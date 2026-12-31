# Three-platform completion plan

The active product goal is a fully functional installer on Linux, Windows x64,
and macOS on Intel and Apple Silicon. Linux leads implementation; it is not the
finish line for this goal. No platform is release-qualified merely because it
compiles or passes a component probe. Game transfer remains outside scope.

The [product specification](spec.md) defines the shared fresh-install flow.
Each platform needs edition-filtered official releases and local-file browsing,
image verification, safe card selection, destructive-action review, optional
whole-card backup and Wi-Fi/SSH provisioning, complete write/flush/readback,
cancellation and cleanup, explicit safe eject, and a distributable application.
OTA and preserving an existing installation remain outside scope.

## Implementation and qualification

| Boundary | Linux | Windows | macOS |
|---|---|---|---|
| Shared GUI, release/image handling, validation and provisioning | Implemented; broader desktop qualification remains | Native build, common tests and actual current-image CLI checks passed; GUI startup check pending | Both native builds, common tests, current-image CLI checks and installed native-window startup passed; interaction qualification pending |
| Inventory and system-disk protection | Implemented Linux backend | Production admission components implemented; complete installed session pending | Fresh native checks and composed lease producer; native admission qualification pending |
| Helper and authenticated install transport | Installed helper and Flatpak broker implemented; package/host matrix remains open | Installed dispatcher/controller and rejection/cancellation tests implemented | Installed rejection tests on both architectures; development bundle selects operation service, managed activation pending |
| Retained device ownership and byte I/O | Existing block backend | Exclusive-device/volume primitives, owned VHD I/O and terminal eject-control result | Both architectures passed scoped media/eject fixtures; earlier intermittent teardown cause remains unexplained |
| Full official-image owned-capability integration | Existing Linux writer and hardware observations | Both beta 5 editions passed full writes, independent all-byte readback and VHD cleanup; synthetic three-input provisioning also passed | Both architectures passed full writes of both beta 5 editions, independent raw-device/backing-file hashes and image cleanup; both architectures have also passed three-input provisioning on their individually recorded candidates |
| Whole-card owned-capability backup | Owner-reported real-card capture/verification and cancellation passed | Complete 8 GiB provisioned fixture capture, independent XZ/manifest verification, interrupted capture cleanup and unchanged source bytes passed | Both architectures passed complete 8 GiB capture, independent XZ/manifest verification, interrupted capture cleanup, unchanged source bytes and image cleanup on their individually recorded candidates |
| Full GUI installation, backup and eject | Owner-reported hardware flows passed; broader package/desktop coverage remains | Typed callbacks and source/capture/eject pipelines staged behind disabled gate; full installed image transaction pending | Typed callbacks and source/capture/eject pipelines staged behind disabled gate; full installed image transaction pending |
| Distribution | AppImage construction/default-runtime CLI and refreshed Flatpak build/export/isolated-install/document-image checks passed; desktop/helper/card qualification remains | Unsigned x64 MSI construction and owned install/trust/shortcut-target/peer-refusal/repair/uninstall passed; interactive consent/signing pending | Both architectures passed unsigned PKG construction, owned install/source/window/normal-quit/cleanup; signing and ordinary consent pending |

Use the exact-candidate evidence in [native installation](native-installation.md),
[native owned media](native-owned-media.md), and [release readiness](release-readiness.md)
to assess an individual result. This table summarizes implementation boundaries;
it is not a test report.

## Current candidate checkpoint

