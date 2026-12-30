# Mac native media lease

`platform::macos_lease::Lease` composes the native admission components. It is
implemented behind the Mac boundary but is not yet exposed by the installed
helper or GUI. Intel Mac compilation, ordinary native tests, full desktop build
and portable tests passed at `dd7562e` in
[run 52648130861](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52648130861).
The Apple Silicon job was cancelled without qualification. Positive production
admission remains pending. A component test is not a complete installation result.

Preparation checks cancellation, canonical selection and supported capacity,
image space, the separate large-drive acknowledgement and explicit unmount
consent before native work. It then requires helper privilege, freshly compares
Disk Arbitration/IOMedia facts with the selected intent, excludes system and
cross-disk backing, and requires a supported standalone storage layout.
Privilege alone does not authenticate a caller or grant operation authority.

A read-only preparation descriptor must independently match the selected raw
whole-device name, registry identity and capacity. Disk Arbitration claims that
same media and attempts whole-disk unmount without force. Both preparation
descriptor aliases close before the only exclusive data open. Fresh metadata
and backing/layout checks run again before that transition. Busy, changed,
unknown or unsupported targets fail; no alternative device or nonexclusive
fallback is selected.

The retained exclusive data capability is checked before returning a lease.
Data operations retain its binding and claim through flush and cleanup. Later
transaction revalidation repeats identity/system protection but does not reject
the intentional change to partition contents made by the checked installer.
It never reopens or substitutes a target after confirmation or a data failure.
Ordinary explicit release closes data before joining arbitration teardown.
Terminal eject has a separate [exclusive-handle handoff](macos-exclusive-data.md):
only proven exclusive data ownership allows arbitration to end while that handle
remains open for the consuming eject. Preparation
failures attempt release and retain any reported cleanup failure alongside the
primary error.

Arbitration now uses the same cooperative cancellation token as native metadata
and helper preparation. Once data ownership is established, a cancellation
request does not release the claim under a writer still flushing. The shared
transaction adapter uses this lease for revalidation, cleanup synchronization
and explicit release. Read-only backup preparation requests `O_RDONLY` data
access; archive publication remains in the unprivileged application.

Ordinary native tests reject malformed/tiny targets, insufficient image space,
missing large-drive acknowledgement, missing consent and precancellation before
native collection. The owned 64 MiB facts control also requires the actual
production factory to reject that virtual fixture at its capacity gate. There
is no small-card or virtual-device admission exception. Positive factory tests
on real removable readers remain outstanding; those are not authorized by the
current scratch-media goal.

The authenticated Mac operation dispatcher, full image transaction, backup
transport, eject and GUI connection remain separate implementation/qualification
gates. The current managed helper still serves only its harmless read-only
bootstrap probe. Do not add destructive methods to that interface without the
required caller identity and operation authority checks.

The separate [Authorization Services owner](macos-authorization.md) implements
right request, noninteractive helper validation and scoped revocation underneath
that future dispatcher. It is not caller authentication or positive installed
operation qualification, and enables no bootstrap or GUI card action.
