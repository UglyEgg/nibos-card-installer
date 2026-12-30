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
int nibos_macos_code_open(void **result);
int nibos_macos_code_check_self(void *owner, unsigned role);
int nibos_macos_code_release(void *owner);
#include <errno.h>
int main(int argc, const char **argv) {
    (void)argv;
    assert(argc == 1);
    void *owner = 0;
    assert(nibos_macos_code_open(&owner) == 0 && owner);
    assert(nibos_macos_code_check_self(owner, NIBOS_TEST_ROLE) == 0);
    assert(nibos_macos_code_check_self(owner, 1 - NIBOS_TEST_ROLE) == EACCES);
    assert(nibos_macos_code_release(owner) == 0);
    return 0;
}
