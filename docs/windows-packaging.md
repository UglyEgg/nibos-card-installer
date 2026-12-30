# Windows development package

The build-only packaging stage targets Windows x64. It assembles an **unsigned
development MSI**, not a release-qualified installer. Native card actions remain
disabled until the full installed-operation gates pass. A package build cannot
establish standard-user consent, a physical reader or handheld boot.

The MSI places the standalone GUI, isolated helper and GPL license under the
native `ProgramFiles64Folder/nibOS Card Installer` default location. This matches
the fixed helper path resolved through the Windows known-folder API. The app
continues checking ownership, ACLs, reparse points and retained identity before
launching the helper. The package does not weaken directory permissions, register
a service, run a custom action or start either application. A Start menu shortcut
uses the GUI file's MSI advertised entry point, with no per-user registry marker.
Package installation needs administrator authorization to
write Program Files; each card operation has its separate helper authorization.

The GUI explicitly embeds `asInvoker` with `uiAccess=false`. Assembly extracts
the actual PE manifest with the Windows SDK and rejects a missing, elevated or
ambiguous execution-level declaration. This is a manifest check, not a test of
the ordinary-user desktop or UAC dialog. Both binaries must be x64 PE32+ GUI-subsystem executables, report
the matching version and use a static CRT; the builder rejects development
self-helper builds. `standalone-core` statically links the XZ dependency.

Use native Windows build tools, preinstalled WiX 3 and the Windows SDK:

```powershell
$env:RUSTFLAGS = '-C target-feature=+crt-static'
cargo build --release --locked --target x86_64-pc-windows-msvc --features standalone-core --bin nibos-card-installer
cargo build --release --locked --target x86_64-pc-windows-msvc --manifest-path crates/native-helper/Cargo.toml
python tools/build_windows_package.py --gui target/x86_64-pc-windows-msvc/release/nibos-card-installer.exe --helper crates/native-helper/target/x86_64-pc-windows-msvc/release/nibos-card-helper.exe --output out/windows-package --wix-bin "$env:WIX\bin" --mt "<Windows SDK bin>\x64\mt.exe"
```

The output must be a new directory. Assembly works from private staging copies,
runs only the fixed read-only identity commands, and publishes the completed MSI
and a checksum report after successful compiler/linker validation. Existing
output is never replaced. Builds perform no installation, elevation or media I/O.
The CI artifact is a development test artifact; there is no GitHub Release action.

The upgrade family has a fixed identifier. MSI authoring blocks downgrades, and a different
package at the same three-part version must first be uninstalled. This avoids
silently replacing one development candidate with another under the same version.
Future version upgrades remove the old installation inside the MSI transaction
so Windows Installer can restore it if installation fails. The owned-runner install/remove result below qualifies that narrow lifecycle.
Repair, version upgrades and upgrade rollback remain unqualified. Code signing, a polished setup UI and supported Windows
desktop baselines remain release gates.

The native build at `4af5435` passed in
[run 52726056706](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52726056706).
The actual x64 release binaries passed the PE/subsystem, embedded manifest,
version/static-CRT checks and WiX validation. The resulting MSI and its checksum
report were independently downloaded and checked against the workflow artifact
digest. This proves package construction; no installation, upgrade, removal,
ordinary-user consent or physical reader was tested by that job.

