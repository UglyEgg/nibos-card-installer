// Test actual private signature policy; no production arbitrary-path entry point.
#ifdef NDEBUG
#error Code trust tests require assertions
#endif
#include "../../src/platform/macos_code.m"
#include <assert.h>
#include <stdlib.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>
#include <dirent.h>
#define CHECK(condition) do { if (!(condition)) { \
    fprintf(stderr, "NIBOS_CODE_META={\"check_line\":%d}\n", __LINE__); abort(); \
} } while (0)
static size_t descriptor_count(void) {
    DIR *directory = opendir("/dev/fd");
    CHECK(directory);
    size_t count = 0;
    struct dirent *entry;
    errno = 0;
    while ((entry = readdir(directory))) {
        if (strcmp(entry->d_name, ".") && strcmp(entry->d_name, "..")) ++count;
    }
    CHECK(errno == 0);
    CHECK(closedir(directory) == 0);
    return count;
}
int main(int argc, const char **argv) {
    CHECK(argc == 1 || argc == 2);
    CHECK(nibos_macos_code_open(NULL) == EINVAL);
    CHECK(nibos_macos_code_revalidate(NULL) == EINVAL);
    CHECK(nibos_macos_code_release(NULL) == EINVAL);
    CHECK(nibos_macos_code_check_self(NULL, 0) == EINVAL);
    CFStringRef text = (CFStringRef)1;
    CHECK(nibos_macos_code_copy_requirement(NULL, 0, &text) == EINVAL && !text);
    CHECK(nibos_macos_payload_open(NULL) == EINVAL);
    CHECK(nibos_macos_payload_revalidate(NULL) == EINVAL);
    CHECK(nibos_macos_payload_release(NULL) == EINVAL);
    if (argc == 1) {
        // An uninstalled host must not return a holder or repair its namespace.
        void *owner = NULL;
        CHECK(nibos_macos_code_open(&owner) != 0 && !owner);
        return 0;
    }
    if (!strcmp(argv[1], "--installed-pair") || !strcmp(argv[1], "--hold-payload")) {
        void *owner = NULL;
        int code = nibos_macos_code_open(&owner);
        if (code) {
            fprintf(stderr, "NIBOS_CODE_META={\"open_status\":%d}\n", code);
            void *payload = NULL;
            int observed = nibos_macos_payload_open(&payload);
            fprintf(stderr, "NIBOS_CODE_META={\"payload_status\":%d}\n", observed);
            if (payload) CHECK(nibos_macos_payload_release(payload) == 0);
            for (unsigned role = 0; role < 2; ++role) {
                SecRequirementRef pin = NULL;
                NSURL *url = [NSURL fileURLWithPath:[InstalledExecutableRoot stringByAppendingString:RoleNames[role]]];
                observed = verified_requirement(url, role, &pin);
                fprintf(stderr, "NIBOS_CODE_META={\"role\":%u,\"signature_status\":%d}\n", role, observed);
                if (pin) CFRelease(pin);
                SecStaticCodeRef observedCode = NULL;
                OSStatus created = SecStaticCodeCreateWithPath((__bridge CFURLRef)url, kSecCSDefaultFlags, &observedCode);
                OSStatus validity = observedCode ? SecStaticCodeCheckValidity(observedCode, kSecCSStrictValidate | kSecCSCheckAllArchitectures, NULL) : created;
                CFDictionaryRef rawInfo = NULL;
                OSStatus information = observedCode ? SecCodeCopySigningInformation(observedCode, kSecCSSigningInformation, &rawInfo) : created;
                NSDictionary *info = CFBridgingRelease(rawInfo);
                fprintf(stderr, "NIBOS_CODE_META={\"role\":%u,\"create_status\":%d,\"validity_status\":%d,\"information_status\":%d,\"identifier_matches\":%d,\"has_entitlements\":%d}\n",
                    role, (int)created, (int)validity, (int)information,
                    [info[(__bridge NSString *)kSecCodeInfoIdentifier] isEqual:RoleIdentifiers[role]],
                    info[(__bridge NSString *)kSecCodeInfoEntitlements] != nil || info[(__bridge NSString *)kSecCodeInfoEntitlementsDict] != nil);
                if (observedCode) CFRelease(observedCode);
            }
        }
        CHECK(code == 0 && owner);
        CHECK(nibos_macos_code_revalidate(owner) == 0);
        // This test driver is not either installed executable. UID/path alone
        // must not allow it to claim either role's running-code identity.
        CHECK(nibos_macos_code_check_self(owner, 0) == EACCES);
        CHECK(nibos_macos_code_check_self(owner, 1) == EACCES);
        for (unsigned role = 0; role < 2; ++role) {
            CFStringRef requirement = NULL;
            CHECK(nibos_macos_code_copy_requirement(owner, role, &requirement) == 0 && requirement);
            SecRequirementRef parsed = NULL;
            CHECK(SecRequirementCreateWithString(requirement, kSecCSDefaultFlags, &parsed) == errSecSuccess && parsed);
            CFRelease(parsed); CFRelease(requirement);
        }
        if (!strcmp(argv[1], "--hold-payload")) {
            puts("code-held"); CHECK(fflush(stdout) == 0);
            unsigned char gate;
            CHECK(read(STDIN_FILENO, &gate, 1) == 1 && gate == 'C');
            CHECK(nibos_macos_code_revalidate(owner) == ESTALE);
            CFStringRef requirement = (CFStringRef)1;
            CHECK(nibos_macos_code_copy_requirement(owner, 0, &requirement) == ESTALE && !requirement);
            puts("code-stale"); CHECK(fflush(stdout) == 0);
            CHECK(read(STDIN_FILENO, &gate, 1) == 1 && gate == 'D');
            CHECK(nibos_macos_code_revalidate(owner) == ESTALE);
        }
        CHECK(nibos_macos_code_release(owner) == 0);
        if (!strcmp(argv[1], "--installed-pair")) {
            // Warm framework state above, then independently observe OS FDs.
            size_t before = descriptor_count();
            for (size_t i = 0; i < 32; ++i) {
                owner = NULL;
                CHECK(nibos_macos_code_open(&owner) == 0 && owner);
                CHECK(nibos_macos_code_revalidate(owner) == 0);
                CHECK(nibos_macos_code_release(owner) == 0);
            }
            CHECK(descriptor_count() == before);
        }
        return 0;
    }
    if (!strcmp(argv[1], "--reject-installed-code")) {
        size_t before = 0;
        for (size_t attempt = 0; attempt < 33; ++attempt) {
            if (attempt == 1) before = descriptor_count();
            void *owner = NULL;
            CHECK(nibos_macos_code_open(&owner) != 0 && !owner);
        }
        CHECK(descriptor_count() == before);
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
                CHECK(code == 0 && pin);
                SecStaticCodeRef original = NULL, other = NULL;
                CHECK(SecStaticCodeCreateWithPath((__bridge CFURLRef)url, kSecCSDefaultFlags, &original) == errSecSuccess);
                CHECK(SecStaticCodeCheckValidity(original, kSecCSDefaultFlags, pin) == errSecSuccess);
                NSURL *replacement = [NSURL fileURLWithPath:[root stringByAppendingPathComponent:i ? @"controller" : @"controller-other-version"]];
                CHECK(SecStaticCodeCreateWithPath((__bridge CFURLRef)replacement, kSecCSDefaultFlags, &other) == errSecSuccess);
                // Same fixed identifier on a different version must not match.
                CHECK(SecStaticCodeCheckValidity(other, kSecCSDefaultFlags, pin) != errSecSuccess);
                CFRelease(original); CFRelease(other); CFRelease(pin);
            } else CHECK(code == EACCES && !pin);
        }
    }
    return 0;
}
