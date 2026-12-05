# Historical physical-card evidence

On Fedora 45, the headless helper used by the GUI selected only a 59.5 GiB removable card in
an MXT USB reader; a separate 6 TB USB disk was excluded. The official RG DS+ DSlot beta 2
image passed compressed and expanded image checks. The existing nibOS card passed the strict
preservation probe. A disposable file was written to `NIBOS-DATA`, and the helper replaced
the system image, flushed it, and read back all 7,265,583,104 written bytes successfully.
Its preservation checks passed. The owner then booted the card in TF1 and confirmed DSlot
started. After first boot, the card returned to the reader with partition 6 recreated as
exFAT `nibos-data`; the file's SHA-256 still matched. No whole-card backup was made because
this was a clean test install whose contents the owner was willing to lose. The card was
safely ejected after each reader session. This tested the headless preservation path and
device boot, not the full graphical workflow or any other card and reader combination.

A second run used the same preservation path with a dedicated SSH public key. Full image
readback, `provision.toml` readback, and the data-preservation checks passed. The file on the
boot partition contained only the intended key. On the handheld, `nibos-provision` reported
that it applied the file, `sshd.socket` was active, and SSH login with the dedicated key
succeeded. After a manual mount of p6, the sentinel still matched on the device. The old
Wi-Fi configuration was gone because p5 was replaced, so Wi-Fi was reconnected on the device.
This did **not** validate Wi-Fi provisioning through the installer. p6 was recreated and
labelled correctly but did not mount automatically at `/mnt/roms`: `nibos-mount-cards` exited
successfully while the partition's sysfs `uevent` lacked the `PARTNAME` field its detector
uses. This appears to be a separate nibOS mount issue; the manual mount is not a persistent
fix. At that prototype stage, the complete GUI write flow had not been tested on hardware.


These are historical prototype results, not qualification of the fresh-install-only v1 candidate. See [release readiness](release-readiness.md).

## Later development-preview smoke checks

In December 2026, the owner reported that a card written through the Quiet Guide GUI booted
successfully and joined Wi-Fi using credentials entered in the app. The owner subsequently
reported that native Browse and the explicit Eject button worked. These are owner-reported
manual observations; an exact binary/source identity and full test matrix were not retained
for those individual runs. They are not qualification of every edition, reader, package,
or the later cancellation changes. No Wi-Fi credentials are included in this record.

## Cancellation smoke checks

The owner also exercised two separate cancellation paths in the development preview:

- Cancelling an actual card write waited for the writer to return, displayed “Installation
  did not complete” with the incomplete-card warning, and offered renewed card selection
  and review. This was a write cancellation, not an image-verification gate bypass.
- Cancelling download/verification stopped the operation on the Image page. The owner
  confirmed that **Choose a card** remained grey and non-clickable afterward.

The prepared executable’s SHA-256 was
`a04717f5bee2462c2cb1f159af1cbae901ae11f4324757f6ca94777e524cb620`.
The cached image digest was checked before and after the manual run and remained unchanged;
no download staging directories remained. The controls/screens are owner observations;
there was no independent measurement of the cancelled writer’s flush or final media contents.
The interrupted card may be incomplete. Backup cancellation through real polkit, authorization
races, device removal and the installed-package matrix remain unqualified. These observations
do not imply that every cancellation phase or reader has been tested on hardware.

## Read-only backup through polkit

For product `51484174f21c09e773d3ce95c5748066bc439914` (prepared executable SHA-256
`a04717f5bee2462c2cb1f159af1cbae901ae11f4324757f6ca94777e524cb620`), the owner
exercised the native backup flow on one 59.5 GiB card through an MXT USB reader:

- Refusing/cancelling polkit authorization returned to a usable UI. Independent checks
  found no archive, manifest, staging file or matching helper/pkexec process left behind.
- Authorizing backup and cancelling after streaming began reported cleanup complete.
  Independent checks again found no archive, manifest, staging file or matching helper.
- Letting backup finish published the archive and manifest, and the UI marked it verified.
  A separate Python `lzma`/`hashlib` pass checked the compressed SHA-256, decompressed the
  entire stream, and matched its raw SHA-256 and exact **63,864,569,856-byte** length to
  the manifest. The compressed archive was **384,647,560 bytes**. This check took about
  107 seconds without extracting an image or rereading the physical card.

The owner stopped watching after roughly 45 minutes. Filesystem timestamps suggest about
2,969 seconds for capture/compression and 71 seconds afterward through publication, or
about 50 minutes 40 seconds total. These are approximate boundaries rather than an
instrumented profile; they do not isolate reader throughput from compression cost.
The established whole-card `.img.xz` and JSON manifest format remains unchanged.

This qualifies these bounded observations for one development build/card/reader. The
backup has not been physically restored or boot-tested, and power loss, unplugging,
authorization races and packaged builds remain outside this result. The 6 TB data disk
was not used. A wording issue remains: authorization refusal is followed by a misleading
“card ended” stream-EOF clause, which should not imply a damaged or short card.
