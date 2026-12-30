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
service activation, Finder launch or Gatekeeper behavior. Those tests remain
pending. Release signing/notarization and the helper setup UX also remain open.

Both native Mac builds at `4af5435` passed in
[run 52726056819](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52726056819),
including native package construction, independent archive expansion, exact
component destinations, signature verification and executable hash checks.
The downloaded artifact digest and package checksum also matched its report.
This records build/audit evidence only; it predates the separate registration-source
guard and does not qualify that guard or any installation/consent/hardware flow.

## Owned package lifecycle fixture

The separately approved disposable helper workflow now includes a package fixture.
Ordinary development pushes still only build/audit packages. The owned fixture
requires a new application namespace, absent Finder launcher and absent component
receipts before installation. It checks the package against this job's actual built
executables, repeats the native payload audit, then uses the standard installer.
It verifies the complete installed inventory, root ownership/modes, signatures,
unprivileged GUI build report and read-only protected-source preflight. It never
registers a managed service, opens a card or requests a user authorization right.

Removal uses only verified, unchanged file identities and exact owned component
receipts. Foreign contents or changed entries fail cleanup; there is no privileged
recursive deletion or modification of shared system ancestors. If the installer
client times out or is killed, its transaction is unknown and no concurrent file
removal is attempted. Such a run fails and leaves the disposable VM to be discarded.

This fixture is implemented but awaits native results. It does not establish a
real Finder launch, ordinary-user consent, managed activation, upgrade rollback
or physical-card qualification. Those remain separate gates.

Native tool references: [pkgbuild](https://keith.github.io/xcode-man-pages/pkgbuild.1.html)
and [productbuild](https://keith.github.io/xcode-man-pages/productbuild.1.html).
