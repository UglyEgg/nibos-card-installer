// Harmless owned-runner executable: prove installed running-code role identity.
// No service registration, authorization, commands, paths or device operations.
#ifdef NDEBUG
#error Role identity tests require assertions
#endif
#include <assert.h>
#ifndef NIBOS_TEST_ROLE
#error Define the fixed fixture role
#endif
_Static_assert(NIBOS_TEST_ROLE == 0 || NIBOS_TEST_ROLE == 1, "fixed role");
#include "../../src/platform/macos_code_internal.h"
#include <errno.h>
#include <stdint.h>
#include <string.h>
#include <unistd.h>
int nibos_macos_service_main(void);
int nibos_macos_service_authenticated_probe(const uint64_t *nonce, uint32_t *uid);
int main(int argc, const char **argv) {
    assert(argc == 1 || argc == 2);
    void *owner = 0;
    assert(nibos_macos_code_open(&owner) == 0 && owner);
    assert(nibos_macos_code_check_self(owner, NIBOS_TEST_ROLE) == 0);
    assert(nibos_macos_code_check_self(owner, 1 - NIBOS_TEST_ROLE) == EACCES);
    assert(nibos_macos_code_release(owner) == 0);
    if (argc == 2) {
        if (NIBOS_TEST_ROLE == 1 && !strcmp(argv[1], "--native-service")) {
            assert(geteuid() == 0);
            return nibos_macos_service_main();
        }
        assert(NIBOS_TEST_ROLE == 0 && !strcmp(argv[1], "--authenticated-probe"));
        uint64_t nonce[4] = {1, 2, 3, 4};
        uint32_t uid = UINT32_MAX;
        assert(nibos_macos_service_authenticated_probe(nonce, &uid) == 0 && uid == 0);
    }
    return 0;
}
