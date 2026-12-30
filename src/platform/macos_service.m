// Native service registration, read-only bootstrap and staged operation ownership.
// Operation sessions require exact installed peer identity and an existing right.
// No caller path or command is accepted over XPC; only an anonymous byte endpoint.
#import <Foundation/Foundation.h>
#import <ServiceManagement/ServiceManagement.h>
#include <dispatch/dispatch.h>
#include <errno.h>
#include <limits.h>
#include <stdint.h>
#include <unistd.h>
#include "macos_code_internal.h"
#include "macos_operation_internal.h"
#include "macos_authorization_internal.h"
#include <fcntl.h>
#include <sys/socket.h>
#include <string.h>

static NSString * const ServiceName = @"io.github.uglyegg.nibos-card-installer.helper";
static NSString * const ServicePlist = @"io.github.uglyegg.nibos-card-installer.helper.plist";
_Static_assert(SMAppServiceStatusNotRegistered == 0, "Rust registration state");
_Static_assert(SMAppServiceStatusEnabled == 1, "Rust enabled state");
_Static_assert(SMAppServiceStatusRequiresApproval == 2, "Rust approval state");
_Static_assert(SMAppServiceStatusNotFound == 3, "Rust missing state");

@protocol NibosBootstrap
- (void)probe:(uint64_t)a second:(uint64_t)b third:(uint64_t)c fourth:(uint64_t)d
        reply:(void (^)(uint64_t, uint64_t, uint64_t, uint64_t, uint32_t))reply;
@end

@interface NibosProbe : NSObject <NibosBootstrap>
@end
@implementation NibosProbe
- (void)probe:(uint64_t)a second:(uint64_t)b third:(uint64_t)c fourth:(uint64_t)d
        reply:(void (^)(uint64_t, uint64_t, uint64_t, uint64_t, uint32_t))reply {
    reply(a, b, c, d, (uint32_t)geteuid());
}
@end

// A strict, read-only handshake is distinct from the legacy nonce diagnostic.
// Only this interface can be extended into an authenticated operation protocol.
@protocol NibosAuthenticatedBootstrap <NibosBootstrap>
- (void)authenticatedProbe:(uint64_t)a second:(uint64_t)b third:(uint64_t)c fourth:(uint64_t)d
        reply:(void (^)(uint64_t, uint64_t, uint64_t, uint64_t, uint32_t))reply;
@end

@interface NibosProbeCode : NSObject
@property (nonatomic) void *owner;
- (int)close;
@end
@implementation NibosProbeCode
- (int)close {
    void *owner = self.owner; self.owner = NULL;
    return owner ? nibos_macos_code_release(owner) : 0;
}
- (void)dealloc { (void)[self close]; }
@end
static NibosProbeCode *probe_code(unsigned role, int *status) {
    *status = EACCES;
    if (role > 1 || (role == 1 ? geteuid() != 0 : geteuid() == 0)) return nil;
    NibosProbeCode *trust = [NibosProbeCode new];
    void *owner = NULL;
    int code = nibos_macos_code_open(&owner);
    trust.owner = owner;
    if (!code) code = nibos_macos_code_check_self(owner, role);
    if (code) { *status = [trust close] ? EIO : code; return nil; }
    *status = 0;
    return trust;
}
static int require_peer(NibosProbeCode *trust, unsigned role, NSXPCConnection *connection) {
    CFStringRef requirement = NULL;
    int code = nibos_macos_code_copy_requirement(trust.owner, role, &requirement);
    if (code) return code;
    @try { [connection setCodeSigningRequirement:(__bridge NSString *)requirement]; }
    @catch (NSException *exception) { (void)exception; code = EPROTO; }
    CFRelease(requirement);
    return code;
}
@interface NibosAuthenticatedProbe : NSObject <NibosAuthenticatedBootstrap>
@property (strong, nonatomic) NibosProbeCode *trust;
@property (weak, nonatomic) NSXPCConnection *connection;
@end
@implementation NibosAuthenticatedProbe
- (void)probe:(uint64_t)a second:(uint64_t)b third:(uint64_t)c fourth:(uint64_t)d
        reply:(void (^)(uint64_t, uint64_t, uint64_t, uint64_t, uint32_t))reply {
    [self authenticatedProbe:a second:b third:c fourth:d reply:reply];
}
- (void)authenticatedProbe:(uint64_t)a second:(uint64_t)b third:(uint64_t)c fourth:(uint64_t)d
        reply:(void (^)(uint64_t, uint64_t, uint64_t, uint64_t, uint32_t))reply {
    NibosProbeCode *trust = self.trust;
    NSXPCConnection *connection = self.connection;
    @synchronized (trust) {
        // Pin enforcement precedes dispatch; kernel UID is an additional check.
        if (!trust || !connection || geteuid() != 0 || connection.effectiveUserIdentifier == 0
            || nibos_macos_code_revalidate(trust.owner) != 0) {
            [connection invalidate]; return;
        }
        reply(a, b, c, d, (uint32_t)geteuid());
    }
}
@end

