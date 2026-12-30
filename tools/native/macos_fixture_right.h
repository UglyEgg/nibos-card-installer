// Shared hosted-fixture authorization issuer. Never packaged or linked into the app.
#ifndef NIBOS_MACOS_FIXTURE_RIGHT_H
#define NIBOS_MACOS_FIXTURE_RIGHT_H
#include <assert.h>
#include <errno.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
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
    // Parent acknowledges after receiver helper cleanup completes. Keep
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
#endif
