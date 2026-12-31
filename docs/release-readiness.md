# Linux release readiness

Status: development preview. Version `0.1.0` in Cargo metadata is not a released binary.
Public source availability does not establish release qualification.
[AppImage and Flatpak are the only Linux release formats](decisions/0002-linux-distribution.md).
Local [packaging prototypes, the native helper split and the Flatpak host broker](linux-packaging.md) are implemented. Local AppImage and Flatpak builds have passed CLI smoke checks; installed-host authorization, desktop integration and the package/hardware matrix remain open.
The [screenshot tour](screenshots/README.md) illustrates the current UI with synthetic data.

## Supported v1 contract

The shared first-release objective includes Linux, Windows and macOS; the
[three-platform plan](platform-release-plan.md) tracks native implementation and
qualification. This page tracks the Linux portion of that release contract.

Community-maintained desktop app; Anbernic RG DS+; official nibOS and DSlot whole-card
images from upstream GitHub Releases; fresh installs only; explicit card selection and erase
confirmation; full written-image readback; optional Wi-Fi and SSH-public-key provisioning.
Back up games, saves and settings before writing. No data-preserving reinstall,
OTA updater or game transfer is included. Windows and macOS remain disabled development previews
until their separate release gates pass.

## Source review corrections

The December 4 source review corrections initially passed 80 Rust tests and 3 Python tool tests. The subsequent packaging and broker work passes 91 Rust tests and 8 Python tool tests.
The writer binds a private checksum-verified compressed snapshot before opening the target;
image validation rejects extra GPT partitions and limits decoder workspace. Local input,
helper preflight cancellation, canonical-path review, cache conflicts and cleanup diagnostics
have focused regressions. These source/file/process results do not qualify installed packages
or replace the hardware and desktop matrix below.

Local AppImage startup and Flatpak build/export/bundle-integrity checks pass. One explicitly
approved Fedora KDE setup also passes installed-file trust checks, unprivileged broker activation,
root helper authorization, synthetic-image rejection before target access, and explicit
authorization cancellation with temporary-copy cleanup. The Flatpak client ran in the uninstalled
build sandbox with a read-only fixture-directory override. Installed-app/portal behavior,
desktop/portability coverage and package-level physical-card operations remain unqualified.

The subsequent [portability foundation](platform-portability.md) passes 96 Rust tests and 8
Python tests on Linux, including a small-stack image/write regression. Its macOS/Windows hosted
build gates now run on its branch (see the linked Actions results); card support remains
disabled on those platforms.
Foundation commit `5acc5a3` passed all four hosted jobs. The separate
[native inventory stage](native-inventory.md) adds metadata-only diagnostics and
synthetic replay checks; live collector behavior and native card operations are unqualified.
The [topology/ownership stage](native-helper-contract.md) adds graph assessment and
regular-file lease tests. The following collector stage adds incomplete metadata-only
source projections and synthetic replay; no live query or native device qualification is
claimed. The [local-session stage](native-session.md) adds bounded same-user IPC and
read-only file-claim lifecycle checks. These stages do not qualify an installed native
service, privileged authorization or device lease.
The [native sector I/O stage](native-io.md) adds retained-descriptor byte adaptation
and owned-image qualification. Native card operations remain disabled pending
production admission, claims, authorization and packaging. Hosted read-only metadata
smoke checks exercise collection and replay separately from raw disk I/O.
Existing local package artifacts and installed components retain their earlier source identity.

## Remaining release gates

