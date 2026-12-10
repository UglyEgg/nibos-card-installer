/* Compile-only assertions for the numeric Rust raw-disk ABI. No device I/O. */
#include <stddef.h>
#include <sys/disk.h>

_Static_assert(sizeof(dk_synchronize_t) == 24, "disk sync input size");
_Static_assert(_Alignof(dk_synchronize_t) == 8, "disk sync input alignment");
_Static_assert(offsetof(dk_synchronize_t, options) == 16, "disk sync options offset");
_Static_assert(DKIOCSYNCHRONIZE == 0x80186416UL, "disk sync request");
_Static_assert(DKIOCGETBLOCKSIZE == 0x40046418UL, "block size request");
_Static_assert(DKIOCGETBLOCKCOUNT == 0x40086419UL, "block count request");
