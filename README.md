# nibOS Card Installer (working name)

A community Rust/Slint desktop installer for the Anbernic RG DS+ firmware card. It is not an
official nibOS or DSlot release. The Linux prototype has not written or validated
a physical card.

The app offers the official nibOS image, checks its release checksum and RG DS+ layout, asks
you to choose a removable whole card, then writes and reads back the image. The DSlot edition,
which includes nibOS and the game shelf, is the default; plain nibOS is an advanced choice.
Linux comes first. macOS, Windows, and game transfer are later work.

## Run the Linux prototype

Build with Rust 1.96 or newer and the development libraries required by Slint, including
Fontconfig, X11/Wayland, and OpenGL. `curl`, `lsblk` (util-linux), and `pkexec` are used at run
time. From this directory:

```sh
cargo run
```

Choose an official download or enter an existing `.img.xz` path and the matching release
`SHA256SUMS` path, then select **Verify image**. Use **Refresh cards** and select the intended
whole card. Nothing is preselected. A fresh install erases existing games and saves on that
card. Type `ERASE` to enable the write button; `pkexec` asks for administrator authorization.
If the card is absent from the list, unmount its partitions through the desktop file manager
and refresh; the app refuses mounted or busy cards.
For a card that already runs nibOS, a whole-card backup is recommended if it holds anything
you need. Enter a new backup filename ending in `.img.xz` on a different drive with at least
the full card capacity plus 1 GiB free. **Back up card** reads the whole card, verifies the
archive, and publishes it with a JSON manifest only on success. You can skip this step for a
clean test card whose contents you are willing to lose.
Then **Check for a compatible data-preserving reinstall** checks the existing GPT partition
offsets, `nibos-data` identity, and `NIBOS-DATA` exFAT label. If it passes, select **Keep existing
NIBOS-DATA games and saves** and type `KEEP`. The helper repeats the compatibility check after
opening the card. It replaces the system image while keeping the data partition. The app checks
the preserved partition's first and last MiB afterward; this does not validate every game file.
The privileged helper rechecks the image and selected disk before an exclusive open. A failed
write can leave the card incomplete. After a verified result, eject it through your desktop
and put it in TF1.

To inspect a local image without opening any card:

```sh
cargo run -- --inspect /path/to/dslot-VERSION-rg-ds-plus.img.xz /path/to/SHA256SUMS
```

This is a development prototype. The regular-file writer and safety rules have automated
tests, including a sparse disposable-card preservation test and an exFAT label test, but
physical-card writing, booting, first-boot data creation, GUI usability, and distribution
packaging remain unvalidated. Optional `provision.toml` setup, safe eject, and macOS/Windows
adapters are not implemented. A whole-card backup is the recovery path if a real reinstall fails.
The backup manifest records both archive and expanded-image SHA-256 values. If recovery is
needed, verify the archive against that manifest, then write its `.img.xz` through Raspberry Pi
Imager's custom-image option to the **same explicitly selected card**. That recovery path also
needs a physical-card test before we call it validated.

## Current documents

- [Product and engineering spec](docs/spec.md)
- [Scope decision](docs/decisions/0001-scope.md)
- [Upstream discussion](https://github.com/abradburne/nibos/issues/2)

## Next work

1. Run the hardware acceptance matrix, including a boot and recovery run. A clean test card
   can exercise preservation with a disposable sentinel file, but a spare card is still needed
   before recommending the app to others.
2. Add provisioning and recovery through the backup archive.
3. Compare a Raspberry Pi Imager custom catalog with the guided flow and perform user tests.

This project is licensed under GPL-3.0-or-later; see [LICENSE](LICENSE).

## Use of AI

I lead the engineering work on this project and make the design and release decisions. I use
AI coding assistants to help write and review code, develop tests, and draft documentation.
I decide what ships and take responsibility for each release.
