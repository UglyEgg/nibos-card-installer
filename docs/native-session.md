# Native local-session boundary

Status: same-user local IPC and a read-only regular-file session are implemented on
`native-helper-session`. Native service installation, authorization, app identity,
physical-device leases and writing remain unimplemented. This module is not wired
into GUI card operations. Linux helper protocol 1 is unchanged.

The [native helper contract](native-helper-contract.md) remains the intended service
boundary. This stage establishes only a narrower, independently testable part of it.
No command launches an elevated application or accepts a card path.

## Implemented behavior

`platform::native_session::Listener` owns a private endpoint for one connection.
A four-byte version handshake precedes the session. Unix sockets live in an owned
0700 temporary directory with a 0600 socket. Linux uses kernel `SO_PEERCRED`; macOS
uses `getpeereid`. Peers must have the same effective user identity. Wire UID/PID
fields never establish identity. Linux socket creation sets close-on-exec atomically;
Darwin sets it before connecting. Accepted sockets use the standard library's
close-on-exec behavior. Dropping a Unix connection shuts it down before closing,
so an accidental duplicate cannot prolong a normal owner's connection lifetime.
Darwin's separate create/fcntl calls are not an atomic fork barrier; a competing
uncoordinated fork and abrupt owner death can still defer EOF to the absolute
session deadline. This remains a bounded unprivileged proof, not a native-service
lifetime guarantee.

Windows uses a local named pipe with a random 256-bit name, one instance,
`FILE_FLAG_FIRST_PIPE_INSTANCE`, remote-client rejection and a protected user-only
DACL. The client access mask omits `FILE_CREATE_PIPE_INSTANCE`. The client checks
kernel pipe ownership; the server reads the handshake, obtains the client's token
through identification-only impersonation and checks its user SID. It reverts the
thread on every error path; failure to revert terminates the process. It rejects
already-impersonating threads rather than discarding a caller-owned context. Native token
and security-descriptor allocations and handles have scoped owners.

This isolates different ordinary users. It does not distinguish programs running
as the same user or attest the server executable. It does not require a particular
Windows logon session. Delegated handles remain capabilities delegated by an
already trusted principal. This is not authenticated communication with an installed
root/System service; that needs a separate service identity, installation trust,
authorization and active-session policy. Do not reuse the same-user policy as a
privileged production authorization rule.

`serve_review` consumes an already opened `regular_lease::Review`, locks that exact
object and keeps the claim until cleanup. It accepts no input path or device
constructor. Its offer contains version 2, a fresh random lease token and capacity.
The only requests are `check` (identity/capacity) and `release`. A request must have
the exact connection's token and the next sequence number, starting at 1. Unknown
operations/fields, stale sequences, foreign tokens and invalid frames terminate
the session. Release explicitly unlocks the claim and drops its file before sending
its acknowledgement; an unlock failure is an error and receives no successful receipt.

Frames contain a four-byte big-endian length and JSON, capped at 4,096 bytes.
EOF before a frame means abandonment; truncated frames are errors. Read/write and
accept loops use nonblocking I/O and an absolute session deadline, configured
between zero-exclusive and 60 seconds. It is not extended by traffic. Errors make
the framed channel unusable. Timeout, caller death and worker death release the
owned file without reporting successful completion. These are userspace bounds,
not a guarantee that an OS metadata/security syscall or process cleanup cannot
block. This short read-only session deadline is not a future whole-card write timeout.

File locking is not content integrity or a physical-device insertion proof. A
`checked` response only confirms the retained regular-file identity and capacity.
No image, provisioning secret, raw handle, read data or write operation crosses
this proof protocol.

## Software checks and remaining work

`tests/native_session.rs` uses disposable files, private endpoints and unprivileged
child test processes. It exercises the actual native transport, sequence/token
rejection, file contention, caller EOF, process termination, idle expiry and
release acknowledgement. Unix raw-socket cases send partial and oversized frames
through the real boundary. Test readiness/results are published by rename so a
parent cannot mistake a partially written marker for a completed observation.
No test changes host accounts or claims a cross-user denial observation. Windows
pipe DACL and credential error paths still need controlled multi-user qualification.

Native CI must compile and exercise these file/process fixtures on both macOS
architectures and Windows. It must not query host storage or access a raw device.
Passing those checks does not qualify an installed helper, UAC/launchd authorization,
physical USB behavior, native packaging or handheld boot. Service authentication,
verified source transfer, exclusive volume/device claims, media removal and full
write/flush/readback remain required before native GUI card writing can be enabled.

References: [Windows pipe security](https://learn.microsoft.com/en-us/windows/win32/ipc/named-pipe-security-and-access-rights),
[client impersonation](https://learn.microsoft.com/en-us/windows/win32/api/namedpipeapi/nf-namedpipeapi-impersonatenamedpipeclient).
