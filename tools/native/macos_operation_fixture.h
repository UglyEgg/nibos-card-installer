// Hosted, byte-only ownership fixture. Never built into the installer library,
// packaged helper or GUI. No image/target paths and no card or filesystem I/O.
#ifndef NIBOS_MACOS_OPERATION_FIXTURE_H
#define NIBOS_MACOS_OPERATION_FIXTURE_H
#include <Security/Authorization.h>
#include <poll.h>
#include <fcntl.h>
#include <signal.h>
#include <stdbool.h>
#include <sys/resource.h>
#include <sys/socket.h>
#include <sys/time.h>
#include <sys/stat.h>
#include <time.h>
#include <stdio.h>
static int fixture_status(const char *stage, int code) {
    // stage is a compile-time fixture label, code a numeric status only.
    // Never send forms, buffers, OS messages or arbitrary strings to diagnostics.
    fprintf(stderr, "NIBOS_OPERATION_META={\"stage\":\"%s\",\"code\":%d}\n", stage, code);
    return code;
}

static void require_hosted(void) {
    const char *actions = getenv("GITHUB_ACTIONS");
    const char *runner = getenv("RUNNER_ENVIRONMENT");
    int code = actions && !strcmp(actions, "true") && runner && !strcmp(runner, "github-hosted") ? 0 : EACCES;
    assert(fixture_status("hosted", code) == 0);
}
static void wipe_fixture(void *raw, size_t length) {
    volatile uint8_t *p = raw;
    for (size_t i = 0; i < length; ++i) p[i] = 0;
}
static int exact_bytes(int fd, void *raw, size_t length, int writing) {
    uint8_t *bytes = raw;
    while (length) {
        ssize_t n = writing ? write(fd, bytes, length) : read(fd, bytes, length);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) return EIO;
        bytes += n; length -= (size_t)n;
    }
    return 0;
}
// A new, root-created test reference travels directly from stdout's anonymous
// pipe into the pinned controller's stdin. Python never reads or logs its bytes.
// No authorization DB edits, rule installation, user prompt or production bypass.
static int issue_fixture_right(void) {
    require_hosted(); assert(geteuid() == 0);
    struct stat input, output;
    // Refuse token creation unless both transfer and acknowledgement channels
    // are already-opened pipes. A path or redirected regular file cannot qualify.
    if (fstat(STDIN_FILENO, &input) || !S_ISFIFO(input.st_mode)
        || fstat(STDOUT_FILENO, &output) || !S_ISFIFO(output.st_mode)) return EINVAL;
    AuthorizationRef authorization = NULL;
    AuthorizationRights *granted = NULL;
    AuthorizationExternalForm external = {{0}};
    int result = EIO;
    if (fixture_status("authorization_create", AuthorizationCreate(NULL, kAuthorizationEmptyEnvironment,
            kAuthorizationFlagDefaults, &authorization)) != errAuthorizationSuccess) goto cleanup;
    AuthorizationItem item = {"system.privilege.admin", 0, NULL, 0};
    AuthorizationRights rights = {1, &item};
    // Root fixture only: require a real right from the OS without interaction.
    // Whether this works on a hosted OS is a measured assumption, never a skip.
    if (fixture_status("authorization_right", AuthorizationCopyRights(authorization, &rights, kAuthorizationEmptyEnvironment,
            kAuthorizationFlagExtendRights, &granted)) != errAuthorizationSuccess) goto cleanup;
    if (!granted || granted->count != 1 || !granted->items
        || !granted->items[0].name || strcmp(granted->items[0].name, item.name)) goto cleanup;
    if (fixture_status("authorization_external", AuthorizationMakeExternalForm(authorization, &external)) != errAuthorizationSuccess) goto cleanup;
    if (fixture_status("form_write", exact_bytes(STDOUT_FILENO, &external, sizeof(external), 1))) goto cleanup;
    wipe_fixture(&external, sizeof(external));
    // Parent closes the acknowledgement pipe after the receiver exits. Keep
    // ownership through its session, then revoke even on EOF, timeout or error.
    struct pollfd control = {STDIN_FILENO, POLLIN, 0};
    if (poll(&control, 1, 60000) == 1) {
        char ack = 0;
        if (read(STDIN_FILENO, &ack, 1) == 1 && ack == 'D') result = 0;
    }
cleanup:
    wipe_fixture(&external, sizeof(external));
    fixture_status("issuer_ack", result);
    if (granted && fixture_status("authorization_items_release", AuthorizationFreeItemSet(granted)) != errAuthorizationSuccess) result = EIO;
    if (authorization && fixture_status("authorization_release", AuthorizationFree(authorization, kAuthorizationFlagDestroyRights)) != errAuthorizationSuccess) result = EIO;
    if (!result) {
        uint8_t released_signal = 'F';
        result = fixture_status("issuer_release_sent", exact_bytes(STDOUT_FILENO, &released_signal, 1, 1));
    }
    return result;
}
typedef struct {
    int fd;
    atomic_bool cancelled;
    atomic_bool started;
    atomic_bool done;
} ByteWorker;
static void *create_byte_worker(int fd) {
    require_hosted(); assert(geteuid() == 0);
    struct stat metadata;
    assert(fstat(fd, &metadata) == 0 && S_ISSOCK(metadata.st_mode));
    struct timeval timeout = {5, 0};
    int yes = 1;
    assert(setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &timeout, sizeof(timeout)) == 0);
    assert(setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &timeout, sizeof(timeout)) == 0);
    assert(setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &yes, sizeof(yes)) == 0);
    ByteWorker *worker = calloc(1, sizeof(*worker));
    if (!worker) { (void)close(fd); return NULL; }
    worker->fd = fd;
    atomic_init(&worker->cancelled, false);
    atomic_init(&worker->started, false);
    atomic_init(&worker->done, false);
    return worker;
}
static int run_byte_worker(void *raw) {
    ByteWorker *worker = raw;
    assert(!atomic_exchange(&worker->started, true));
    uint8_t bytes[32] = {0};
    int result = exact_bytes(worker->fd, bytes, sizeof(bytes), 0);
    if (!result && memcmp(bytes, "nibos-byte-only", sizeof("nibos-byte-only") - 1)) result = EPROTO;
    if (!result) result = exact_bytes(worker->fd, bytes, sizeof(bytes), 1);
    if (!result && bytes[31] == 1) {
        // Active operation may only be cancelled cooperatively by control loss.
        // No descriptor is closed until this worker reports done.
        struct timespec start; assert(clock_gettime(CLOCK_MONOTONIC, &start) == 0);
        while (!atomic_load(&worker->cancelled)) {
            struct timespec now; assert(clock_gettime(CLOCK_MONOTONIC, &now) == 0);
            if (now.tv_sec - start.tv_sec >= 10) { result = ETIMEDOUT; break; }
            struct pollfd quiet = {worker->fd, 0, 0};
            int code = poll(&quiet, 1, 20);
            if (code < 0 && errno != EINTR) { result = EIO; break; }
        }
        if (!result) result = ECANCELED;
    } else if (!result) {
        uint8_t extra;
        ssize_t count = read(worker->fd, &extra, 1);
        if (count != 0) result = EPROTO; // healthy controller sends EOF, no extra data.
    }
    wipe_fixture(bytes, sizeof(bytes));
    atomic_store(&worker->done, true);
    return result;
}
static void cancel_byte_worker(void *raw) {
    ByteWorker *worker = raw; atomic_store(&worker->cancelled, true);
}
static void release_byte_worker(void *raw) {
    ByteWorker *worker = raw;
    assert(!atomic_load(&worker->started) || atomic_load(&worker->done));
    assert(close(worker->fd) == 0); free(worker);
}
static const NibosOperationCallbacks byte_callbacks = {
    create_byte_worker, run_byte_worker, cancel_byte_worker, release_byte_worker
};
static void fixture_descriptor_operation(int abandon) {
    require_hosted(); assert(geteuid() != 0);
    struct stat input;
    assert(fstat(STDIN_FILENO, &input) == 0 && S_ISFIFO(input.st_mode));
    uint8_t form[32] = {0};
    assert(fixture_status("form_read", exact_bytes(STDIN_FILENO, form, sizeof(form), 0)) == 0);
    Monitor monitor = {0}; void *operation = NULL; int fd = -1;
    assert(fixture_status("operation_begin", nibos_macos_operation_begin(form, sizeof(form),
        (NibosPeerMonitor){&monitor, lost, released}, &operation, &fd)) == 0);
    assert(operation && fd >= 0);
    int descriptor_flags = fcntl(fd, F_GETFD);
    assert(descriptor_flags >= 0 && (descriptor_flags & FD_CLOEXEC));
    struct stat endpoint;
    assert(fstat(fd, &endpoint) == 0 && S_ISSOCK(endpoint.st_mode));
    struct timeval timeout = {5, 0};
    assert(setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &timeout, sizeof(timeout)) == 0);
    assert(setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &timeout, sizeof(timeout)) == 0);
    uint8_t bytes[32] = "nibos-byte-only"; bytes[31] = (uint8_t)abandon;
    // Queue before activation; the helper must not run or reply until ownership
    // is explicitly acknowledged. Marker is public fixture data, never the form.
    assert(exact_bytes(fd, bytes, sizeof(bytes), 1) == 0);
    struct pollfd pending = {fd, POLLIN, 0};
    assert(poll(&pending, 1, 50) == 0);
    assert(fixture_status("operation_activate", nibos_macos_operation_activate(operation)) == 0);
    uint8_t echoed[32] = {0};
    assert(fixture_status("echo_read", exact_bytes(fd, echoed, sizeof(echoed), 0)) == 0);
    assert(!memcmp(bytes, echoed, sizeof(bytes)));
    if (abandon) {
        // Exceed the bootstrap's five-second deadline while an operation is
        // active. There must be no premature socket close or control loss.
        struct pollfd active = {fd, POLLIN, 0};
        assert(poll(&active, 1, 5500) == 0);
        nibos_macos_operation_abandon(operation);
        // Independently observe the worker FD closing while our endpoint stays
        // alive. Cleanup, not the caller's close, must produce this EOF.
        uint8_t extra; assert(read(fd, &extra, 1) == 0);
        assert(close(fd) == 0);
    } else {
        // A full close, not SHUT_WR: any hidden publication/encoding alias would
        // keep the worker's final read alive and prevent successful finish.
        assert(close(fd) == 0);
        assert(fixture_status("operation_finish", nibos_macos_operation_finish(operation)) == 0);
    }
    assert(fixture_status("monitor_release", atomic_load(&monitor.released)) == 1);
    // Model the production owner fully: it releases its original controller
    // reference after helper finish. The root fixture issuer is a separate
    // process, so request explicit revocation and wait for its notification AND
    // pipe EOF (issuer exit) before testing the stale form. A still-live root
    // issuer is not a completed one-operation authorization lifetime.
    uint8_t request = 'R', released_signal = 0;
    assert(fixture_status("issuer_release_request", exact_bytes(STDOUT_FILENO, &request, 1, 1)) == 0);
    assert(fixture_status("issuer_release_read", exact_bytes(STDIN_FILENO, &released_signal, 1, 0)) == 0 && released_signal == 'F');
    uint8_t trailing;
    assert(read(STDIN_FILENO, &trailing, 1) == 0);
    // In the abandon case worker FD EOF can precede helper right/slot release.
    // Only EBUSY may briefly precede explicit refusal; transport errors fail.
    for (unsigned attempt = 0; attempt < 100; ++attempt) {
        Monitor replay = {0}; void *again = NULL; int replay_fd = -1;
        int code = nibos_macos_operation_begin(form, sizeof(form),
            (NibosPeerMonitor){&replay, lost, released}, &again, &replay_fd);
        if (attempt == 0 || code != EBUSY) fixture_status("operation_replay", code);
        assert(!again && replay_fd == -1 && atomic_load(&replay.released) == 1);
        if (code == EAUTH) { fixture_status("operation_replay", code); break; }
        if (code != EBUSY) fixture_status("operation_replay", code);
        assert(code == EBUSY && abandon && attempt < 99);
        struct timespec delay = {0, 20000000}; assert(nanosleep(&delay, NULL) == 0);
    }
    wipe_fixture(form, sizeof(form));
}
#endif
