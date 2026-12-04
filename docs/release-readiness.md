# First Linux release readiness

Status: development preview. Version `0.1.0` in Cargo metadata is not a released binary.
Public source availability does not establish release qualification.
[AppImage and Flatpak are the only Linux release formats](decisions/0002-linux-distribution.md).
The [screenshot tour](screenshots/README.md) illustrates the current UI with synthetic data.

## Supported v1 contract

Community-maintained Linux desktop app; Anbernic RG DS+; official nibOS and DSlot whole-card
images from upstream GitHub Releases; fresh installs only; explicit card selection and erase
confirmation; full written-image readback; optional Wi-Fi and SSH-public-key provisioning.
Back up games, saves and settings before writing. No data-preserving reinstall, OTA updater,
game transfer, macOS or Windows support is promised for v1.

## Remaining release gates

| Area | Required before recommending the first binary release |
|---|---|
| Build and distribution | Clean-clone locked build and tests in Linux CI; inspect dependency licences; document the supported distro/runtime baseline; produce AppImage and Flatpak with installation/removal instructions, checksums and format-specific validation. No .deb, .rpm or other Linux packages are planned. |
| Privilege boundary | Review the installed executable trust model, request limits, descriptor/identity revalidation and helper lifetime; prove malformed requests cannot redirect or broaden a write. Qualify AppImage helper trust and Flatpak-to-host authorization/device access separately; neither is solved by the development launcher. |
| Cancellation and close | Cooperative writer control, helper-disconnection detection, completion acknowledgement, concurrent bounded stderr draining and a busy-window close guard are implemented. File/process regressions pass. Still qualify the real GUI/polkit flow, authorization cancellation, UI termination and blocked/unplugged-device behavior. Downloads, local verification and backups now have cooperative cancellation, quiet-pipe polling, cleanup waits and publication boundaries. Owner-reported write-cancel and download/verification gate smoke checks passed; backup/polkit cancellation, authorization races and the wider desktop matrix still need qualification. |
| Download lifecycle | Current-release default, explicit published-image selection, transfer byte progress and separate verification states are implemented. Transfer size/time bounds and failure/cache regressions pass. Checksums have a 4 MiB body bound and cancellation coverage. Still qualify production transport, release-metadata body limits, cache concurrency and real desktop cancellation. |
| Card lifecycle | Reject changed, busy and unexpected targets; test unplug/reinsert and insufficient capacity; qualify the explicit UDisks2 eject action and desktop-eject fallback, including unavailable services, shared readers, mounted cards and authorization failure. No automatic device selection. |
| Fresh installation | Retain regular-file failure tests; test real fresh writes through the complete GUI for both editions, including an existing nibOS card with stale data. Confirm first boot creates fresh data and the requested frontend starts. |
| Provisioning | Qualify Wi-Fi and SSH end to end on the matched image; no secrets in diagnostics; verify failure/retry guidance. The owner reports one successful full GUI write, boot and Wi-Fi provision; historical SSH evidence is separate. The complete edition/package matrix remains open. |
| Backup and recovery | Either qualify the exposed backup/archive/manifest/recovery path on disposable media, including helper failures, or remove the backup feature from the release UI and document an external backup route. |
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
