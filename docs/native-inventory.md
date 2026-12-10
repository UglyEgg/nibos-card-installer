# Native inventory diagnostic

This development stage adds read-only macOS and Windows observations. It does not
enable a native card writer, backup, eject, unmount, or an authorization helper.
The graphical application continues to reject native card operations. Linux's
existing inventory and protocol-1 target remain unchanged.

## Export and replay

On a native machine, the explicit diagnostic exports a versioned snapshot:

```sh
nibos-card-installer --native-inventory > inventory.json
```

That command enumerates metadata. macOS uses IOKit registry properties without
opening device nodes; Windows uses a fixed, noninteractive PowerShell CIM query
without elevation. It is not run automatically or from the GUI. The native hosted
CI smoke step explicitly invokes it and replays its output. Linux
rejects it before calling any device-discovery backend.

Replay a snapshot on any platform:

```sh
nibos-card-installer --inspect-native-inventory inventory.json
```

Replay opens only a regular file and recomputes findings. Input is limited to
1 MiB and 256 devices; unknown versions, mixed platforms, contradictory duplicate
locators, invalid names/capacities, and invalid field types reject the whole input.
No partial report is printed. Fixture examples in `tests/fixtures/inventory` are
synthetic; they are not captures from hardware. Real exports contain device identifiers
and should be reviewed before sharing.

## Observations are not write authority

The inventory snapshot has its own schema version, currently 1. This is independent
of helper protocol 1. Native records cannot deserialize as the Linux `Target`.

macOS records the whole-media BSD name, IOMedia registry entry ID, capacity and
optional removable/writable/open properties. It rejects invalidated iterator walks.
Registry IDs describe kernel objects; this stage does not retain an exclusive media
lease or prove identity across boots. The parent transport has not been queried;
removability does not identify a USB connection. An `Open=false` property is not proof that all
descendant volumes are free. Boot-volume ancestry remains unverified.

Windows records the disk number, opaque interface path, media ID/serial, capacity,
bus type, and boot/system/cluster/offline/read-only flags from MSFT_Disk. Missing
flags remain unknown rather than becoming false. Disk numbers can be reused, and
interface paths and persistent identifiers do not establish a new insertion's
identity. Identical observations therefore do not prove that a card was not swapped.

The report always states `physical_operations_available=false` and includes missing
exclusive-insertion binding, occupancy and system-ancestry checks. It has no
conversion to a writable target. Comparing two observations can reveal a change;
it cannot authorize a write, even when every field is equal.

The Windows command uses the executable under the OS-provided system directory,
not PATH lookup. Its output is bounded to 1 MiB and its total operation has a
20-second deadline. Errors, cancellation and excess output kill and reap the query.
Timeout consumes that operation's cancellation token. Metadata collection itself
is not atomic. Abrupt controller termination, native registry/provider behavior and
actual device identity/exclusivity remain unqualified.

## Qualification boundary

CI compiles the native collectors and runs synthetic snapshot, regular-file CLI,
and disposable-process tests. A separate read-only smoke step now invokes the native
inventory and topology-source commands on disposable hosted VMs and replays their
results. It publishes counts and disabled-operation flags, not raw host identifiers.
It opens no raw device and does not attach an image. The separately authorized
owned-media workflow is described in [native I/O](native-io.md). Passing these tests does not
qualify a USB reader, physical card, host privilege dialog or handheld boot.

The next implementation stage must resolve system/volume ancestry, model a reviewed
insertion with an exclusively retained native handle, and introduce a separately
versioned helper request and authenticated IPC. Those checks must bind capacity
and identity to the handle used through write, flush and readback. Inventory metadata
must not be promoted into authority by adding an `eligible=true` flag.

The [topology and ownership stage](native-helper-contract.md) implements the graph
policy and a regular-file retention/locking proof. Its native helper contract remains
a proposal. The later metadata-only source collector stage exports incomplete
volume relationships for replay. Hosted metadata smoke results must be tied to their
exact candidate; physical exclusivity remains unqualified.

API references: Microsoft's [MSFT_Disk schema](https://learn.microsoft.com/en-us/windows-hardware/drivers/storage/msft-disk),
Apple's [IOMedia property definitions](https://github.com/apple-oss-distributions/IOStorageFamily/blob/main/IOMedia.h),
and Apple's [IOKitLib declarations](https://github.com/apple-oss-distributions/IOKitUser/blob/main/IOKitLib.h).
