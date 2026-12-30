// Independent same-identifier sender bypasses the client's self checks.
// It must observe explicit XPC rejection, not mistake a timeout for rejection.
#ifdef NDEBUG
#error Peer rejection tests require assertions
#endif
#import <Foundation/Foundation.h>
#include <assert.h>
#include <unistd.h>
@protocol NibosAuthenticatedBootstrap
- (void)authenticatedProbe:(uint64_t)a second:(uint64_t)b third:(uint64_t)c fourth:(uint64_t)d
        reply:(void (^)(uint64_t, uint64_t, uint64_t, uint64_t, uint32_t))reply;
@end
int main(void) {
    assert(geteuid() != 0);
    @autoreleasepool {
        NSXPCConnection *connection = [[NSXPCConnection alloc] initWithMachServiceName:@"io.github.uglyegg.nibos-card-installer.helper" options:NSXPCConnectionPrivileged];
        connection.remoteObjectInterface = [NSXPCInterface interfaceWithProtocol:@protocol(NibosAuthenticatedBootstrap)];
        NSLock *lock = [NSLock new];
        dispatch_semaphore_t ready = dispatch_semaphore_create(0);
        __block BOOL replied = NO, rejected = NO;
        void (^failure)(void) = ^{ [lock lock]; rejected = YES; [lock unlock]; dispatch_semaphore_signal(ready); };
        connection.invalidationHandler = failure;
        connection.interruptionHandler = failure;
        [connection resume];
        id<NibosAuthenticatedBootstrap> proxy = [connection remoteObjectProxyWithErrorHandler:^(NSError *error) { (void)error; failure(); }];
        [proxy authenticatedProbe:1 second:2 third:3 fourth:4 reply:^(uint64_t a, uint64_t b, uint64_t c, uint64_t d, uint32_t uid) {
            (void)a; (void)b; (void)c; (void)d; (void)uid;
            [lock lock]; replied = YES; [lock unlock]; dispatch_semaphore_signal(ready);
        }];
        long expired = dispatch_semaphore_wait(ready, dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC));
        [lock lock]; BOOL correct = !expired && rejected && !replied; [lock unlock];
        [connection invalidate];
        assert(correct);
    }
    return 0;
}
