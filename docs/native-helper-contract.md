# Native topology and resource ownership

Status: topology assessment and a read-only regular-file ownership proof are
implemented. Native topology collectors, authenticated helper IPC and native
device leases are not implemented. macOS/Windows writing, backup and eject remain
disabled. Nothing in this stage changes the existing Linux helper protocol 1.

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

Unknown versions/types, duplicate IDs/edges, missing references, unresolved nonphysical
roots, cycles and oversized inputs reject the whole snapshot. Limits are 1 MiB,
1,024 nodes, 4,096 edges and 96 ASCII characters per node ID. Traversal is iterative
with bounded ancestor bitsets, rather than recursive traversal of caller data.
Rejected input prints no report.

The output always has `physical_operations_available=false`, even if its input
claims every flag is clear and complete. It also reports the missing exclusive
insertion binding. Input is untrusted diagnostic data; a future privileged helper
must obtain its own complete topology from native APIs, not accept this graph as
authority from the GUI.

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

## Proposed native helper contract — not yet an executable protocol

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