@protocol NibosOperationLifetime
- (void)disconnected;
@end
@class NibosListener;
static id operation_exporter(NibosListener *, NibosProbeCode *, NSXPCConnection *, const NibosOperationCallbacks *);
static NSXPCInterface *operation_interface(void);
static BOOL is_operation_exporter(id object);
@interface NibosListener : NSObject <NSXPCListenerDelegate>
@property (strong, nonatomic) NSLock *lock;
@property (strong, nonatomic) NSMutableSet<NSXPCConnection *> *connections;
@property (nonatomic) NSTimeInterval lastActivity;
@property (nonatomic) BOOL closing;
@property (nonatomic) BOOL activeOperation;
@property (nonatomic) const NibosOperationCallbacks *callbacks;
- (BOOL)reserveOperation;
- (void)releaseOperation;
- (BOOL)idle;
@end
@implementation NibosListener
- (instancetype)init {
    self = [super init];
    if (self) {
        _lock = [NSLock new]; _connections = [NSMutableSet new];
        _lastActivity = NSProcessInfo.processInfo.systemUptime;
    }
    return self;
}
- (BOOL)listener:(NSXPCListener *)listener shouldAcceptNewConnection:(NSXPCConnection *)connection {
    (void)listener;
    if (geteuid() != 0 || connection.effectiveUserIdentifier == 0) return NO;
    int nativeStatus = 0;
    NibosProbeCode *trust = probe_code(1, &nativeStatus);
    (void)nativeStatus;
    if (trust) {
        if (require_peer(trust, 0, connection)) { [connection invalidate]; return NO; }
        if (self.callbacks) {
            connection.exportedInterface = operation_interface();
            connection.exportedObject = operation_exporter(self, trust, connection, self.callbacks);
        } else {
            NibosAuthenticatedProbe *probe = [NibosAuthenticatedProbe new];
            probe.trust = trust; probe.connection = connection;
            connection.exportedInterface = [NSXPCInterface interfaceWithProtocol:@protocol(NibosAuthenticatedBootstrap)];
            connection.exportedObject = probe;
        }
    } else {
        // Uninstalled bootstrap diagnostics never acquire operation authority.
        connection.exportedInterface = [NSXPCInterface interfaceWithProtocol:@protocol(NibosBootstrap)];
        connection.exportedObject = [NibosProbe new];
    }
    [self.lock lock];
    if (self.closing || self.connections.count >= 8) {
        [self.lock unlock]; [connection invalidate]; return NO;
    }
    [self.connections addObject:connection];
    self.lastActivity = NSProcessInfo.processInfo.systemUptime;
    [self.lock unlock];
    __weak id weakExport = connection.exportedObject;
    __weak NibosListener *weakSelf = self;
    __weak NSXPCConnection *weakConnection = connection;
    connection.invalidationHandler = ^{
        id exported = weakExport;
        if (is_operation_exporter(exported)) [(id<NibosOperationLifetime>)exported disconnected];
        NibosListener *owner = weakSelf;
        NSXPCConnection *closed = weakConnection;
        if (owner && closed) {
            [owner.lock lock]; [owner.connections removeObject:closed];
            owner.lastActivity = NSProcessInfo.processInfo.systemUptime;
            [owner.lock unlock];
        }
    };
    connection.interruptionHandler = ^{ [weakConnection invalidate]; };
    [connection resume];
    // Bound idle clients without retaining the connection through the timer.
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC),
                   dispatch_get_global_queue(QOS_CLASS_UTILITY, 0), ^{
                       NSXPCConnection *connection = weakConnection;
                       if (!is_operation_exporter(connection.exportedObject)) [connection invalidate];
                   });
    return YES;
}
- (BOOL)reserveOperation {
    [self.lock lock];
    BOOL available = !self.closing && !self.activeOperation;
    if (available) { self.activeOperation = YES; self.lastActivity = NSProcessInfo.processInfo.systemUptime; }
    [self.lock unlock]; return available;
}
- (void)releaseOperation {
    [self.lock lock]; self.activeOperation = NO;
    self.lastActivity = NSProcessInfo.processInfo.systemUptime; [self.lock unlock];
}
- (BOOL)idle {
    [self.lock lock];
    BOOL idle = self.connections.count == 0 && !self.activeOperation
        && NSProcessInfo.processInfo.systemUptime - self.lastActivity >= 10;
    if (idle) self.closing = YES;
    [self.lock unlock];
    return idle;
}
@end

