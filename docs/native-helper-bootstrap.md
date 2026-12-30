# macOS managed helper

Status: the actual framework bridge compiled on both Mac architectures. A cold,
unregistered development bundle reports `not_found` on the tested macOS 15 VMs;
this is retained distinctly from `not_registered`, rather than inferred as activation.
The cold bundle check requires a non-active state and disabled card operations.
A separately approved owned-VM check exercises privileged startup without enabling
card operations; its precise scope is recorded below.
Requires macOS 13 or later. The Windows one-shot elevation prototype is described
in [Windows helper trust](windows-helper-trust.md).
Card operations remain disabled on both platforms.

The GUI remains unprivileged. On macOS, Apple's `SMAppService` manages the fixed
app-associated launch daemon. Registration is an explicit setup action subject to
system approval; application startup, inventory and status never register a job.
Registration additionally requires the protected installed app and its matching
code/namespace checks before even querying Service Management for setup. A matching
copy in a writable development directory is insufficient. The same trust owner
is retained and revalidated through the registration call. The Intel owned-code
fixture at `a0cd05f` passed the protected path and a matching writable-copy refusal
in [run 52727441683](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52727441683),
without requesting managed registration. The Apple Silicon check and the later
registration-outcome interface remain pending. Managed registration and
its consent UI remain unqualified. Unregistration retains its existing cleanup path.
The native registration reply distinguishes rejected source, checked completion
and uncertain call/cleanup. Rust rejects unverified or unknown results before
querying service state; an already-enabled service cannot mask those failures.
Only a checked call may report a pending approval alongside its native error code.
SDK exceptions become an uncertain result after retained-owner cleanup, rather
than crossing the Rust FFI boundary.

`--native-helper-registration-preflight` is a read-only CLI check for the installed
app. It verifies protected source/code ownership and returns no registration or
card authority. It neither queries Service Management nor activates a service.
A development copy outside the installed namespace is expected to fail this check.
The bootstrap diagnostic method remains a fixed-size, read-only challenge/response.
It accepts four integers, not paths, files, commands, image data or device identifiers.
The development bundle now selects `--native-operation-service`, which retains
that diagnostic interface and adds the authenticated, one-operation dispatcher.
Assembly does not register it, and native GUI card actions remain disabled.

The client uses the privileged system Mach-service namespace and verifies the
kernel-reported peer UID is root, alongside its fresh 256-bit challenge. A returned
UID alone is not authentication. The daemon refuses to run unprivileged, bounds
active connections to eight, expires each connection after five seconds and exits
after ten idle seconds. Its connection set closes atomically before idle exit.
RPC callbacks own their state and retain no caller buffer pointer after a timeout.
Status and setup first validate the bounded, fixed daemon plist and embedded helper
independently of the system's registration state. A missing or altered resource
rejects before an `SMAppService` query or registration attempt. The first registration
may return an error while recording pending approval; the report preserves that
code alongside `approval_required`. That state does not mean the helper is active.

This proves neither per-operation authorization nor device ownership. The separate
[staged operation service](native-installation.md) implements those boundaries
and has installed source/absent-target rejection evidence. The packaged service
now selects that entry, with managed activation and full-operation qualification
still pending. Registration or a successful root
probe cannot convert inventory observations into card authority. The existing
same-user file session and Linux helper protocol retain their prior meanings.

## Development bundle

On a native Mac, build the two binaries and assemble a new bundle:

```sh
cargo build --locked --features standalone-core --bin nibos-card-installer
cargo build --locked --manifest-path crates/native-helper/Cargo.toml
python3 tools/build_macos_bootstrap.py --output out/macos-bootstrap/nibos-card-installer.app
out/macos-bootstrap/nibos-card-installer.app/Contents/MacOS/nibos-card-installer --native-helper-status
```

The builder validates native architecture, rejects non-system dynamic dependencies,
embeds the fixed daemon plist, and ad-hoc
signs and verifies its own staging bundle, and refuses to replace existing output.
It performs no service activation or administrator action. The executable
dependency audit permits only system libraries/frameworks. This is not a
distributable Mac package, Developer ID signature, notarization or release qualification.

Explicit CLI setup commands are `--register-native-helper` and
`--unregister-native-helper`; `--probe-native-helper` checks an already available
root service. These require the matching app bundle and an unprivileged caller.
Ordinary CI makes no registration request or root-service connection. Do not run setup on an
owner's machine as part of a build or a status check.

CI first compiles the actual Objective-C framework bridge and tests rejection of
unbundled/invalid probe access, with no registration. The full native build then
assembles the real app/helper binaries and checks unregistered status and the
separate bootstrap version. A separately approved VM job now covers temporary installation, root peer probes,
idle exit, restart and cleanup. Managed registration, system approval and hostile-client
behavior remain separate qualification gates. An
owned-media approval does not itself authorize installing this service. The
opt-in helper lifecycle job requires its own operator approval.

