# Mac operation authorization

`platform::macos_authorization` implements scoped Authorization Services reference
ownership. The development bundle selects its authenticated operation service;
native GUI card actions remain disabled pending full qualification.
It does not authenticate a caller, choose media or grant a device capability.
The staged dispatcher and protected installed-code policy described below are
not yet a qualified GUI backend for installation, backup or eject.

After explicit operation review, an unprivileged application worker can request
the fixed `system.privilege.admin` right. The bridge rejects root and unbundled
callers before asking Authorization Services for anything. It requests the actual
right, without partial-right or preauthorization-success shortcuts, and checks
the single returned right before exporting its opaque 32-byte external form.
This fixed right follows the host's authorization policy, including any OS
credential caching; a fresh password prompt on every request is not claimed.
No authorization database rule, account or system policy is changed.

The helper-side claim requires root and can only validate that existing right.
It sets neither interaction nor extension flags: it cannot prompt or grant a
missing right on behalf of the controller. The staged dispatcher binds the form to its authenticated connection and one
admitted operation. An external
form is a bearer credential, not proof of the sender's identity or card consent.
It must never appear in argv, environment variables, files or diagnostics.

Rust owners cannot be cloned, formatted, serialized or sent between threads.
The controller's token storage is wiped on drop; native temporary forms are
cleared after use. Both controller and helper retain their references through
operation cleanup, then explicitly release with rights destruction. Explicit
release errors propagate. Drop provides fallback revocation during early return
or unwinding but cannot report its own failure. This component does not promise
to erase copies made by a future IPC layer; that layer must own their lifetime.

Authorization may wait for an OS dialog. Cancellation first waits for that owned
request to return, then revokes any resulting right before reporting cancellation.
Revocation failure remains an error. It does not claim to dismiss the OS dialog
programmatically. Once card I/O is active, the separate card lease must remain
held until flush and release finish, regardless of authorization lifetime.

The fast native bridge check compiles the real C implementation and tests invalid
arguments, an unbundled request, token-buffer clearing and unprivileged claim
rejection. Those checks neither display a dialog nor request rights. The native
Rust worker tests precancellation and malformed forms against the same bridge.
Positive user authorization, refusal, credential expiry/replay, revocation and
authenticated installed-operation integration still require qualification.
Linux formatting or source-only checks cannot establish those Mac behaviors.

References: Apple's [Authorization Services interface](https://github.com/apple-oss-distributions/Security/blob/main/OSX/libsecurity_authorization/lib/Authorization.h)
and [XPC peer code-signing requirements](https://developer.apple.com/documentation/foundation/nsxpcconnection/setcodesigningrequirement(_:)).

## Staged XPC operation owner

The staged Rust controller verifies the protected installed code before requesting
an OS right. The internal operation bridge transfers only an anonymous socket endpoint after
both peers match the protected installed code and the helper claims the existing
administrator right. The caller must acknowledge ownership of its descriptor
copy before the helper starts I/O. Only one operation may reserve the helper at
a time. This bridge remains staged infrastructure: macOS card actions stay disabled
and managed activation is unqualified. The fixed `--native-operation-service`
helper entry connects the same shared
controller, bounded image upload, independent source inspection, native lease,
write/provision/readback and cleanup protocol used by the Windows adapter. It is
selected by the development launchd plist without activation during assembly.
Elevated source staging uses an
anonymous file in the fixed protected application parent, outside the signed
bundle; it accepts no controller-selected staging path or environment override.

Connection loss signals cooperative cancellation. It does not close a card,
release the right, free the worker or terminate the helper during active I/O.
The worker reports completion after cleanup; only then may its operation slot,
right and resources be released. The five-second bootstrap probe timer does not
apply to a running operation. A fresh or unactivated session expires after
30 seconds; completion waiting has a separate two-hour deadline. A timeout or
lost completion is failure, never permission to retry a destructive operation.

Native ownership tests exercise invalid arguments, late descriptor replies,
pending-session cleanup, cancellation signaling and completion ordering without
requesting a right, registering a service or opening media. These tests do not
qualify a valid grant, an OS consent dialog, descriptor transfer through a live
authorized XPC session, or a physical reader. Those remain separate gates before
enabling the GUI's macOS card actions.

The owned installed-code fixture also exercises a deliberately invalid external
form through the pinned connection. It requires the helper's explicit right
refusal, not a generic connection error or timeout, and repeats the attempt to
check that denial releases its operation slot. Its worker factory aborts if
reached. This negative control requests no right, displays no dialog and cannot
open media; it does not qualify a valid authorized operation.

The next hosted fixture tests a positive descriptor lifecycle using an ephemeral
root-created OS authorization, passed through an anonymous pipe directly to the
pinned test controller. The fixture enables no authorization interaction and
changes no authorization database rule. Forms are not logged, written to a file,
placed in arguments or environment variables, or read into the Python harness;
core dumps are disabled for the fixture processes. The issuer retains its
reference until helper cleanup completes, then explicitly destroys its rights,
including on receiver failure or a bounded timeout.

This fixture replaces only its owned test job with a byte-only worker. It checks
that activation precedes worker I/O, the transferred endpoint exchanges the
expected bytes, successful completion follows descriptor release, and controller
loss requests cooperative cleanup. A running cancellation case remains active
past the bootstrap's five-second timeout. Both cases require refusal of the old
external form after the helper and original issuer references have been released.
The receiver requires an explicit issuer-release notification and issuer pipe EOF
before attempting reuse, matching the production owner’s final reference cleanup.
A root issuer deliberately left alive is not treated as completed cleanup. These assertions passed on the owned Intel macOS runner in
[run 52687779044](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52687779044)
at `99b5eae` on both Intel and Apple Silicon.
This is not a claim about an ordinary user's grant, real card I/O, image
installation or the production Rust worker. The packaged service at that candidate
was the read-only bootstrap. Current development bundles select the operation
service; macOS GUI card actions remain disabled.
