// Internal fixed-role code trust. Caller serializes its retained owner.
#ifndef NIBOS_MACOS_CODE_INTERNAL_H
#define NIBOS_MACOS_CODE_INTERNAL_H
#include <CoreFoundation/CoreFoundation.h>
int nibos_macos_code_open(void **result);
int nibos_macos_code_revalidate(void *owner);
int nibos_macos_code_release(void *owner);
int nibos_macos_code_check_self(void *owner, unsigned role);
// Registration may originate only from the protected app, not a matching copy.
int nibos_macos_code_check_registration(void *owner);
enum {
    NibosRegistrationRejected = 0,
    NibosRegistrationChecked = 1,
    NibosRegistrationUncertain = 2
};
// role: 0 controller, 1 helper. Success returns a retained native string.
int nibos_macos_code_copy_requirement(void *owner, unsigned peer_role, CFStringRef *result);
#endif