| Area | Required before recommending the first binary release |
|---|---|
| Build and distribution | Clean-clone locked build and tests in Linux CI; inspect dependency licences; document the supported distro/runtime baseline; produce AppImage and Flatpak with installation/removal instructions, checksums and format-specific validation. No .deb, .rpm or other Linux packages are planned. |
| Privilege boundary | Review the installed executable trust model, request limits, descriptor/identity revalidation and helper lifetime; prove malformed requests cannot redirect or broaden a write. Qualify AppImage helper trust and Flatpak-to-host authorization/device access separately; the GUI-free native helper, fixed root-owned path validation, non-retained polkit template and unprivileged session-bus broker are implemented, but their installed-host behavior is not yet qualified. Real private-bus fixtures cover descriptor transfer, cancellation, caller loss and input rejection. |
| Cancellation and close | Cooperative writer control, helper-disconnection detection, completion acknowledgement, concurrent bounded stderr draining and a busy-window close guard are implemented. File/process regressions pass. Still qualify the real GUI/polkit flow, authorization cancellation, UI termination and blocked/unplugged-device behavior. Downloads, local verification and backups now have cooperative cancellation, quiet-pipe polling, cleanup waits and publication boundaries. Owner-reported write-cancel and download/verification gate smoke checks passed; one manual backup/polkit refusal, stream-cancel and completion run also passed. Authorization races and the wider desktop matrix still need qualification. |
| Download lifecycle | Current-release default, explicit published-image selection, transfer byte progress and separate verification states are implemented. Transfer size/time bounds and failure/cache regressions pass. Remote and local checksums have a 4 MiB bound and cancellation coverage; permanent cache-path conflicts fail before transfer. Still qualify production transport, release-metadata body limits, cache concurrency and real desktop cancellation. |
| Card lifecycle | Reject changed, busy and unexpected targets; test unplug/reinsert and insufficient capacity; qualify the explicit UDisks2 eject action and desktop-eject fallback, including unavailable services, shared readers, mounted cards and authorization failure. No automatic device selection. |
| Fresh installation | Retain regular-file failure tests; test real fresh writes through the complete GUI for both editions, including an existing nibOS card with stale data. Confirm first boot creates fresh data and the requested frontend starts. |
| Provisioning | Qualify Wi-Fi and SSH end to end on the matched image; no secrets in diagnostics; verify failure/retry guidance. The owner reports one successful full GUI write, boot and Wi-Fi provision; historical SSH evidence is separate. The complete edition/package matrix remains open. |
| Backup and recovery | One real GUI/polkit run passed authorization-refusal cleanup, authorized stream-cancel cleanup, and full backup with independent archive/hash/length verification. Still qualify physical restore/recovery, unplug/power-loss behavior and the package/reader matrix before claiming recoverability. |
| User flow | Five-stage guided flow, approved icon, guarded review and explicit success/failure views are implemented. The screenshot gallery covers main screens and failure/progress states with example data. Software-rendered fixtures and gate checks pass. Still qualify keyboard/screen-reader behavior, actual native interaction, file pickers and representative new-user comprehension. |
| Release evidence | Record exact source/artifact identities, distro, reader/card, commands and outcomes. Separate automated checks, file fixtures and physical-card observations. No unexplained failed safety test may be presented as passing. |

The existing [hardware observations](hardware-evidence.md) are retained as history. They are
not blanket approval of the v1 UI or package. Hardware tests need an explicitly selected
disposable card and owner coordination; source publication does not authorize a new write.

## Delivery sequence

1. Align shipped behavior and public documentation with the accepted scope.
2. Finish and test operation/helper lifecycle and failure handling.
3. Finish the guided interface and Linux packaging, then exercise the installed application.
4. Run the fresh-install/provisioning/recovery hardware matrix and publish the resulting
   qualified preview or release with its limitations.
5. Add macOS and Windows adapters and qualify each separately. Game workflows follow them.

A Raspberry Pi Imager catalog generator and pinned beta 3 example now exist. Device/image
selection has been exercised manually; see the [comparison](imager-comparison.md), including
the Linux GUI privilege trade-off. Hosted-feed maintenance, storage/write/boot and usability
qualification remain pending. Signed image
digest metadata belongs in a separately agreed upstream release-format change.

## Current software qualification checkpoint

