# Decision 0003: native card helper and Flatpak host boundary

Status: prototype implemented and tested with files/private buses; installed-host qualification pending.

## Native/AppImage

The GUI runs as the ordinary user and refuses GUI startup as root. Standard builds invoke
`/usr/bin/pkexec /usr/local/libexec/nibos-card-helper` for the reviewed write/backup operation.
The helper has no GUI or shell-command entry. Its bounded stdin/control/progress contracts
are shared with source regressions. Every installed helper path component must be root-owned,
non-writable by group/others, and not a symlink. Packaging rejects native-component RPATH/RUNPATH;
pkexec's cleaned environment prevents loading user-owned AppImage libraries into the helper.
The policy requires active-session administrator authentication on every invocation; no cached
authorization, setuid bit or GUI-environment exception is added.

The matched helper/broker/policy/service payload ships inside the AppImage for explicit
administrator-controlled setup. Launching an AppImage does not install or elevate its mounted
files. Source developers may opt into `--features dev-self-helper`; it is off by default and
package staging rejects such a build. The broker always uses the fixed installed helper.

Helper/proxy child launches mark all descriptors above stdio close-on-exec, including transient
received descriptors. This requires Linux 5.11+ and fails closed if unsupported. Stdio descriptors
remain the only intended inheritance boundary. This control also prevents a leaked writer end
from hiding controller EOF; it is tested with an explicitly inheritable fixture descriptor.

## Flatpak

The GUI talks only to `io.github.UglyEgg.NibosCardHost1` on the session bus. This name is outside
the GUI's own namespace so its default sandbox ownership permission cannot impersonate the host.
There is no raw-disk, broad host/home filesystem, full-bus, Flatpak development, or host-command
permission. Native helper/proxy selection uses the sandbox marker; portal-selected files stay
inside the client until opened regular-file descriptors are transferred.

The administrator-installed broker runs **unprivileged as the desktop user**. It obtains actual
caller credentials from the bus, accepts only its own user, and retains the caller's unique name.
It provides Version, Inventory, Eject, BeginWrite and BeginBackup. It never accepts a command or
user-supplied authorization identity. Inventory/ejection use the existing unprivileged host code;
write/backup authorization remains in the fixed installed helper through pkexec.

Each operation returns four separate one-way descriptors: cancellation input, data/progress
output, diagnostics output, and completion status. There are no guessable job IDs or cross-caller
cancel methods. EOF/cancel input or loss of the originating bus owner stops the job. Completion
requires the exact helper's successful exit; data EOF alone never means success. The existing GUI
supervisors still require structured write completion and validate backup size/integrity before
publication. One host operation at a time includes preflight, authorization and cleanup.

Write inputs are bounded regular-file descriptors (32 GiB compressed image, 4 MiB checksums).
The broker copies them into a private temporary directory and substitutes its own host paths;
it does not open sandbox path strings. The helper independently validates hashes/layout/target
and binds its private verified snapshot before device access. Normal failure/cancellation removes
the broker's source copies only after helper exit. Flatpak adds one compressed-image temporary
copy on the host to the native helper's compressed snapshot; no expanded image is staged.

## Qualification still required

Private-bus tests use fake helpers and disposable files: real SCM_RIGHTS transfer, nonregular and
oversized requests, helper failure versus EOF, busy/cross-caller rejection, cancellation, control
EOF and bus-owner disappearance. They do not prove native polkit or a real Flatpak installation.
The original duplex-control failure and descriptor-inheritance control are retained privately.

Subsequent owner-approved checks on one Fedora KDE host verified the installed file identities,
ordinary-user service activation, actual root helper authorization and malformed-request refusal.
The uninstalled Flatpak client transferred a synthetic archive through that broker and the
authorized helper rejected its invalid layout before target validation. A subsequent explicit
Cancel denied authorization before verification and cleaned up the broker's source copies.
These are bounded observations on one desktop; no physical device or file-picker portal was exercised.

Before release qualify the installed root-owned files/service activation, active-session polkit
attribution of the D-Bus-activated broker, actual portal descriptor forwarding, sandbox/client
lifecycle, helper version pairing and real write/backup/eject/restore. The policy must not be
broadened to conceal an authorization/activation failure. Supported build/runtime baselines,
dependency licences, package launch/removal, unplug/power-loss and accessibility remain gates.
No native helper, broker, service or polkit file is installed automatically by staging/building.

References: [pkexec environment and action semantics](https://freedesktop.org/software/polkit/docs/latest/pkexec.1.html),
[Flatpak least-privilege guidance](https://docs.flatpak.org/en/latest/sandbox-permissions.html).
