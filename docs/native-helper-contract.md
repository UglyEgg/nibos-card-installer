# Native topology and resource ownership

This document records the earlier topology and regular-file ownership stage.
Topology assessment, metadata-only source collectors and a read-only
regular-file ownership proof are implemented. A hosted read-only smoke step now exercises native collection and diagnostic replay;
its results require an exact passing candidate. Physical collector coverage remains
unqualified. Subsequent work adds a Windows authenticated operation dispatcher
and native admission producer, plus a composed Mac media lease. See the current
[native installation status](native-installation.md),
[Windows helper trust](windows-helper-trust.md) and
[Mac admission status](macos-admission.md) for their separate implementation and
qualification boundaries. The generic diagnostic graph described here never
becomes operation authority.
The [local-session stage](native-session.md) adds same-user IPC and a read-only
regular-file session, without installed-service authorization. macOS/Windows writing,
backup and eject remain disabled. Nothing in this stage changes the existing Linux helper protocol 1.

## Topology assessment

```sh
nibos-card-installer --inspect-native-topology tests/fixtures/topology/macos-apfs.json
nibos-card-installer --inspect-native-topology tests/fixtures/topology/windows-virtual-spanned.json
```

These are synthetic regular files, not hardware captures. This is a separate
schema from the [inventory observations](native-inventory.md); `--native-inventory`
does not yet export volume-backing topology.

Topology schema 1 declares `platform`, `collection_complete`, and a list of nodes.
Each node has a snapshot-local `id`, `kind`, `parents`, and optional Boolean
`backing_complete`, `critical`, `mounted`, `busy` and `read_only` fields. Parents
mean backing resources, not directory ancestry. A physical-media root has no
parents; partitions, containers, volumes and virtual media must name their backing
parents. A normalized `physical_media` classification requires independent native
verification: an IOMedia whole object or a Windows disk number is not sufficient.

The engine traces every backing parent. A critical volume protects every physical
ancestor, including APFS containers with multiple stores and volumes with multiple
Windows disk extents. Virtual media must resolve through their backing resources.
Mounted/busy/read-only and unknown flags propagate to each affected physical root.
An incomplete collection or any unresolved backing-completeness flag marks all
media incomplete. The first witness for each finding identifies a snapshot-local
node so results remain bounded; the source graph contains the backing edges.

Schema 2 adds explicit `unresolved_media` roots and allows an empty observation.
Every unresolved root forces an incomplete result even if the input claims completeness.
Reports identify each root kind; schema 1 keeps its existing output and rejects the new kind.

Unknown versions/types, duplicate IDs/edges, missing references, other unresolved
nonphysical roots, cycles and oversized inputs reject the whole snapshot. Limits are 1 MiB,
1,024 nodes, 4,096 edges and 96 ASCII characters per node ID. Traversal is iterative
with bounded ancestor bitsets, rather than recursive traversal of caller data.
Rejected input prints no report.

The output always has `physical_operations_available=false`, even if its input
claims every flag is clear and complete. It also reports the missing exclusive
insertion binding. Input is untrusted diagnostic data; a future privileged helper
must obtain its own complete topology from native APIs, not accept this graph as
authority from the GUI.

## Metadata-only topology source collectors

The `native-topology-collectors` stage adds an explicit diagnostic command on macOS
and Windows. It is not invoked by the GUI or automatically during card discovery.
Local checks compile collectors and test synthetic source bundles without live
storage queries. Native hosted CI now explicitly runs a read-only metadata smoke
check through the application entry points. It retains only counts and conservative
operation flags in public logs, without opening raw devices or attaching images.

```sh
# Native hosts only; this explicit command queries storage metadata.
nibos-card-installer --native-topology-source > source.json
# These two commands work on any supported host, using regular files only.
nibos-card-installer --normalize-native-topology source.json > topology.json
nibos-card-installer --inspect-native-topology topology.json
```

Source bundle schema 1 contains `source_schema`, `platform` and a platform-specific
`data` projection. It is distinct from topology schemas 1/2 and inventory schema 1.
The normalizer validates the entire bundle before emitting a schema-2 graph.
Failed collection or normalization prints no partial JSON. Shell redirection can
still create an empty output file. Source bundles can contain host object IDs and
mount paths; inspect them before sharing.

On macOS, fixed `diskutil list -plist` and `diskutil apfs list -plist` commands
supply disk/partition/container/volume relationships. A bounded Core Foundation
property-list conversion projects the required fields; cached `getfsstat` mount
records add mount relationships and observed root/data/VM critical roles. APFS
containers retain every listed store. A canonical mounted snapshot suffix can map
to a listed volume; ambiguous mappings reject the observation. Unmapped mounts and
stores remain explicit unknown roots.

