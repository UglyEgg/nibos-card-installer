// Scoped Authorization Services ownership only. No service, command, path or
// device operation is exposed here. Caller identity must be authenticated first.
#import <Foundation/Foundation.h>
#include <Security/Authorization.h>
#include <Security/AuthorizationTags.h>
#include <errno.h>
#include <stdint.h>
#include <string.h>
#include <unistd.h>
#include "macos_authorization_internal.h"

_Static_assert(sizeof(AuthorizationExternalForm) == 32, "Rust authorization form ABI");
static const char CardRight[] = "system.privilege.admin";

static void clear_form(void *bytes) {
    volatile unsigned char *p = bytes;
    for (size_t i = 0; i < sizeof(AuthorizationExternalForm); ++i) p[i] = 0;
}
static int status_code(OSStatus status) {
    if (status == errAuthorizationSuccess) return 0;
    if (status == errAuthorizationCanceled) return ECANCELED;
    if (status == errAuthorizationDenied || status == errAuthorizationInteractionNotAllowed
        || status == errAuthorizationInvalidRef) return EACCES;
    return EIO;
}
static int failed(AuthorizationRef authorization, OSStatus status) {
    if (authorization && AuthorizationFree(authorization, kAuthorizationFlagDestroyRights) != errAuthorizationSuccess) return EIO;
    return status_code(status);
}
static OSStatus check_right(AuthorizationRef authorization, AuthorizationFlags flags,
                            const AuthorizationEnvironment *environment) {
    AuthorizationItem item = { CardRight, 0, NULL, 0 };
    AuthorizationRights rights = { 1, &item };
    AuthorizationRights *granted = NULL;
    OSStatus status = AuthorizationCopyRights(authorization, &rights, environment, flags, &granted);
    if (status == errAuthorizationSuccess && (!granted || granted->count != 1 || !granted->items
        || !granted->items[0].name || strcmp(granted->items[0].name, CardRight) != 0
        || granted->items[0].flags != 0)) status = errAuthorizationDenied;
    if (granted && AuthorizationFreeItemSet(granted) != errAuthorizationSuccess) status = errAuthorizationInternal;
    return status;
}

// Called only on an operation worker after explicit review/erase consent and
// matching signed-app/helper checks. An unbundled test cannot display auth UI.
int nibos_macos_authorization_request(void **ticket, uint8_t *form, size_t length) {
    if (ticket) *ticket = NULL;
    if (form && length == sizeof(AuthorizationExternalForm)) clear_form(form);
    if (!ticket || !form || length != sizeof(AuthorizationExternalForm) || geteuid() == 0) return EINVAL;
    @autoreleasepool {
        NSBundle *bundle = NSBundle.mainBundle;
        if (![bundle.bundleIdentifier isEqualToString:@"io.github.uglyegg.nibos-card-installer"]
            || [bundle.bundleURL.pathExtension caseInsensitiveCompare:@"app"] != NSOrderedSame) return EINVAL;
        AuthorizationRef authorization = NULL;
        OSStatus status = AuthorizationCreate(NULL, kAuthorizationEmptyEnvironment, kAuthorizationFlagDefaults, &authorization);
        if (status != errAuthorizationSuccess) return failed(authorization, status);
        static const char Prompt[] = "Allow nibOS Card Installer to access the selected memory card.";
        AuthorizationItem prompt = { kAuthorizationEnvironmentPrompt, sizeof(Prompt) - 1, (void *)Prompt, 0 };
        AuthorizationEnvironment environment = { 1, &prompt };
        // Obtain the right now: no partial-right or preauthorization-success shortcut.
        status = check_right(authorization, kAuthorizationFlagInteractionAllowed | kAuthorizationFlagExtendRights, &environment);
        if (status != errAuthorizationSuccess) return failed(authorization, status);
        AuthorizationExternalForm external = { { 0 } };
        status = AuthorizationMakeExternalForm(authorization, &external);
        if (status != errAuthorizationSuccess) { clear_form(&external); return failed(authorization, status); }
        memcpy(form, &external, sizeof(external));
        clear_form(&external);
        *ticket = (void *)authorization;
        return 0;
    }
}

// No UI, rights extension or arbitrary right name. This checks a right already
// granted to the authenticated controller, and retains it for one operation.
int nibos_macos_authorization_claim(void **ticket, const uint8_t *form, size_t length) {
    if (ticket) *ticket = NULL;
    if (!ticket || !form || length != sizeof(AuthorizationExternalForm)) return EINVAL;
    if (geteuid() != 0) return EPERM;
    AuthorizationExternalForm external;
    memcpy(&external, form, sizeof(external));
    AuthorizationRef authorization = NULL;
    OSStatus status = AuthorizationCreateFromExternalForm(&external, &authorization);
    clear_form(&external);
    if (status != errAuthorizationSuccess) return failed(authorization, status);
    status = check_right(authorization, kAuthorizationFlagDefaults, kAuthorizationEmptyEnvironment);
    if (status != errAuthorizationSuccess) return failed(authorization, status);
    *ticket = (void *)authorization;
    return 0;
}

int nibos_macos_authorization_release(void *ticket) {
    if (!ticket) return EINVAL;
    return status_code(AuthorizationFree((AuthorizationRef)ticket, kAuthorizationFlagDestroyRights));
}
