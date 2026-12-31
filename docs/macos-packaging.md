# macOS development package

The build-only package stage produces a separate unsigned development `.pkg` for
Intel and Apple Silicon. It is not a release, notarized application or qualified
installation. Native card actions stay disabled; creating the package installs
nothing, requests no authorization and registers no service.

The actual app/helper bundle belongs at the existing protected namespace:
`/Library/Application Support/io.github.uglyegg.nibos-card-installer/nibos-card-installer.app`.
The helper's ownership, ACL, retained identity and peer-code checks depend on that
fixed namespace. The package adds a small Finder launcher in
`/Applications/nibOS Card Installer.app`. It refuses root and invokes only
`/usr/bin/open` with that fixed protected app path. It accepts no shell command,
card target or caller-supplied path, and launches no helper. The real GUI then runs
as the user from its protected app bundle. Actual Finder interaction remains a
qualification gate.

The builder checks the copied bundle's signature, native architectures, system-only
dynamic dependencies, version and exact operation-service plist. Fixed read-only
version commands reject development self-helper builds, an enabled preview backend
or an unmatched operation helper. Assembly creates and ad-hoc signs the small
launcher, normalizes only the new staging payload's modes/ACLs, and uses native
`pkgbuild`/`productbuild` tools. No installer scripts or automatic service setup
are included. The components disallow relocation, require the expected bundle
identifiers and replace whole bundles when upgraded. Their payload roots exclude
shared system ancestors such as `/Applications` and `/Library`.
Before publishing, the builder independently expands the resulting product archive,
requires exactly the two expected component destinations, rejects scripts and
unexpected top-level payloads, rechecks native app signatures and compares each
executable with its original payload hash. This does not establish installed
ownership or ACL behavior; those require the separate installation test.

After [assembling the development bundle](native-helper-bootstrap.md), run:

```sh
python3 tools/build_macos_package.py \
  --bundle out/macos-ci/nibos-card-installer.app \
  --output out/macos-package
```

The output directory must be new. It receives the completed package and a report
with architecture, package/payload hashes and explicit unqualified status. The
installer declares macOS 13 or newer and the built architecture. Package creation
and structural model tests do not establish installation permissions, existing
bundle handling, upgrade rollback, removal, standard-user authorization, managed
service activation, Finder launch or Gatekeeper behavior. The owned-runner result below covers a narrow installation/removal scope on both architectures.
Release signing/notarization and native approval of the implemented helper setup
UI remain open.

Both native Mac builds at `4af5435` passed in
[run 52726056819](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52726056819),
including native package construction, independent archive expansion, exact
component destinations, signature verification and executable hash checks.
The downloaded artifact digest and package checksum also matched its report.
This records build/audit evidence only; it predates the separate registration-source
guard and does not qualify that guard or any installation/consent/hardware flow.

## Owned package lifecycle fixture

The owned package workflow builds the GUI and isolated helper in release mode.
After successful installation, startup and cleanup, its
`macos-lifecycle-development-package-*` artifact retains that exact tested
package, its checksum report and its lifecycle result. The upload guard requires
matching package digests, the same source commit, confirmed cleanup and a
non-debug GUI. These remain unsigned development artifacts; signing, ordinary
consent and card-operation qualification are separate gates.

The separately approved disposable helper workflow now includes a package fixture.
Ordinary development pushes still only build/audit packages. The owned fixture
requires a new application namespace, absent Finder launcher and absent component
receipts before installation. It checks the package against this job's freshly assembled, signed bundle
executables, repeats the native payload audit, then uses the standard installer.
It verifies the complete installed inventory, root ownership/modes, signatures,
unprivileged GUI build report and read-only protected-source preflight. It never
registers a managed service, opens a card or requests a user authorization right.

Removal uses only verified, unchanged file identities and exact owned component
receipts. Foreign contents or changed entries fail cleanup; there is no privileged
recursive deletion or modification of shared system ancestors. If the installer
client times out or is killed, its transaction is unknown and no concurrent file
removal is attempted. Such a run fails and leaves the disposable VM to be discarded.

Both Intel and ARM fixtures passed for `de2f2e8` in
[run 52742428947](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52742428947).
Each downloaded report matched its workflow artifact digest before parsing. They
record actual installation of the debug development payload, complete payload
and protected-source verification, unchanged shared ancestor identities/modes,
and removal of all owned files and receipts on both architectures.
This does not establish a real Finder launch, ordinary-user consent, managed
activation, upgrade rollback or physical-card qualification.