// A callback can arrive after the deadline. Its state is heap-owned and contains
// no caller buffer pointers. Completion and connection invalidation have one winner.
@interface NibosOutcome : NSObject
@property (strong, nonatomic) NSLock *lock;
@property (strong, nonatomic) dispatch_semaphore_t ready;
@property (nonatomic) BOOL completed;
@property (nonatomic) int code;
@property (nonatomic) uint32_t uid;
- (void)finish:(int)code uid:(uint32_t)uid;
@end
@implementation NibosOutcome
- (instancetype)init {
    self = [super init];
    if (self) { _lock = [NSLock new]; _ready = dispatch_semaphore_create(0); _code = EIO; }
    return self;
}
- (void)finish:(int)code uid:(uint32_t)uid {
    [self.lock lock];
    if (!self.completed) {
        self.completed = YES; self.code = code; self.uid = uid;
        dispatch_semaphore_signal(self.ready);
    }
    [self.lock unlock];
}
@end

static BOOL has_app_bundle(void) {
    NSBundle *bundle = NSBundle.mainBundle;
    if (![bundle.bundleIdentifier isEqualToString:@"io.github.uglyegg.nibos-card-installer"]
        || [bundle.bundleURL.pathExtension caseInsensitiveCompare:@"app"] != NSOrderedSame) return NO;
    NSURL *plistURL = [bundle.bundleURL URLByAppendingPathComponent:
        [@"Contents/Library/LaunchDaemons/" stringByAppendingString:ServicePlist]];
    NSFileHandle *file = [NSFileHandle fileHandleForReadingFromURL:plistURL error:nil];
    if (!file) return NO;
    NSData *data = [file readDataUpToLength:4097 error:nil];
    BOOL closed = [file closeAndReturnError:nil];
    if (!closed || !data || data.length > 4096) return NO;
    id parsed = [NSPropertyListSerialization propertyListWithData:data options:NSPropertyListImmutable format:nil error:nil];
    if (![parsed isKindOfClass:NSDictionary.class]) return NO;
    NSDictionary *plist = parsed;
    NSSet *keys = [NSSet setWithArray:@[@"Label", @"BundleProgram", @"ProgramArguments", @"MachServices", @"ProcessType"]];
    if (![[NSSet setWithArray:plist.allKeys] isEqualToSet:keys]) return NO;
    if (![plist[@"Label"] isEqual:ServiceName]
        || ![plist[@"BundleProgram"] isEqual:@"Contents/MacOS/nibos-card-helper"]
        || ![plist[@"ProgramArguments"] isEqual:@[@"nibos-card-helper", @"--native-operation-service"]]
        || ![plist[@"MachServices"] isEqual:@{ServiceName: @YES}]
        || ![plist[@"ProcessType"] isEqual:@"Background"]) return NO;
    NSURL *helper = [bundle.bundleURL URLByAppendingPathComponent:@"Contents/MacOS/nibos-card-helper"];
    NSDictionary *attributes = [NSFileManager.defaultManager attributesOfItemAtPath:helper.path error:nil];
    return [attributes[NSFileType] isEqual:NSFileTypeRegular]
        && [NSFileManager.defaultManager isExecutableFileAtPath:helper.path];
}

static int registration_error(NSError *error) {
    return error && error.code > 0 && error.code <= INT_MAX ? (int)error.code : EPERM;
}

int nibos_macos_service_status(void) {
    @autoreleasepool {
        if (!has_app_bundle() || geteuid() == 0) return -EINVAL;
        return (int)[SMAppService daemonServiceWithPlistName:ServicePlist].status;
    }
}

