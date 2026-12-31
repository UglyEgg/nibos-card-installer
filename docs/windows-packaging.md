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

The optional `native-standard-user.yml` workflow creates exactly one fresh local
standard account/profile on a disposable Windows 2022 VM. It verifies Users-only
membership, uses a memory-held random password with buffer clearing, and binds
the suspended test child to the new SID and an unelevated native token. The
static-CRT observer uses a minimal user environment without workflow credentials.
Its bounded receipt is matched to the retained kernel process and the parent's
nonce. Existing accounts, UAC rules and security policies are unchanged.

The workflow requires an explicit default-false dispatch input or a deliberate
push to its separately approved branch. Ordinary development checks create no
accounts. Guard tests and a metadata-only host station check precede account
creation. Read/execute and effective station/desktop access are checked under the
new user's logon, including after native creation and before child resume.
Temporary impersonation must revert successfully before further privileged work.
These checks open only the current interactive objects and do not switch them or
change their permissions.

Cleanup requires a settled exact child, the original SID, registry mapping and
profile-directory identity, observed hive unload, native profile/account removal
and unchanged shared namespaces. Unknown completion or identity prevents cleanup;
the disposable VM is left for teardown. No foreign process or guessed path is
removed.

The account-only hosted preflight denies the new user access to its station and
desktop, so that preflight does not qualify a standard-user GUI. The guard stops
the suspended child before resume. A proper interactive Windows session or a
separately authorized, bounded test-only permission change remains necessary.
The first stage does not itself qualify installed GUI startup, event-loop
behavior, ordinary UAC consent, interactive controls or card operations. Native
card-operation gates stay disabled pending their required integration gates.

The account-only query diagnostic found matching caller, original logon-token
and suspended-child session IDs. This rejects a session mismatch as the cause;
it does not establish desktop access. The existing access guard still refuses
to resume the observer. No desktop permission or production privilege-guard
change was made, and repeated account creation is not a substitute for a usable
interactive test session.


A separate desktop-access opt-in is now prepared for disposable-runner testing.
It adds one non-inheriting allow entry for only the new token's native logon SID,
with fixed station and desktop masks. Existing access-entry bytes and order,
owner/group and descriptor control must remain unchanged. The caller must retain
the current visible WinSta0/Default objects. The actual suspended child's logon
SID is checked before resume. After all owned children settle, restoration
requires an exact match to the observed post-grant state; foreign changes or
unknown completion prevent rollback and account cleanup.

This is a test-context adjustment, not a shipped permission change. It uses a
separate default-false dispatch input or the explicitly approved
`native-windows-desktop-access-approved` branch. The account-only branch does
not opt into it. Pure planning/rejection/restoration controls passed locally. Native descriptor
and effective-access checks passed after the scoped grant, but the complete
standard-user startup and cleanup stage remains unqualified. No product privilege guard is bypassed, and
GUI startup would still leave normal UAC consent and card operations unqualified.


The subsequent native comparison at `a322a56` in
[run 52865893912](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52865893912)
completed its kernel-only C control and exact marker. A control adding User32
stalled before its marker, as the Rust observer had done earlier. Read/execute
and basic window-object access checks succeeded. Read-only diagnostics recorded
no Win32k-disable flag, child integrity RID 8192 and object integrity RID 4096;
the fresh logon was denied `READ_CONTROL` on both objects.

These facts narrow the test-environment startup problem; they do not identify
its root cause or establish that more read access would fix it. No mitigation,
integrity label or broader permission was changed. Unknown child completion
correctly prevented permission restoration and account cleanup. The installed
GUI stage remains held pending usable standard-user startup and confirmed cleanup.

The separately approved read-security comparison at `f543646` in
[run 52873588242](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52873588242)
added only `READ_CONTROL` to the fresh logon SID's existing entries. Both native
read-security checks then passed. The kernel-only control completed, while the
User32 control still timed out without a marker. The extra read bit alone did
not resolve the startup problem. No later control or installed GUI ran, and
unknown child state again prevented descriptor restoration and account cleanup.
The next fixed control imports only Kernel32 and records bounded, flushed stages
around explicitly loading the system copy of User32. Its stage labels are
diagnostics, never completion receipts or cleanup authority; no further access
rights, policy or process-creation changes are included.

