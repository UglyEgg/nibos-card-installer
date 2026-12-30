# macOS and Windows portability

Status: Linux remains the only enabled GUI physical-card backend. The
`native-install-stream` checkpoint `8fc46a5` passed all four software build jobs,
the macOS helper bridge checks, the Windows helper checks, and explicitly
approved disposable-media probes. The Windows install transport/admission
components exist; macOS now has a composed admission/claim producer, while its
authenticated operation dispatcher and both native desktop integrations remain
incomplete. See [Mac admission](macos-admission.md) for the exact current scope. See [native installation](native-installation.md) for the
current boundary. Earlier stages below are retained as qualified history.
No macOS or Windows release or physical-card-support claim is made. The owner has
neither native machine; hosted-runner checks run on `native-install-stream`.
[Actions results](https://github.com/UglyEgg/nibos-card-installer/actions/workflows/check.yml?query=branch%3Anative-install-stream)
are the source of truth for each exact commit.

Foundation commit `5acc5a3` passed Linux, Apple silicon macOS, Intel macOS and Windows
x64 in [run 47562579656](https://github.com/UglyEgg/nibos-card-installer/actions/runs/47562579656).
The next [read-only native inventory stage](native-inventory.md) is isolated on
`native-inventory`; it does not enable physical card operations or change GUI selection.
That stage passed all four jobs at `1d5caf6` in
[run 47569440806](https://github.com/UglyEgg/nibos-card-installer/actions/runs/47569440806).
The [topology and resource-ownership stage](native-helper-contract.md) adds the next
policy/regular-file proof on `native-topology-lease`, with native media operations disabled.
The subsequent `native-topology-collectors` stage adds explicit metadata queries and
fixture normalization with unresolved backing preserved; live collection is not qualified.
The [local-session stage](native-session.md) on `native-helper-session` adds same-user
kernel/pipe credentials, bounded framing and a held regular-file session. It does not
implement installed-service authentication or enable native media operations.

## Shared application and OS boundaries

The existing Rust/Slint interface, release selection, image/checksum/GPT validation,
provisioning text and FAT edits, regular-file writer/readback, backup archive/manifest format,
and operation completion contracts remain shared. The public module facades preserve callers.

```mermaid
flowchart TD
    App[Shared UI and operation contracts] --> Core[Image validation, file writer, provisioning and backup]
    Core --> Files[Native file, capacity and pipe primitives]
    App --> Card[Physical-card boundary]
    Card --> Linux[Linux: implemented backend]
    Card --> Mac[macOS: operations disabled]
    Card --> Windows[Windows: operations disabled]
```

`src/platform/linux` owns lsblk/sysfs identity and occupancy checks, fixed root-owned helper
selection, Linux exclusive device opens/ioctls, and UDisks ejection. The extraction keeps its
existing safety checks and the Linux protocol-1 JSON fields. `src/protocol.rs` owns request
types independently of the Linux helper; a regression checks the original serialized shape.

`src/platform/unix.rs` owns regular-file opens, capacity queries, ordinary-user GUI checks and
pipe readiness for Unix. `src/platform/windows.rs` provides Windows file-kind/namespace checks,
free-space queries, process-token elevation inspection and owned-pipe readiness. Downloads use
the native cache location. These Windows primitives are compiled and exercised by native CI; Linux
compilation alone does not check their target-specific code. Pipe polling assumes a single consumer
owns the stream. It is not a generic deadline for arbitrary storage/kernel I/O.

The GUI's unavailable backend returns explicit errors before discovery, authorization, input reads,
physical writes, backup or ejection. It never constructs an elevated command. Software previews
may inspect images; they must not look like functioning macOS/Windows card writers.

Large image/write working buffers now live on the heap. A 256 KiB-stack regression exercises
image preflight and regular-file writing; this addresses a release-mode stack overflow found
during Linux validation and avoids assuming generous thread stacks on future platforms.

## Identity and authorization contract before enabling either adapter

The current `Target` wire model deliberately retains Linux identity fields for compatibility.
They must not be filled with dummy values or interpreted as macOS/Windows identities. Native
card support needs an explicitly versioned platform identity, reviewed together with the helper
protocol; do not silently change the meaning of protocol 1 or reuse Linux diskseq/major:minor.

Each adapter must reject system disks, unexpected media, busy/mounted targets, read-only media,
insufficient capacity and unknown identity. Revalidation must bind the reviewed insertion to the
opened device handle and capacity; a path, disk number or serial alone is insufficient. Hold the
exclusive device/volume lease through writing, flushing and verified readback. Cache behavior,
replug/reuse, alignment and cancellation must be qualified for that OS.

The GUI stays unprivileged. Native helper installation, authenticated local IPC, caller identity,
request limits, source snapshots, failure cleanup and helper lifetime need independent review.
No fallback may elevate the whole GUI or broaden access because authorization failed.

The [owned virtual-media probe](native-owned-media.md) is prepared as a separate,
manual-only step. Normal CI checks its source/ABI without attaching a disk. Its live
run requires separate operator authorization for owned virtual-block access.

The [native sector-I/O stage](native-io.md) adapts the shared writer's byte-level
operations to aligned native handles. Its capability-only worker is a separate CI
crate using the actual app modules; it is not a packaged or privileged installer helper.

## Implementation sequence

1. Obtain native build/test results for the foundation; correct compile and fixture failures.
2. Add a versioned native identity contract and read-only discovery adapters, tested against
   positive and hostile inventory fixtures. No disk writer is enabled by passing discovery.
3. Implement the native helper/IPC and exclusive device adapter, with authorization rejection,
   caller disappearance, stale selection and incomplete-operation tests. Preserve common format
   and readback invariants. Each OS is a separate implementation/qualification milestone.
4. Exercise disposable virtual-media integration where practical, with explicit test-only
   capabilities; do not add a production "allow any disk" escape hatch for CI.
5. Arrange physical removable-card testing on each OS before claiming parity. Hosted VM tests
   cannot establish USB reader behavior, hot removal, hardware flushing or actual handheld boot.
6. Qualify packaging, signing/notarization or Windows signing, installation/removal and desktop
   behavior. Minimum OS versions and non-Linux packaging formats remain decisions to make.

Apple's [Service Management](https://developer.apple.com/documentation/servicemanagement/smappservice)
and Microsoft's [device control](https://learn.microsoft.com/en-us/windows/win32/api/ioapiset/nf-ioapiset-deviceiocontrol)
are references for adapter design, not claims that helper/device implementations already exist.

## Native build gates without local machines

The local workflow adds macOS Apple silicon (`macos-15`), macOS Intel (`macos-15-intel`) and
Windows x64 (`windows-2022`) jobs. They compile desktop/component entry points, run common
file/format/cancellation fixtures, and check frontend build identity. Linux-only subprocess and
native-device contract tests remain on Linux; portable tests are retained on other platforms.
Windows ARM64 is not covered by this initial matrix.

A passing job establishes only its recorded software checks for its exact source commit.
The first native run exposed fixture assumptions about fixed UI coordinates and interpreter
startup time. UI interactions now locate named controls and click their actual geometry.
The quiet-pipe fixture observes child startup separately before timing pipe readiness and
cancellation; startup failure and cancellation failure have distinct diagnostics. CI pins the
fixture interpreter to setup-python's actual executable instead of relying on subprocess
command search. The startup marker is independent of stdout so it cannot wait on the reader
being tested.

These jobs must never touch host disks or physical devices. GitHub documents the native runner
architectures [here](https://docs.github.com/en/actions/reference/runners/github-hosted-runners).
No additional host dependencies or native Rust targets were installed during this stage.
Earlier local Linux packages and installed host components remain pinned to their previous
checkpoint; this refactor has not rebuilt/requalified those distributed artifacts.

The [macOS managed-helper bootstrap](native-helper-bootstrap.md) adds an explicit
macOS 13+ service-registration interface and a read-only root-peer probe. It is not
an authorization or device-claim implementation, and normal CI never registers it.

## Native helper milestone and remaining implementation

The `native-helper-launch` stage isolates the shipped native helper from the UI
build and implements the explicit Windows one-shot launcher. The separately
approved [owned-helper VM run](https://github.com/UglyEgg/nibos-card-installer/actions/runs/48698620062)
uses candidate `6fee0ba70fdd748a8442598c3b0283dd1458284f`; it installs only its
own temporary helper and requires cleanup before publishing a successful result.
See [macOS bootstrap](native-helper-bootstrap.md) and
[Windows launcher](windows-helper-trust.md) for the exact tested scope.

The next implementation boundary is the actual native operation session:

1. Bind authenticated operation IPC to the approved helper and live caller, with
   bounded messages, source capabilities, replay rejection and controller-loss cleanup.
2. Obtain fresh boot/system ancestry and retain native exclusive device/volume
   claims. Bind review and confirmation to those claims; reject unknown topology,
   busy targets, changed media and stale confirmation.
3. Connect the shared image/provision/write/readback and backup contracts to those
   retained claims, then integrate native selection, authorization, cancellation,
   completion and ejection into the GUI. Keep Linux protocol 1 unchanged.

The current root-peer/bootstrap methods carry no card operation. The native GUI
still uses the disabled backend. Passing a helper startup check cannot enable it.
Packaging, signing/notarization, ordinary-user consent and physical removable-media
qualification remain additional release gates.