static NibosProbeCode *registration_code(int *status) {
    if (!has_app_bundle() || geteuid() == 0) { *status = EINVAL; return nil; }
    NibosProbeCode *trust = probe_code(0, status);
    if (!trust) return nil;
    *status = nibos_macos_code_check_registration(trust.owner);
    if (*status) { if ([trust close]) *status = EIO; return nil; }
    return trust;
}

// Read-only entry for testing/setup guidance. It never queries or mutates
// Service Management. The real registration holds the same trust owner below.
int nibos_macos_service_registration_preflight(void) {
    @autoreleasepool {
        int code = 0;
        NibosProbeCode *trust = registration_code(&code);
        if (!trust) return code;
        return [trust close];
    }
}

int nibos_macos_service_register(uint32_t *completion) {
    if (!completion) return EINVAL;
    *completion = NibosRegistrationRejected;
    @autoreleasepool {
        int code = 0;
        NibosProbeCode *trust = registration_code(&code);
        if (!trust) return code; // No SMAppService object or setup attempt yet.
        BOOL uncertain = NO;
        @try {
            SMAppService *service = [SMAppService daemonServiceWithPlistName:ServicePlist];
            SMAppServiceStatus state = service.status;
            if (state != SMAppServiceStatusEnabled && state != SMAppServiceStatusRequiresApproval) {
                NSError *error = nil;
                code = [service registerAndReturnError:&error] ? 0 : registration_error(error);
            }
        } @catch (NSException *exception) {
            (void)exception; code = EPROTO; uncertain = YES;
        }
        int revalidated = nibos_macos_code_revalidate(trust.owner);
        int closed = [trust close];
        *completion = uncertain || revalidated || closed ? NibosRegistrationUncertain : NibosRegistrationChecked;
        return revalidated || closed ? EIO : code;
    }
}

int nibos_macos_service_unregister(void) {
    @autoreleasepool {
        if (!has_app_bundle() || geteuid() == 0) return EINVAL;
        SMAppService *service = [SMAppService daemonServiceWithPlistName:ServicePlist];
        if (service.status == SMAppServiceStatusNotRegistered) return 0;
        NSError *error = nil;
        return [service unregisterAndReturnError:&error] ? 0 : registration_error(error);
    }
}

static int service_probe(const uint64_t *nonce, uint32_t *observed_uid, BOOL authenticated) {
    if (!nonce || !observed_uid || geteuid() == 0) return EINVAL;
    @autoreleasepool {
        if (!has_app_bundle()) return EINVAL;
        int code = 0;
        NibosProbeCode *trust = authenticated ? probe_code(0, &code) : nil;
        if (authenticated && !trust) return code;
        const uint64_t a = nonce[0], b = nonce[1], c = nonce[2], d = nonce[3];
        NSXPCConnection *connection = [[NSXPCConnection alloc]
            initWithMachServiceName:ServiceName options:NSXPCConnectionPrivileged];
        if (authenticated) {
            code = require_peer(trust, 1, connection);
            if (code) { [connection invalidate]; return [trust close] ? EIO : code; }
        }
        connection.remoteObjectInterface = [NSXPCInterface interfaceWithProtocol:
            authenticated ? @protocol(NibosAuthenticatedBootstrap) : @protocol(NibosBootstrap)];
        NibosOutcome *outcome = [NibosOutcome new];
        connection.invalidationHandler = ^{ [outcome finish:EPIPE uid:UINT32_MAX]; };
        connection.interruptionHandler = ^{ [outcome finish:EPIPE uid:UINT32_MAX]; };
        [connection resume];
        id proxy = [connection remoteObjectProxyWithErrorHandler:^(NSError *error) {
            (void)error; [outcome finish:EIO uid:UINT32_MAX];
        }];
        void (^reply)(uint64_t, uint64_t, uint64_t, uint64_t, uint32_t) =
            ^(uint64_t x, uint64_t y, uint64_t z, uint64_t w, uint32_t uid) {
                BOOL correct = x == a && y == b && z == c && w == d && uid == 0
                    && connection.effectiveUserIdentifier == 0;
                [outcome finish:(correct ? 0 : EPERM) uid:uid];
            };
        if (authenticated) [(id<NibosAuthenticatedBootstrap>)proxy authenticatedProbe:a second:b third:c fourth:d reply:reply];
        else [(id<NibosBootstrap>)proxy probe:a second:b third:c fourth:d reply:reply];
        long expired = dispatch_semaphore_wait(outcome.ready,
            dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC));
        [connection invalidate];
        [outcome.lock lock];
        code = expired ? ETIMEDOUT : outcome.code;
        uint32_t uid = outcome.uid;
        [outcome.lock unlock];
        // Only this worker owns trust. Late callbacks never touch its C handle.
        if (!code && trust) code = nibos_macos_code_revalidate(trust.owner);
        if ([trust close]) code = EIO;
        if (!code) *observed_uid = uid;
        return code;
    }
}

