// Compile-only SDK agreement for the read-only native window fixture's FFI.
#include <CoreFoundation/CoreFoundation.h>
#include <CoreGraphics/CoreGraphics.h>
#include <SystemConfiguration/SystemConfiguration.h>
#include <stdbool.h>
#include <stdint.h>
#include <stddef.h>
#include <sys/types.h>
_Static_assert(sizeof(CGWindowListOption) == sizeof(uint32_t), "window options ABI");
_Static_assert(sizeof(CGWindowID) == sizeof(uint32_t), "window ID ABI");
_Static_assert(sizeof(CFIndex) == sizeof(long), "CF index ABI");
_Static_assert(sizeof(CFNumberType) == sizeof(long), "CF number enum ABI");
_Static_assert(sizeof(Boolean) == 1, "CF boolean ABI");
_Static_assert(sizeof(CGFloat) == sizeof(double), "CG scalar ABI");
_Static_assert(sizeof(CGRect) == 4 * sizeof(double), "CG rect ABI");
_Static_assert(_Alignof(CGRect) == _Alignof(double) && offsetof(CGRect, size) == 2 * sizeof(double), "CG rect layout ABI");
_Static_assert(sizeof(uid_t) == sizeof(uint32_t) && sizeof(gid_t) == sizeof(uint32_t), "console IDs ABI");
_Static_assert(kCFNumberSInt32Type == 3 && kCFNumberFloat64Type == 6, "CF number constants");
_Static_assert(kCGWindowListOptionOnScreenOnly == 1 && kCGWindowListExcludeDesktopElements == 16, "window constants");
_Static_assert(__builtin_types_compatible_p(__typeof__(&CGRectMakeWithDictionaryRepresentation), bool (*)(CFDictionaryRef, CGRect *)), "rect function ABI");
