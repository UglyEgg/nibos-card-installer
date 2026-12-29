# nibOS Card Installer

A **community-maintained** Rust/Slint application for creating an Anbernic RG DS+ TF1 firmware
card. This is an independent project, not an official nibOS or DSlot installer.

**Development preview — no v1 binary release yet. Linux first. Fresh installs only.**
A fresh install replaces the selected card's system, games, saves and settings.
**Back up anything you need before writing.** This is not a secure wipe.
Data-preserving reinstalls are deferred; historical experimental code is not an available
installation mode in this version. macOS and Windows follow Linux; game transfer comes after
both platforms are supported.

The active [three-platform completion plan](docs/platform-release-plan.md) tracks
Linux, Windows and macOS through full installation, native integration and release
qualification. Windows and macOS card operations remain disabled in this preview.

## Preview

[Explore the complete screenshot tour](docs/screenshots/README.md) · [Current user flow](docs/ux-flow.md)

[![Experience selection in the Linux preview](docs/screenshots/01-experience.png)](docs/screenshots/README.md)

The **Quiet Guide** interface keeps one decision in focus, with expandable details and
status/navigation always visible. These captures render the compiled Slint UI with illustrative
data. Write, cancellation and result screens are simulated; the screenshots do not represent
new physical-card tests.

Linux releases will be distributed as **AppImage and Flatpak only**. No binary release is
available yet. See the [distribution decision](docs/decisions/0002-linux-distribution.md).

## Choose an image

- **nibOS + DSlot** is recommended for playing games and contributing. It includes nibOS and
  the game frontend. You do not need a special developer image to contribute.
- **Plain nibOS** is for users who want a shell and their own frontend.