On Windows, the system WindowsPowerShell executable runs a fixed CIM query for
`MSFT_Disk`, `MSFT_Partition`, `MSFT_Volume`, partition-to-volume associations and
the running OS drive. Every observed association is retained, including multiple
backing partitions. Missing disks or unmapped volumes become explicit unknown
roots. Boot/system flags and the OS drive can establish a positive critical
observation; their absence does not establish safety.

Neither collector certifies physical backing, complete system roles, occupancy or
an atomic snapshot. All collected disk roots are therefore `unresolved_media`,
`collection_complete` is false, and unobserved flags remain unknown. VHD, Storage
Spaces, CoreStorage, encrypted/offline backing, paging/crash-dump roles and media
removal need further native mapping and qualification. No collected graph is a
writable `Target` or an insertion identity.

Command output is capped at 1 MiB. Query deadlines are 30 seconds per macOS command
and 45 seconds for the Windows query, with cancellation and child kill/reap on
failure. An independent query token enforces the deadline even if the caller has
committed another operation; it does not alter the caller token. These are
userspace command deadlines, not guarantees that an OS process-spawn, kill/reap
or metadata syscall can never block. macOS property-list conversion and mount
queries are not separately preemptible. Queries are sequential and their results
may race; the graph always preserves that incomplete status.

## Implemented regular-file proof

`platform::regular_lease::Review` opens and retains a read-only regular file through
review. It records opened-object identity and capacity: device/inode on Unix;
volume serial plus the 128-bit file ID on Windows. Consuming the review acquires a
nonblocking exclusive file lock on that same descriptor. No filename is reopened.
The lease provides bounded reads and identity/capacity checks, with sticky invalidation
after an observed resource change or I/O failure. Neither type is cloneable or
serializable, and neither exports a raw handle or converts to a writable target.

Tests use only temporary files and ordinary child test processes. They check busy
rejection, release on owner drop, caller EOF and abrupt owner-process termination.
Unix tests also replace the pathname while the original is held and demonstrate
capacity-change detection. That replacement case is not claimed for Windows.

This is not a native media lease. Unix file locks are advisory; an uncooperative
writer can change file content. Identity/capacity checks do not establish content
integrity or detect an intervening same-size rewrite. Native devices additionally
need volume claims, an exclusively retained native handle and media-change/removal
checks. A file ID, registry ID, disk number, UUID or serial alone cannot prove an
unchanged insertion.

## Contract established by this stage

1. The GUI remains unprivileged and prepares only an intent. The helper independently
   validates the image, board/layout, capacity and source snapshot. Images/setup
   travel through bounded authenticated IPC and verified file capabilities, not
   privileged opens of arbitrary GUI-provided paths. Provisioned secrets must not
   appear in argv or diagnostics.
2. Authorization permits a bounded preparation operation for the selected media.
   The helper obtains fresh system/volume ancestry and the native device/volume
   claims. Unknown ancestry, mounted/busy media, insufficient capacity, unsupported
   transport or uncertain identity stops preparation. Forced unmount is not a
   fallback; any future unmount workflow needs explicit product consent and scope.
3. The helper retains the opened resource and returns a lease-bound review summary.
   Fresh final confirmation must bind that exact summary, image identity, capacity
   and operation. The required native UX differs from today's Linux flow and is
   not implemented here. A changed/expired lease requires a new review.
4. An opaque, unpredictable helper-issued lease identifier is bound to one
   authenticated connection/process instance and one operation. Client-provided
   PID/UID/handle numbers or serialized identity structs are not authentication.
   OS peer credentials, lifetime and the installed-helper trust model need separate
   platform implementation and qualification. No GUI elevation fallback is allowed.
5. Writing uses the already retained handle, with identity, media-change and capacity
   checks at relevant transitions. A path lookup after confirmation must not retarget
   an operation. Hold native claims through write, flush, verified readback and
   terminal cleanup. Preserve the shared fresh-install/image/provisioning contracts.
6. Cancellation, client disappearance and helper failure must stop new work, wait
   for owned I/O/children to finish and release claims without fabricating success.
   Completion needs verified readback and successful cleanup. Lost acknowledgements
   must not trigger an automatic second destructive operation. A partially written
   card remains explicitly incomplete; an interrupted write is not rolled back.
7. Native requests need a separately versioned protocol and strict size, operation,
   replay, ownership and large-target confirmation gates. Linux protocol 1 must keep
   its existing meaning. No native protocol-2 endpoint or physical-media constructor
   is exposed by this stage.

Actual topology mapping, service installation, OS authorization, IPC authentication,
device exclusivity/removal, virtual-media and physical USB tests, packaging and
native desktop behavior remain qualification gates. Hosted file/process results
cannot qualify a handheld boot or physical card safety.

References: [Windows volume disk extents](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/ntddvol/ni-ntddvol-ioctl_volume_get_volume_disk_extents),
[APFS shared containers](https://developer.apple.com/documentation/foundation/about-apple-file-system),
[Rust file-lock semantics](https://doc.rust-lang.org/std/fs/struct.File.html#method.try_lock).