Apple references: [SMAppService](https://developer.apple.com/documentation/servicemanagement/smappservice)
and [registration approval](https://developer.apple.com/documentation/servicemanagement/smappservice/register()).

## Separate helper build and pending VM lifecycle check

The shipped native helper has its own minimal crate, `crates/native-helper`.
It shares the actual platform entry points with the app but links no Slint UI.
On Windows, build it with `RUSTFLAGS="-C target-feature=+crt-static"` and
`--target x86_64-pc-windows-msvc`. Its version report must confirm the static CRT
before the launcher can request elevation. The packaged Mac job selects its
operation entry; neither app launch nor bundle assembly activates it.
Both native helpers implement the staged bounded
[installation dispatcher](native-installation.md); native desktop card actions are
still disabled pending full qualification. Bootstrap success alone
does not establish that either platform can install a card.

`tools/native/helper_install_probe.py` and the opt-in
`native-helper-install-approved` workflow implement the separately approved disposable-VM check.
They are not activated by ordinary development pushes. Separate approval is
required before temporarily installing an owned helper and exercising privileged
startup. The Mac check uses a temporary launchd job to test root-peer IPC, idle
exit, restart and cleanup; it does not qualify SMAppService registration or its
approval UI. The Windows check verifies the retained launched process and exit
from the hosted administrator account; it does not qualify standard-user consent,
alternate administrator credentials or cancellation of the UAC dialog. Neither
check opens any device. A success report requires cleanup to finish.

## Recorded owned-VM lifecycle check

[Run 48698620062](https://github.com/UglyEgg/nibos-card-installer/actions/runs/48698620062)
passed on Apple silicon macOS, Intel macOS and Windows at candidate
`6fee0ba70fdd748a8442598c3b0283dd1458284f`. Both Mac jobs built the actual
app and isolated helper, verified their ad-hoc development bundle, installed an
owned temporary system launchd job and ran the actual app's root-peer probe as
the ordinary runner user. They observed a clean idle exit, successfully probed a
fresh launch and removed their owned job/files before publishing success.
Physical operations stayed disabled; no physical device was opened.

This tests direct launchd installation in a disposable VM. The production
SMAppService registration/approval UI, durable app installation and ordinary-user
setup still need qualification. The development bundle is not a standalone
signed/notarized distribution. Physical card admission, operations and USB behavior
remain unimplemented or unqualified as described in the portability plan.

The development bundle is signed with hardened-runtime options, without
entitlements. The GUI's `standalone-core` build links xz statically; the isolated
helper already selects this feature. Assembly inspects both executables with
`otool -L` and rejects Homebrew, relative loader paths and unknown dependency
reports. This is a build boundary, not notarization or distribution qualification.
The [installed-code policy](macos-namespace.md) additionally needs protected
installation, signature/role verification and authenticated operation integration.

## Authenticated read-only handshake (under native qualification)

`--probe-authenticated-native-helper` is a separate read-only command. It requires
the protected installed pair and verifies the running controller against its
installed exact code pin. It installs the helper's exact code requirement on a
fresh XPC connection before resume, checks the returned nonce and kernel root
UID, then revalidates and closes its retained trust holder. Native callbacks do
not own caller buffer pointers or touch a closed trust holder after timeout.
There is no fallback from this command to the legacy probe.

The helper exposes the authenticated method only when its own running code
matches the protected installed helper. It applies the controller's exact peer
requirement before resuming an accepted connection, additionally checks non-root
caller UID and revalidates retained trust before replying. Its metadata holder is
serialized. A missing or untrusted installation exposes only the original harmless
nonce diagnostic; that interface cannot acquire operation authority. The verified
exporter also retains the legacy read-only method for matching existing clients.

The owned installed-code job temporarily bootstraps only its harmless signed
helper fixture on an otherwise absent fixed service label. A matching installed
controller must complete the handshake before and after an independent sender
tries it. That sender is runtime-signed with the same identifier but different
code: it bypasses client-side checks and must observe an explicit XPC error or
invalidation, with no reply. Timeout is a test failure. The owned job is unloaded
before identity/content-checked file cleanup; no existing service is replaced.

This is an authenticated diagnostic, not an installation operation owner. No
Authorization Services form, source stream, media, write, backup or eject request
is accepted. The probe's existing five-second timeout and idle lifetime cannot be
used for a writer. Grant binding, one-operation admission, owned stream transfer
and retaining cleanup through connection loss remain required before card actions.

## Explicit Mac GUI setup

The Mac Card & setup page now has **Enable card helper…** and a separate
**Check helper status** action. Creating the window, switching pages and card
discovery make no setup request. Enable calls the same protected-source native
registration path as the CLI. Status checks never register or launch a helper.
The app remains unprivileged and locks other operations while either action is
running. Each action clears the previous erase confirmation and review approval.

Pending approval directs the user to Login Items in System Settings. An enabled
service is shown as setup state only; it does not enable native card operations.
A failed or uncertain request disables repeated Enable clicks until an explicit
status check. The macOS native card gate remains disabled in this development
build. This view has event-driven regression coverage with inert callbacks;
real macOS Service Management approval and complete native card transactions
remain separate qualification gates. The controls are absent on Linux and Windows.
