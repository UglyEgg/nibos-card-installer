# Windows installed-helper trust

Status: read-only trust checks and the installed one-shot launcher passed on a
disposable Windows runner. This covers an administrator-hosted test account, not
standard-user UAC consent or alternate administrator credentials. Card operations
remain disabled.

`platform::windows_helper_trust::InstalledHelper` resolves the configured native
Program Files folder through the Windows known-folder API and selects the fixed
`nibOS Card Installer/nibos-card-helper.exe` location. Caller paths and process
environment variables do not select an executable. Every existing path component
must have a trusted owner and DACL and contain no reparse point.

Trusted administrative principals are SYSTEM, Builtin Administrators and the local
TrustedInstaller service, resolved through Windows APIs. Untrusted grants that can
modify an executable, delete/replace a protected child, alter attributes/security or
change ownership reject. Rights to add a new sibling directory are evaluated
separately from rights to replace the existing checked child. Unknown allow-entry
semantics reject. Denies never grant access; the check conservatively rejects a
dangerous untrusted allow even when another entry might deny it. Managed ACL layouts
may therefore require additional qualification.

The final executable stays open read-only without write/delete sharing. The claim
records the native volume serial and 128-bit file ID, rechecks the complete path,
and compares the current opened object with the retained one. Any failed recheck
invalidates the claim permanently. The path is exposed only after revalidation;
the object has no clone, serialization, arbitrary-path constructor or handle export.

This establishes filesystem control and object binding, not publisher identity,
runtime dependency safety, successful elevation or permission to access a card.
The launcher retains this object through native process launch, compares the
OS-returned process image with its native file identity, and requires that child
to exit successfully. The bootstrap probe has no card dispatcher. The separate
[staged operation controller](native-installation.md) authenticates its returned
process and bounded channel and retains the same owner through cleanup.
Standard-user UAC with alternate administrator credentials remains unqualified.
Installation, standard-user UAC behavior and device
admission remain separate qualification steps.

The isolated native-worker test crate compiles this actual app module. Tests read
security metadata for an existing Windows executable, reject user-owned paths,
check different-object/sticky invalidation, exercise real Windows-parsed ACLs, and
challenge known-folder resolution in a fresh child with changed environment
variables. They use ordinary temporary files and no administrative mutations.
Hosted-account metadata results do not establish a standard-user elevation flow.

References: [known folders](https://learn.microsoft.com/en-us/windows/win32/api/shlobj_core/nf-shlobj_core-shgetknownfolderpath),
[file and directory rights](https://learn.microsoft.com/en-us/windows/win32/fileio/file-access-rights-constants),
[UAC launch](https://learn.microsoft.com/en-us/windows/win32/api/shellapi/ns-shellapi-shellexecuteinfow).

## Explicit no-op launch

`--probe-native-helper` requires an unprivileged GUI caller. It checks the fixed
installed helper's bounded version report before UAC, requires its isolated static
CRT build, then invokes `ShellExecuteExW` with `runas`, a fixed argument and a
retained process handle. It does not construct shell commands or accept helper
paths. Cancellation reported by Windows remains cancellation. The child checks its elevated token and waits on a fresh, protected Windows event
while its controller verifies the live process image. The controller then releases
it to exit. The event name is a system-random 256-bit nonce; it carries no file,
device or operation request. Existing events are refused, event handles are not
inherited, and the child's wait expires after 15 seconds. The event gives the owner
control and SYSTEM/administrators wait access. It cannot authorize card access.

This live gate addresses a native test finding: querying an already exited Windows
process image can fail even with its process handle retained. A sleep would leave
the verification race. The controller verifies before signaling the gate instead.

The launcher retains both executable and process handles through the bounded wait,
including an identity rejection. It reports a timeout as an unknown outcome and
never kills an unverified elevated process. The consent dialog itself is controlled
by Windows and cannot be interrupted by the application's cancellation token.
An administrative hosted-account test cannot qualify the standard-user UAC flow.

## Recorded installed-helper check

[Owned VM lifecycle run 48698620062](https://github.com/UglyEgg/nibos-card-installer/actions/runs/48698620062)
tests candidate `6fee0ba70fdd748a8442598c3b0283dd1458284f`. The Windows job
created a new protected installation at the fixed native Program Files location,
used the actual launcher core to verify the version/static CRT and OS-returned
child image, required a successful child exit, then removed the owned installation.
Its success report confirms cleanup and disabled physical operations. The desktop
GUI was not elevated or used to write a card.

The focused native suite also checks the live process-image identity, protected
ACLs, environment-independent known folders, incompatible versions, event release,
timeout, collision and namespace rejection. The full-suite fixture explicitly
releases a fixed `cmd` builtin with input; it does not depend on PowerShell startup
or EOF delivery under parallel process load. The fixture is ordinary test code,
not a launcher or command-dispatch fallback.
