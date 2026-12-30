// Harmless owned-runner executable: prove installed running-code role identity.
// Hosted lifecycle only: code pins, scoped rights and anonymous byte endpoints.
// No user prompt, device selection, path command, image or media I/O.
#ifdef NDEBUG
#error Role identity tests require assertions
#endif
#include <assert.h>
#ifndef NIBOS_TEST_ROLE
#error Define the fixed fixture role
#endif
_Static_assert(NIBOS_TEST_ROLE == 0 || NIBOS_TEST_ROLE == 1, "fixed role");
#include "../../src/platform/macos_code_internal.h"
#include "../../src/platform/macos_operation_internal.h"
#include <stdatomic.h>
#include <stdlib.h>
#include <errno.h>
#include <stdint.h>
#include <string.h>
#include <unistd.h>
// Any attempt to create a worker means an invalid right crossed admission.
// These fixture callbacks cannot open media or execute an installer operation.
static void *unexpected_create(int fd) { (void)close(fd); abort(); }
static int unexpected_run(void *worker) { (void)worker; abort(); }
static void unexpected_cleanup(void *worker) { (void)worker; abort(); }
static const NibosOperationCallbacks callbacks = {
    unexpected_create, unexpected_run, unexpected_cleanup, unexpected_cleanup
};
typedef struct { atomic_int released; } Monitor;
static void lost(void *raw) { (void)raw; }
static void released(void *raw) { Monitor *m = raw; atomic_fetch_add(&m->released, 1); }
#include "macos_operation_fixture.h"
int nibos_macos_service_authenticated_probe(const uint64_t *nonce, uint32_t *uid);
int nibos_macos_service_registration_preflight(void);
int main(int argc, const char **argv) {
    assert(argc == 1 || argc == 2);
    // Forms never reach a core dump, including an assertion failure in a fixture.
    struct rlimit no_core = {0, 0}; assert(setrlimit(RLIMIT_CORE, &no_core) == 0);
    assert(signal(SIGPIPE, SIG_IGN) != SIG_ERR);
    void *owner = 0;
    assert(fixture_status("code_open", nibos_macos_code_open(&owner)) == 0 && owner);
    assert(fixture_status("code_self", nibos_macos_code_check_self(owner, NIBOS_TEST_ROLE)) == 0);
    assert(nibos_macos_code_check_self(owner, 1 - NIBOS_TEST_ROLE) == EACCES);
    assert(fixture_status("code_release", nibos_macos_code_release(owner)) == 0);
    if (argc == 2) {
        if (NIBOS_TEST_ROLE == 1 && !strcmp(argv[1], "--native-service")) {
            assert(geteuid() == 0);
            return nibos_macos_service_main_with_operations(&callbacks);
        }
        if (NIBOS_TEST_ROLE == 1 && !strcmp(argv[1], "--byte-operation-service")) {
            require_hosted(); assert(geteuid() == 0);
            return nibos_macos_service_main_with_operations(&byte_callbacks);
        }
        assert(NIBOS_TEST_ROLE == 0);
        if (!strcmp(argv[1], "--registration-preflight")) {
            assert(nibos_macos_service_registration_preflight() == 0);
            return 0;
        }
        if (!strcmp(argv[1], "--reject-registration-copy")) {
            // Startup already proved that this copy matches the installed code
            // pin. Its writable location must still prohibit registration.
            assert(nibos_macos_service_registration_preflight() == EACCES);
            return 0;
        }
        if (!strcmp(argv[1], "--issue-fixture-right")) return issue_fixture_right();
        if (!strcmp(argv[1], "--descriptor-operation") || !strcmp(argv[1], "--abandon-descriptor-operation")) {
            fixture_descriptor_operation(!strcmp(argv[1], "--abandon-descriptor-operation")); return 0;
        }
        if (!strcmp(argv[1], "--reject-invalid-operation")) {
            // No request/extension/UI: the helper must reject a nonexistent
            // external form after peer authentication and release its slot.
            // Repetition checks the next independent connection is not busy.
            for (unsigned attempt = 0; attempt < 2; ++attempt) {
                uint8_t form[32] = {0}; Monitor monitor = {0};
                void *operation = (void *)1; int fd = 999;
                int code = nibos_macos_operation_begin(form, sizeof(form),
                    (NibosPeerMonitor){&monitor, lost, released}, &operation, &fd);
                assert(code == EAUTH); // explicit authenticated helper refusal, not any error
                assert(operation == NULL && fd == -1);
                assert(atomic_load(&monitor.released) == 1);
            }
            return 0;
        }
        assert(!strcmp(argv[1], "--authenticated-probe"));
        uint64_t nonce[4] = {1, 2, 3, 4};
        uint32_t uid = UINT32_MAX;
        assert(nibos_macos_service_authenticated_probe(nonce, &uid) == 0 && uid == 0);
    }
    return 0;
}
