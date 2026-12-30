# Disposable native virtual-media test

Status: component runs executed on Windows, Intel Mac and Apple Silicon. The
`abf961f` candidate passed all three jobs in run `52638644117`, including fresh
Mac facts, claim ownership, busy-filesystem rejection and independent Mac backing
verification. Subsequent controls need their own exact-candidate results.
This is a native driver probe, not a product writer
or USB qualification. The normal CI workflow performs only an ABI/compile check;
it does not attach, open or write a device. No physical card or local computer disk
is used by the proposed live test.

The `native-owned-media.yml` workflow is activated only on the dedicated
`native-owned-media-approved` branch after explicit operator approval. Normal
development pushes and PRs cannot trigger native disk I/O. Manual dispatch, where
available, also requires its confirmation input. The dedicated branch must advance
only from a software-checked candidate; source changes are developed and checked
in the normal development checkout first. The focused workflow requires native
worker lint, component tests and ABI checks before creating media. Full desktop
CI remains a separate development/release gate. Source/ABI checks alone never authorize a
live run or qualify raw I/O.

## Exact proposed operation

Three ephemeral GitHub-hosted jobs: Apple silicon macOS, Intel macOS and Windows x64.
Each creates a new 64 MiB image under a fresh temporary directory. The script accepts
no disk number, target pathname, existing image or source-image argument. The live
mode additionally requires explicit confirmation and hosted-runner environment markers.
Those environment markers are accident guards, not a security or authorization boundary.
The script is not bundled into the installer and provides no production safety bypass.

On macOS, attach only that blank raw image with `hdiutil -nomount`. Correlate the
attachment with the exact created image in `hdiutil info`; require one unmounted
whole virtual disk with the expected capacity. Open its derived raw node, verify
capacity on the retained descriptor, write 64 MiB of deterministic data, flush and
read it back. Detach without force and independently hash the backing file after
detach. The job uses root only for this probe because macOS raw nodes need privilege.
It installs no service or host dependency.

On Windows, create a new VHD with `CreateVirtualDisk`, without a parent or source.
Retain that returned handle, attach without a drive letter and obtain its native
path directly from that handle. Do not enumerate disks or pick a numbered drive
from inventory. On the opened raw handle require the expected capacity and device
number. Write/flush/read back 64 MiB, close the raw handle, detach the owned VHD and
close its owning virtual-disk handle. No filesystem is mounted or formatted.
The preconfigured hosted account must already have the required privilege; failure
is reported without installing dependencies, changing privileges or an elevation fallback.

Additional controls create a separate new 64 MiB filesystem image/VHD to test busy
volumes and retained ownership. The Mac fixture mounts its FAT filesystem only at
its private temporary mount point, verifies a sentinel, requires busy non-forced
unmount rejection, then tests the idle preparation/data transition and remounts
after release. Windows separately tests exclusive access and busy-volume handling.
No existing device is accepted for these controls. See the
[exclusive Mac transition](macos-exclusive-data.md) for the new pressure boundary.
The new Mac partitioned variant creates another 64 MiB MBR/FAT image and requires
exactly one whole-disk entity and its sole `s1` child in the owning attachment.
Whole-device capacity/identity and child parentage are checked independently.
Both filesystem fixtures require successful mounting before the rejection test
and after ownership release. No fixture is enlarged or reused as a fallback.
The ordinary whole-writer controls use separate new 64 MiB images; their
asynchronous partition reprobes must not precede a positive exclusive transition
on the same image. Those controls qualify only deficient writer-open acceptance
and explicit detach, rather than a positive remount or exclusive lease.
Read-only data controls likewise have separate new filesystem images, rather
than immediately preparing another operation on a just-released raw writer's
partition reprobes. Their results retain write-refusal, exclusivity, first-sector
and sentinel verification. Write-fixture results no longer claim those separate
read-only outcomes.

The independent eject step may run after an earlier media-fixture failure only
when the native software, ABI and required control-driver prerequisites passed.
It creates different owned media and reports a separate result. The original
failure still fails the job; a passing eject artifact cannot qualify the entire
suite or suppress that failure.
The VHD backing file is not a flat raw image, so Windows reports only native-handle
readback, not an independent backing-file digest claim.

The separate [terminal eject fixture](native-installation.md#owned-media-eject-fixture-pending-native-results)
also uses only new 64 MiB media and transferred capabilities. Initial Windows
driver-control acceptance and cleanup do not establish physical-reader removal;
Mac eject remains unresolved. A passing earlier I/O candidate does not override
a later failed or unqualified eject result.

Any unknown ownership or topology blocks writing. No existing target is accepted
as a retry fallback. Cleanup failures fail the test; a backing file is not deleted
while attachment is uncertain. The ephemeral VM teardown is the final containment
for failed cleanup. Normal API calls can still block; command and job deadlines
bound the test process, not an uninterruptible kernel I/O guarantee.

The only artifact is a small result JSON with commit, platform, byte count, digest
and cleanup/qualification status. No image, host inventory, credentials or disk
serials are uploaded. Source/ABI guard tests and regular-file transfer tests are
ordinary public regressions; private failure campaigns remain outside this repo.

## What success would establish

Native image attachment, owned-object correlation, raw I/O, flush/readback and
cleanup worked on that exact hosted VM/software build. It would not qualify the
installer's elevated helper, complete system ancestry, removable USB hardware,
hot removal, native packaging, signing or an RG DS+ boot. GUI writing remains
disabled until the product's own native helpers/adapters and their qualification
are complete. This probe deliberately precedes that integration.

The owned installed-code workflow also stages an anonymous-byte operation
lifecycle fixture. Its ephemeral root-created authorization is a test input,
not a standard-user consent result. It opens no host block device or scratch
media and does not expand the 64 MiB destructive-media scope. See
[Mac operation authorization](macos-authorization.md) for its authority and
cleanup boundaries; passing it does not qualify an official-image installation.
