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
window open. Close again after the result. Other busy operations currently keep the window
open until they return; download/backup cancellation is future work.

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

These tests use no polkit authorization or physical card. Real GUI interaction, authorization
timing, controller termination and blocked/unplugged-device behavior remain separate
[release gates](release-readiness.md).