Application candidate `3df07a8` passed all four
[software and current-image targets](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52819165764).
Its [owned-media checks](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52819306931)
passed both complete official beta 5 images, independent readback, all three
synthetic provisioning inputs, full 8 GiB backup, interrupted capture without
publication and cleanup on Windows, Intel Mac and Apple Silicon. The ARM result
passed on attempt 3; the two earlier cancellations supplied no completed result.
Both Macs passed [release-package installation, native-window startup, normal quit and cleanup](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52827498695)
with the same application code at `924746b`. The exact tested unsigned packages
are retained with matching lifecycle hashes. Native GUI card gates remain
disabled; these results do not qualify production admission, installed positive
card transactions, ordinary consent, interactive controls or physical hardware.
The [completion plan](platform-release-plan.md#current-candidate-checkpoint)
records the current package and external gates.

The earlier checkpoints below retain their own candidate identities.


Candidate `8cb3a0e` subsequently passed all four native software/current-image
targets in [run 52776949004](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52776949004),
plus its AppImage and Windows MSI construction checks. Candidate `8fc1727`
passed full-size owned-capability writes of both official beta 5 editions on
Windows, Intel Mac and ARM Mac, with independent all-image-byte readback and
verified virtual-media removal in
[run 52795541143](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52795541143).
Mac checks also matched backing-file bytes. The Windows and ARM Mac `8f8a521`
stage additionally verified all three synthetic provisioning inputs through an
independent FAT/TOML observation and unchanged non-boot bytes in
[run 52798612725](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52798612725).
These tests use owned adapters; they do not qualify production admission,
installed transport, normal consent or physical hardware. The Windows `ea71b75`
stage additionally passed a read-only backup of the complete 8 GiB provisioned
fixture, independent archive/manifest validation, interrupted capture without
published output, unchanged source bytes and cleanup in
[run 52806260960](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52806260960).
The ARM Mac job in that same run passed full-size backup and interruption,
including independent archive verification, unchanged source bytes and original
image/backup-file cleanup. Intel Mac full-size backup was pending at that
checkpoint; the `3df07a8` result above subsequently passed.

Candidate `976b4a1` passed the [four-platform software and current-image checks](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52745351666),
including both official beta 5 editions and independent expanded-image checks.
Its [AppImage construction and packaged CLI checks](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52745351555)
also passed on the Ubuntu 24.04 build baseline. This does not establish older
Linux compatibility, FUSE execution or installed Flatpak portal/helper behavior.
The [refreshed Flatpak checkpoint](linux-packaging.md#refreshed-flatpak-checkpoint)
now includes frozen `3df07a8` sources, native bundle validation, isolated
install/run/uninstall and both beta 5 image inspections through read-only
document access, including independent expansion and wrong-checksum controls.
The earlier `1dfedaf` checkpoint remains recorded separately. File-picker UI,
helper authorization and card operations remain separate gates.

The [Windows owned MSI fixture](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52745360755)
passed install, production helper trust, shortcut-target resolution, same-version
peer refusal, license repair and uninstall at `976b4a1`. The
[Mac owned package fixture](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52751825452)
passed installation, protected-source checks, native-window startup and cleanup
on Intel and ARM at `6c4b6f9`. These exact-candidate observations do not qualify
ordinary consent dialogs, interactive controls, removable readers or boot.
Both Mac architectures subsequently passed normal application quit and actual
owned-child exit at `ae9c00e` in
[run 52759814898](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52759814898).
That result does not qualify clicking the window-close control or a busy-operation close.

The Windows GUI host preflight found no limited linked token on the elevated
hosted runner. Its separately approved temporary standard-user context has not
yet produced a working observer; [the startup limitation](windows-packaging.md)
remains open. Native Windows/Mac card operations remain disabled. Remaining
backup, installed-path, GUI and external hardware gates are tracked in the
[three-platform plan](platform-release-plan.md). Full-image 8 GiB virtual tests
have separate opt-in scope; the earlier 64 MiB fixture approval alone does not
authorize larger media or any existing disk.

## Earlier native checkpoints

The `native-install-stream` checkpoint `8fc46a5` passed the four-platform
[software run 48718985320](https://github.com/UglyEgg/nibos-card-installer/actions/runs/48718985320)
and the separately approved
[owned-media run 48718999366](https://github.com/UglyEgg/nibos-card-installer/actions/runs/48718999366).
The Windows claim proof adds real busy-volume rejection, exclusive disk/volume
claims, extent revalidation and release on a newly created 64 MiB VHD. This is
component evidence, not an end-to-end native installation or physical-card claim.
The native GUI write actions stay disabled. Next integration gates are an
installed operation session through full image validation/write/readback,
macOS production card admission, and native desktop packaging/integration.
