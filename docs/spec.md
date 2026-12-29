# Card installer: product and engineering specification

Status: v1 scope revised after maintainer feedback, 2026-12-03; implementation status is tracked in the
[README](../README.md). Discussion is in
[nibOS issue #2](https://github.com/abradburne/nibos/issues/2). No device validation
is implied by this document. The first release targets Linux desktops and the
Anbernic RG DS+. This is a community-maintained application, not an official nibOS release.
V1 is fresh-install-only with an explicit backup reminder. Preservation is future work.
The current preview uses the five-stage flow below; see the [screenshots](screenshots/README.md)
and [release gates](release-readiness.md) for implementation/qualification status. Linux release
artifacts are [AppImage and Flatpak only](decisions/0002-linux-distribution.md).
Upstream GitHub Releases are authoritative; a signed image digest index is tracked separately.

The active delivery objective now extends this same contract to Linux, Windows
and macOS. Linux remains the first implementation and the only enabled physical
backend. The [three-platform completion plan](platform-release-plan.md) tracks
native integration and release gates; it does not claim current platform parity.

## Decision and purpose

Build a guided Rust desktop application that helps a person choose the right downloadable
nibOS image, identify the intended microSD card, write it, verify the written bytes, and finish
first-boot setup. The default recommendation is **nibOS + DSlot** for playing games; the plain
**nibOS** image is for someone who wants a shell and to assemble their own frontend. Both are
usable for development. The stock-firmware-derived development-card process is a separate,
advanced workflow and is outside the first release.

The problem is a sequence of decisions, not the absence of a Linux image writer. Existing
writers can copy bytes. The installer will explain the editions, follow nibOS's release and
card layout rules, prevent a wrong-disk write, and give a specific success or recovery result.
It must never suggest that a card is bootable merely because the write system call returned.

## Users and jobs

| Person | Job | Expected route |
|---|---|---|
| Player | Prepare a firmware card for an RG DS+ | DSlot, fresh install, optional Wi-Fi |
| Player replacing an installation | Make a new firmware card | Back up first, then fresh install; OTA remains an upstream OS feature |
| Contributor | Play and inspect the running system | DSlot, with SSH key and optional Wi-Fi |
| System developer | Work without a game frontend | Plain nibOS, with SSH key |
| Source builder | Change bootloader, rootfs, or packages | Link to [development-card instructions](https://github.com/abradburne/nibos/blob/main/docs/install.md#a-development-card); no automated path in v1 |

Success means a person can explain which edition they installed, which physical card was
changed, what data was replaced, and whether the image write was verified. The app
should make its recommendation without hiding the other edition. Game transfer and library
management are outside this installer scope.

## First-release flow

```mermaid
flowchart TD
    A[Experience: DSlot recommended or plain nibOS] --> B[Image: current official release by default]
    B --> C[Download or explicit local image; checksum, expanded hash and layout]
    C --> D[Card and setup: external inventory, explicit eligible card]
    D --> E[Backup reminder; optional backup and Wi-Fi/SSH]
    E --> F[Review: exact image/card, loss acknowledgement and ERASE]
    F --> G{Drive above 64 GiB?}
    G -->|Yes| H[Additional large-drive acknowledgement]
    G -->|No| I[Authorize narrow helper; revalidate identity]
    H --> I
    I --> J[Write, flush, readback and requested setup verification]
    J -->|Verified| K[Finish: explicit eject, TF1 and first-boot guidance]
    J -->|Failed or cancelled| L[Finish: incomplete-card warning; select and review again]
```

### Screen contract

1. **Experience.** State RG DS+, community maintenance and fresh installs only. Recommend
   nibOS + DSlot for gaming and contributing; explain that plain nibOS boots to a shell for
   a custom frontend. Both support development. Advanced source-built development cards are
   a separate documented route, not an installation mode in this app.
2. **Image.** Use the current official release for the chosen edition by default. Load recent
   published images and show version, filename and download size before transferring. An
   explicit opt-out enables other published releases of the chosen edition or local image/checksum paths.
   Provide native Browse actions for local image and checksum files and for the new backup
   destination, while retaining direct path entry. Cancel preserves the current selection.
   Separate lookup, download bytes/percentage, compressed checksum, expanded bytes checked
   and layout validation. An unverified image cannot advance. Do not claim card-image signature
   verification. Failure leaves verification incomplete and permits an explicit retry.
3. **Card and setup.** List external USB/MMC whole devices, including unavailable devices with
   reasons; exclude internal storage. Never preselect a destination. Writing retains strict
   removable-media, stable identity, capacity, occupancy and disk-sequence requirements.
   Missing stable links must block writing, not hide the whole inventory or permit a `/dev/sdX`
   fallback. Refresh is manual; helper revalidation remains mandatory. The current policy
   accepts nominal 16 GB and larger firmware cards up to 2 TB, subject to image capacity.
   Explain that fresh install replaces card data. Offer optional verified whole-card backup
   and optional Wi-Fi/one SSH public key in collapsed sections. Hidden setup fields are not
   applied. Time zone, login password and TF1/TF2 data choice are deferred. Match the upstream
   [`provision.toml` contract](https://github.com/abradburne/nibos/blob/main/docs/design/images.md#first-boot-and-provisioning).
   Describe plaintext first-boot credentials and image defaults; never log secrets.
4. **Review.** Repeat verified image edition/version/path, selected device identity/capacity
   and exact destructive action. Require a backup/loss acknowledgement and typed `ERASE`.
   Targets over **64 GiB** additionally require a large-drive acknowledgement, enforced at
   the helper boundary too. No acknowledgement overrides eligibility. Changed selection or
   reinsertion invalidates review; a privilege prompt alone is never confirmation.
5. **Finish.** Show structured writer phases/byte progress and cooperative cancellation.
   Verified success follows complete readback and requested provisioning verification.
   Offer explicit safe eject after verified completion, with a desktop-file-manager fallback,
   powered-off TF1 insertion and first-boot instructions; do not
   imply the handheld has booted. A failed/cancelled operation warns that the card may be
   incomplete and requires renewed card selection/review. Actual native authorization,
   cancellation and hardware behavior remain qualification gates.

## Functional requirements

### Source and image

- The official source is the nibOS release for this board. Use the release's image and
  `SHA256SUMS` as produced by [release tooling](https://github.com/abradburne/nibos/blob/main/docs/releasing.md#3-signing-and-publishing),
  selecting `dslot-<version>-rg-ds-plus.img.xz` or
  `nibos-<version>-rg-ds-plus.img.xz`. Do not infer edition from a web-page label alone.
- Verify the compressed image's SHA-256 before a device is opened. HTTPS plus `SHA256SUMS`
  checks transfer integrity, but the card-image checksum is not currently bound to the signed
  update manifest; the app must not claim signature verification of the card image. A signed
  image index is a separate release-format proposal.
- Stream `.img.xz` without requiring an expanded temporary copy. Validate decompression,
  expanded length, board/layout metadata and target capacity before writing where feasible;
  if full expanded validation requires a second pass, perform it before opening the target.
  Reject truncated, oversized, wrong-board and unsupported-format input.
- Local checksum input must be a regular file, limited to 4 MiB and read cooperatively
  with cancellation. Limit XZ decoder workspace to 256 MiB separately from the 32 GiB
  expanded-image limit. Unsupported extra GPT entries must be rejected, including slots
  after the future data partition.
- Before opening a write target, create an anonymous private compressed-image snapshot
  and verify its digest against the reviewed asset. Write from that snapshot; never reopen
  the original image path after mutation starts. Temporary storage must have room for one
  compressed image (no expanded temporary image). Copy/read/space/checksum failures must
  occur before target access. Required target checks and written-image readback still apply.
- Pin the chosen release asset and hash through the operation. A changed upstream release or
  an edited local file must require a new review.

### Destination and write

- Accept only an explicitly selected whole removable disk. Resolve its stable identity
  (`/dev/disk/by-id` when available), opened device major/minor, size and partition topology.
  Reject a partition, system disk, read-only disk, active mount, swap, holder, open/in-use
  device, or device without a dependable identity. Do not choose by size alone.
- Recheck identity, capacity, mounts, holders and image hash immediately before the privileged
  operation and again after opening the device. Refuse if the target changed. A detached card
  may never redirect a write to another disk that reused its `/dev/sdX` name.
- Keep the UI unprivileged. A small privileged backend owns only the reviewed write
  transaction. It accepts an image descriptor, an already selected disk identity, an explicit
  data mode and optional validated provisioning; it must not accept arbitrary shell commands.
  Standard native builds use `pkexec` with the separately installed, root-owned GUI-free
  helper; only an explicit `dev-self-helper` build may elevate the source executable.
  Installed-helper and AppImage trust qualification remain open. The Flatpak unprivileged host broker uses named session-bus access and regular-file
  descriptors; installed authorization and sandbox transport still need qualification.
- For fresh install, explicitly remove all previously usable nibOS data on the selected card
  before writing the image, then verify first boot will create a new NIBOS-DATA. The technique
  must be proven on disposable images and spare cards; no privacy-grade wipe is promised.
- Data-preserving reinstall is outside v1. Reject preservation requests at the privileged
  executable boundary, even if an older client sends one. Retained experimental library code
  is not a supported install mode.
- Write the exact expanded image bytes, flush the device, then read back and compare the
  written image range byte for byte or with equivalent collision-resistant streaming hashes.
  Verify any written `provision.toml` by reading it back. Surface read/flush/compare failures.
  Do not claim that this proves the device will boot or that every game file is healthy.
- Cancellation before writing leaves the card unchanged. After writing begins, cancellation
  stops safely, flushes where possible, and marks the card incomplete. No automatic retry may
  silently select a device again. Safely eject only after all writes finish.

## Engineering boundaries

Use a state machine for the operation: `select → validate → review → authorize → revalidate →
write → flush → verify → provision → verify provision → complete`, followed by explicit safe eject (or desktop-file-manager fallback)
and first boot. Phases have structured progress and user-facing failures; a stable public
error-code taxonomy remains release work. The backend owns the device for
the full transaction; the UI must not infer success from a subprocess exit alone. Persist only
non-secret diagnostics: app version, release ID, target model/size, phase, byte count, error
code. Never persist a Wi-Fi password, account password, SSH private key, or full device serial
in a support bundle.

The Linux adapter uses `lsblk`, sysfs and stable by-id links. Inventory and helper
revalidation share eligibility rules; exclusive device access and identity checks remain
mandatory before mutation. Source-built stock-firmware development cards have a different
layout and are outside the downloadable-image path. The
[manual write path](https://github.com/abradburne/nibos/blob/main/docs/install.md#writing-an-image)
remains available.

No embedded firmware, release images, credentials or update signing key are bundled with the
application. Linux formats are AppImage and Flatpak only. The preview uses `pkexec`; the installed-package
trust model and Flatpak host-helper interface remain release requirements.

### Language and UI decision

**Accepted implementation:** Rust for the application and its headless
image-validation and write engine; [Slint](https://docs.slint.dev/latest/docs/slint/guide/platforms/desktop/general/)
for the guided UI. Slint supports Linux, macOS and Windows from one UI codebase. The writer
still runs across a narrow, versioned process boundary so the UI stays unprivileged and can
receive structured progress and errors. Platform adapters handle disk discovery,
authorization, exclusive access and eject separately on each OS; one Rust codebase does not
make those operating-system rules identical.

The single-language choice fits the developer's preference and keeps image validation and UI
logic in one toolchain. The Linux release must qualify Slint's form controls, accessibility,
progress/cancellation, privilege handoff and both packaging formats. Slint's
[open-source GPLv3 option](https://slint.dev/faqs) is used with this project's
GPL-3.0-or-later code; audit exact dependency licences before distributing either binary format.

### Raspberry Pi Imager as a reference

[Raspberry Pi Imager](https://github.com/raspberrypi/rpi-imager) already supports `.img.xz`,
custom image catalogs, disk writing and read-back hash verification on the three intended
desktop platforms. Its main code is [Apache-2.0 licensed](https://github.com/raspberrypi/rpi-imager/blob/main/license.txt),
which can be included in a GPLv3 work with the required notices. Its writer is C++/Qt; adopting
it wholesale would add that runtime and build system to a Rust/Slint application. Reusing a
small, separable part is possible after a file-level licence and maintenance review.

Use Imager as a **comparison implementation**, not the sole correctness oracle. A disposable
image test should write the same official nibOS image through Imager and our engine, then
independently compare the intended written range with the decompressed source and inspect
the partition layout. Test fresh install independently; generic write success does not establish safe data
preservation, which is outside v1. Also prototype a custom
Imager catalog as a low-code way to validate edition descriptions and the download path. If
that catalog and a small nibOS setup companion meet the product requirements, reconsider
whether a new writer is necessary at all.

## Quality gates and acceptance

| Gate | Evidence required |
|---|---|
| Choice | Five representative users can choose DSlot for gaming and explain why plain nibOS differs, using only the flow's copy. |
| Disk safety | Tests reject internal, mounted, busy, swapped-identity, partition and ambiguous targets; a 6 TB USB disk can be visible as unavailable, never auto-selected. Missing stable links cannot enable a write; targets over 64 GiB require separate acknowledgement at the helper boundary. |
| Image | Tests cover correct release, checksum mismatch, truncation, decompression error, unsupported layout, wrong board and insufficient capacity. |
| Data mode | Disposable-card tests show fresh install does not resurrect old NIBOS-DATA; the executable rejects preservation requests before opening a target. |
| Write integrity | Regular-file and disposable-block-image tests show read-back equality, injected short write, read error, unplug and cancellation produce an incomplete result. |
| Provisioning | Generated TOML passes the existing parser's valid and invalid cases; secrets are absent from logs and error reports; on-card read-back matches. |
| Hardware | On a spare RG DS+ card, both editions boot; DSlot reaches its shelf; plain nibOS reaches shell; first boot creates data; optional provisioning works; a deliberately failed write is recovered. Record reader, card, host distro, commands, times and results. |
| Repository | `cargo fmt`, `cargo clippy`, unit and integration tests pass in this project; any nibOS change also passes its `make check`. User instructions and recovery guidance change with behavior. The human contributor reviews and submits each focused patch. |

Hardware tests require a spare card and owner approval. A simulated or regular-file run is
useful evidence but must not be reported as a successful physical-card boot.

## Delivery plan

1. **Design issue and evidence.** Share the two-edition flow, destructive-action wording,
   compatibility rules and this specification with maintainers. Confirm release-source and
   signed-image-index plans. Compare Raspberry Pi Imager's custom catalog and write/verify
   behavior on disposable images. The proposal and accepted scope are already recorded in issue #2; follow upstream
   contribution rules for any OS changes, keeping this community application separate.
2. **Writer contract.** Build a headless Linux path for an official local image and explicit
   removable target. Test on regular files, disposable block images and then a spare card.
   Publish its structured phases and errors to the UI. Keep it a focused reviewable patch.
3. **Guided Rust UI.** Implement edition selection, download/checksum, target picker,
   review, progress and recovery using the writer contract. Conduct the choice and disk-safety
   usability checks before broad release.
4. **Provisioning.** Qualify optional Wi-Fi and SSH setup against the upstream parser and
   actual first boot. Keep preservation outside v1; retained experimental code needs a
   separate design and spare-card qualification before any future supported mode.
5. **Linux packaging and release.** Produce AppImage and Flatpak only. Document supported
   runtimes and privilege setup, build reproducibly, and qualify each artifact through the
   spare-card hardware matrix. Do not build .deb, .rpm or another Linux format.
6. **macOS and Windows.** Add and validate each platform's disk, privilege and eject adapter;
   share the product flow and image-validation contract. Test packaging and physical-card
   writes on each supported OS before announcing support.
7. **Later game workflow.** Only after both desktop platforms are supported, consider a
   separate game-transfer and library experience. It has its own product scope and tests.

## Remaining engineering decisions

- Whether the official card images gain a signed digest index. Upstream GitHub Releases
  are already confirmed as authoritative.
- How the preview's `pkexec` boundary becomes a trustworthy AppImage helper path, and how
  Flatpak authorizes the narrow host writer without relying on broad host access.
- Qualifying the implemented stale-data metadata invalidation and readback behavior through
  the complete packaged GUI on disposable cards; this is not secure erasure.
- How to qualify a future compatible reinstall separately. The first public version is
  fresh-install-only; it does not wait on preservation evidence.

The development preview provides cancellation for image download/verification and read-only
backup, with a stopping/cleanup state and an atomic boundary before final file publication.
Progress separates phase bytes/rates from elapsed time and uses indeterminate progress
when no reliable total is known. Native authorization and hardware cancellation remain
release qualification work.