static int service_main(const NibosOperationCallbacks *callbacks) {
    if (geteuid() != 0) return EPERM;
    @autoreleasepool {
        __attribute__((objc_precise_lifetime)) NibosListener *delegate = [NibosListener new];
        delegate.callbacks = callbacks;
        NSXPCListener *listener = [[NSXPCListener alloc] initWithMachServiceName:ServiceName];
        listener.delegate = delegate;
        [listener resume];
        NSTimer *timer = [NSTimer scheduledTimerWithTimeInterval:1 repeats:YES block:^(NSTimer *tick) { (void)tick; }];
        while (![delegate idle]) {
            [[NSRunLoop currentRunLoop] runMode:NSDefaultRunLoopMode beforeDate:[NSDate dateWithTimeIntervalSinceNow:1]];
        }
        [timer invalidate];
        [listener invalidate];
        return 0; // Idle exit; launchd may start a fresh process for the next request.
    }
}

int nibos_macos_service_probe(const uint64_t *nonce, uint32_t *observed_uid) {
    return service_probe(nonce, observed_uid, NO);
}
int nibos_macos_service_authenticated_probe(const uint64_t *nonce, uint32_t *observed_uid) {
    return service_probe(nonce, observed_uid, YES);
}

int nibos_macos_service_main(void) { return service_main(NULL); }
int nibos_macos_service_main_with_operations(const NibosOperationCallbacks *callbacks) {
    if (!callbacks || !callbacks->create || !callbacks->run || !callbacks->cancel || !callbacks->release) return EINVAL;
    return service_main(callbacks);
}

@protocol NibosOperations <NibosAuthenticatedBootstrap>
- (void)beginOperationAuth:(uint64_t)a second:(uint64_t)b third:(uint64_t)c fourth:(uint64_t)d
        reply:(void (^)(NSFileHandle *, int32_t))reply;
