// Native helper registration and a fixed-size, read-only XPC bootstrap probe.
// No pathname, file descriptor, command or disk operation is accepted over this interface.
#import <Foundation/Foundation.h>
#import <ServiceManagement/ServiceManagement.h>
#include <dispatch/dispatch.h>
#include <errno.h>
#include <limits.h>
#include <stdint.h>
#include <unistd.h>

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

@interface NibosListener : NSObject <NSXPCListenerDelegate>
@property (strong, nonatomic) NSLock *lock;
@property (strong, nonatomic) NSMutableSet<NSXPCConnection *> *connections;
@property (nonatomic) NSTimeInterval lastActivity;
@property (nonatomic) BOOL closing;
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
    [self.lock lock];
    if (self.closing || self.connections.count >= 8) { [self.lock unlock]; return NO; }
    [self.connections addObject:connection];
    self.lastActivity = NSProcessInfo.processInfo.systemUptime;
    [self.lock unlock];
    connection.exportedInterface = [NSXPCInterface interfaceWithProtocol:@protocol(NibosBootstrap)];
    connection.exportedObject = [NibosProbe new];
    __weak NibosListener *weakSelf = self;
    __weak NSXPCConnection *weakConnection = connection;
    connection.invalidationHandler = ^{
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
                   dispatch_get_global_queue(QOS_CLASS_UTILITY, 0), ^{ [weakConnection invalidate]; });
    return YES;
}
- (BOOL)idle {
    [self.lock lock];
    BOOL idle = self.connections.count == 0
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
        || ![plist[@"ProgramArguments"] isEqual:@[@"nibos-card-helper", @"--native-service"]]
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

int nibos_macos_service_register(void) {
    @autoreleasepool {
        if (!has_app_bundle() || geteuid() == 0) return EINVAL;
        SMAppService *service = [SMAppService daemonServiceWithPlistName:ServicePlist];
        if (service.status == SMAppServiceStatusEnabled || service.status == SMAppServiceStatusRequiresApproval) return 0;
        NSError *error = nil;
        return [service registerAndReturnError:&error] ? 0 : registration_error(error);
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

int nibos_macos_service_probe(const uint64_t *nonce, uint32_t *observed_uid) {
    if (!nonce || !observed_uid || geteuid() == 0) return EINVAL;
    @autoreleasepool {
        if (!has_app_bundle()) return EINVAL;
        const uint64_t a = nonce[0], b = nonce[1], c = nonce[2], d = nonce[3];
        NSXPCConnection *connection = [[NSXPCConnection alloc]
            initWithMachServiceName:ServiceName options:NSXPCConnectionPrivileged];
        connection.remoteObjectInterface = [NSXPCInterface interfaceWithProtocol:@protocol(NibosBootstrap)];
        NibosOutcome *outcome = [NibosOutcome new];
        connection.invalidationHandler = ^{ [outcome finish:EPIPE uid:UINT32_MAX]; };
        connection.interruptionHandler = ^{ [outcome finish:EPIPE uid:UINT32_MAX]; };
        [connection resume];
        id<NibosBootstrap> proxy = [connection remoteObjectProxyWithErrorHandler:^(NSError *error) {
            (void)error; [outcome finish:EIO uid:UINT32_MAX];
        }];
        [proxy probe:a second:b third:c fourth:d
            reply:^(uint64_t x, uint64_t y, uint64_t z, uint64_t w, uint32_t uid) {
                BOOL correct = x == a && y == b && z == c && w == d && uid == 0
                    && connection.effectiveUserIdentifier == 0;
                [outcome finish:(correct ? 0 : EPERM) uid:uid];
            }];
        long expired = dispatch_semaphore_wait(outcome.ready,
            dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC));
        [connection invalidate];
        if (expired) return ETIMEDOUT;
        [outcome.lock lock];
        int code = outcome.code;
        if (code == 0) *observed_uid = outcome.uid;
        [outcome.lock unlock];
        return code;
    }
}

int nibos_macos_service_main(void) {
    if (geteuid() != 0) return EPERM;
    @autoreleasepool {
        __attribute__((objc_precise_lifetime)) NibosListener *delegate = [NibosListener new];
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
