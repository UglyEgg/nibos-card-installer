#ifdef NDEBUG
#error Authorization tests require assertions
#endif
#include <assert.h>
#include <errno.h>
#include <stddef.h>
#include <stdint.h>
#include <unistd.h>
extern int nibos_macos_authorization_request(void **, uint8_t *, size_t);
extern int nibos_macos_authorization_claim(void **, const uint8_t *, size_t);
extern int nibos_macos_authorization_release(void *);
int main(void) {
    assert(geteuid() != 0); // Ordinary hosted bridge job: never prompt or elevate.
    uint8_t form[32];
    for (size_t i = 0; i < sizeof(form); ++i) form[i] = 0xa5;
    void *ticket = (void *)1;
    assert(nibos_macos_authorization_request(&ticket, form, sizeof(form)) == EINVAL);
    assert(ticket == 0); // Loose executable cannot request authorization.
    for (size_t i = 0; i < sizeof(form); ++i) assert(form[i] == 0);
    assert(nibos_macos_authorization_request(0, form, sizeof(form)) == EINVAL);
    assert(nibos_macos_authorization_request(&ticket, 0, 32) == EINVAL);
    assert(nibos_macos_authorization_claim(&ticket, form, 31) == EINVAL);
    assert(nibos_macos_authorization_claim(&ticket, form, 32) == EPERM);
    assert(ticket == 0);
    assert(nibos_macos_authorization_claim(0, form, 32) == EINVAL);
    assert(nibos_macos_authorization_claim(&ticket, 0, 32) == EINVAL);
    assert(nibos_macos_authorization_release(0) == EINVAL);
    return 0;
}
