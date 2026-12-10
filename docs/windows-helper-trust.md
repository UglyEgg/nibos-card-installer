# Windows installed-helper trust

Status: implemented read-only checks; native qualification is pending. This stage
does not launch a helper, request UAC, install software or enable card operations.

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
The future launcher must retain this object through native process launch and use
the returned process handle to authenticate its IPC peer, including when UAC uses
another administrator account. Installation, standard-user UAC behavior and device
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
