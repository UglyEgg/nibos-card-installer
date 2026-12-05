# Writer operation lifecycle

The desktop remains unprivileged. A write owns one helper and one cancellation flag until
the helper exits and is reaped. The UI stays busy during authorization, writing, readback,
provisioning and stopping; it clears the erase confirmation before starting.

## Control and result

The internal helper input starts with one compact JSON request and a newline, at most
64 KiB including that newline. The desktop keeps stdin open. Any subsequent input, or EOF,
requests cancellation. The helper watches that control pipe while checking the image and
performing the operation. Legacy EOF-terminated one-shot requests remain accepted for
compatibility; they do not provide the cooperative control channel.

Cancellation is checked before opening the card and between write/readback phases and
chunks. An interrupted physical writer attempts a final device sync before returning. It
does not undo bytes already written. Provisioning completes its current file operation
before cancellation is observed; the writer checks again before acknowledging completion.

The helper emits newline-delimited JSON progress, bounded to 4 KiB per event. The desktop
requires a complete event with equal positive done/total counts, no later events, and exit 0.
EOF or exit 0 alone cannot establish verified completion. Malformed/truncated/oversized
events request cancellation and produce a failure. The helper treats a broken progress pipe
as cancellation rather than panicking while writing a progress message.

Diagnostics are drained concurrently, retaining at most the last 8 KiB, so a full stderr pipe
cannot deadlock an otherwise progressing helper. The backup helper uses the same bounded
diagnostics reader. A failed backup consumer closes its stream and waits for the producer's
exit instead of trying to signal a root-owned process.

## User behavior and limits

**Cancel write** requests a stop; closing during a write requests the same stop and keeps the
window open. Close again after the result. Downloads, image verification and backups expose **Cancel operation**. Closing during
these operations requests cancellation and keeps the window open until cleanup finishes.
Release-list lookup, native dialogs and ejection remain separate busy operations.

If polkit authorization is still open, cancel that dialog too. The controller cannot kill a
root-owned helper. A blocked kernel read/write/sync can delay cancellation, so no fixed stop
deadline is promised. Keep the card connected while stopping. Completion that wins a race
with cancellation can still report success if the acknowledgement and successful exit arrive.
Otherwise a write failure warns that the card may be incomplete and requires a fresh review
and confirmation for another attempt.

## Automated evidence

- Disposable regular files: cancellation at preparing, writing, flushing, readback,
  provisioning and provisioning verification cannot emit completion. Pre-write cancellation
  preserves the destination witness.
- Real test subprocesses: cancellation waits for a cleanup witness and reaps the exact child;
  missing completion, nonzero exit, signal death, invalid counts and malformed/oversized
  progress are failures. Multi-megabyte stderr works without unbounded retained diagnostics.
- Actual installer executable: oversized requests are rejected without echoing their contents;
  v1 preservation rejection remains intact.

These automated tests use no polkit authorization or physical card. The owner separately
confirmed a cancelled card write reached the failure/retry screen and cancelled
download/verification kept card selection blocked; see [manual observations](hardware-evidence.md).
The wider native GUI/polkit matrix, authorization timing, controller termination and
blocked/unplugged-device behavior remain separate
[release gates](release-readiness.md).

## Download, verification and backup lifecycle

These jobs share a cancellation token with three states: running, stop requested and
publishing. Stop and publication compete atomically; after publication starts, Cancel is
disabled and completion may still win a late cancellation request. The UI must not report
“cancelled” before the worker and any owned helper have returned.

Image inspection checks cancellation between compressed and expanded reads and before
layout validation. Transfers poll their owned stdout pipe so a silent stream can be stopped,
then kill/reap their unprivileged curl child. Checksums share this path and have a 4 MiB body
limit. Previous completed cache entries are retained when cancellation is accepted before
publication. Release-list metadata lookup retains its existing 30-second deadline.