Native tool references: [pkgbuild](https://keith.github.io/xcode-man-pages/pkgbuild.1.html)
and [productbuild](https://keith.github.io/xcode-man-pages/productbuild.1.html).


## Installed GUI startup observation

The next package fixture launches the installed GUI as the ordinary console user,
with its default renderer configuration, and observes only a stable, visible,
normal-layer window owned by that exact child process. A successful `--build-info`
process with no window must be rejected by the same observer. The native SDK
compile check verifies the ctypes sizes/constants before this test runs. No screen
capture, accessibility input, permission override or helper setup is requested.

Only the retained child is terminated and reaped after this idle observation. An
unknown child exit prevents package removal; the disposable VM is then discarded.
The fixture rechecks that managed helper setup remains unregistered. Both Intel
and ARM startup observations passed at `6c4b6f9` in
[run 52751825452](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52751825452);
their artifact digests were verified before parsing the reports. The observed
native windows were 860 by 788 on Intel and 860 by 681 on ARM. Even a passing window observation does not establish
rendered pixels, interactive controls, normal window closing, Finder launch,
Service Management approval or card operations.


The window observation uses Apple's
[window metadata API](https://developer.apple.com/documentation/coregraphics/cgwindowlistcopywindowinfo(_:_:)),
filtering the [owner PID](https://developer.apple.com/documentation/coregraphics/kcgwindowownerpid)
before retaining bounds. A missing GUI security session is an unavailable
qualification environment, not evidence of a product failure. Window metadata
alone is not a rendered-content assertion.

The follow-up fixture requests a normal application quit through
[`NSRunningApplication.terminate`](https://developer.apple.com/documentation/appkit/nsrunningapplication/terminate()).
It requires the fixed protected executable, the observer's direct child and the
same kernel process-start identity before sending the request. Request acceptance
is insufficient: the retained child must actually exit with status zero. Refusal,
timeout or a failed exit fails the observation; forced cleanup cannot qualify it.
The observer rejects its own PID as a non-child control. No Accessibility input,
AppleScript, activation, account change or helper setup is involved. Both native
architectures passed this stage at `ae9c00e` in
[run 52759814898](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52759814898).
The artifact digests were verified before parsing their reports; both recorded
normal quit, actual owned-child exit and complete owned package cleanup.
Normal application quit
also does not establish clicking the window's close control or a busy-operation
close/cancellation flow.

Both architectures repeated the installed debug-package window, normal-quit and
owned-cleanup observations for application candidate `3df07a8` in
[run 52821294803](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52821294803).
The reports identify each exact installed package; these differ from packages
constructed in the main software job. The release-mode lifecycle workflow now
retains the exact successfully tested package alongside its matching report and
lifecycle result. Release-mode installation, payload verification, native-window
startup, normal application quit and owned cleanup passed on both architectures
at `924746b` in [run 52827498695](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52827498695).
Each retained package hash matches its successful installed lifecycle report.
These unsigned development packages do not qualify Finder launch, interactive
controls, normal consent, managed registration or card operations. See the [candidate checkpoint](platform-release-plan.md#current-candidate-checkpoint)
for the remaining integration and external gates.

A further installed-helper rejection control is prepared on the dedicated
`native-macos-source-layout-approved` branch. It supplies a tiny, independently
verified valid XZ stream whose sector-aligned content has no MBR/GPT, and requires
a layout-specific terminal failure before native admission. This preserves the
existing fixed absent targets, credential lifetime, protected namespace checks,
terminal acknowledgement and cleanup. It adds no storage operation or release
qualification; native results are pending.

The first Intel run of that control failed its expected-error check: the 64 KiB
expanded fixture hit the existing 8 MiB minimum before reaching the MBR check.
That was a harness assumption, with no admitted card. The fixture now expands
to exactly 8 MiB (1,356 compressed bytes); both sizes have been checked through
the retained packaged inspector, which returns the short-image and missing-MBR
errors respectively. The production size floor and parser are unchanged. The
corrected native result remains pending.

The corrected `5ae0311` candidate passed the Intel installed-helper job in
[run 52889314339](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52889314339).
Its exact reports confirm layout-specific rejection, terminal acknowledgement,
owned helper completion, fixture-right cleanup, no staging leftovers and removal
of the owned namespace. The native report explicitly records no host block-device
opens and no ordinary-user consent or GUI-controller qualification. Apple Silicon
remains pending on this candidate; the result must not be generalized to it.

The Apple Silicon installed-helper job subsequently passed on that same
`5ae0311` candidate in the same run. Its exact reports independently confirm
the same layout rejection, terminal completion and owned cleanup checks with
no host block-device opens. Both Mac architectures now pass this narrow test;
ordinary consent, GUI card transactions and physical hardware remain separate
gates.
