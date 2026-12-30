# Mac installed application namespace

`platform::macos_namespace::InstalledNamespace` holds read-only descriptors for
the fixed installation directory chain ending at
`/Library/Application Support/io.github.uglyegg.nibos-card-installer/nibos-card-installer.app`.
This is a metadata component for the [operation trust plan](decisions/0004-macos-operation-trust.md).
It does not validate executable files, code signatures or callers, and is not
used to enable GUI card actions or add a bootstrap method.

Each directory must be root-owned, lack group/other write bits and have a
successful native metadata/security snapshot. An explicitly absent extended ACL
is allowed; a present ACL must be valid. Retrieval errors remain failures. Deny
entries and read/search grants are allowed;
ACL grants to change data, children, attributes, security or ownership are
rejected. Unknown grant permissions and oversized ACLs also reject. A restrictive
POSIX mode alone cannot conceal an ACL write grant.

The chain is opened through retained parent directory descriptors with no-follow,
directory-only, nonblocking and close-on-exec flags. There is no caller-supplied
path or environment override. Before returning a holder, every object is checked
again. Later revalidation repeats ownership/permission/ACL checks and compares
each parent entry with the still-open directory identity. Replacement, symlinks,
unknown protection or missing components fail; no alternate namespace is tried.
An observed revalidation failure permanently invalidates that holder, even if a
path or permission is later restored. New trust requires a fresh inspection.
An error closes the partial chain before returning. Explicit close reports errors;
drop supplies fallback cleanup. Nothing installs or repairs directories.

The native bridge tests the actual private ACL checker with in-memory ACLs:
empty/read-only/deny cases and each write/ownership grant. It rejects an ordinary
user's temporary directory and exercises null-owner guards. An additional
read-only inspection either validates an already installed namespace or returns
failure without a holder. That observation cannot qualify a successful installer
or a signature policy. Positive administrator-installed ownership, namespace
replacement and signature/peer checks remain separate owned-helper tests.
After warming library state, the test repeats inspection/close 32 times and
independently compares the process's open-descriptor count, covering partial-chain
cleanup on uninstalled hosts without exporting descriptor identities.

The fast Mac bridge workflow also runs ordinary Rust worker tests and strict
lint against the actual native modules. Media tests stay ignored there: no image
is attached, helper installed, authorization requested or card opened.

The separately approved owned-helper workflow adds an empty root-owned namespace
fixture on disposable Mac runners. It refuses an existing installation, checks
positive inspection, adds an ACL write grant while retaining read-only POSIX mode,
and requires rejection. It replaces the directory while a production holder is
open, requires stale detection, restores the original directory and requires the
old holder to remain invalid while fresh inspection succeeds. Cleanup checks
owned identities and uses empty-directory removal, never recursive deletion.
These remain namespace tests: no application payload, signature, authorization,
service or device is supplied by this fixture.

ACL absence is obtained from `fstatx_np` followed by
`filesec_query_property(FILESEC_ACL)`, on the retained descriptor. It is never
inferred by accepting an `acl_get_fd_np` error. Apple's
[ACL retrieval implementation](https://github.com/apple-oss-distributions/Libc/blob/main/posix1e/acl_file.c)
uses the same metadata snapshot and its
[property accessor](https://github.com/apple-oss-distributions/Libc/blob/main/gen/filesec.c)
returns `ENOENT` for an absent property; the convenience API alone cannot
distinguish that case from an unsuccessful metadata lookup.

## Executable payload and native code pins (not activated)

The internal payload holder additionally retains `Contents`, `MacOS`, the two
fixed executable files, `Info.plist`, the fixed service configuration under
`Contents/Library/LaunchDaemons`, and `Contents/_CodeSignature/CodeResources`,
including each directory ancestor. All files must be root-owned, regular and nonempty, with one hard link, no set-ID
bits and no group/other writes or unsafe ACL grants. The two executable roles
additionally require executable permission; metadata files need no execute bit.
Revalidation compares parent entries and retained objects, including size, link
count and nanosecond modification/change timestamps. Any observed change
permanently invalidates the payload holder. No caller selects an executable path.

The native installed-code owner validates both protected executables through
Security.framework, requires their exact role identifiers, hardened runtime and
no entitlements, and obtains each native code-directory hash from the OS. A
requirement combines the fixed identifier with that exact hash. A second build
with the same identifier must fail the retained first-build requirement. Both
signatures are checked across architectures; current packages contain one native
architecture. Running-process self checks and retained native requirement strings
are available internally for the future authenticated XPC owner.

This is not yet connected to registration or card operations. Bootstrap
bundles are not protected installed payloads and cannot satisfy this policy.
The protected installer, native dependency release qualification, authenticated
operation transfer and operation lifetime still require integration. Static signature validation does not establish publisher trust or
prevent an administrator from changing installed code. Protected metadata is
checked before and after validation and again before admitting a new operation.
The future owner must serialize access to its non-thread-safe native holder.

Ordinary native tests validate the real signature checker using local signed
Mach-O fixtures: correct controller/helper, unsigned or unrelated identifier,
missing runtime, debugger entitlement, and another build with the same identifier.
They do not install those fixtures or qualify the positive protected-code factory.
The installed code factory fails on an uninstalled runner without mutation.

A separate job in the approved owned-helper workflow installs only two harmless,
ad-hoc runtime-signed fixture programs in a sealed application bundle into a
previously absent protected tree. The fixture uses the same unprivileged bundle
assembler as the real application. A missing resource seal must fail even with
safe executable ownership and unchanged executable bytes.
It verifies the actual installed-code factory and rejects the unrelated running
test driver as either role. Each installed fixture also runs as an ordinary user,
verifies its own running-code pin and rejects the opposite role. No installed
fixture can request commands or device operations. Unsafe mode, a write ACL with unchanged POSIX mode,
and a symlink to otherwise valid signed code must fail. A retained owner must
reject replacement by an identical signed file with a new inode, and remain
invalid after restoration while a fresh owner succeeds. Cleanup checks created
directory identities and each file's identity/content digest, then removes only
those files and empty directories. Unknown contents fail cleanup rather than
being deleted recursively. The next stage also runs the harmless fixture helper
as an owned root nonce service for the [authenticated handshake](native-helper-bootstrap.md#authenticated-read-only-handshake-under-native-qualification).
It never requests an administrator right, opens a device or qualifies distribution.

`native-installed-code-approved` runs only the two owned installed-code jobs,
within the existing disposable-runner helper-lifecycle scope. This focused branch
avoids rebuilding unrelated GUI/helper and media checks for a code-test diagnostic.
It grants no physical-device or owner-machine installation access, and no
authorization-database changes.

The owned fixture also makes each signed metadata file writable without changing
its bytes. The actual factory must reject that state and succeed after mode
restoration: cryptographic validity alone does not establish protected metadata.

Installed-code tests warm native framework state before independently comparing
OS descriptor counts across 32 repeated successful inspections/releases. Rejected
owned fixtures also repeat 32 times after warmup to expose partial-constructor
leaks. These checks run in the native driver; they do not infer cleanup from a
Rust flag or a fabricated receipt.
