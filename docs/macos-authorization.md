# Mac operation authorization

`platform::macos_authorization` implements scoped Authorization Services reference
ownership. It is not connected to the bootstrap service or GUI card actions yet.
It does not authenticate a caller, choose media or grant a device capability.
An authenticated operation dispatcher and installed application trust policy
remain required before using it for installation, backup or eject.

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
missing right on behalf of the controller. The future dispatcher must bind the
form to its authenticated connection and one admitted operation. An external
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
