# Native installation transaction

## Prepared full-image owned-capability worker

`tools/full-image-worker` is a separate, non-shipped integration executable for
explicitly approved, newly created 8 GiB virtual media on disposable native
runners. It calls the product library's `PreparedInstall`, `Ready` transaction,
fresh writer, provisioning and readback code. The only device input is a
parent-transferred handle; there is no target-path argument or production
admission override. Source validation precedes consuming that capability, and
the parent must close its preparation alias before data access.

On Mac it uses the existing registry-binding, claim and exclusive-data
constructors. On Windows it exercises the native byte adapter on the owned raw
handle; this does **not** qualify production volume admission or its claims.
The fixture size remains below the nominal 16 GB production-card threshold.
The receipt is reported only after the shared transaction releases its lease.
Wrong-confirmation and pre-write cancellation cases use that same transaction.

The compile jobs in `native-full-image.yml` test the guard and capacity
separation and require refusal without explicit media approval. They create no
media. A separately approved Windows job additionally creates exactly one new
8 GiB VHD and reuses it for both official editions with provisioning off. Its
parent owns the VHD creation handle, checks the opened whole-device number and
actual capacity before every transfer/read, and closes its data alias before
allowing the worker to proceed. After the shared transaction reports release,
Python independently reads and hashes every source-image byte and checks the
fresh-data clearing regions. Source expansion is streamed; no expanded image
file is needed.

The VHD stays attached for VM disposal if writer completion or cleanup is
unknown; a parent timeout never kills the writer and starts a concurrent detach.
Known cleanup uses only non-forced removal of that exact VHD and its unchanged
backing file. Ordinary development pushes create no media; this job requires its
approved branch or explicit default-false dispatch input. The first Windows run
completed both official beta 5 editions, independently matched every raw-image
byte, checked clearing and removed its VHD. This used the owned-capability
adapter, not the installed helper or production volume admission.

The separate Mac jobs each create one new raw 8 GiB image and reuse it for both
editions. The parent checks the image-to-device mapping, original IOMedia registry
ID, raw-node identity and actual geometry before each open. The product worker
then takes its real Disk Arbitration claim and exclusive data descriptor. After
release, Python independently checks both the raw-device bytes and backing-file
bytes. Only bounded, unmounted children of the original whole image are accepted;
this does not qualify partition-arrival behavior. Unknown writer completion
prevents detach and removal. Known cleanup requires the original ownership and
registry identity, one non-forced detach, native absence and unchanged backing
identity before deleting the owned file. The first ARM Mac run completed both
beta 5 editions, with independent raw-device and backing-file hashes and verified
removal. The Intel Mac run subsequently passed the same two-edition checks.
Windows, Intel Mac and ARM Mac all passed at `8fc1727` in
[run 52795541143](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52795541143).
This is owned-capability integration, not an installed-helper or hardware claim.