References: [WiX package scope](https://docs.firegiant.com/wix3/xsd/wix/package/),
[transactional upgrades](https://docs.firegiant.com/wix3/xsd/wix/majorupgrade/),
and [MSVC UAC manifest settings](https://learn.microsoft.com/en-us/cpp/build/reference/manifestuac-embeds-uac-information-in-manifest).

## Separately approved installed-package fixture

The owned-helper lifecycle workflow also has a Windows MSI job on its existing
approved branches. Ordinary development pushes still build packages without
installing them. The fixture requires an administrator on a disposable hosted
Windows x64 runner, absent application and common Start menu directories, and no
registered member of this MSI upgrade family. It accepts no caller-selected MSI,
installation directory or product identifier. It verifies the current candidate's
package/payload hashes and reads the exact product identity through Windows
Installer's read-only database API before installation.

A quiet, reboot-suppressed install is followed by exact payload hashes, installed
read-only version commands, the production helper's ownership/ACL/reparse/identity
checks, and native resolution of the advertised shortcut to the installed GUI.
The trust inspector neither launches the helper nor opens a card. Cleanup uses
Windows Installer's uninstall for that exact product only, after rechecking the
owned inventory. Changed, missing, extra or aliased files cause refusal rather
than recursive deletion. A timed-out installer has unknown completion and is
never raced with an uninstall or blindly retried. Successful cleanup requires
both owned directories and the upgrade-family registration to be absent.

This fixture passed for candidate `723446f` in
[run 52739559310](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52739559310).
The installed payload, production helper trust, native advertised shortcut target
and uninstall checks passed. The downloaded report was checked against the
workflow artifact digest before parsing. It does not qualify standard-user UAC,
interactive shortcut launch, repair, version upgrade/rollback, signing, physical
readers or complete card transactions. Its local regression tests exercise guard,
inventory and unknown-completion failures without running Windows Installer.

The next owned-runner maintenance stage builds a second MSI with the same version
and payload but a distinct product identity. While the first is installed, the
peer must fail with the specific same-version launch condition, remain
unregistered and leave the existing payload identities unchanged. An unrelated
installer error is not accepted as this proof.

The fixture then removes only its verified owned `LICENSE.txt` component and
requests native MSI repair. Complete payload hashes, production helper trust and
the advertised shortcut are checked again before uninstall. Each installer call
has its own completion state: an uncertain peer or repair transaction prohibits
concurrent cleanup even after a prior successful install. This maintenance stage passed for `976b4a1` in
[run 52745360755](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52745360755),
including exact peer refusal, verified license repair, repeated production helper
trust checks and clean uninstall. The artifact digest was verified before its
report was parsed. It does not establish a version upgrade or rollback.

The next startup stage observes the installed GUI from the same owned MSI fixture.
The administrator test driver uses its own
[limited linked token](https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-token_linked_token),
without changing accounts, UAC or machine policy. An already unelevated driver
can use its own token. An elevated driver must have a split token, and the linked
token must have the native limited type. The driver duplicates that token with
the primary-token launch rights and checks `TokenElevation` on both it and the actual suspended
child before resuming that child. The production GUI's privilege guard remains
active. A host that cannot supply this token or a desktop session does not pass.
When the observer already runs as a standard user, child creation uses ordinary
`CreateProcessW` with inherited identity, avoiding an unnecessary impersonation
privilege requirement. The administrator/limited-linked-token route retains
`CreateProcessWithTokenW`. Both routes inspect the actual suspended child.
The follow-up observer also requires the current window station's native
`WSF_VISIBLE` flag: a window on an invisible service desktop is insufficient.
This read-only check never switches stations or changes desktop permissions.

The fixed installed executable is held against writes/deletion. The observer
requires a stable visible window belonging to its retained child process, a
bounded event-loop response and successful exit after normal `WM_CLOSE`. A
successful `--build-info` invocation without a window is the negative control.
Only the observer's retained child handles can be terminated; an unknown worker
or child outcome prohibits concurrent MSI uninstall. No window titles, screenshots,
other processes' tokens, helper launch or card access are used. These are pending
hosted observations, not evidence of ordinary-user UAC, rendered content,
interactive controls, shortcut launch or physical-reader qualification.

The initial `bb55b3c` attempt in
[run 52758132959](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52758132959)
failed the elevation guard before GUI code could run. The SAFER restriction used
by that fixture did not establish a launch path accepted by the elevation check.
That attempt is not a GUI defect or a startup pass. The linked-token replacement
has a read-only host preflight before the expensive GUI build or MSI installation;
an elevated host without a limited linked token remains unqualified. Failure
diagnostics distinguish input-token checks from the actual suspended child check.

The replacement `5770b8f` preflight in
[run 52761816529](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52761816529)
observed an elevated default-type token with no split limited token on that
runner. It stopped before building or installing the GUI. Its tooling and native
worker tests passed; this is a host qualification limitation, not a GUI startup
pass. Standard-user GUI testing needs an actual standard-user context. Existing
account or UAC-policy changes and a privilege-guard bypass are not part of this fixture.

## Separately approved standard-user preflight

The optional `native-standard-user.yml` workflow tests the actual normal-user
context before an expensive installed GUI run. It creates exactly one new local
standard account/profile on a disposable Windows 2022 VM, verifies built-in
Users-only membership, logs on with a random memory-held password, and clears
the password buffer. It binds the suspended child to the new SID and native
unelevated token before resuming it. The native window-station preflight runs
under that account with a minimal user environment and no workflow credentials.
The retained child is the native observer itself, with no interpreter trampoline.
It writes a bounded exclusive receipt carrying its own PID and the parent's
nonce; the parent obtains the SID and exit status from the kernel process handle.
No existing account, UAC rule or system authorization policy is modified.

This workflow requires either its explicit default-false dispatch approval or a
deliberate push to `native-windows-standard-user-approved`; normal development
pushes cannot create accounts. It runs only harmless guard/cleanup tests and the
small native worker before that mutation. Account and profile cleanup require a
settled exact process, the original SID, registry mapping and profile-directory
identity, followed by observed hive unload, native profile deletion and exact
account removal. Shared account/profile namespace snapshots must agree after
cleanup. Unknown completion or identity prevents deletion; the disposable VM is
left for runner disposal. No guessed-path recursive removal is used.
The current runner's visible-station observation must pass before account APIs
are reached, independently of whether its administrator token is split. A
service-only desktop cannot qualify a visible GUI through a different account.

The first stage is prepared, not yet qualified. A passing host preflight would
establish a usable actual standard-user context, not installed GUI startup,
user-facing consent, any card operation or hardware qualification. Production
GUI privilege checks and native card-operation gates remain unchanged.

The runner has passed the parent visible-station gate, profile creation and the
actual suspended-child SID/elevation checks, but its resumed observer has timed
out without a receipt. Removing the interpreter and console did not resolve that
failure. The next diagnostic records a fixed, bounded sequence of startup stages
in the new user's own temporary directory. On timeout the parent reports only
the last complete recognized stage, or its absence; it never exports arbitrary
file contents. These markers distinguish application entry, token inspection,
host observation and receipt synchronization. They are diagnostics only and
cannot authorize cleanup, count as a receipt or qualify a GUI. No desktop ACL,
UAC policy or token restrictions are relaxed to obtain a passing result.
The first marker diagnostic returned no marker. A fixed `System32/cmd.exe /d /c
exit 0` control now uses the same newly owned account, native launch API,
suspended-child SID/elevation check, minimal environment and creation flags
before launching the observer. It neither runs an input script nor tests a GUI.
A timed-out system control prevents observer startup and account cleanup, leaving
the disposable VM for teardown. This is a comparison to locate the startup
failure, not an alternate authorization or installer execution path.
That system-command control passed, while the observer still returned no startup
marker. The observer was built with a dynamic CRT, unlike the shipped static-CRT
packages. The next run retains both import lists using the installed Visual C++
dependency inspector, then tests and launches the observer with the same static
CRT contract. A build-info check rejects a mismatched executable before account
creation. This removes a build-parity difference; it is not yet evidence that
the runtime difference caused the hang. The earlier failures remain failures.
The static observer also timed out before its first marker, with the fixed OS
command still completing. The next observation opens the exact compiled
observer for read/execute under only the newly owned user's native logon, then
reverts the thread before any further launch or privileged cleanup. It changes
no ACL and reports only success or a numeric status. Denied access prevents
observer launch; failure to restore the original thread context prevents account
cleanup. This separates artifact-path access from loader/runtime hypotheses.
That read/execute check passed. Read-only checks now also open the current
station and desktop under the new user's logon, without switching either object
or changing its permissions. The required access is checked again after native
process creation, while the exact child is still suspended, so native inherited
permission setup gets a chance to complete. Missing interactive-object access
prevents resume; it cannot be mistaken for a later observer startup failure.
