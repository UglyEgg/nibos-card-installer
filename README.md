# nibOS Card Installer (working name)

A community proposal for a guided desktop installer for the Anbernic RG DS+ firmware card.
It is not an official nibOS or DSlot release. The project is in design and has not written or
validated a physical card.

The installer will help a person choose an official nibOS image, identify a removable whole
card, write it and verify the result. The DSlot edition, which includes nibOS and the game
shelf, is the default; plain nibOS is an advanced choice. Linux comes first, followed by
macOS and Windows. Game transfer and library management are a later project.

## Current documents

- [Product and engineering spec](docs/spec.md)
- [Scope decision](docs/decisions/0001-scope.md)
- [Upstream discussion](https://github.com/abradburne/nibos/issues/2)

## First work

1. Compare a Raspberry Pi Imager custom catalog with the proposed guided flow.
2. Prove the write and read-back contract on regular files and disposable images.
3. Prototype a Rust/Slint UI and Linux privilege boundary without touching a physical card.

Source code and hardware work will follow the maintainer discussion and focused tests.
This project is licensed under GPL-3.0-or-later; see [LICENSE](LICENSE).

## Use of AI

I lead the engineering work on this project and make the design and release decisions. I use
AI coding assistants to help write and review code, develop tests, and draft documentation.
I decide what ships and take responsibility for each release.
