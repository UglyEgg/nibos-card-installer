# Decision 0001: initial installer scope

Status: accepted for v1 after [maintainer feedback](https://github.com/abradburne/nibos/issues/2#issuecomment-7367439493).

## Decision

Build a community-maintained host-side installer in this separate repository for official
RG DS+ whole-card images. V1 supports fresh installs only, with a clear backup reminder.
Do not expose the prototype data-preserving mode in the UI or privileged helper.
Upstream GitHub Releases are authoritative; a signed image digest index is separate work.
The maintainer favors a Raspberry Pi Imager catalog first and has no official desktop
installer planned; the catalog remains a separately tracked option.

Start with Linux. Add
macOS and Windows after the Linux write and verification path is proven on a spare card.
Use Rust for the application and prototype Slint for the UI. Keep the UI unprivileged and
make the writer's target identity, operation phases and errors explicit.

The first product result is a verified card and clear first-boot instruction. Game transfer,
BIOS handling and library management are outside scope until all three desktop platforms
are supported. The stock-firmware-derived development-card path is also outside scope.

## Rationale

The immediate user problem is image choice and safe card creation. Existing image writers
may provide much of the byte-copying work. Test a Raspberry Pi Imager custom catalog before
committing to a new writer; compare write results against independent source-image hashes.

## Revisit when

A tested smaller workflow meets the same requirements, or enough spare-card reinstall
evidence supports a separate preservation design. This does not expand v1 implicitly.

Linux release distribution is separately fixed by
[Decision 0002](0002-linux-distribution.md): AppImage and Flatpak only.
