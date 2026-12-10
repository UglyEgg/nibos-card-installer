# Native sector I/O

Status: the Rust retained-descriptor adapter passed the [owned-image workflow](https://github.com/UglyEgg/nibos-card-installer/actions/runs/48659590409)
at `23f2d0d7c50aa9e2e6e92836fc22b14dc698f3d2` on Windows, Intel macOS and
Apple silicon macOS. Each verified 64 MiB plus four cross-sector byte edits and
successful detach. Both Macs independently matched the detached backing-file hash;
Windows independently read the retained raw handle. The [normal build/test matrix](https://github.com/UglyEgg/nibos-card-installer/actions/runs/48659568819)
also passed all four jobs, including hosted read-only collection and replay.
These are component and virtual-image results. Native GUI card writing, admission,
exclusivity, installed authorization and physical USB behavior remain unqualified.

## Boundary and invariants

`platform::sector_io::SectorIo` consumes one `SectorDevice`. It implements the same
`Read + Write + Seek` boundary used by the shared image and provisioning code.
Partial-sector writes read, modify and write the entire logical sector; aligned
bulk requests use a bounded 1 MiB buffer. Buffer addresses meet the reported
power-of-two alignment. Bytes outside the requested range are preserved. Requests
outside capacity reject before mutation. Geometry changes and backend failures
invalidate the adapter permanently; restoring old geometry cannot revive it.
Cleanup may still attempt synchronization without restoring validity.

`platform::native_io::NativeFile` consumes an already opened descriptor capability
and verifies capacity against the producer's prepared value. It opens no pathname,
exports no handle and has no clone/serialization operation. macOS requires a raw
character descriptor, reads disk geometry through its descriptor and records native
file-object metadata. Windows requires native whole-disk control responses and
records the returned device binding. Both query fresh geometry/binding on I/O.
Short aligned transfers fail; they are not retried at an unaligned byte offset.
Native synchronization uses the retained object's OS flush operation.
On macOS raw devices this is `DKIOCSYNCHRONIZE` with a fully zeroed whole-medium
request; filesystem `F_FULLFSYNC` is unsuitable for that descriptor. The compile-only
C probe checks the Rust request numbers and layout against the runner's installed
Darwin SDK. Unsupported/failed synchronization is fatal; no success fallback exists.
See Apple's [disk interface](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/sys/disk.h)
and Rust 1.96's [Apple file synchronization](https://github.com/rust-lang/rust/blob/1.96.0/library/std/src/sys/fs/unix.rs).

These are I/O checks, not media admission or exclusive claims. An unchanged capacity,
disk number or device-node identity is not proof of an unchanged physical insertion.
The producer must independently establish system protection, transport, busy/mount
state, volume/device exclusivity and media-generation checks. Actual native removal
behavior remains unqualified. No constructor is reachable from the GUI card path or
from serialized client data. Native card operations remain disabled. Linux's existing
physical-card backend and protocol 1 retain their previous behavior.

Logical 512/4096-byte adapter tests do not establish firmware boot compatibility on
4 KiB logical media. Image/layout eligibility is a separate higher-layer decision.

## Software and owned-image tests

Strict memory backends reject misaligned buffers, offsets and lengths, and compare
the full resulting image with an independent byte-range model. Tests cover crossing
sector/chunk boundaries, untouched neighbors, EOF, range rejection, geometry changes,
backend failures and sticky invalidation. Native constructors reject ordinary files.

The isolated `tools/native-worker` crate compiles the actual two app modules by
source path. It contains no Slint/UI dependencies and is not packaged or published.
Its build-info mode opens no target. Live mode requires hosted-runner markers,
accepts no target pathname, and duplicates only an already opened scratch-device
capability on stdin. Markers prevent accidental use; they are not authorization.
The authorized parent creates and correlates its own image before granting a handle.

The owned-media probe's `--rust-worker` mode builds that fixed worker from the checked
source, passes the retained descriptor, writes 64 MiB and performs four small writes
crossing sector boundaries. The Rust adapter reads back the full device. Python
independently derives the expected byte-edit digest. Windows opens with no-buffering
and write-through flags and independently reads through an aligned native buffer;
macOS additionally verifies the backing file after detach. No target is reopened
between validation and these operations. Failures synchronize incomplete data where
possible and do not publish a completed result. The short worker/job deadlines are
not guarantees about uninterruptible kernel I/O.

A regular-file integration test also runs the shared compressed-image writer and FAT
provisioning through the sector adapter at 512/4096-byte logical sizes. It inspects
the backing bytes and provision file independently and rejects false completion
on cancellation or synchronization failure. This tests byte adaptation, not firmware
boot compatibility.

The software branch runs normal CI without raw device I/O. Its separate read-only
metadata smoke check queries hosted-native inventory and topology, replays the
results, and requires physical operations to remain disabled. Only the separately authorized
CI branch may run the owned-media workflow. Its purpose is to qualify the actual Rust
I/O component on fresh scratch images; it does not bypass production admission,
create an installed helper, establish caller/service trust or qualify USB hardware.
