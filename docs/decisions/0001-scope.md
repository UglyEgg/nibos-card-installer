# Decision 0001: initial installer scope

Status: proposed, pending [upstream discussion](https://github.com/abradburne/nibos/issues/2).

## Decision

Build a host-side installer for official RG DS+ whole-card images. Start with Linux. Add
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

The nibOS maintainer answers the repository, release-metadata and preservation questions,
or the Imager comparison shows that a smaller companion workflow meets the same requirements.
