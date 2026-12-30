// Native operation ownership tests. No service registration, rights requests,
// valid external forms, disk opens or operation admission occurs in this test.
// Private state is exercised directly; this is not an authenticated XPC proof.
#include "../../src/platform/macos_service.m"
#include <assert.h>
#include <stdatomic.h>

typedef struct { atomic_int lost; atomic_int released; } Monitor;
static void monitor_lost(void *raw) { Monitor *m = raw; atomic_fetch_add(&m->lost, 1); }
static void monitor_release(void *raw) { Monitor *m = raw; atomic_fetch_add(&m->released, 1); }
static NibosPeerMonitor monitor(Monitor *m) {
    return (NibosPeerMonitor){m, monitor_lost, monitor_release};
}
typedef struct { atomic_int cancelled; atomic_int released; } Worker;
static void *create_worker(int fd) { (void)close(fd); return NULL; }
static int run_worker(void *raw) { (void)raw; return 0; }
static void cancel_worker(void *raw) { Worker *w = raw; atomic_store(&w->cancelled, 1); }
static void release_worker(void *raw) { Worker *w = raw; atomic_fetch_add(&w->released, 1); }
static const NibosOperationCallbacks callbacks = {create_worker, run_worker, cancel_worker, release_worker};
static void wait_test(dispatch_semaphore_t semaphore) {
    assert(dispatch_semaphore_wait(semaphore, dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC)) == 0);
}
int main(void) {
    @autoreleasepool {
        // Invalid arguments cannot enter launchd or ask for authorization, and
        // every provided monitor reference has exactly one release.
        uint8_t form[32] = {0};
        for (unsigned variant = 0; variant < 4; ++variant) {
            Monitor m = {0}; void *owner = (void *)1; int fd = 999;
            int code = nibos_macos_operation_begin(variant == 0 ? NULL : form,
                variant == 1 ? 31 : sizeof(form), monitor(&m),
                variant == 2 ? NULL : &owner, variant == 3 ? NULL : &fd);
            assert(code == EINVAL);
            if (variant != 2) assert(owner == NULL);
            if (variant != 3) assert(fd == -1);
            assert(atomic_load(&m.released) == 1);
        }
        assert(nibos_macos_operation_activate(NULL) == EINVAL);
        assert(nibos_macos_operation_finish(NULL) == EINVAL);
        nibos_macos_operation_abandon(NULL);
        assert(nibos_macos_service_main_with_operations(NULL) == EINVAL);
        NibosOperationCallbacks invalid = callbacks; invalid.cancel = NULL;
        assert(nibos_macos_service_main_with_operations(&invalid) == EINVAL);
        assert(operation_interface() != nil);

        // A late reply owns only heap state. Its descriptor is closed when a
        // timeout/connection failure has already won; no stack output is kept.
        int sockets[2]; assert(socketpair(AF_UNIX, SOCK_STREAM, 0, sockets) == 0);
        NibosOperationCall *call = [NibosOperationCall new];
        [call complete:ETIMEDOUT file:nil];
        NSFileHandle *late = [[NSFileHandle alloc] initWithFileDescriptor:sockets[0] closeOnDealloc:YES];
        [call complete:0 file:late];
        assert(call.code == ETIMEDOUT && !call.file);
        assert(fcntl(sockets[0], F_GETFD) == -1 && errno == EBADF);
        assert(close(sockets[1]) == 0);

        NibosListener *listener = [NibosListener new];
        assert([listener reserveOperation]); assert(![listener reserveOperation]);
        Worker pending = {0};
        NibosOperationProbe *operation = [NibosOperationProbe new];
        operation.callbacks = callbacks; operation.lifecycle = listener;
        operation.reserved = YES; operation.worker = &pending;
        operation.state = NibosOperationPending;
        assert(socketpair(AF_UNIX, SOCK_STREAM, 0, sockets) == 0);
        operation.published = [[NSFileHandle alloc] initWithFileDescriptor:sockets[0] closeOnDealloc:YES];
        [operation disconnected]; [operation disconnected];
        assert(operation.state == NibosOperationFinished);
        assert(operation.result == ECANCELED);
        assert(atomic_load(&pending.released) == 1);
        assert(!listener.activeOperation);
        assert(fcntl(sockets[0], F_GETFD) == -1 && errno == EBADF);
        assert(close(sockets[1]) == 0);
        __block int duplicate = 0;
        [operation beginOperationAuth:0 second:0 third:0 fourth:0 reply:^(NSFileHandle *file, int32_t code) {
            assert(!file && code == EALREADY); ++duplicate;
        }];
        assert(duplicate == 1);

        // Model an already-running worker, without granting or entering one.
        // Control loss may only signal it. The real completion path retains the
        // slot and resources until the worker reports it has finished cleanup.
        Worker running = {0};
        Worker *running_pointer = &running;
        operation = [NibosOperationProbe new];
        operation.callbacks = callbacks; operation.lifecycle = listener;
        operation.reserved = [listener reserveOperation]; assert(operation.reserved);
        operation.worker = &running; operation.state = NibosOperationRunning;
        dispatch_semaphore_t finished = dispatch_semaphore_create(0);
        __block BOOL receipt = NO;
        [operation finishOperation:^(int32_t code) {
            assert(code == ECANCELED);
            assert(atomic_load(&running_pointer->released) == 1);
            assert(!listener.activeOperation); receipt = YES;
            dispatch_semaphore_signal(finished);
        }];
        [operation disconnected];
        assert(atomic_load(&running.cancelled));
        assert(!atomic_load(&running.released)); assert(listener.activeOperation);
        assert(!receipt);
        NibosOperationProbe *retained = operation;
        dispatch_async(dispatch_get_global_queue(QOS_CLASS_UTILITY, 0), ^{
            @synchronized (retained) { [retained complete:ECANCELED]; }
        });
        wait_test(finished);
        assert(receipt && !listener.activeOperation);

        Monitor m = {0};
        NibosClientOperation *client = [NibosClientOperation new];
        client.monitor = monitor(&m);
        NibosOperationCall *lost = start_operation_call(client);
        [client markLost];
        assert(wait_operation_call(lost, 1) == EPIPE);
        assert([client close] == 0 && [client close] == 0);
        assert(atomic_load(&m.released) == 1);
        assert(atomic_load(&m.lost) >= 1);
    }
    return 0;
}