The next stage reuses that same image for a second write of each edition with
synthetic Wi-Fi name, password and SSH public key. Python independently compares
every byte outside the exact source boot partition, then reads `provision.toml`
through a separate, read-only FAT16/32 parser and checks its parsed TOML against
all three inputs. The parser supports bounded root-directory/file chains,
matching FAT copies and long-name order/checksums; it does not import `fatfs`,
open a device or mount a filesystem. Its format interpretation follows the
[FAT directory and long-name layout](https://wiki.osdev.org/FAT16). Regular-file
controls include a bad password, non-boot byte changes, duplicate/missing root
files, broken long names, cyclic/bad chains and differing FAT copies. This is a
targeted file observation, not a filesystem check or validation of all changed
boot-partition metadata. Windows and ARM Mac at `8f8a521` passed for both beta 5
editions, including all three settings, unchanged non-boot bytes and VHD cleanup
([run 52798612725](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52798612725)).
The ARM run additionally matched the provisioned backing-file view. The Intel
Mac job was cancelled without step evidence and supplied no provisioning result
for that candidate. Intel subsequently passed at `3df07a8` as recorded below. These results do not
qualify the installed helper, production admission, consent or hardware.

Backup, partition-arrival pressure, production admission, installed helper
transport, native GUI and physical qualification remain separate gates.

### Prepared whole-card backup integration

The next owned-media stage captures the entire 8 GiB card after installation
through a kernel read-only capability. It composes the product's `ReadLease`
capture and archive staging through a bounded standard-library pipe, retaining
the existing `nibos-card-backup-v1` XZ/manifest format. A capture-result handshake
and independently observed successful lease release precede publication. There
is no raw 8 GiB scratch copy. The destination is one fixed, newly created CI
namespace; there is no arbitrary privileged destination argument.

The parent independently hashes the whole card, checks the compressed checksum,
strict XZ expansion, manifest, full capacity and raw digest, then removes only
the verified owned pair. A second read-only attempt requests interruption after
1 MiB and requires successful source release and no staged archive or manifest.
A final whole-card hash must remain unchanged. Unknown child/cleanup outcomes
prevent media detach or archive deletion. The ordinary prerequisite controls
also cover wrong manifests, valid compressed hashes with wrong/trailing/short
expansions, changed namespace identities and insufficient space.

This stage requires the product's measured capacity-plus-1-GiB headroom after
image writes. It fails without starting capture if that space is unavailable;
it does not reduce the fixture or relax backup policy. The
`native-backup-compile` branch runs only media-free native compilation and
regular-file Rust composition tests. The Windows full-size stage at `ea71b75`
passed capture of the actual 8 GiB provisioned fixture, independent XZ/manifest
verification, interruption after 1 MiB with no published output, unchanged card
bytes and exact VHD/backup-file removal in
[run 52806260960](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52806260960).
The ARM Mac job in that run also passed full-size capture, independent archive
verification, interrupted capture without output, unchanged card bytes and
removal of the original image and owned backup files. Its artifact additionally
confirms both editions' provisioned raw-device and backing-file observations.
The Intel Mac job was cancelled near its 60-minute job budget during the media
step, without a completion artifact. Its full-size backup and cleanup remain
unqualified. Future jobs have a 120-minute overall budget and bounded diagnostic
milestones; individual child deadlines and refusal to clean up an unknown
writer are unchanged. This composition does not qualify the installed helper's
authenticated transport, normal OS consent or a physical card reader.

Native backup capture reads storage in bounded 1 MiB blocks, separately from the
16 KiB transport-frame limit. The output adapter splits larger writes, checking
cancellation before every frame. Native insertion/geometry checks still guard
each actual storage I/O. Packet bounds, archive format and XZ settings are
unchanged. Regression controls verify exact bytes and sequence, valid short
reads, storage-call counts independent of frames, and release after cancellation
within a larger storage block. The candidate `3df07a8` passed all four
[software gates](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52819165764).
Its [owned-media run](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52819306931)
also passed full-image writes, independent readback, all three synthetic
provisioning inputs, full 8 GiB backup, interrupted capture without publication
and owned cleanup on Windows and Intel Mac. The Intel observation additionally
matched raw-device and backing-file views. Apple Silicon subsequently passed
the same complete stage on attempt 3 of this candidate, including the independent
backing-file view. The two earlier cancelled ARM attempts supplied no completed
result and are not counted as application passes.
These results qualify the owned adapters and capture/archive composition;
installed authenticated transport, ordinary consent and physical hardware remain open.

## Staged product transaction

The macOS and Windows desktop card-writing actions are still disabled. The
following shared components are implemented underneath those actions; they do
not yet constitute an end-to-end native installer or hardware qualification.

Desktop card discovery and `--list-devices` now use unprivileged native metadata.
Windows lists USB/SD/MMC media only when all three system-disk flags are explicitly
false. macOS lists media explicitly marked removable by IOKit. Internal and
unclassified media are excluded. Every displayed observation is unavailable for
writing, backup or eject; `--list-cards` remains empty on native previews. Listing
does not open a raw device, request authorization or claim an insertion-bound
identity. Native helper admission must still establish topology, occupancy and
exclusive ownership before an operation can be enabled.

The staged `native_backup` engine separates a retained read-only media capability
from desktop archive paths. It bounds capture to the reviewed capacity, hashes
raw bytes, and returns a summary only after releasing the source. Native adapters
retain the existing admission and occupancy checks: macOS opens a read-only
claimed descriptor; Windows requests read access on the raw disk while retaining
the existing volume-control handles for locking. No writable API is exposed by
the backup source wrapper. The original writable install adapter is unchanged.

Desktop staging keeps the existing `.img.xz` and `nibos-card-backup-v1` manifest.
It compares the raw capture digest with the helper summary and finishes that
owned session before offline archive finalization. It then independently
hashes/decompresses the archive before returning a publishable backup. Local
capture failure must also cancel/finish the helper; a later offline failure
needs no second privileged session or cleanup request. Source cancellation,
short reads, changed identity, failed transport or release, missing completion,
and digest/length disagreement cannot produce a completed backup.

This backup composition has a bounded-pipe, read-only **64 MiB regular-file**
roundtrip and failure controls. The backup operation has distinct protocol messages
and a controller wired to both staged native services, using the existing authenticated operation owner.
It cannot enter the writable install factory or accept an image upload. Archive
paths stay on the desktop. Terminal outcomes, exact byte/digest agreement and
owned-helper completion gate publication. The controller acknowledges and closes
the privileged capture before offline archive finalization/verification; the
helper's receipt timeout is not extended to cover slow decompression.

The actual dispatcher/controller composition also has regular-file controls for
source failure, cancellation during capture and offline verification, source
release failure, helper-finish failure, malformed/contradictory receipts and
trailing data. A further 64 MiB regular-file test exercises the actual anonymous
socket framing, controller, dispatcher and archive pipeline, requiring helper
completion before every offline phase. These use owned files and in-process
peers; neither test channel qualifies OS peer authentication. Successful installed backup capture and actual-reader qualification remain
pending. The owned Mac helper suite additionally requests only a fixed absent
target and requires rejection, no data, receipt acknowledgement, same-owner
finish and issuer revocation; it does not qualify capture or a physical reader. Native GUI card actions remain disabled pending admission and release qualification. No small-media
exception is added to production admission.

The desktop callbacks now use a typed card-operation layer. Linux keeps its
existing v1 request/target fields; macOS keeps the IOMedia registry identity and
Windows keeps its interface/media counter. A write plan freezes the verified
source and selected identity without converting a native card to a Linux path.
The native write/backup/eject adapters are connected behind the disabled capability
gate; metadata-only rows still cannot become selectable targets. Native plans
require explicit non-forced unmount consent, and unavailable eject support uses
the desktop-file-manager instructions. Selection changes invalidate prior erase,
backup and unmount acknowledgements. Unknown progress totals are indeterminate.

Selectable native discovery has a separate staged producer behind that same gate.
macOS compares each removable IOKit observation with fresh Disk Arbitration and
IOMedia facts, including the full registry identity and capacity, then checks
running-system backing and supported standalone layout. Missing system evidence,
changed media, unknown writability and unsupported capacity produce unavailable
rows. Cancellation discards the entire partial refresh. Windows uses its native
storage inventory and zero-data-access identity handles, retaining interface path,
media counter, capacity, unique ID and serial. Those handles are not opened by
the currently disabled desktop producer. Diagnostic snapshots remain metadata
only and cannot become selection authority. Neither producer creates a lease;
the helper independently repeats admission before any unmount or data access.

The nominal 16 GB–2 TB capacity rule is shared by desktop review, Mac intent
validation and Windows native discovery/admission. Large-drive acknowledgement
does not override eligibility. This is separate from the small regular-file and
owned-media component tests; no miniature production-card exception is introduced.

`PreparedInstall` receives an exactly bounded compressed stream into a private
anonymous file. It independently checks the release filename, compressed digest,
expanded digest and RG DS+ partition layout before device admission. No privileged
source path is accepted. A small composition-test image is not an admissible
production board image.

`native_stream` protocol 2 selects one install, read-only backup or terminal eject per authenticated
connection. Each direction has a strictly increasing sequence. Install source
chunks are at most 16 KiB;
the receiver queues at most two. The explicit end message must follow exactly the
declared byte count before the OS card factory runs. Uploads, validation and
writing remain cancellable. A duplicate begin, source overrun, early confirmation
or unknown field is rejected. A rejected/cancelled source can still have valid
upload frames in flight: the helper drains only that bounded original upload
until receipt acknowledgement, without advancing the terminal operation or
admitting media. Early/duplicate End and excess bytes remain invalid. Upload
framing is tracked independently from the operation's terminal state. Linux
protocol 1 is unchanged.

The unprivileged `native_client` controller now owns the common upload, review,
cancellation and receipt exchange. Its platform owner must supply an already
authenticated channel and retain the exact helper until its completion is checked.
Windows uses this controller through its existing launcher and admission producer.
The staged Mac adapter now connects it to an authenticated XPC operation owner,
anonymous socket transport and native lease. The development Mac bundle now
selects that operation entry but does not register it during assembly. Neither
native desktop card backend is enabled. Managed activation and full installed
operations remain qualification gates. See [Mac operation authorization](macos-authorization.md)
for the staged service boundary and outstanding qualification gates.

The client confirms only an exact image/capacity review and refuses completion
without that review. A complete receipt must also report successful cleanup, no
possibly incomplete card and no error. Contradictory completion is rejected before
acknowledgement; channel aliases close before the owned helper is joined. A
receipt alone cannot override a failed helper exit. Ordinary protocol-peer tests
exercise changed reviews, partial-upload cancellation, missing reviews,
contradictory completion and unsuccessful helper exit using temporary files and
memory channels. Installed helper and physical-reader qualification are separate.

The OS factory must independently discover and protect system backing, establish
stable identity, obtain the required volume claims and retain the opened card.
Intent metadata is never a device capability. Windows admission currently checks
direct native storage metadata, all system-volume extents, exclusive disk access,
volume locks and the native media-change counter. Missing or unsupported evidence
fails closed. Card volumes require explicit non-forced dismount consent; a busy
volume is rejected. The shared claim primitives passed the owned 64 MiB VHD proof at `8fc46a5`
([run 48718999366](https://github.com/UglyEgg/nibos-card-installer/actions/runs/48718999366)):
busy-volume rejection, successful non-forced locking after the busy file closes,
exclusive-disk and volume-lock contender rejection, locked extent revalidation,
and release. This does not qualify the complete production admission/installation
session, native GUI or a physical reader.

`Ready` retains that claim and the validated source. It returns a fresh random
confirmation tied to this transaction, with a two-minute review lifetime. A
foreign, expired, cancelled or changed review cannot start writing. The same
byte writer used on Linux creates the fresh layout, provisions optional first-boot
settings, flushes and reads back the result. The progress stream never publishes
completion. Only a terminal receipt after card release can report success.

After failure or cancellation, attempted writes are conservatively reported as a
possibly incomplete card. The helper attempts to synchronize incomplete writes,
then releases the claim. Flush or release failures remain failures and indicate
incomplete cleanup. A lost connection or missing terminal receipt is an unknown
outcome, never success or permission to retry automatically. The controller
acknowledges the receipt and closes the connection before the helper exits.

The Windows operation pipe has a separate two-hour absolute budget and 128 KiB
frame bound; the small bootstrap probe retains its original 60-second maximum
and 4 KiB frames. Both endpoints are checked against retained kernel process
objects, and the controller is also bound to its original creation time. There
is no source/device command-line path or generic privileged dispatcher. The isolated Windows helper now exposes `--native-install` with only the
channel nonce and original controller process identity as arguments. Source and
card intents travel over that authenticated stream. It advertises installation
protocol 2 only in a static-CRT build. The desktop card-writing actions remain
disabled until the native integration gates are complete.

Outgoing Windows frames additionally have a 30-second no-progress budget shared
across their length header and payload. Actual bytes written refresh that budget;
the absolute session deadline remains in force. A stalled output fails and
invalidates the channel rather than retaining a half-frame or holding a card
until the two-hour deadline. A failed progress send requests transaction
cancellation so device flush/release can finish before the helper exits. A lost
receipt still cannot mean success. The new ordinary native pipe regression keeps
an authenticated peer alive without reading, fills the fixed quota, and requires
the shorter stall error and immediate rejection of a subsequent frame. Its
initial native result passed at `928f811` in
[run 52649632443](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52649632443),
Windows job 162931453445 (51 ordinary tests passed, two media tests ignored).
A stronger control now requires a healthy initial frame and an independent
4 KiB write to demonstrate backpressure at the writer's actual transfer size,
while its peer remains alive. This passed at `ee92fdf` in
[run 52651549698](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52651549698),
Windows job 162937773416. Smaller writes can fit when a 4 KiB request cannot;
the control does not require literally zero spare bytes. This test opens no device or
privileged helper; the run's separately approved owned-media results are not
complete installed-path or hardware qualification.

Outbound checking, review and writing failures are connection failures, even
though cooperative cancellation performs their cleanup. They cannot be reported
as user cancellation. Composition tests inject each failure, require no admission
after a checking failure, release without writes after a failed review, and
incomplete-write synchronization followed by release after lost writing progress.
A second lost-output case also refuses the terminal receipt: the helper returns
an error after cleanup, leaving the controller's outcome unknown. These tests use
in-memory media and do not qualify OS admission or physical devices.

Elevated Windows source staging uses an anonymous, non-shared file under the
verified protected helper directory, with a source-size-plus-1-GiB free-space
check. Caller `TEMP` and `TMP` do not select an elevated staging directory.
Selection also records the native media-change counter before authorization; the
helper must observe the same counter after opening the card.

The Windows controller validates the held helper image before transferring an
intent. It accepts a helper review only when the complete image identity and
held capacity match the already approved erase action. Cancellation closes no
writer prematurely: the operation worker waits for the same child to finish
cleanup and validates its exit before returning. The same operation cancellation
signal now reaches helper startup and its metadata query; startup does not create
an unrelated token. Cancellation during the Windows consent dialog still waits
for that owned launch to return before cleanup, rather than claiming the dialog
can be dismissed programmatically.

Remaining gates include complete installed operation integration, valid Mac
authorization and descriptor handoff, desktop integration, native backup/eject,
native packaging and full official-image installation/readback. The currently
authorized hosted destructive tests are limited to newly created 64 MiB media;
no full-size official-image device test is claimed or authorized by those results. Native consent dialogs,
removable readers, card removal and booting an actual handheld require external
testers; hosted CI cannot qualify those behaviors.

The separately approved helper lifecycle workflow now includes an ignored Windows
controller integration test. It runs the actual upload/controller and installed
helper against two source rejection cases and cancellation partway through an
upload. A deliberately nonexistent card is the only target intent. The test
requires terminal receipts, retained-child exit, source snapshot cleanup,
concurrent-operation rejection and successful admission of successive sessions.
Its test-only launcher enters from the hosted administrator account; shipped code
retains the unprivileged GUI requirement. This test does not qualify a complete
image installation, physical media or the standard-user consent UI. Its first
hosted Windows result passed at `42541f3`
([run 52539759490](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52539759490),
Windows job). The Mac jobs in that run remain pending; this Windows result is not
a statement about the aggregate run or full native installation.

An additional Windows case now requests cancellation after observing the helper's
expanded-image validation phase. It generates a small XZ stream of 8 GiB of zeroes
without storing expanded bytes. This provides sustained validation work while
remaining an inadmissible board image with only the nonexistent card intent.
The case requires a Cancelled receipt and the same child-exit/snapshot-cleanup
checks as upload cancellation. All four installed controller sessions passed at
`d1f0da9` in the Windows helper lifecycle job of
[run 52546374084](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52546374084).
This is not a
full image installation or an enlargement of the 64 MiB virtual-media test.

The macOS descriptor adapter now cross-checks a whole IOMedia registry identity,
its capacity and the device-node metadata against the already opened descriptor.
It captures that identity once and rejects a changed registry identity before
subsequent reads, writes and synchronization. This is an additional guard around
an existing descriptor, not an admission or exclusive-claim implementation. The
producer still needs independent system backing, selection identity and retained
Disk Arbitration claims. A race or USB media-change behavior cannot be qualified
by the metadata check alone.

The approved 64 MiB virtual-media test adds a negative control that corrupts only
the adapter's expected registry identity while retaining valid geometry and an
aligned buffer. Geometry, read, write and synchronization must all reject the
changed binding; an independent post-detach backing-file hash must still match.
The control is compiled without privileges, then passed only the same owned
descriptor used by the byte-I/O test. It simulates a stale expected identity,
not a physical removal/reinsert. This guard passed the Intel and Apple Silicon
owned-media jobs at `d1f0da9` in
[run 52546374126](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52546374126).

The macOS claim primitive now owns a dedicated Disk Arbitration run-loop thread.
It requires a held raw descriptor and the independently selected registry ID;
the factory still has to establish system backing and eligibility first. The
arbitration disk must match that same IOMedia before acquisition, after claiming,
and around any explicitly requested whole-disk unmount. Unmounting uses the
non-forced option. A dissenter, deadline, stopped run loop or missing identity
fails preparation. A preallocated busy dissenter rejects competing claims.

Callback contexts live until the session is unscheduled and destroyed on its
own thread. Release joins that thread. After readiness, data-operation
cancellation leaves ownership in place for flush/cleanup; the owner explicitly
releases it. A stopped worker or lost claim invalidates the guard. This is a
claim component, not a complete macOS card lease or installer backend. It does
not yet establish complete mounted-volume ancestry, remount prevention, raw-open
exclusivity, or daemon-restart behavior under active I/O.

The approved 64 MiB probe now also challenges the claim with an unexpected
registry ID and a second session, tests the non-forced unmount callback on the
unmounted virtual image, and requires release followed by reacquisition. Setting
data cancellation before the contender must leave the first claim held. The
same independent backing-file readback still applies. Busy mounted filesystems,
physical readers and full installation remain separate gates. These component
controls passed on both Mac architectures at `d1f0da9` in run 52546374126;
the desktop card-writing actions stay disabled.

At `d1f0da9`, the Intel Mac software, helper lifecycle, raw-descriptor binding
controls, claim conflict/release controls and 64 MiB virtual-image readback passed.
The Apple Silicon helper lifecycle also passed. Retried Apple Silicon bridge and
owned-media jobs passed; the full Apple Silicon software job was still cancelled
at the last check. See [software](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52546373938),
[helper lifecycle](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52546374084)
and [owned media](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52546374126).
These are component results; no native physical-card qualification is implied.

The next Mac probe creates a separate new 64 MiB FAT32 image, mounts it only under
its private temporary directory, and holds a sentinel file open. The real claim
must fail specifically during non-forced unmount with a native busy cause. The
mounted state and sentinel bytes must remain intact. After closing that file,
the same claim must unmount successfully; the harness independently checks state,
remounts and verifies the sentinel. Cleanup uses non-forced detach only. This
mounted-busy-volume result is pending and does not cover other filesystems.
The first Intel run failed before this control, while creating the fixture:
`hdiutil create` rejects the source-only `-format` option for a blank image.
The fixture now uses the default read/write image format, retaining the same
64 MiB size, filesystem, ownership validation and non-forced cleanup.

The claim worker now returns its original typed native rejection through join,
instead of reconstructing it as a string. Claim/unmount phase and native status
are retained; documented busy/exclusive statuses map to `WouldBlock`, privilege
refusals to `PermissionDenied`, and unknown statuses remain errors. The busy
probe requires the native unmount cause, so an unrelated preparation failure
cannot pass as successful busy-volume rejection.

The Mac data adapter is now coupled to its claim by `macos_claimed_io::ClaimedIo`.
It consumes an already admitted descriptor, requires the selected registry ID in
the adapter itself, and checks claim health before and after read, write, seek
and synchronization. The data descriptor closes before explicit claim teardown
or Drop. Callers still flush before release, including incomplete-write cleanup.
This does not supply target admission, remount prevention or a production Mac
helper dispatcher; desktop writing remains disabled.

The owned raw-image worker now uses that wrapper for its complete 64 MiB write,
unaligned edits, flush and readback, and reports success only after explicit
release. An additional native control retains the claim after data cancellation,
releases and reacquires it, then deliberately removes the guard from an otherwise
valid adapter. Every I/O entry point must reject; independent bytes and the
post-detach backing-file digest must remain unchanged. Native results for this
composition are pending.

The mount diagnostic at `1ee94bd` established that an unmounted FAT volume can
omit `Mounted` entirely from `diskutil` metadata. The busy-volume harness now
uses a bounded, complete kernel mount snapshot for the same held owned-device
capability. It exports only that fixture's mount points. Missing/truncated kernel
evidence, a foreign device, duplicate mounts, an unexpected mount path or a
contradictory supplied diskutil field rejects the test. An absent provider field
alone never establishes that the volume is unmounted. This correction still
requires hosted runtime confirmation.

Mounted-volume preparation and data I/O have separate descriptor lifetimes.
An unmount attempt can revoke a preparation descriptor, so the retained Disk
Arbitration object must still match the selected IOMedia after the transition.
The producer then obtains a fresh data descriptor before review/confirmation;
`ClaimedIo::from_claimed` consumes it and the retained claim, checking both against
the same capacity and registry identity. A claim-only preparation cannot construct
this data capability. The data descriptor is never automatically reopened after
confirmation, during writing or after a failure. `from_admitted` is a convenience
only for already admitted, unmounted capabilities; it cannot recover a revoked
mounted preparation descriptor. Full admission and remount prevention remain
unimplemented gates.

The mounted-image control now rejects a busy filesystem, then starts a separate
idle preparation on a fresh owned capability. It must unmount non-forcibly, bind
fresh read-only data to the retained claim, read and release; independent kernel
mount state and the sentinel after remount must agree. Harness observation
handles are short-lived across intentional mount transitions. Their capacity
comes from raw block geometry and whole-IOMedia Size, not diskutil's mounted
filesystem `TotalSize`. These new lifecycle controls still need native results.

At `572fdd6`, the Intel Mac owned-media job passed the complete raw claimed-I/O
and mounted/busy-volume controls, including fresh post-unmount data binding and
sentinel verification after remount. Windows owned-media checks passed on the
same candidate. The Apple Silicon job remained queued at this checkpoint. See
[run 52631840809](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52631840809).
This qualifies those owned 64 MiB component controls, not production admission,
the complete installed operation, native GUI writing or a physical reader.

## Anonymous Unix stream (not yet exposed as a card backend)

`native_unix::AnonymousStream` supplies the byte channel for the future Mac
operation owner. It accepts only an unnamed connected Unix socket, uses
nonblocking I/O and close-on-exec descriptors, and suppresses socket SIGPIPE on
Mac. It has no pathname connector or identity assertion. Socketpair credentials
can identify their creator instead of the sender: the retained XPC operation
owner must establish both peers, bind the administrator right and own cleanup.

Frames have a four-byte network-order length and at most 128 KiB of JSON.
Serialization is bounded while writing to memory, before publishing a header.
One send shares a 30-second no-progress budget across header and body; successful
bytes reset that budget. Reads observe the shared two-hour install-session limit
and reader stop flag, without treating a long active write as an idle controller.
Any failed frame invalidates every alias and retires the single owned socket.
Logical reader aliases cannot send or retain independent descriptor duplicates.
Short read guards permit concurrent nonblocking I/O/poll and prevent descriptor
closure/reuse during a syscall; failure closes after those guards drain. This
does not depend on `shutdown` succeeding after a Darwin peer half-close.
Dropping a finished reader releases its reference without closing the writer. User cancellation remains a protocol command;
the reader stop flag ends transport ownership and is not a substitute for it.

After the terminal receipt is acknowledged, closure requires actual incoming
EOF, no trailing bytes and a bounded 15-second grace period. This grace starts
after the shared transaction has completed and released its lease. It never
interrupts an active flush or substitutes for the native owner's successful
completion. The existing bootstrap probe's five-second timer is unrelated.

Direct socket-pair tests use an independent byte peer for fragmented frames,
malformed/oversized/truncated input, oversized output before header publication,
quiet-reader stop, live unread-peer backpressure, shared alias invalidation,
deadlines, trailing data, retained peer aliases and named-socket refusal.
A separate composition test runs the actual controller and dispatcher over this
channel with a fresh regular-file lease: write/readback/release, independent file
prefix and gap verification, and upload cancellation preserving every byte.
Its miniature source is a private test composition fixture; production RG DS+
validation and native device admission are unchanged. These tests do not prove
XPC descriptor transfer, native rights, actual card access or hardware behavior.

## Staged installed Mac source-validation proof

The owned-helper workflow now stages the actual compiled Rust helper with a
GUI-free test controller in a matched, protected bundle. It executes this stage
only after that runner passes the anonymous-byte authorization lifecycle tests.
The tests send a wrong digest, an invalid XZ stream with its correct digest, and a
partial upload followed by cancellation. The only target intent is a fixed
nonexistent BSD name and registry identity. Both raw and buffered names must be
absent before a right is requested. No board image or confirmation is supplied.

The test controller uses the real bounded protocol with separate sequence counters
for each direction. It requires the expected terminal receipt, known cleanup,
no incomplete card, an acknowledgement, full endpoint close and the same owned
helper's completion. An independent pipe protocol retains and then explicitly
releases the test issuer's original authorization reference. Staging entries and
the owned protected namespace must be cleaned up. The shared issuer utility accepts
only pipes, never form paths or caller commands; it remains outside shipped code.

This bounded stage passed on Intel and Apple Silicon in
[run 52691295452](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52691295452)
at `7810101`, including native strict lint and exact architecture checks.
Its authorizations are root-created fixture inputs, not ordinary-user consent. It does not qualify native card
admission, writing, readback, removal, eject, backup or the production GUI. The
packaged Mac plist at that candidate used the read-only bootstrap. Current bundle
assembly selects the operation service; desktop card actions stay disabled.
These tests neither open host block devices nor expand the separately
authorized 64 MiB virtual-media scope.

## Staged retained-capability eject

The native sector adapter has a consuming eject operation. It checks the live
adapter and native insertion binding before issuing `DKIOCEJECT` on macOS or
`IOCTL_STORAGE_EJECT_MEDIA` on Windows, using the same retained descriptor. It
does not reopen a disk name, remove a parent USB device, retry, or substitute a
different eject mechanism. An unsupported reader returns an error. The descriptor
closes on both success and failure; no subsequent I/O is possible through it.
The Darwin request number is checked against the runner's SDK header.

This is an internal primitive, not an enabled desktop feature. Its caller must
independently admit the target, hold the appropriate native claim and volume
locks, unmount without force, and complete any outstanding synchronization.
Windows closes data and explicitly releases volume locks after the terminal
operation, including driver refusal. Mac eject requires the private proof made
only by the successful `O_EXLOCK` data constructor. It first joins arbitration
teardown while keeping that same exclusive handle open, then issues the terminal
control through it. This prevents intentional removal from being misreported as
a lost arbitration claim. A genuinely failed claim still rejects before eject;
ordinary write/backup claim monitoring is unchanged. Supplied descriptors cannot
assert this exclusive-data proof. No lock is relaxed or error silently ignored.
Both primary and cleanup errors are retained. A shared transaction checks the
live lease and lets cancellation win before its commit boundary. After commit,
the terminal driver result wins over late cancellation. On any native eject
error, cleanup remains conservatively unconfirmed; the GUI cannot treat that
result as permission to remove the card.

A distinct `eject` opening now routes through the authenticated operation
dispatcher to a fresh read-only admitted lease. It accepts only card identity,
the oversized-target acknowledgement and explicit non-forced unmount consent;
it accepts no source image, destination path or erase command. Existing
install/backup-only compositions explicitly reject eject without falling through
to another factory. The staged platform controllers perform frontend checks
before requesting a fresh native owner; the GUI remains unprivileged.

The controller requires a consistent terminal receipt, sends its acknowledgement,
closes every transport alias and finishes the same owned helper. The server
requires that acknowledgement followed by EOF without trailing control bytes;
its 15-second receipt grace begins after the terminal operation. Cancellation
is cooperative during admission and cannot interrupt an active kernel control.
There is no forced process termination, broader eject fallback or automatic retry.
The native GUI capability gate stays disabled until installed and media
qualification passes. The development Mac plist now selects the operation service,
without activating or qualifying managed registration.
Unit tests cover single attempt and descriptor disposal, driver refusal, changed
geometry and previously invalidated adapters. These tests use in-memory devices;
they do not establish reader support or physical removal safety. Transaction
tests additionally cover cancellation before/during validation, failed release,
changed identity, late cancellation and terminal driver failure without retry.
Controller/dispatcher compositions cover success, cancellation, busy admission,
driver refusal and owner-finish failure with in-memory leases. Real anonymous
socket tests additionally exercise receipt acknowledgement, full closure,
missing acknowledgement and trailing bytes. These are software protocol proofs;
they do not establish actual driver ejection, consent dialogs or physical removal.

## Owned-media eject fixture (component evidence)

The separately approved virtual-media workflow adds another new 64 MiB image
for eject testing. Its CI-only worker consumes the inherited preparation capability
and waits on a distinct pipe until the parent closes its copy. Mac then uses the
actual prepared-data constructor to open the same registry-bound target exclusively
under its retained claim; no arbitrary pathname is accepted. The terminal data
handle is never reopened or substituted. Windows uses its inherited data handle.
The Windows test tool adds only
the SDK console API feature needed to own inherited standard input; the shipped
helper dependency graph is unchanged. Local tests cover transfer cleanup and
reject incomplete or contradictory fixture results.

Mac controls reject unproven exclusivity and verify that arbitration handoff
still rejects raw/block competing opens through the retained kernel exclusion.
The fixture then requires busy rejection with a deliberate competing open.
It then closes that contender and starts a separate fresh operation, requiring
actual owned-image detachment and an unchanged backing-file hash. Cleanup
refreshes the exact new image-to-device mapping rather than trusting an old BSD
name. Windows uses another owned VHD, retains its virtual-disk owner handle, and
checks whether its driver accepts eject or explicitly refuses it as unsupported.
An unsupported-driver result proves failure propagation only. It cannot qualify
physical eject, even when the rest of that fixture passes. Virtual-container
cleanup is checked separately through its owning handle.

These component tests do not bypass production capacity policy or admit a
miniature board image. They do not qualify the installed eject transaction,
ordinary-user prompts, a physical reader, unplug behavior or handheld boot.

The first Windows result at `d80416d` accepted the eject control and confirmed
separate owned-container cleanup; the VHD container itself remained attached
after the control. This is not physical-reader qualification. Earlier Mac runs
identified `Disk Arbitration claim was lost` during post-eject teardown. After
the exclusive-handle handoff, both Mac architectures passed the independent
eject fixture at `63ef3f6`: busy rejection, refusal of unproven exclusivity,
kernel exclusion after arbitration handoff, successful image removal and an
unchanged backing-file hash. Apple Silicon passed the aggregate job. Intel's
aggregate job still failed when detaching a different read-only filesystem
fixture; its successful eject result does not erase that failure.

Nonexclusive whole-writer controls use separate new images from the positive
exclusive-open tests. Even opening and closing an ordinary whole-disk writer can
tear down and asynchronously reprobe partition services. A positive test must
not immediately reuse that contaminated state. The ordinary read-contender
controls, exclusive raw/block/child rejection, mount rejection, read-only write
refusal and sentinel verification remain required; no retry or sleep substitutes
for a successful exclusive transition.
Read-only preparation/write-refusal controls also use fresh images, separately
from writable-data teardown. A released writer's reappeared partition nodes do
not establish an idle read-only preparation boundary. Independent eject evidence
is collected on different new media after mandatory software prerequisites even
if an earlier fixture fails; that failure remains an aggregate job failure.

Filesystem fixture cleanup now explicitly requests one non-forced whole-disk
unmount, checks native mount metadata and kernel state, refreshes the exact owned
image mapping, then requests one non-forced detach and checks image absence.
Any failure still fails the fixture. Bounded opener diagnostics include only
process names and PIDs for that owned filesystem, never command arguments or file
contents. Intel passed the aggregate media suite with this cleanup protocol at
`08a7811` in [run 52720709385](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52720709385),
including every filesystem fixture and detachment check. The process responsible
for the earlier busy result has not been established; one passing rerun does not
identify it. Apple Silicon's initially cancelled job was retried separately. That
rerun passed the earlier fixtures but failed to detach the separate partitioned
nonexclusive-writer control, even after explicit unmount and verification. Scoped
filesystem opener diagnostics found no processes; that does not rule out raw-device
openers or an in-kernel transition. The aggregate remains failed and the cleanup
cause unresolved. Its earlier `63ef3f6` result remains separate evidence.

Failure diagnostics now additionally inspect raw/block openers for that exact
owned whole disk and its expected child, only after refreshing image ownership.
They also read the already-bound IOMedia registry service's busy count, with
identity/class checks and explicit reference release. A zero busy count is not
proof that no process holds the device. This count reflects asynchronous service
registration/matching/termination, as described by
[Apple's IOKit interface](https://github.com/apple-oss-distributions/IOKitUser/blob/main/IOKitLib.h).
Both Mac architectures passed the diagnostic candidate at `89a567e` in
[run 52729112078](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52729112078),
including SDK ABI checks and all six filesystem fixtures. Each recorded a zero
busy count before successful detach. The Apple Silicon retry also recorded zero
before every successful detach. These passing observations do not explain the
earlier busy-detach failures. Observation itself can change timing; the diagnostic
addition is not presented as a demonstrated root-cause repair.
The diagnostic changes introduce no probe request,
state-changing control, wait, retry or forced detach. Missing diagnostics cannot
turn a cleanup failure into success.

## Current official image compatibility

`tools/native/current_release_probe.py --binary <built-app>` exercises the real
application's `--inspect` entry point against both images in the latest published
upstream release. It checks exact official asset URLs, bounded download sizes and
unambiguous SHA256SUMS entries before invoking the app. An independent Python XZ
reader and SHA-256 implementation compare every expanded byte count and digest
with the app's result. A deliberately wrong checksum must then fail at the checksum
boundary. The report records the exact release and hashes; it is never a card
installation or hardware qualification.

The fixture owns temporary compressed regular files and removes them on exit.
No expanded image, virtual disk, physical device, helper, mount or authorization
request is created. `--scratch-parent <directory>` can place its temporary files
on a disk-backed filesystem when the host's temporary directory uses RAM. The
native/Linux check jobs include this compatibility step after building the app.
Network/API or release-asset collection failures are fixture failures, not proof
of a product defect; an actual CLI rejection or independent-byte mismatch needs
investigation against the recorded image identity. The checks use the current
release at execution time, so their reports, rather than a moving tag alone,
define the source that was tested.

A local run against the previously exported Flatpak application whose staged
sources matched `4af5435` accepted both official beta 5 images. Independent Python
XZ expansion matched both 7,265,583,104-byte streams and their raw SHA-256 digests;
wrong checksum controls were rejected. The command ran through `flatpak build`
with the application read-only, network/devices/buses removed, and only the owned
input directory exposed read-only. This is application CLI/image compatibility,
not installed Flatpak portal/helper, a newer UI build, card writing or boot proof.
The built Windows, Mac Intel, Mac ARM and Linux application entry points also
passed both beta 5 image checks at `976b4a1` in
[run 52745351666](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52745351666).
The packaged AppImage passed the same image and checksum controls in
[run 52745351555](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52745351555).
These results establish CLI/image compatibility for those exact candidates;
they do not exercise native target admission, writing, provisioning or boot.

The explicit Mac GUI helper setup controls and shared frontend passed the full
software gate at `1987b8e` on Linux, Windows, Mac Intel and Mac ARM in
[run 52740764026](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52740764026).
The view tests use inert setup callbacks; native status/preflight checks do not
request registration. These results do not qualify a real Service Management
approval dialog or enable the Mac/Windows card-operation gates.