[Upstream GitHub Releases](https://github.com/abradburne/nibos/releases) are the authoritative
image source. The app downloads the selected edition and its release `SHA256SUMS`, checks the
compressed image, expanded image and RG DS+ layout, then writes and reads back the image on an
explicitly selected removable card. The current release is the default image choice;
no destination device is selected automatically.

Checksums establish agreement with the fetched release metadata; **card-image signatures are
not verified**. A signed image digest index is separate upstream work. The app does not bundle
firmware, images, signing keys or games.

## Run the Linux development preview

The approved download-badge icon is embedded in the window and header. To add a development
launcher with the same desktop/taskbar identity, see [Linux desktop registration](docs/linux-desktop.md).

Requires Rust 1.96 or newer, a C/C++ build toolchain, pkg-config, liblzma development headers,
and Slint's Linux desktop libraries (Fontconfig, X11/Wayland, OpenGL). Runtime tools are `curl`,
`lsblk` (util-linux), `pkexec`, and `busctl` (systemd) with UDisks2 and a desktop polkit
authentication agent. Native file dialogs use the desktop’s XDG portal backend, with Zenity
as the Linux fallback; direct path entry also remains available. Run as your normal user; only the narrow card helper requests administrator authorization.

```sh
cargo run --locked --features dev-self-helper
```

1. Choose your experience (DSlot is recommended). On Image, **Use current official release**
   is checked by default. Review its filename/size, then download with progress and verification.
   Uncheck it to choose an older release of that edition or enable local `.img.xz` / `SHA256SUMS` inputs.
   Each local path has a **Browse…** button; Cancel keeps the current path and verification state.
2. Verify the image. Refresh cards and explicitly select the intended whole card by its
   identity and capacity. External USB/MMC devices remain visible with reasons when they
   cannot be used. Writing refuses mounted, busy, internal or ambiguous targets. If needed,
   unmount the card's partitions through your desktop file manager and refresh.
3. Back up games, saves and settings you need. The optional whole-card backup needs a new
   `.img.xz` destination on another disk with at least the card capacity plus 1 GiB free.
   Use **Browse…** to choose a new backup filename. This only selects a destination; it does
   not create a backup. Existing backups are refused even if the host Save dialog offers replacement.
   A backup archive and JSON manifest are published only after verification succeeds.
4. Optionally enable first-boot setup and enter Wi-Fi details and one SSH **public** key.
   Leave fields blank for image defaults. Never paste a private key.
   Provisioning stores Wi-Fi credentials in plaintext on
   the boot partition until nibOS applies and removes the file at first boot; an invalid file
   can remain there. Do not share that file. A passwordless console login remains the image
   default; SSH is enabled only when a public key is provisioned.
5. Review the image and card, acknowledge the backup/data-loss reminder and type `ERASE`,
   then authorize the write in the polkit dialog. Targets larger than 64 GiB require a
   separate acknowledgement; this never overrides device safety checks.
6. Wait for write, flush, full image readback and any requested provisioning verification.
   Progress shows the phase, bytes processed, phase-average throughput and elapsed time.
   A failure after writing starts can leave the card unbootable: fix the cause and start again.
7. After verification, choose **Eject card** and wait for confirmation before removing the
   reader. Insert the card in **TF1** and let first boot finish. If the reader cannot be
   ejected here, use your desktop file manager instead.
   Verified card bytes do not guarantee a successful boot; follow the
   [upstream installation guide](https://github.com/abradburne/nibos/blob/main/docs/install.md).

The provisioning password is masked, cleared from the form at submission, and passed to the
helper through stdin rather than command-line arguments.

Ejection is an explicit action after a verified write, not automatic. It revalidates the
written card’s stable identity and disk sequence, refuses mounted/busy cards and shared
readers, then asks UDisks2 to power off the USB reader as the desktop user. No force-unmount
or root GUI fallback is used. Unsupported readers, missing services and authorization
failures leave desktop ejection available. Eject failures do not undo a verified write.
Removing/reinserting the card invalidates the remembered device identity; use your desktop
file manager in that case. The owner reports a successful manual eject and native Browse
check; these smoke tests do not qualify every desktop, reader, error path or future package.

**Cancel write** requests a cooperative stop and waits for the helper to finish
cleanup; an interrupted card may be incomplete. Closing the window during a write requests
the same stop and keeps the window open until the operation returns. If the authorization
dialog is still open, cancel it there too.

Downloads, local image verification and backups have **Cancel operation**. Closing during
one of these operations requests the same stop and keeps the window open until cleanup
finishes. Cancel any pending backup authorization dialog too. Cancellation discards temporary
downloads or staged backups and retains the previous cache; it cannot interrupt final
publication once that has begun. A publication that wins the race may finish successfully.
Native file dialogs, ejection and release-list lookup must finish or be dismissed separately.
A blocked kernel I/O call can delay stopping; keep the card connected while a backup or
write is stopping. Completion that wins the writer’s cancellation race can still report a
verified write.

This behavior has file/process tests; real polkit and hardware cancellation remain release
gates.

Read-only local image inspection does not open a card:

```sh
cargo run --locked -- --inspect /path/to/dslot-VERSION-rg-ds-plus.img.xz /path/to/SHA256SUMS
```

For backup recovery, verify the archive SHA-256 against its JSON manifest before using
Raspberry Pi Imager's custom-image option on the intended card. Recovery from a full-card
backup also erases its destination and is not yet hardware-qualified by this application.

## Development and release status

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
python3 -m unittest discover -s tools -p 'test_*.py'
```

Lifecycle subprocess tests also need Python 3; they never authorize access to a card.

The [macOS/Windows portability plan](docs/platform-portability.md) tracks the platform boundary
and native build gates. Physical card operations remain Linux-only; native runner jobs are
not evidence of removable-card qualification.
The [read-only native inventory diagnostic](docs/native-inventory.md) is a separate
development stage; it is separate from GUI card selection and writing.
The [topology collectors and helper ownership contract](docs/native-helper-contract.md) describes
the graph, metadata source projections, regular-file proof and remaining native safety gates.
The [local-session stage](docs/native-session.md) adds same-user IPC and connection-bound
file claims; installed-service authorization and native card writing remain unavailable.
The [native sector-I/O stage](docs/native-io.md) tests aligned native handles against
the shared byte-I/O contract before those operations can be exposed by the installer.
The [macOS helper bootstrap](docs/native-helper-bootstrap.md) and
[Windows helper trust and launcher](docs/windows-helper-trust.md) are separate,
non-writing stages. Their owned-VM lifecycle checks are separate from system
approval, standard-user elevation and physical-card qualification. Native helpers have a separate minimal build without
the UI dependencies.

The repository is public for development and review, not a claim that the first release is
finished. See the [release gates and known gaps](docs/release-readiness.md). Historical
[hardware evidence](docs/hardware-evidence.md) includes successful prototype writes and SSH
provisioning; those results do not qualify every current UI path or a distributable package.

- [Product and engineering specification](docs/spec.md)
- [Accepted scope](docs/decisions/0001-scope.md)
- [Linux distribution: AppImage and Flatpak](docs/decisions/0002-linux-distribution.md)
- [Linux desktop identity and launcher](docs/linux-desktop.md)
- [Screenshot gallery and regeneration](docs/screenshots/README.md)
- [Linux package workbench](docs/linux-packaging.md)
- [Writer lifecycle and cancellation](docs/operation-lifecycle.md)
- [Backup format and failure behavior](docs/backup-format.md)
- [Guided user flow](docs/ux-flow.md)
- [Raspberry Pi Imager comparison](docs/imager-comparison.md)
- [Experimental beta 3 Imager catalog](examples/imager/README.md)
- [Maintainer feedback](https://github.com/abradburne/nibos/issues/2#issuecomment-7367439493)
- [Contributing and support boundaries](CONTRIBUTING.md)

The nibOS maintainer recommends a Raspberry Pi Imager catalog as a useful first step. A
catalog can complement this app and is a separate deliverable; none is claimed published yet.
This community app remains independently maintained. Report installer defects here; report
OS or frontend defects in the appropriate upstream repository, with reproducible evidence.

This project is licensed under GPL-3.0-or-later; see [LICENSE](LICENSE).

Image preparation needs temporary free space for one compressed image. Before opening
any write target, the writer makes a private, checksum-verified snapshot so changes to
the original download or local file cannot redirect the write. No expanded temporary
image is required.

## Use of AI

I lead the engineering work on this project and make the design and release decisions. I use
AI coding assistants to help write and review code, develop tests, and draft documentation.
I decide what ships and take responsibility for each release.
