# macOS running-system backing

The read-only `--native-system-protection` diagnostic resolves physical backing
for three fixed paths: `/`, `/System/Volumes/Data`, and `/private/var/vm`.
It performs no device-node open, unmount, authorization or write. The desktop
card backend remains disabled.

The collector obtains bounded property-list projections from the fixed system
`diskutil` executable: the complete disk listing, APFS containers and their full
physical-store lists, and a separate physical-only disk listing. Commands have
cleared environments, bounded output, cancellation and per-query deadlines.
Native `statfs` observations establish the actual backing source for each path;
the VM directory need not be a separate mount.

The resolver matches sealed snapshot sources only to observed APFS volumes,
traverses every store and partition edge, and requires every terminal root to
agree with the physical-only listing. Missing roles, contradictory partition
parentage, physical/synthetic conflicts, unknown or virtual terminal roots,
duplicate identifiers and cyclic/incomplete graphs reject the observation.
CoreStorage, disk-image boot chains and other unsupported backing are not guessed.

`SystemProtection` cannot be deserialized from a report. Its API can say that an
observed whole BSD disk backs these running-system paths. A negative answer is
not eligibility or permission to open any other disk. These sequential metadata
queries are not an atomic snapshot or an insertion lease. Production admission
must still refresh protection, establish transport/removability, bind selected
registry identity and capacity to the opened device, retain claims, prevent
remounting and handle device/daemon loss. Additional system configurations and
roles need qualification; this component does not certify complete admission.

Before a whole-disk unmount, `check_target_backing` additionally requires the
target to appear in the matching physical-only listing and excludes any known
container or volume whose terminal backing includes that disk and another root.
This includes unmounted, non-system APFS pools. An unresolved sibling root is
not treated as harmless. Two stores on the same whole disk remain single-disk
backing. Passing this check is a necessary metadata condition, not complete
eligibility or permission; unsupported storage families and stale observations
remain separate admission concerns.

On Mac:

```sh
nibos-card-installer --native-system-protection
```

The JSON contains a report version, observed path count, protected-disk count and
explicit false flags for physical operations, raw-device access and publication
of host identifiers. It contains no device names, registry IDs or mount paths.
Other OSes reject this command before collection. The hosted read-only smoke
check exercises this app entry point and rejects missing protection or invented
write authority. At `bb84e0b`, the Intel Mac library-runner step passed in
[run 52634750601](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52634750601),
job 162881629097. This establishes native collection/resolution on that hosted
configuration. At `fb7f88a`, the GUI-free runner passed on both Intel and Apple
Silicon in [run 52637180210](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52637180210).
The complete GUI command route remains a separate gate. These are not
physical-reader or admission qualification results.

A small development runner exercises the same library API before CI builds the
complete GUI:

```sh
cargo run --locked --manifest-path crates/native-helper/Cargo.toml --example macos-system-protection
```

This example lives in the GUI-free package so app test dependencies are excluded;
it is not a command exposed by the installed helper.
It accepts no arguments and withholds provider error details that could contain
host identifiers. The later application smoke check separately verifies the
actual command entry point.

Synthetic tests cover a sealed snapshot over a two-store APFS container,
unmounted cross-disk pools, unknown pool siblings, same-disk stores, target
membership, and hostile/missing observations. Those tests and source-only Linux checks are not
native runtime or physical-reader evidence. See the
[three-platform completion plan](platform-release-plan.md) for the remaining gates.

The query formats are documented in the
[diskutil manual](https://keith.github.io/xcode-man-pages/diskutil.8.html).