The GUI uses the framed `--backup-helper-stdin` entry point and an EOF/control watcher.
The root helper checks cancellation before opening the card and between reads. The desktop
compresses to staging, hashes and verifies that archive, drains bounded diagnostics, and
waits for helper exit 0 before publication. Cancellation or a failed consumer closes the
data pipe and signals the control pipe; no signal to a root-owned process is needed.
Authorization dialogs and blocked kernel I/O can delay helper exit. No hard stop deadline
is promised. The legacy one-shot read-only backup entry remains available.

The progress view reports bytes and phase-average throughput, plus a live elapsed clock.
Backup phases have separate totals; expanded image verification has an unknown total.
No ETA or whole-operation percentage is inferred from these phase counters.

Regressions cover cancellation in each image/backup phase, quiet checksum/image pipes,
cache retention, staging cleanup, publication races, helper failures, bounded diagnostic
draining, cleanup witnesses and exact-child reaping. The CLI also successfully inspected
the cached official DSlot beta 3 image (7,265,583,104 expanded bytes) after this refactor.
These file/process checks do not qualify real polkit cancellation or physical-card removal.

A later [manual backup/polkit check](hardware-evidence.md#read-only-backup-through-polkit)
covered authorization refusal, cancellation during authorized streaming, and completion
on one real card. Filesystem/process checks confirmed cancellation cleanup; an independent
archive pass matched compressed/raw hashes and all 63,864,569,856 expanded bytes. This
evidence does not qualify physical restore, blocked kernel I/O or the wider package matrix.

## Image input and preflight boundaries

Local `SHA256SUMS` is opened nonblocking, checked as a regular file on its opened
handle, bounded to 4 MiB during reading, and checked for cancellation between chunks.
Image inspection and writing use a 256 MiB XZ decoder-workspace limit; this is separate
from the 32 GiB expanded-image limit. All GPT slots after the five supported system
partitions must be unused.

The helper reports `checking compressed image`, `checking expanded image`, and
`checking image layout` before target revalidation. These stages use the controller's
live cancellation state. `staging image` makes an anonymous private compressed copy and
verifies its reviewed digest before the target is opened. It needs temporary space for
one compressed image and keeps cancellation active between reads. Source path replacement
or in-place changes cannot alter the private byte source used for the write. A copy,
space, source-open or checksum failure leaves the target unopened.

A local verification completion reconciles the canonical image path with the displayed
selection before enabling review. Same-name directory aliases are accepted; a filename
alias declaring a different release identity is rejected. A genuine selection edit still
invalidates verification. Permanent nonregular cache-path conflicts fail before transfer;
read/I/O failures retain the cache error instead of triggering an ineffective redownload.
Cancellation/write errors retain an additional failed cleanup-sync error when present;
the card remains explicitly incomplete.

The new regressions use disposable regular files, controlled subprocesses and the real
local-image/helper entry points. They do not establish native polkit, physical-card
removal, filesystem power-loss durability or AppImage/Flatpak qualification.

## Native package helper

Standard native builds now select an administrator-owned standalone helper at a fixed path,
using the same stdin/control/progress contracts. Only explicit development builds with
`dev-self-helper` select the GUI executable for elevation. GUI startup refuses root. See
[the package workbench](linux-packaging.md) for setup and current qualification limits.
Flatpak builds use the unprivileged named host broker and four one-way channels. The broker
requests native helper authorization; the sandbox does not execute host commands. Installed-host
qualification is pending. Helper/proxy child launches isolate all non-stdio descriptors on exec
(Linux 5.11+); an explicit inherited-FD control covers that boundary.
Native helper output uses nonblocking, cancellation-aware writes so a stalled progress or
backup-stream consumer cannot hide cancellation behind a full pipe. The regression fills a
socket, cancels without draining it, and checks both completion and restored descriptor flags.
This does not impose a deadline on blocked storage/kernel I/O or authorization dialogs.
