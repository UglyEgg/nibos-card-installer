# Mac exclusive data transition

`ClaimedIo::open_prepared` opens the canonical raw whole-disk node once, after
non-forced unmount and before review/confirmation. It consumes the retained claim,
checks its capacity and registry identity, requests `O_EXLOCK | O_NONBLOCK`, and
independently binds the resulting descriptor to that same selected IOMedia and
capacity. Failed identity checks close the descriptor. There is no nonexclusive
fallback, retry, or reopen after confirmation or data failure. Backup callers can
request a read-only descriptor; this does not grant write permission.

Only this successful constructor creates the private exclusive-data proof used
by terminal eject. Constructors from supplied descriptors do not infer that
proof. Eject transfers ownership from arbitration to the retained exclusive data
handle: revalidate, join arbitration teardown while the handle remains open,
then perform the consuming eject control. A new ignored control requires raw
and block contenders to remain rejected after arbitration has ended. Ordinary
read/write/backup cleanup still closes data before releasing arbitration.
This handoff avoids interpreting intentional removal as unexpected claim loss;
the claim monitor is not weakened or muted for other operations. Native results
for the new terminal handoff remain pending.

All preparation descriptors must be closed before this transition. Darwin may
revoke preparation descriptors during an actual filesystem unmount; their lifetime
must not be confused with that of the future data descriptor. A plain supplied
descriptor passed to an older component constructor does not gain exclusivity.

Apple's [IOMedia BSD open implementation](https://github.com/apple-oss-distributions/IOStorageFamily/blob/main/IOMediaBSDClient.cpp)
maps `O_EXLOCK` to exclusive IOStorage access and aggregates block and raw opens.
That source contract motivates the implementation; runtime negative controls must
still establish its behavior on each supported system.

The hosted mounted-media regression uses only a newly created 64 MiB FAT image.
It requires successful preparation and exclusive data open, rejects independent
read/write opens of both raw and block nodes, and requires a bounded filesystem
mount attempt to fail while ownership is held. The outer fixture verifies actual
unmounted state, successful remount after release, and the unchanged sentinel.
The control performs no raw data writes. Candidate results remain pending until
the native jobs complete. A known-bad control deliberately opens without
exclusivity while retaining the claim, and must allow the competing opens that
the exclusive transition rejects. A second variant uses an MBR image with exactly
one `s1` FAT child, requires the same whole-disk ownership, and adds read/write
contenders and a remount attempt for that child. Attachment correlation and
child-to-parent metadata must agree; any unexpected entity rejects the fixture.
This variant is prepared; native results remain pending.
The first Intel attempt at `7808507` stopped at attachment/image ownership
correlation before the child control ran (run `52643423218`, job `162910596755`).
The two projections are now compared by exact entity set and count rather than
order, with bounded mismatch diagnostics. Unexpected or mounted entities still
reject. The `9448292` run passed correlation and then stopped at the child
metadata guard. Diagnostic candidate `4b35cfe` established that the MBR child
omits `VirtualOrPhysical`, while child identity, parent and bounded size agree.
The guard now requires independent positive whole-image virtual/identity/capacity
metadata and exact child parentage. It allows that observed child-field omission;
explicit physical, unknown or contradictory values still reject. Complete child
controls remain pending on the corrected candidate.

The phase diagnostic at `ee92fdf` identified the next child-control failure:
an ordinary whole writer had already removed the child node. Apple's
[IOMedia implementation](https://github.com/apple-oss-distributions/IOStorageFamily/blob/main/IOMedia.cpp)
can terminate partition drivers for a whole writer without a shared lock and
schedule their reprobe when it closes. The regression therefore observes child
readers before opening any whole writer. Its known-bad ordinary descriptor must
still admit independent whole writers and child readers.

During the exclusive writer, both whole-node aliases must reject with `EBUSY`.
Child opens must either reject with `EBUSY`, or both raw/block child nodes must
be absent with an independently observed absence of their BSD registry service.
The retained whole capability must still pass its claim, registry, node and
geometry checks before and after those observations. Missing whole media or an
arbitrary child-open error never passes. After release, the test waits within a
fixed deadline for the exact child service and both nodes to return; the outer
fixture then remounts it and checks the sentinel. These assertions concern the
owned fixture only; no production admission predicate or data opener is relaxed.
The revised child control passed on Intel and Apple Silicon at `da5001c` in
[run 52653373273](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52653373273)
(jobs 162943802497 and 162943802438). Both jobs also passed the whole-filesystem,
busy-volume, read-only rejection, remount/sentinel and raw-I/O/readback controls.
Windows passed its separate owned VHD checks in the same run. These are bounded
64 MiB virtual-media component results, not positive production-card admission,
installed full-image transactions, GUI consent, a removable reader or boot.

The test-only service observer distinguishes a failed query from successful
absence. Apple's [IOKitLib header](https://github.com/apple-oss-distributions/IOKitUser/blob/main/IOKitLib.h)
allows a successful matching query to return a null iterator when nothing matches;
that is accepted only as no matching child service. Nonzero status, ambiguous
matches or invalidated iterators remain errors.

The mounted tests transfer their preparation descriptor to a dedicated child
process. A pipe acknowledges that the parent closed its alias; the child then
closes its inherited stdin after claim preparation and before data open. This
does not rely on unmount revoking aliases. Local regular-file tests cover the
handoff, spawn failure and timeout cleanup. Physical readers and supported OS
coverage remain additional gates.

This primitive does not establish target eligibility, running-system protection,
cross-disk volume ownership or authenticated operation dispatch. Native GUI
installation remains disabled until those gates and full transaction tests pass.

An additional read-only control prepares a separate claim after the first data
operation has released. It reads the first sector through a read-only exclusive
descriptor, requires a write attempt to fail even as the hosted privileged user,
and checks that failure retains exclusivity until explicit cleanup. A separately
bound observer compares the first sector after release. The outer filesystem
fixture also checks its sentinel after remount. This qualifies the access mode
only; complete backup archive publication remains a separate integration gate.

At `eedd1d1`, the exclusive transition and its rejection/release controls passed
on Intel Mac in [run 52641563491](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52641563491),
job 162904401479. That candidate predates the explicit nonexclusive control.
Apple Silicon was still queued when this result was recorded. This is hosted
whole-filesystem evidence, not partitioned media, a physical reader or complete
installation qualification.
