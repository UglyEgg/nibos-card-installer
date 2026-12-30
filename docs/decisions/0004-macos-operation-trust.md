# Decision 0004: Mac installed-code and operation trust

Status: staged implementation. Scoped Authorization Services ownership and a
[installed namespace, executable holder and native code-pin implementation](../macos-namespace.md)
exist. Hosted protected-payload and exact-peer controls have passed on Intel and
Apple Silicon. The staged authorized operation bridge and shared Rust adapter
are undergoing software qualification. Owned Intel and Apple Silicon fixtures
passed the live root-created authorization/descriptor lifecycle. Actual user
consent and complete native installation still require qualification. The
installed production Rust dispatcher has passed wrong-digest, malformed-XZ and
partial-upload cancellation cases on both architectures; the test controller is
GUI-free and supplies no admissible image, real target or erase confirmation. Desktop card operations remain disabled.

## Trust the installed payload before accepting an operation

The GUI remains an ordinary-user process. An explicit administrator installation
will place the matched application and helper in a protected application bundle
under `/Library/Application Support/io.github.uglyegg.nibos-card-installer/`.
An Applications launcher may point to that bundle. Registration remains managed
by `SMAppService`; launching the application does not silently install a service.
The installer must not change permissions on existing system directories.

The operation service must establish that the fixed installed namespace, code
files and their ancestors are administrator-controlled. Follow directory
descriptors through fixed components; reject symlinks, untrusted ownership,
group/other writes, unsafe ACL grants and unknown protection. Retain the opened
objects and detect namespace replacement before admitting another operation.
An unknown configuration fails with setup guidance. It cannot authorize deriving
an expected peer identity from the caller's writable application directory.

Use Security.framework to validate the installed GUI/helper signatures, exact
identifiers and hardened-runtime configuration. Obtain the installed code-directory
hash from that verified code and create the peer requirement through the native
requirement APIs. Pin the exact installed code, not just a bundle identifier or
publisher name. The running process must itself satisfy its installed counterpart's
requirement before opening an operation connection.

Both ends apply their peer requirement with the public macOS 13+
`NSXPCConnection.setCodeSigningRequirement` API before resuming the connection.
The service also requires an ordinary-user controller; the controller requires
the kernel-reported service UID to be root. A PID, UID, filename or challenge
response alone is insufficient. Code-signing errors refuse the operation.

This installation trust permits testing an ad-hoc signed, administrator-installed
development payload without inventing a signing authority or requiring paid
publisher credentials for local functionality. Ad-hoc signing alone establishes
no publisher trust: the protected installation and verified exact-code pin are
both required. Developer ID signing, notarization, Gatekeeper behavior and public
distribution qualification remain separate release requirements. No certificate,
account or system trust-store changes have been made by this plan.

## Authorize and retain one operation

After the user's explicit card review, the application requests the fixed
administrator right using [Authorization Services](../macos-authorization.md).
Send its external form only over the authenticated connection. The helper checks
the already granted right without interaction or extension, associates it with
that connection and admits one operation at a time. It then independently
validates image, target identity, system backing and the native card lease.
Registration, code identity and the authorization ticket never substitute for
those card checks.

The operation transport may use a fresh anonymous stream transferred over XPC.
Such a stream inherits authority from the authenticated transfer; socketpair peer
credentials alone do not identify the GUI, because the creator may be root.
There must be no public socket pathname, generic command or caller-selected
privileged source path. Use the shared bounded installation stream and controller
for bytes, review, confirmation and receipt exchange.

Keep the authenticated owner and authorization references through cleanup.
Connection loss requests cooperative cancellation; it must not close the card
under an active flush. Completion requires verified readback, card release and
the owned helper/session's successful completion. A lost receipt or contradictory
completion remains unknown/failure. Never automatically retry a write.

An installed payload change prevents new operations on the old session. Existing
operations retain their original resources to finish cleanup; an updater must not
kill a writer or replace its target. Rights destruction and session close prevent
reuse after completion. These behaviors need explicit installed-path tests.

## Qualification before activation

Use the actual production policy in owned-helper lifecycle tests on disposable
Mac runners, with an absent-before-test namespace and ownership/digest-checked
cleanup. Test the correct installed pair, unrelated code, writable and replaced
paths, unsafe ACLs, mismatched versions, lost connection and retained cleanup.
Ordinary tests must neither install the payload nor request authorization.
Do not add a test-only trusted publisher, small-card admission exception or
destructive operation to the harmless bootstrap probe.

Build and qualify the hardened application without user-controlled dynamic
libraries before activating this boundary. Native packaging, managed registration,
actual authorization refusal/cancellation, physical readers, removal and handheld
boot remain distinct gates. Hosted metadata, protocol and 64 MiB media results
do not establish those outcomes.

Reference: Apple's [per-connection code-signing requirements](https://developer.apple.com/documentation/foundation/nsxpcconnection/setcodesigningrequirement(_:)).
