# Quiet Guide screenshot tour

[Back to the README](../../README.md) · [User flow](../ux-flow.md) · [Release gates](../release-readiness.md)

These are **software-rendered captures of the actual compiled Slint UI**, using inert example
services and synthetic data. They are not native desktop/window-manager captures. They show
no real passwords, SSH keys, host paths or disk serials. Release versions and sizes are
illustrative snapshots, not a live release catalog. **Write, cancellation and result states
are simulated. No card was discovered, written, mounted, unmounted or read by this capture.**
Native authorization dialogs, taskbar behavior and physical-card results are not represented.

The larger backup/setup and large-drive views use a taller window to show the full form.
Normal/minimum-window rendering and navigation are checked separately by the UI test.

## Contents

- [Experience: recommended DSlot](#01-experience)
- [Experience: plain nibOS](#02-plain-nibos)
- [Loading official releases](#03-release-lookup)
- [Current official image](#04-official-image)
- [Choose another published image](#05-other-release)
- [Use a local image](#06-local-image)
- [Download progress](#07-download)
- [Compressed-file checksum](#08-compressed-checksum)
- [Expanded-image verification](#09-expanded-check)
- [Partition-layout validation](#10-layout-check)
- [Download failure and retry](#11-download-error)
- [Explicit card selection](#12-card-selection)
- [Unavailable external storage](#13-unavailable-device)
- [Optional backup, Wi-Fi and SSH](#14-backup-and-setup)
- [Destructive-action review](#15-review)
- [Additional approval above 64 GiB](#16-large-drive-warning)
- [Write progress — simulated](#17-writing)
- [Stopping the writer — simulated](#18-cancelling)
- [Verified result — simulated](#19-success)
- [Failed result — simulated](#20-failure)
- [Ejecting — simulated](#21-ejecting)
- [Eject failure and retry — simulated](#22-eject-failure)
- [Card ejected — simulated](#23-ejected)
- [Stopping a download — simulated](#24-cancel-download)
- [Backup progress — simulated](#25-backup-progress)
- [Stopping a backup — simulated](#26-cancel-backup)

<a id="01-experience"></a>

## Experience: recommended DSlot

The default recommendation supports gaming and contributing. Expand “What’s included?”
for context or “Explore the other edition” to reveal the advanced choice.

![Experience: recommended DSlot](01-experience.png)

<a id="02-plain-nibos"></a>

## Experience: plain nibOS

The advanced shell/frontend choice is available without describing it as a special developer image.

![Experience: plain nibOS](02-plain-nibos.png)

<a id="03-release-lookup"></a>

## Loading official releases

Release lookup has its own visible activity state.

![Loading official releases](03-release-lookup.png)

<a id="04-official-image"></a>

## Current official image

Current official release is checked by default; filename, version and compressed download size are visible.

![Current official image](04-official-image.png)

<a id="05-other-release"></a>

## Choose another published image

Opt out of the current-release default to select another published release of the edition
chosen on Experience. The example shows an older release, not a recommendation.
Return to Experience to change editions.

![Choose another published image](05-other-release.png)

<a id="06-local-image"></a>

## Use a local image

Local image and checksum paths appear only after an explicit choice.

Use **Browse…** to open a native file chooser for either path, or enter the path directly.
The native chooser itself is not represented in these software-rendered captures.

![Use a local image](06-local-image.png)

<a id="07-download"></a>

## Download progress

Transfer progress shows received bytes and percentage.

![Download progress](07-download.png)

<a id="08-compressed-checksum"></a>

## Compressed-file checksum

The checksum pass reports checked bytes against the compressed file size.

![Compressed-file checksum](08-compressed-checksum.png)

<a id="09-expanded-check"></a>

## Expanded-image verification

Decompression and hashing report expanded bytes checked without guessing a completion percentage.

![Expanded-image verification](09-expanded-check.png)

<a id="10-layout-check"></a>

## Partition-layout validation

Layout checking remains separate from checksum and decompression.

![Partition-layout validation](10-layout-check.png)

<a id="11-download-error"></a>

## Download failure and retry

Failure leaves Continue blocked; the selected image must be verified before advancing.

![Download failure and retry](11-download-error.png)

<a id="12-card-selection"></a>

## Explicit card selection

No card is preselected in normal discovery. This fixture illustrates a user-selected example card, with backup and setup options collapsed.

![Explicit card selection](12-card-selection.png)

<a id="13-unavailable-device"></a>

## Unavailable external storage

Mounted or unidentified external disks remain visible with reasons. They cannot be used for writing.

![Unavailable external storage](13-unavailable-device.png)

<a id="14-backup-and-setup"></a>

## Optional backup, Wi-Fi and SSH

Expanded options use dummy paths and example Wi-Fi details. There are no real credentials or device identities in these captures.

![Optional backup, Wi-Fi and SSH](14-backup-and-setup.png)

<a id="15-review"></a>

## Destructive-action review

Image, exact destination, data-loss acknowledgement and typed ERASE precede authorization.

![Destructive-action review](15-review.png)

<a id="16-large-drive-warning"></a>

## Additional approval above 64 GiB

A separate large-drive acknowledgement is required. It does not override eligibility checks.

![Additional approval above 64 GiB](16-large-drive-warning.png)

<a id="17-writing"></a>

## Write progress — simulated

Illustrates the write progress and cooperative cancellation controls; no write was performed.

![Write progress — simulated](17-writing.png)

<a id="18-cancelling"></a>

## Stopping the writer — simulated

Cancellation waits for cleanup and warns that an interrupted card may be incomplete.

![Stopping the writer — simulated](18-cancelling.png)

<a id="19-success"></a>

## Verified result — simulated

Illustrates the result shown after readback/setup verification, with an explicit eject action, desktop fallback, TF1 and first-boot guidance. It is not a hardware-success claim.

![Verified result — simulated](19-success.png)

<a id="20-failure"></a>

## Failed result — simulated

A failed or cancelled write requires renewed device selection and review before retry.

![Failed result — simulated](20-failure.png)

<a id="21-ejecting"></a>

## Ejecting — simulated

The written card remains verified while the eject action is pending. Repeated activation is blocked.

![Ejecting — simulated](21-ejecting.png)

<a id="22-eject-failure"></a>

## Eject failure and retry — simulated

Eject errors are separate from write errors. Retry or use the desktop file manager; do not remove the card without confirmation.

![Eject failure and retry — simulated](22-eject-failure.png)

<a id="23-ejected"></a>

## Card ejected — simulated

A successful UDisks operation enables safe-removal guidance. This is an example result, not a physical ejection test.

![Card ejected — simulated](23-ejected.png)

<a id="24-cancel-download"></a>

## Stopping a download — simulated

Cancel requests cleanup and keeps the application busy until the worker returns.

![Stopping a download — simulated](24-cancel-download.png)

<a id="25-backup-progress"></a>

## Backup progress — simulated

Backup phases show their own byte counts, throughput and elapsed time. Reading the whole card is followed by archive hashing and verification.

![Backup progress — simulated](25-backup-progress.png)

<a id="26-cancel-backup"></a>

## Stopping a backup — simulated

The app waits for helper cleanup before enabling controls; no completed backup is published for an accepted cancellation.

![Stopping a backup — simulated](26-cancel-backup.png)

## Regenerate

Use the project's documented Rust/build dependencies and Python 3. No image conversion
package or desktop automation is needed:

```sh
python3 tools/capture_screenshots.py
```

The command runs the compiled UI test with inert services, writes intermediate PPM captures
under ignored `out/documentation-renders`, and exports lossless PNGs here. `manifest.json`
records dimensions, PNG hashes and the hashes of UI/fixture/lock/icon inputs. This gallery
contains product documentation, not private test campaigns or a release qualification report.

An already compiled UI test executable can also be used with
`python3 tools/capture_screenshots.py --test-binary /path/to/matched-test-binary`.
It must be built from the same source and assets as the current checkout; the tool still runs
the actual software-rendered UI test and records the source hashes.
