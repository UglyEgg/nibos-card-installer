// Test actual private signature policy; no production arbitrary-path entry point.
#ifdef NDEBUG
#error Code trust tests require assertions
#endif
#include "../../src/platform/macos_code.m"
#include <assert.h>
int main(int argc, const char **argv) {
    assert(argc == 1 || argc == 2);
    assert(nibos_macos_code_open(NULL) == EINVAL);
    assert(nibos_macos_code_revalidate(NULL) == EINVAL);
    assert(nibos_macos_code_release(NULL) == EINVAL);
    assert(nibos_macos_code_check_self(NULL, 0) == EINVAL);
    CFStringRef text = (CFStringRef)1;
    assert(nibos_macos_code_copy_requirement(NULL, 0, &text) == EINVAL && !text);
    assert(nibos_macos_payload_open(NULL) == EINVAL);
    assert(nibos_macos_payload_revalidate(NULL) == EINVAL);
    assert(nibos_macos_payload_release(NULL) == EINVAL);
    if (argc == 1) {
        // An uninstalled host must not return a holder or repair its namespace.
        void *owner = NULL;
        assert(nibos_macos_code_open(&owner) != 0 && !owner);
        return 0;
    }
    @autoreleasepool {
        NSString *root = [NSString stringWithUTF8String:argv[1]];
        const char *names[] = {"controller", "helper", "unsigned", "wrong-id", "no-runtime", "entitled"};
        for (unsigned i = 0; i < 6; ++i) {
            NSURL *url = [NSURL fileURLWithPath:[root stringByAppendingPathComponent:[NSString stringWithUTF8String:names[i]]]];
            SecRequirementRef pin = NULL;
            int code = verified_requirement(url, i == 1 ? 1 : 0, &pin);
            if (i < 2) {
                assert(code == 0 && pin);
                SecStaticCodeRef original = NULL, other = NULL;
                assert(SecStaticCodeCreateWithPath((__bridge CFURLRef)url, kSecCSDefaultFlags, &original) == errSecSuccess);
                assert(SecStaticCodeCheckValidity(original, kSecCSDefaultFlags, pin) == errSecSuccess);
                NSURL *replacement = [NSURL fileURLWithPath:[root stringByAppendingPathComponent:i ? @"controller" : @"controller-other-version"]];
                assert(SecStaticCodeCreateWithPath((__bridge CFURLRef)replacement, kSecCSDefaultFlags, &other) == errSecSuccess);
                // Same fixed identifier on a different version must not match.
                assert(SecStaticCodeCheckValidity(other, kSecCSDefaultFlags, pin) != errSecSuccess);
                CFRelease(original); CFRelease(other); CFRelease(pin);
            } else assert(code == EACCES && !pin);
        }
    }
    return 0;
}