The explicit-load control subsequently reached its pre-load marker and returned
promptly. A follow-up preserving the actual `GetLastError` value at `ae1bb68` in
[run 52875538130](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52875538130)
reported error 1114. Microsoft defines this as
[`ERROR_DLL_INIT_FAILED`](https://learn.microsoft.com/en-us/windows/win32/debug/system-error-codes--1000-1299-):
a DLL initialization routine failed. This occurs before the installer GUI runs.
It narrows the native test-context failure but does not identify its cause.
The later installed-GUI stage remains held; no additional permissions have been
granted beyond the separately approved read-security bit.

A subsequent read-only context probe confirmed the owned profile hive is loaded
and the child is not an AppContainer, while the load still returned 1114. Its
historical-filter query returned one byte rather than the documented DWORD; the
fixture records that raw response and leaves its interpretation unqualified.

A diagnostic at `0f8f46e` in
[run 52880906118](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52880906118)
passed the native SDK layout check, but `CreateProcessWithTokenW` rejected its
debug-launch flags with status 87 before event capture. No debugger lifetime or
event behavior was qualified. That unsupported path was removed from the active
fixture; its source and result remain in history.

The next diagnostic uses an observer inside the existing loader control with
the original launch flags. It records at most 16 numeric exception observations,
allocates no memory and performs no I/O in its callback, and always continues
normal exception handling. Controlled exceptions before and after loading check
that the observer sees events without consuming them. Observations and partial
snapshots are diagnostic only; they cannot authorize cleanup or establish the
absence of access failures. No attach API, new process API, registry debugging
configuration, external debugger or privilege adjustment is involved. Unexpected
child identity keeps cleanup unsafe even after a never-resumed child is stopped.

The in-process observer at `cab612a` in
[run 52884715361](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52884715361)
compiled and ran. It captured both known test exceptions, which normal SEH
handling caught, and no exceptions during the load; User32 still returned 1114.
Registration/removal and a complete two-record snapshot were observed. The
initial parser incorrectly required `ExceptionFlags == 0`; Windows supplied
128 for each known exception. The parser now preserves raw flags and tests only
the documented noncontinuable bit, allowing reserved system flags as described
by Microsoft's [EXCEPTION_RECORD contract](https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-exception_record).
Reinterpreting the retained numeric report corrects the sensor result; it does
not rerun native code, establish absence of all access failures, qualify complete
cleanup or resolve GUI startup. No further desktop rights have been added.

The next bounded comparison checks fixed system `win32u.dll` and `gdi32.dll`
loads in separate Kernel32-only control processes before repeating the User32
control. Both keep the existing launch API, flags, fresh-user token and desktop
grant. Names are compiled in and loading is restricted to System32. Actual
system DLL dependency reports are retained separately from the control imports;
a dependency load result does not establish that it can draw a window or that
its dependencies are independent. Unknown child completion stops the sequence
and prevents cleanup. Native results remain pending.

That comparison at `268460f` in
[run 52885889493](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52885889493)
passed its kernel and `win32u.dll` controls, then the separate `gdi32.dll` control
exited with 1114. The later User32 and GUI controls were not launched. The
independently retained system import report lists GDI32 as a User32 dependency.
This narrows the failing graphics initialization path in the fresh-account test
context; it does not identify the failed initialization routine or establish a
missing permission. No further access change is justified by this result alone.

The next comparison adds a GUI-subsystem version of the same fixed GDI32 loader,
using the normal `wWinMain` CRT entry point. Its x64 GUI PE header is checked
before any account is created. The caller's API, creation flags, identity checks,
desktop and permissions stay the same; a successful library load still does not
qualify a window or the installer. A read-only `TokenRestrictedSids` query on the
actual retained child token separately records a bounded group count, with
failed or malformed responses left unknown. This tests the current restricting
list directly rather than interpreting the historical-filter flag. Native
results are pending.

The GUI-subsystem comparison at `0c83359` in
[run 52887069421](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52887069421)
passed native compilation and the independent x64 GUI PE-header check. Kernel
and win32u controls passed, while the GUI-subsystem GDI32 loader still exited
with 1114. Actual child `TokenRestrictedSids` queries succeeded, returning an
empty list (count zero, eight-byte response). This does not establish that every
token property is unrestricted. It leaves the graphics initialization cause
unresolved and supplies no installed GUI or complete cleanup qualification.
No permission or process-launch change followed from this result.

A separately approved station-attribute comparison adds exactly
`WINSTA_WRITEATTRIBUTES` (`0x10`) to the same fresh logon SID's station entry:
station `0x20327` becomes `0x20337`; desktop stays `0x200c7`. It has its own
false-by-default input and `native-windows-station-attributes-approved` branch,
requires all three earlier approval gates and keeps their existing identity,
settlement and exact descriptor-restoration rules. Existing branches do not
opt into this extra bit. The launch API and flags remain unchanged; the held
installed-GUI stage is excluded. Native results are pending, and a permission
hypothesis is not a shipped-app requirement or a release qualification.

The approved station-attribute comparison at `1e123e9` in
[run 52951239589](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52951239589)
confirmed the grant masks `0x20337` and `0x200c7`. The kernel and win32u controls
passed, but the GUI-subsystem GDI32 loader still returned error 1114. This
additional bit alone was insufficient; it does not identify the cause or justify
another permission change. The run produced no successful complete preflight
receipt, so full cleanup and GUI startup remain unqualified. Later controls and
the held installed-GUI stage did not run.
