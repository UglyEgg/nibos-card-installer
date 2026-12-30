// Fixed installed-code pins for a future authenticated operation connection.
// No registration, authorization, connection or card I/O occurs here.
#import <Foundation/Foundation.h>
#import <Security/Security.h>
#include <errno.h>
#include "macos_trust_internal.h"
#include "macos_code_internal.h"

static NSString * const InstalledExecutableRoot = @"/Library/Application Support/io.github.uglyegg.nibos-card-installer/nibos-card-installer.app/Contents/MacOS/";
static NSString * const RoleNames[] = {@"nibos-card-installer", @"nibos-card-helper"};
static NSString * const RoleIdentifiers[] = {@"io.github.uglyegg.nibos-card-installer", @"io.github.uglyegg.nibos-card-installer.helper"};

// Requirement syntax is constructed only from fixed identifiers and OS bytes.
static int verified_requirement(NSURL *url, unsigned role, SecRequirementRef *result) {
    *result = NULL;
    if (role > 1) return EINVAL;
    SecStaticCodeRef code = NULL;
    OSStatus status = SecStaticCodeCreateWithPath((__bridge CFURLRef)url, kSecCSDefaultFlags, &code);
    if (status != errSecSuccess || !code) { if (code) CFRelease(code); return EACCES; }
    status = SecStaticCodeCheckValidity(code, kSecCSStrictValidate | kSecCSCheckAllArchitectures, NULL);
    CFDictionaryRef raw = NULL;
    if (status == errSecSuccess) status = SecCodeCopySigningInformation(code, kSecCSSigningInformation, &raw);
    NSDictionary *info = CFBridgingRelease(raw);
    CFRelease(code);
    if (status != errSecSuccess || !info) return EACCES;
    id identifier = info[(__bridge NSString *)kSecCodeInfoIdentifier];
    id flags = info[(__bridge NSString *)kSecCodeInfoFlags];
    id hash = info[(__bridge NSString *)kSecCodeInfoUnique];
    if (![identifier isEqual:RoleIdentifiers[role]] || ![flags isKindOfClass:NSNumber.class]
        || !([flags unsignedIntValue] & kSecCodeSignatureRuntime)
        || ![hash isKindOfClass:NSData.class] || [hash length] != 20) return EACCES;
    // This application needs no entitlements. Reject all, including unknown or
    // non-dictionary forms, rather than maintaining a permissive exception list.
    if (info[(__bridge NSString *)kSecCodeInfoEntitlements]
        || info[(__bridge NSString *)kSecCodeInfoEntitlementsDict]) return EACCES;
    NSMutableString *hex = [NSMutableString stringWithCapacity:40];
    const unsigned char *bytes = [hash bytes];
    for (size_t i = 0; i < 20; ++i) [hex appendFormat:@"%02x", bytes[i]];
    NSString *text = [NSString stringWithFormat:@"identifier \"%@\" and cdhash H\"%@\"", RoleIdentifiers[role], hex];
    status = SecRequirementCreateWithString((__bridge CFStringRef)text, kSecCSDefaultFlags, result);
    if (status != errSecSuccess || !*result) {
        if (*result) CFRelease(*result);
        *result = NULL;
        return EACCES;
    }
    return 0;
}

@interface NibosInstalledCode : NSObject
@property (nonatomic) void *payload;
@property (nonatomic) SecRequirementRef controller;
@property (nonatomic) SecRequirementRef helper;
@property (nonatomic) BOOL valid;
- (int)revalidate;
- (int)close;
@end
@implementation NibosInstalledCode
- (int)revalidate {
    if (!self.valid) return ESTALE;
    int code = nibos_macos_payload_revalidate(self.payload);
    if (code) self.valid = NO;
    return code;
}
- (int)close {
    self.valid = NO;
    if (self.controller) { CFRelease(self.controller); self.controller = NULL; }
    if (self.helper) { CFRelease(self.helper); self.helper = NULL; }
    void *payload = self.payload; self.payload = NULL;
    return payload ? nibos_macos_payload_release(payload) : 0;
}
- (void)dealloc { (void)[self close]; }
@end

int nibos_macos_code_open(void **result) {
    if (!result) return EINVAL;
    *result = NULL;
    @autoreleasepool {
        NibosInstalledCode *owner = [NibosInstalledCode new];
        void *payload = NULL;
        int code = nibos_macos_payload_open(&payload);
        if (code) return code;
        owner.payload = payload; owner.valid = YES;
        for (unsigned role = 0; !code && role < 2; ++role) {
            NSURL *url = [NSURL fileURLWithPath:[InstalledExecutableRoot stringByAppendingString:RoleNames[role]]];
            SecRequirementRef requirement = NULL;
            code = verified_requirement(url, role, &requirement);
            if (role == 0) owner.controller = requirement;
            else owner.helper = requirement;
        }
        if (!code) code = [owner revalidate];
        if (code) { return [owner close] ? EIO : code; }
        *result = (__bridge_retained void *)owner;
        return 0;
    }
}
int nibos_macos_code_revalidate(void *raw) {
    if (!raw) return EINVAL;
    @autoreleasepool { return [(__bridge NibosInstalledCode *)raw revalidate]; }
}
int nibos_macos_code_release(void *raw) {
    if (!raw) return EINVAL;
    @autoreleasepool {
        NibosInstalledCode *owner = CFBridgingRelease(raw);
        return [owner close];
    }
}
int nibos_macos_code_check_self(void *raw, unsigned role) {
    if (!raw || role > 1) return EINVAL;
    @autoreleasepool {
        NibosInstalledCode *owner = (__bridge NibosInstalledCode *)raw;
        int code = [owner revalidate];
        if (code) return code;
        SecCodeRef process = NULL;
        OSStatus status = SecCodeCopySelf(kSecCSDefaultFlags, &process);
        if (status == errSecSuccess && process)
            status = SecCodeCheckValidity(process, kSecCSDefaultFlags, role ? owner.helper : owner.controller);
        else status = errSecCSUnsigned;
        if (process) CFRelease(process);
        if (status != errSecSuccess) return EACCES;
        return [owner revalidate];
    }
}

int nibos_macos_code_check_registration(void *raw) {
    if (!raw) return EINVAL;
    @autoreleasepool {
        NSURL *executable = [NSURL fileURLWithPath:[InstalledExecutableRoot stringByAppendingString:RoleNames[0]]];
        NSURL *application = executable.URLByDeletingLastPathComponent.URLByDeletingLastPathComponent.URLByDeletingLastPathComponent;
        NSBundle *bundle = NSBundle.mainBundle;
        if (![bundle.bundleURL.path isEqualToString:application.path]
            || ![bundle.executableURL.path isEqualToString:executable.path]) return EACCES;
        return nibos_macos_code_check_self(raw, 0);
    }
}
// Returns a retained native string; caller owns CFRelease. No caller hash/name.
int nibos_macos_code_copy_requirement(void *raw, unsigned peer_role, CFStringRef *result) {
    if (!result) return EINVAL;
    *result = NULL;
    if (!raw || peer_role > 1) return EINVAL;
    @autoreleasepool {
        NibosInstalledCode *owner = (__bridge NibosInstalledCode *)raw;
        int code = [owner revalidate];
        if (code) return code;
        OSStatus status = SecRequirementCopyString(peer_role ? owner.helper : owner.controller, kSecCSDefaultFlags, result);
        if (status == errSecSuccess && *result) return 0;
        if (*result) CFRelease(*result);
        *result = NULL;
        return EACCES;
    }
}
