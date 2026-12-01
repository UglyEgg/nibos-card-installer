# Linux card installer: product and engineering specification

Status: proposed product contract, 2026-12-01; implementation status is tracked in the
[README](../README.md). Discussion is in
[nibOS issue #2](https://github.com/abradburne/nibos/issues/2). No device validation
is implied by this document. The first release targets Linux desktops and the
Anbernic RG DS+. This is a community proposal, not an official nibOS release.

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
| Player updating a card | Get a newer edition without losing games and saves | Compatible reinstall, only after layout and data checks |
| Contributor | Play and inspect the running system | DSlot, with SSH key and optional Wi-Fi |
| System developer | Work without a game frontend | Plain nibOS, with SSH key |
| Source builder | Change bootloader, rootfs, or packages | Link to [development-card instructions](https://github.com/abradburne/nibos/blob/main/docs/install.md#a-development-card); no automated path in v1 |

Success means a person can explain which edition they installed, which physical card was
changed, what data was kept or erased, and whether the image write was verified. The app
should make its recommendation without hiding the other edition. Game transfer and library
management are outside this installer scope.

## First-release flow

```mermaid
flowchart TD
    A[Welcome: RG DS+ and required microSD card] --> B{What do you want?}
    B -->|Play games or play and contribute| C[DSlot edition: recommended]
    B -->|Build my own frontend| D[Plain nibOS edition]
    B -->|Build from source on a stock card| E[Open development-card guide]
    C --> F[Choose current release or local image]
    D --> F
    F --> G[Verify image and show version, board, edition, size]
    G --> H[Choose a removable whole card]
    H --> I{Existing nibOS data?}
    I -->|Keep games and saves, compatible layout| J[Compatible reinstall]
    I -->|Start clean or unknown layout| K[Fresh install: erase card data]
    J --> L[Optional first-boot settings]
    K --> L
    L --> M[Review exact image, disk identity and data action]
    M --> N[Authorize narrow write operation]
    N --> O[Write, flush, read back, compare]
    O -->|Verified| P[Safely eject; TF1 and first-boot guide]
    O -->|Failed or cancelled| Q[Card may be incomplete; retry or recover]
```

### Screen contract

1. **Welcome.** State that this writes a TF1 firmware card for the RG DS+, needs at least
   16 GB, and changes the selected card. Link to the manual installation and recovery guides.
2. **Edition.** Lead with "Install nibOS with games menu" (DSlot), the default action for a
   new owner. Put plain nibOS and the source-built route under a clearly labelled advanced
   choice. Explain in plain language that DSlot includes nibOS, a game shelf and emulators;
   plain nibOS boots to a shell. Show the release version and notes. Contributions to nibOS or
   DSlot do not require a special image.
3. **Image.** Offer an official release download and a local `.img.xz` with its checksum file.
   Show provenance, board, edition, version, compressed size and expanded size. A local image
   without a trusted checksum may be inspected, but v1 must not write it under a "verified"
   label. Release discovery must fail closed if the expected asset or digest is absent.
4. **Card.** List removable whole disks with capacity, transport, vendor/model, serial or
   stable path where available, and current partitions. Never preselect a disk. Show internal
   disks and ambiguous devices as unavailable with a reason. Refresh on insertion/removal.
5. **Data choice.** Offer "Erase card data and install" and, only when recognized as compatible,
   "Keep games and saves, then reinstall". Explain that preservation covers NIBOS-DATA,
   including games and saves, while the system and state partition are replaced. Explain that
   saved Wi-Fi networks, SSH keys, password, time zone and data-card choice need setup again.
   Say that a backup is advisable.
   Fresh install must prevent the old data partition from being reused on first boot; removing
   a partition entry alone is insufficient. Do not describe this as secure erasure.
6. **Setup.** Optional time zone, Wi-Fi, login password, SSH public keys, and TF1/TF2 data-card
   choice map to the documented [`provision.toml` fields](https://github.com/abradburne/nibos/blob/main/docs/design/images.md#first-boot-and-provisioning).
   Validate locally against the device's rules before writing. Show that a passwordless
   default has console auto-login and passwordless sudo, while SSH needs an authorized key.
   Secrets are never placed in logs, crash reports, or saved session state.
7. **Review.** Repeat image edition/version, destination device identity and capacity, and
   exact data action. The destructive action requires a deliberate confirmation identifying
   the card; an OS privilege prompt alone is not confirmation. A changed or reinserted card
   invalidates this review.
8. **Progress and result.** Distinguish download, checksum verification, write, flush,
   read-back comparison, provisioning, and eject. Report a byte count and meaningful phase.
   "Card verified" appears only after read-back and all requested setup steps succeed.
   Give the TF1 insertion and first-boot instruction. Failure states say whether the card
   might be unbootable and link to retry/recovery instructions.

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
  Choose and document the Linux authorization mechanism during the technical prototype.
- For fresh install, explicitly remove all previously usable nibOS data on the selected card
  before writing the image, then verify first boot will create a new NIBOS-DATA. The technique
  must be proven on disposable images and spare cards; no privacy-grade wipe is promised.
- For compatible reinstall, allow preservation only if the existing partition offsets,
  filesystem identity and release compatibility meet the contract in
  [the image design](https://github.com/abradburne/nibos/blob/main/docs/design/images.md#first-boot-and-provisioning). Ambiguity disables this mode.
  The UI must state that backup remains prudent.
- Write the exact expanded image bytes, flush the device, then read back and compare the
  written image range byte for byte or with equivalent collision-resistant streaming hashes.
  Verify any written `provision.toml` by reading it back. Surface read/flush/compare failures.
  Do not claim that this proves the device will boot or that every game file is healthy.
- Cancellation before writing leaves the card unchanged. After writing begins, cancellation
  stops safely, flushes where possible, and marks the card incomplete. No automatic retry may
  silently select a device again. Safely eject only after all writes finish.

## Engineering boundaries

Use a state machine for the operation: `select → validate → review → authorize → revalidate →
write → flush → verify → provision → verify provision → eject → complete`. Each transition has
a structured error code and a user-facing recovery message. The backend owns the device for
the full transaction; the UI must not infer success from a subprocess exit alone. Persist only
non-secret diagnostics: app version, release ID, target model/size, phase, byte count, error
code. Never persist a Wi-Fi password, account password, SSH private key, or full device serial
in a support bundle.

The first implementation should use tested Linux primitives for enumeration, exclusive open,
and flushing. The exploratory Linux card preflight in the local nibOS tooling branch is for a
**stock-derived development-card layout** and cannot recognize a downloadable nibOS image
card as-is. Extract reusable target-safety logic only after tests show the distinct layouts
remain separate. The [manual write path](https://github.com/abradburne/nibos/blob/main/docs/install.md#writing-an-image) remains available.

No embedded firmware, release images, credentials or update signing key are bundled with the
application. Package format and privilege transport are implementation choices to decide after
a small Linux prototype.

### Language and UI decision

**Recommendation for the prototype:** Rust for the application and its headless
image-validation and write engine; [Slint](https://docs.slint.dev/latest/docs/slint/guide/platforms/desktop/general/)
for the guided UI. Slint supports Linux, macOS and Windows from one UI codebase. The writer
still runs across a narrow, versioned process boundary so the UI stays unprivileged and can
receive structured progress and errors. Platform adapters handle disk discovery,
authorization, exclusive access and eject separately on each OS; one Rust codebase does not
make those operating-system rules identical.

The single-language choice fits the developer's preference and keeps image validation and UI
logic in one toolchain. The Linux prototype must prove Slint's form controls, accessibility,
progress/cancellation, privilege handoff and packaging before this choice is final. Slint's
[open-source GPLv3 option](https://slint.dev/faqs) appears compatible with this project's
GPL-3.0-or-later code; confirm the exact dependency licence before adding it. Kotlin/Compose
remains an alternative if the Rust UI prototype fails those gates.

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
the partition layout. Test fresh install and the nibOS-specific NIBOS-DATA preservation path
separately; generic write success does not establish the latter. Also prototype a custom
Imager catalog as a low-code way to validate edition descriptions and the download path. If
that catalog and a small nibOS setup companion meet the product requirements, reconsider
whether a new writer is necessary at all.

## Quality gates and acceptance

| Gate | Evidence required |
|---|---|
| Choice | Five representative users can choose DSlot for gaming and explain why plain nibOS differs, using only the flow's copy. |
| Disk safety | Tests reject internal, mounted, busy, swapped-identity, partition and ambiguous targets; a 6 TB USB disk is never auto-selected merely because it is removable. |
| Image | Tests cover correct release, checksum mismatch, truncation, decompression error, unsupported layout, wrong board and insufficient capacity. |
| Data mode | Disposable-card tests show fresh install does not resurrect old NIBOS-DATA; compatible reinstall preserves a sentinel game/save; incompatible layouts cannot offer preservation. |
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
   behavior on disposable images. A feature issue is required before implementation PRs.
2. **Writer contract.** Build a headless Linux path for an official local image and explicit
   removable target. Test on regular files, disposable block images and then a spare card.
   Publish its structured phases and errors to the UI. Keep it a focused reviewable patch.
3. **Guided Rust UI.** Implement edition selection, download/checksum, target picker,
   review, progress and recovery using the writer contract. Conduct the choice and disk-safety
   usability checks before broad release.
4. **Provisioning and preservation.** Add optional setup and compatible reinstall after the
   corresponding parser, data-preservation and power-loss tests pass. If those gates are not
   ready, ship fresh install with explicit data-erasure copy and defer preservation.
5. **Linux packaging and release.** Document supported distributions and privilege setup,
   package reproducibly, and run the spare-card hardware matrix.
6. **macOS and Windows.** Add and validate each platform's disk, privilege and eject adapter;
   share the product flow and image-validation contract. Test packaging and physical-card
   writes on each supported OS before announcing support.
7. **Later game workflow.** Only after both desktop platforms are supported, consider a
   separate game-transfer and library experience. It has its own product scope and tests.

## Open decisions for the design issue

- Whether the official card images gain a signed digest index, and which release metadata is
  authoritative for edition, board and compatibility.
- Which Linux privilege mechanism can bind the reviewed identity to the opened block device
  across common distributions, with a clear installed-package trust story.
- How fresh install invalidates an existing NIBOS-DATA efficiently without suggesting secure
  erasure, and how compatible reinstall handles unsupported older cards.
- Whether the first public UI should include compatible reinstall or wait for its spare-card
  and power-loss evidence. The product copy must match the shipped capability.