The frozen application candidate is [`3df07a8`](https://github.com/UglyEgg/nibos-card-installer/commit/3df07a857bfb657c56c4995c356cc79166e64bec).
Its [four-platform software run](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52819165764)
passed on Linux, Windows x64, Intel Mac and Apple Silicon. Those checks include
the native entry points, common/component tests and complete independent
expansion of both current beta 5 editions with wrong-checksum controls.

The same candidate's [owned-media run](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52819306931)
passed on Windows: both complete images, synthetic first-boot provisioning,
independent readback, full 8 GiB backup, interrupted-backup cleanup and unchanged
source bytes. Intel Mac also passed all those stages, including independent
backing-file observations. Apple Silicon subsequently passed the same full
write/provision/readback/backup/interruption/cleanup stage on attempt 3 of the
same candidate, also matching the backing-file view. The two earlier cancelled
ARM attempts supplied no completed result; their history remains distinct.

Both Macs passed [installed debug-package window, normal-quit and cleanup checks](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52821294803)
on this candidate. Release-mode package checks
[passed separately](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52827498695)
on both architectures with the same application code, exact tested-package
retention and stricter release-payload checks. A constructed package and a separately installed package
must not be treated as the same binary without matching hashes.

The current AppImage passed packaged image checks and normal host CLI startup
without extraction overrides. Its preceding FUSE failure was specific to the
command sandbox. The frozen `3df07a8` Flatpak has now built and passed native
bundle parsing, isolated install/run/uninstall and both beta 5 image inspections
through temporary read-only document grants. Independent full-image expansion,
wrong-checksum rejection and grant revocation passed. Exact package identities
and limits are recorded in [Linux packaging](linux-packaging.md).

Windows MSI construction passed. Its current standard-user GUI preflight is
blocked at native User32 startup on the hosted desktop. The kernel-only control
passes, and the basic granted station/desktop access checks succeed; the cause
is not established. The separately approved `READ_CONTROL` experiment permitted
both security queries but did not resolve User32 startup. A fixed kernel-only
control then reached its explicit system User32 load and returned Windows error
1114 (`ERROR_DLL_INIT_FAILED`); that identifies DLL initialization failure, not
its cause. An attempted debug launch was rejected with error 87 before collecting
events. The current diagnostic retains the original process-creation flags and
observes exceptions in the owned loader process, with known exceptions before
and after the call to check the observer. In
[run 52884715361](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52884715361),
User32 still returned 1114. Only the two known test exceptions reached the
observer; none were recorded during the load. The initial diagnostic parser
incorrectly required zero exception flags and has been corrected to preserve
reserved system flags while testing documented continuability. This is a
harness correction. A subsequent
[fixed dependency comparison](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52885889493)
loaded `win32u.dll`, then failed to initialize `gdi32.dll` with error 1114 before
reaching User32. The system import report confirms User32 depends on GDI32;
the underlying cause remains unresolved. A later
[GUI-subsystem comparison](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52887069421)
also failed to initialize GDI32, and direct child-token queries reported no
restricting SIDs. The console subsystem and a nonempty restricting-SID list
have therefore not explained the observed failure. No extra permissions are
added. No installed GUI success or permission
restoration is inferred from a child whose completion is unknown.

These are software, owned virtual-media and scoped package observations.
Native Windows/Mac GUI card actions remain disabled. Installed positive card
transactions, normal authorization, interactive controls, real readers,
unplug/reinsert, durable hardware flush, handheld boot and signing remain open.
No release qualification is implied by an all-green software workflow.

## Remaining implementation order

1. Resolve the Mac partition/eject test findings and retain failure causes. Keep claim
   ownership tied to the same device through data I/O and cleanup. Do not relax
   identity or occupancy checks to make a fixture pass.
   The [exclusive data transition](macos-exclusive-data.md) adds competing-open and
   remount rejection controls; it is not complete production admission.
2. Qualify the composed Mac admission and authenticated installed dispatcher through
   actual operations. These components and the shared prepared-image transaction
   are implemented; source completion is not media or package qualification.
   The [running-system protection component](macos-system-protection.md) is a
   read-only part of this gate; it does not establish target eligibility.
   [Fresh target facts and selection intents](macos-media-facts.md) separately
   check identity, capacity and known native media attributes; they are not leases.
   The [composed Mac media lease](macos-admission.md) joins these components but
   is connected to staged authenticated dispatch but is not qualified for native GUI use.
3. Exercise the complete installed Windows and Mac write/flush/provision/readback
   transaction through their real entry points on disposable virtual media. Do not
   weaken shipped validation to admit a tiny test image as a production board image.
   The full-size owned-capability adapters have now passed both official images
   on Windows and both Mac architectures. They deliberately leave production
   admission, installed helper transport and normal consent unqualified.
4. Qualify the connected native card selection/review, optional backup,
   cancellation/results and eject callbacks. Replace disabled operations only
   after their required gates pass. Add package installation/removal, Mac service
   activation and ordinary-user authorization tests.
5. Complete release packages and external hardware/desktop qualification. Publish
   precise support baselines, outstanding limitations and release checksums.

Implementation can proceed while hosted jobs wait, but pending or cancelled jobs
supply no native runtime evidence. Distinguish fixture failures from product
failures. Unknown cleanup or a lost terminal receipt is never success.

The current-image CI probe optionally uses the workflow's read-only token for
its exact upstream release-API request, avoiding shared-runner anonymous rate
limits. API redirects are refused; neither asset/CDN requests nor the inspected
application receive that credential. Local runs need no token. A rate-limited
metadata query is an incomplete compatibility check, never image rejection or
a passing result.

## Execution constraints and external gates

The owner has no Mac or Windows machine. Hosted runners provide native compilation,
file/process tests and separately authorized owned-media/helper tests. The opt-in
full-image jobs have separate approval for **one new 8 GiB virtual disk per
native job**, reused between cases, while the earlier 64 MiB component suites
retain their original scope. The separate Windows GUI preflight may create one
fresh standard account/profile with memory-held synthetic credentials and exact
SID/profile cleanup. Ordinary development pushes do not authorize these actions.
Production capacity rules and virtual-media rejection remain unchanged. No
existing host device is an acceptable fixture.

Ordinary-user consent UI, package installation, real removable readers,
unplug/reinsert, power interruption, hardware flushing and handheld boot need
external qualification. Track these as external gates rather than substituting
software evidence or claiming completion. No physical card is authorized for this
work without a new, specific target approval.

Linux distribution remains **AppImage and Flatpak only**. No .deb, .rpm or other
Linux formats are planned. Windows and Mac packages must retain the unprivileged
GUI and narrow installed-helper boundary.
The [Windows development package](windows-packaging.md) builds without installing
or activating anything; its artifact is not a release qualification.
The [Mac development package](macos-packaging.md) likewise preserves the fixed
protected namespace, with a separate user-level Finder launcher and no activation.

Failure history and proprietary Crucible campaigns remain in the private
repository/VPS. Public source, ordinary regression tests and accurate qualification
documentation can be published; private campaign artifacts cannot.

## Subsequent diagnostic checkpoint

Candidate `5ae0311` passed all four shared software/current-image jobs in
[run 52889314327](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52889314327).
Both Mac architectures also passed the installed-helper invalid-layout rejection
and cleanup test in
[run 52889314339](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52889314339).
The application code remains the frozen `3df07a8` candidate; these later changes
are test fixtures and documentation.

The separately approved Windows station-attribute comparison at `1e123e9`
[still failed during GDI32 initialization](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52951239589)
with error 1114 despite the verified single-bit station grant. Native Windows
GUI qualification remains unresolved. The experiment does not enable shipped
card actions or qualify ordinary consent or physical hardware.
