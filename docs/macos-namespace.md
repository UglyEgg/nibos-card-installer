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