- (void)activateOperation:(void (^)(int32_t))reply;
- (void)finishOperation:(void (^)(int32_t))reply;
@end
typedef NS_ENUM(NSUInteger, NibosOperationState) {
    NibosOperationFresh, NibosOperationClaiming, NibosOperationPending,
    NibosOperationRunning, NibosOperationFinished
};
@interface NibosOperationProbe : NibosAuthenticatedProbe <NibosOperations, NibosOperationLifetime>
@property (weak, nonatomic) NibosListener *lifecycle;
@property (nonatomic) NibosOperationCallbacks callbacks;
@property (nonatomic) NibosOperationState state;
@property (nonatomic) BOOL reserved;
@property (nonatomic) void *ticket;
@property (nonatomic) void *worker;
@property (strong, nonatomic) NSFileHandle *published;
@property (copy, nonatomic) void (^waiter)(int32_t);
@property (nonatomic) int result;
- (void)complete:(int)code;
@end
@implementation NibosOperationProbe
// Caller serializes on self. Only after run returns may this release a worker.
- (void)complete:(int)code {
    if (self.state == NibosOperationFinished) return;
    if (self.published) {
        if (![self.published closeAndReturnError:nil]) code = EIO;
        self.published = nil;
    }
    void *worker = self.worker; self.worker = NULL;
    if (worker) self.callbacks.release(worker);
    void *ticket = self.ticket; self.ticket = NULL;
    if (ticket && nibos_macos_authorization_release(ticket)) code = EIO;
    if (self.reserved) { self.reserved = NO; [self.lifecycle releaseOperation]; }
    self.result = code; self.state = NibosOperationFinished;
    void (^waiter)(int32_t) = self.waiter; self.waiter = nil;
    if (waiter) waiter((int32_t)code);
    __weak NSXPCConnection *connection = self.connection;
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 15 * NSEC_PER_SEC),
        dispatch_get_global_queue(QOS_CLASS_UTILITY, 0), ^{ [connection invalidate]; });
}
- (void)beginOperationAuth:(uint64_t)a second:(uint64_t)b third:(uint64_t)c fourth:(uint64_t)d
        reply:(void (^)(NSFileHandle *, int32_t))reply {
    @synchronized (self) {
        if (self.state != NibosOperationFresh) { reply(nil, EALREADY); return; }
        self.state = NibosOperationClaiming;
        NSXPCConnection *connection = self.connection;
        int code = 0;
        @synchronized (self.trust) {
            if (!connection || geteuid() != 0 || connection.effectiveUserIdentifier == 0) code = EACCES;
            else code = nibos_macos_code_revalidate(self.trust.owner);
        }
        if (!code && ![self.lifecycle reserveOperation]) code = EBUSY;
        if (!code) self.reserved = YES;
        if (code) { [self complete:code]; reply(nil, code); return; }
        uint64_t words[4] = {a, b, c, d};
        void *ticket = NULL;
        code = nibos_macos_authorization_claim(&ticket, (const uint8_t *)words, sizeof(words));
        volatile uint64_t *clear = words;
        for (size_t i = 0; i < 4; ++i) clear[i] = 0;
        self.ticket = ticket;
        if (code) {
            [self complete:code];
            // Distinguish this authenticated helper's explicit right refusal
            // from a local trust error, unavailable service or lost RPC.
            reply(nil, self.result == EACCES ? EAUTH : self.result); return;
        }
        int endpoints[2] = {-1, -1};
        if (socketpair(AF_UNIX, SOCK_STREAM, 0, endpoints) != 0) code = errno;
        for (unsigned i = 0; !code && i < 2; ++i) {
            int flags = fcntl(endpoints[i], F_GETFD);
            if (flags < 0 || fcntl(endpoints[i], F_SETFD, flags | FD_CLOEXEC) != 0) code = errno;
        }
        if (!code) {
            self.worker = self.callbacks.create(endpoints[0]);
            endpoints[0] = -1; // create consumes the endpoint even on failure.
            if (!self.worker) code = EIO;
        }
        if (!code) {
            self.published = [[NSFileHandle alloc] initWithFileDescriptor:endpoints[1] closeOnDealloc:YES];
            if (!self.published) code = EIO;
            else endpoints[1] = -1;
        }
        for (unsigned i = 0; i < 2; ++i) if (endpoints[i] >= 0 && close(endpoints[i]) != 0) code = EIO;
        if (code) { [self complete:code]; reply(nil, self.result); return; }
        self.state = NibosOperationPending;
        reply(self.published, 0);
    }
}
- (void)activateOperation:(void (^)(int32_t))reply {
    @synchronized (self) {
        if (self.state != NibosOperationPending) { reply(EINVAL); return; }
        int code = 0;
        @synchronized (self.trust) {
            if (!self.connection || geteuid() != 0
                || self.connection.effectiveUserIdentifier == 0) code = EACCES;
            else code = nibos_macos_code_revalidate(self.trust.owner);
        }
        if (code) { [self complete:code]; reply(self.result); return; }
        // Receiver explicitly owns a duplicate now. Retire the publication alias
        // before starting I/O; XPC encoder lifetime cannot keep the peer alive.
        if (![self.published closeAndReturnError:nil]) {
            [self complete:EIO]; reply(self.result); return;
        }
        self.published = nil;
        self.state = NibosOperationRunning;
        reply(0);
        dispatch_async(dispatch_get_global_queue(QOS_CLASS_UTILITY, 0), ^{
            @autoreleasepool {
                int result = self.callbacks.run(self.worker);
                @synchronized (self) { [self complete:result]; }
            }
        });
    }
}
- (void)finishOperation:(void (^)(int32_t))reply {
    @synchronized (self) {
        if (self.state == NibosOperationFinished) { reply(self.result); return; }
        if (self.waiter) { reply(EALREADY); return; }
        if (self.state != NibosOperationRunning) {
            [self complete:ECANCELED]; reply(self.result); return;
        }
        self.waiter = reply; // Only the same owned worker can complete this call.
    }
}
- (void)disconnected {
    @synchronized (self) {
        if (self.state == NibosOperationRunning) {
            if (self.worker) self.callbacks.cancel(self.worker);
            // No descriptor/card/ticket release underneath run or an active flush.
        } else [self complete:ECANCELED];
    }
}
- (void)dealloc { [self disconnected]; }
@end
static NSXPCInterface *operation_interface(void) {
    NSXPCInterface *interface = [NSXPCInterface interfaceWithProtocol:@protocol(NibosOperations)];
    [interface setClasses:[NSSet setWithObject:NSFileHandle.class]
        forSelector:@selector(beginOperationAuth:second:third:fourth:reply:) argumentIndex:0 ofReply:YES];
    return interface;
}
static BOOL is_operation_exporter(id object) { return [object isKindOfClass:NibosOperationProbe.class]; }
static id operation_exporter(NibosListener *lifecycle, NibosProbeCode *trust,
    NSXPCConnection *connection, const NibosOperationCallbacks *callbacks) {
    NibosOperationProbe *operation = [NibosOperationProbe new];
    operation.lifecycle = lifecycle; operation.trust = trust; operation.connection = connection;
    operation.callbacks = *callbacks;
    __weak NibosOperationProbe *weak = operation;
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 30 * NSEC_PER_SEC),
        dispatch_get_global_queue(QOS_CLASS_UTILITY, 0), ^{
            NibosOperationProbe *operation = weak;
            if (!operation) return;
            @synchronized (operation) {
                if (operation.state == NibosOperationFresh || operation.state == NibosOperationPending) {
                    [operation disconnected]; [operation.connection invalidate];
                }
            }
        });
    return operation;
}

