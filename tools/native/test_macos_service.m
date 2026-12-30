#include <assert.h>
#include <errno.h>
#include <stdint.h>

extern int nibos_macos_service_status(void);
extern int nibos_macos_service_registration_preflight(void);
extern int nibos_macos_operation_preflight(void);
extern int nibos_macos_service_authenticated_probe(const uint64_t *, uint32_t *);
extern int nibos_macos_service_probe(const uint64_t *, uint32_t *);

int main(void) {
    // A loose executable is not an application bundle. Neither check registers
    // or starts a service, changes authorization or opens a device.
    assert(nibos_macos_service_status() < 0);
    assert(nibos_macos_service_registration_preflight() == EINVAL);
    assert(nibos_macos_operation_preflight() == EINVAL);
    uint64_t nonce[4] = {1, 2, 3, 4};
    uint32_t uid = UINT32_MAX;
    assert(nibos_macos_service_probe(nonce, &uid) == EINVAL);
    assert(uid == UINT32_MAX);
    assert(nibos_macos_service_probe(0, &uid) == EINVAL);
    assert(nibos_macos_service_probe(nonce, 0) == EINVAL);
    assert(nibos_macos_service_authenticated_probe(nonce, &uid) == EINVAL);
    assert(uid == UINT32_MAX);
    assert(nibos_macos_service_authenticated_probe(0, &uid) == EINVAL);
    assert(nibos_macos_service_authenticated_probe(nonce, 0) == EINVAL);
    return 0;
}
