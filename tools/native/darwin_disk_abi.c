/* Compile-only assertions for the numeric Rust raw-disk ABI. No device I/O. */
#include <stddef.h>
#include <stdint.h>
#include <errno.h>
#include <sys/disk.h>
#include <DiskArbitration/DiskArbitration.h>
#include <IOKit/IOKitLib.h>

_Static_assert(sizeof(io_service_t) == 4, "IOKit service handle ABI");
_Static_assert(sizeof(kern_return_t) == 4, "IOKit status ABI");
_Static_assert(__builtin_types_compatible_p(__typeof__(&IOServiceGetBusyState),
    kern_return_t (*)(io_service_t, uint32_t *)), "owned service busy-state ABI");
_Static_assert(__builtin_types_compatible_p(__typeof__(&IORegistryEntryIDMatching),
    CFMutableDictionaryRef (*)(uint64_t)), "registry ID matching ABI");

_Static_assert(sizeof(dk_synchronize_t) == 24, "disk sync input size");
_Static_assert(_Alignof(dk_synchronize_t) == 8, "disk sync input alignment");
_Static_assert(offsetof(dk_synchronize_t, options) == 16, "disk sync options offset");
_Static_assert(DKIOCSYNCHRONIZE == 0x80186416UL, "disk sync request");
_Static_assert(DKIOCEJECT == 0x20006415UL, "disk eject request");
_Static_assert(DKIOCGETBLOCKSIZE == 0x40046418UL, "block size request");
_Static_assert(DKIOCGETBLOCKCOUNT == 0x40086419UL, "block count request");
_Static_assert(sizeof(DAReturn) == sizeof(int32_t), "Disk Arbitration status ABI");
_Static_assert(sizeof(DADiskClaimOptions) == sizeof(uint32_t), "claim option ABI");
_Static_assert(kDADiskClaimOptionDefault == 0, "claim defaults");
_Static_assert(kDADiskUnmountOptionWhole == 1, "non-forced whole-disk unmount");
_Static_assert((uint32_t)kDAReturnBusy == 0xf8da0002U, "busy dissenter status");
_Static_assert((uint32_t)kDAReturnNotMounted == 0xf8da0007U, "not-mounted status");
_Static_assert((uint32_t)kDAReturnExclusiveAccess == 0xf8da0004U, "exclusive-access status");
_Static_assert(unix_err(EBUSY) == 0x0000c010, "encoded BSD busy status");