@interface NibosOperationCall : NSObject
@property (strong, nonatomic) NSLock *lock;
@property (strong, nonatomic) dispatch_semaphore_t ready;
@property (nonatomic) BOOL completed;
@property (nonatomic) int code;
@property (strong, nonatomic) NSFileHandle *file;
- (void)complete:(int)code file:(NSFileHandle *)file;
@end
@implementation NibosOperationCall
- (instancetype)init {
    self = [super init];
    if (self) { _lock = [NSLock new]; _ready = dispatch_semaphore_create(0); _code = EIO; }
    return self;
}
- (void)complete:(int)code file:(NSFileHandle *)file {
    [self.lock lock];
    if (!self.completed) {
        self.completed = YES; self.code = code; self.file = file;
        dispatch_semaphore_signal(self.ready);
    } else if (file) [file closeAndReturnError:nil];
    [self.lock unlock];
}
@end
@interface NibosClientOperation : NSObject
@property (strong, nonatomic) NSLock *lock;
@property (strong, nonatomic) NSXPCConnection *connection;
@property (strong, nonatomic) NibosProbeCode *trust;
@property (strong, nonatomic) NibosOperationCall *call;
@property (nonatomic) NibosPeerMonitor monitor;
@property (nonatomic) BOOL lost;
- (void)markLost;
- (int)close;
@end
@implementation NibosClientOperation
- (instancetype)init { self = [super init]; if (self) _lock = [NSLock new]; return self; }
- (void)markLost {
    [self.lock lock];
    self.lost = YES;
    NibosPeerMonitor monitor = self.monitor;
    if (monitor.lost) monitor.lost(monitor.context); // Must not reenter this owner.
    NibosOperationCall *call = self.call;
    [self.lock unlock];
    [call complete:EPIPE file:nil];
}
- (int)close {
    [self.lock lock];
    self.lost = YES;
    NibosPeerMonitor monitor = self.monitor;
    if (monitor.lost) monitor.lost(monitor.context);
    self.monitor = (NibosPeerMonitor){0};
    NibosOperationCall *call = self.call; self.call = nil;
    NSXPCConnection *connection = self.connection; self.connection = nil;
    NibosProbeCode *trust = self.trust; self.trust = nil;
    [self.lock unlock];
    [call complete:EPIPE file:nil];
    [connection invalidate];
    int code = [trust close];
    if (monitor.release) monitor.release(monitor.context);
    return code;
}
- (void)dealloc { (void)[self close]; }
@end
static int wait_operation_call(NibosOperationCall *call, uint64_t seconds) {
    long expired = dispatch_semaphore_wait(call.ready,
        dispatch_time(DISPATCH_TIME_NOW, (int64_t)seconds * NSEC_PER_SEC));
    if (expired) [call complete:ETIMEDOUT file:nil];
    [call.lock lock]; int code = call.code; [call.lock unlock];
    return code;
}
static NibosOperationCall *start_operation_call(NibosClientOperation *owner) {
    NibosOperationCall *call = [NibosOperationCall new];
    [owner.lock lock];
    owner.call = call;
    if (owner.lost) [call complete:EPIPE file:nil];
    [owner.lock unlock];
    return call;
}
static id<NibosOperations> operation_proxy(NibosClientOperation *owner, NibosOperationCall *call) {
    __weak NibosClientOperation *weak = owner;
    return [owner.connection remoteObjectProxyWithErrorHandler:^(NSError *error) {
        (void)error; [call complete:EIO file:nil]; [weak markLost];
    }];
}
int nibos_macos_operation_preflight(void) {
    @autoreleasepool {
        if (geteuid() == 0 || !has_app_bundle()) return EINVAL;
        int code = 0;
        NibosProbeCode *trust = probe_code(0, &code);
        if (!trust) return code;
        return [trust close];
    }
}
int nibos_macos_operation_begin(const uint8_t *form, size_t length,
    NibosPeerMonitor monitor, void **raw, int *descriptor) {
    if (raw) *raw = NULL;
    if (descriptor) *descriptor = -1;
    @autoreleasepool {
        NibosClientOperation *owner = [NibosClientOperation new];
        owner.monitor = monitor;
        if (!raw || !descriptor || !form || length != 32 || !monitor.lost || !monitor.release
            || geteuid() == 0 || !has_app_bundle()) { (void)[owner close]; return EINVAL; }
        int code = 0;
        owner.trust = probe_code(0, &code);
        if (!owner.trust) return [owner close] ? EIO : code;
        NSXPCConnection *connection = [[NSXPCConnection alloc]
            initWithMachServiceName:ServiceName options:NSXPCConnectionPrivileged];
        owner.connection = connection;
        code = require_peer(owner.trust, 1, connection);
        if (code) return [owner close] ? EIO : code;
        connection.remoteObjectInterface = operation_interface();
        __weak NibosClientOperation *weak = owner;
        connection.invalidationHandler = ^{ [weak markLost]; };
        connection.interruptionHandler = ^{ [weak markLost]; };
        NibosOperationCall *call = start_operation_call(owner);
        [connection resume];
        uint64_t words[4]; memcpy(words, form, sizeof(words));
        [operation_proxy(owner, call) beginOperationAuth:words[0] second:words[1] third:words[2] fourth:words[3]
            reply:^(NSFileHandle *file, int32_t status) {
                BOOL trusted = connection.effectiveUserIdentifier == 0;
                if (status || !trusted || ![file isKindOfClass:NSFileHandle.class]) {
                    [file closeAndReturnError:nil];
                    [call complete:(status ? status : EACCES) file:nil];
                } else [call complete:0 file:file];
            }];
        volatile uint64_t *clear = words; for (size_t i = 0; i < 4; ++i) clear[i] = 0;
        code = wait_operation_call(call, 5);
        int copied = -1;
        [call.lock lock];
        NSFileHandle *file = call.file; call.file = nil;
        [call.lock unlock];
        if (!code) {
            copied = fcntl(file.fileDescriptor, F_DUPFD_CLOEXEC, 0);
            if (copied < 0) code = errno;
        }
        if (file && ![file closeAndReturnError:nil]) code = EIO;
        if (!code) code = nibos_macos_code_revalidate(owner.trust.owner);
        if (code) {
            if (copied >= 0) (void)close(copied);
            return [owner close] ? EIO : code;
        }
        *descriptor = copied;
        *raw = (__bridge_retained void *)owner;
        return 0;
    }
}
int nibos_macos_operation_activate(void *raw) {
    if (!raw) return EINVAL;
    @autoreleasepool {
        NibosClientOperation *owner = (__bridge NibosClientOperation *)raw;
        int code = nibos_macos_code_revalidate(owner.trust.owner);
        if (code) return code;
        NibosOperationCall *call = start_operation_call(owner);
        [operation_proxy(owner, call) activateOperation:^(int32_t status) { [call complete:status file:nil]; }];
        return wait_operation_call(call, 5);
    }
}
int nibos_macos_operation_finish(void *raw) {
    if (!raw) return EINVAL;
    @autoreleasepool {
        NibosClientOperation *owner = CFBridgingRelease(raw);
        NibosOperationCall *call = start_operation_call(owner);
        [operation_proxy(owner, call) finishOperation:^(int32_t status) { [call complete:status file:nil]; }];
        int code = wait_operation_call(call, 7200);
        return [owner close] ? EIO : code;
    }
}
void nibos_macos_operation_abandon(void *raw) {
    if (!raw) return;
    @autoreleasepool { NibosClientOperation *owner = CFBridgingRelease(raw); (void)[owner close]; }
}
