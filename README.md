# nibOS Card Installer (working name)

A community Rust/Slint desktop installer for the Anbernic RG DS+ firmware card. It is not an
official nibOS or DSlot release. Its Linux preservation writer has passed one physical-card
test; this is still a development prototype.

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
The state partition is replaced too. Saved Wi-Fi networks, SSH keys, login password, time zone,
and data-card choice are not retained by this mode; set them again through provisioning or on
the handheld. nibOS may restore separate home settings from its data-partition mirror.
The privileged helper rechecks the image and selected disk before an exclusive open. A failed
write can leave the card incomplete. After a verified result, eject it through your desktop
and put it in TF1.

Before writing, you can optionally enter a Wi-Fi name and password and paste one SSH **public**
key line from a `.pub` file. Leave the password empty for an open network; leave all fields
empty for the image defaults. Wi-Fi passwords must be 8–63 bytes. SSH remains off until a
public key is provisioned. The installer generates `provision.toml` on the image's `NIBOS`
boot partition after image readback, flushes it, and reads the file back before reporting
success. The password is masked in the form, cleared after submission, and sent to the
privileged helper over stdin rather than a command-line argument. nibOS applies and erases
the file on the next boot. A rejected file is retained there with an error explanation.

To inspect a local image without opening any card:

```sh
cargo run -- --inspect /path/to/dslot-VERSION-rg-ds-plus.img.xz /path/to/SHA256SUMS
```

The regular-file writer and safety rules have automated tests, including a sparse
disposable-card preservation test and an exFAT label test. One physical preservation run is
documented below. The complete GUI flow, fresh-install mode, plain nibOS edition, backup and
recovery, cancellation and failure handling on hardware, and distribution packaging remain
unvalidated. The new `provision.toml` writer has passed regular-file and beta 2 boot-partition
copy tests, but has not been tried on a physical card or through first boot. App-controlled
safe eject and macOS/Windows adapters are not implemented. A whole-card backup is the recovery
path if a real reinstall fails.
The backup manifest records both archive and expanded-image SHA-256 values. If recovery is
needed, verify the archive against that manifest, then write its `.img.xz` through Raspberry Pi
Imager's custom-image option to the **same explicitly selected card**. That recovery path also
needs a physical-card test before we call it validated.

## Current documents

- [Product and engineering spec](docs/spec.md)
- [Scope decision](docs/decisions/0001-scope.md)
- [Upstream discussion](https://github.com/abradburne/nibos/issues/2)

## Physical-card evidence

On Fedora 45, the headless helper used by the GUI selected only a 59.5 GiB removable card in
an MXT USB reader; a separate 6 TB USB disk was excluded. The official RG DS+ DSlot beta 2
image passed compressed and expanded image checks. The existing nibOS card passed the strict
preservation probe. A disposable file was written to `NIBOS-DATA`, and the helper replaced
the system image, flushed it, and read back all 7,265,583,104 written bytes successfully.
Its preservation checks passed. The owner then booted the card in TF1 and confirmed DSlot
started. After first boot, the card returned to the reader with partition 6 recreated as
exFAT `nibos-data`; the file's SHA-256 still matched. No whole-card backup was made because
this was a clean test install whose contents the owner was willing to lose. The card was
safely ejected after each reader session. This tested the headless preservation path and
device boot, not the full graphical workflow or any other card and reader combination.

A second run used the same preservation path with a dedicated SSH public key. Full image
readback, `provision.toml` readback, and the data-preservation checks passed. The file on the
boot partition contained only the intended key. On the handheld, `nibos-provision` reported
that it applied the file, `sshd.socket` was active, and SSH login with the dedicated key
succeeded. After a manual mount of p6, the sentinel still matched on the device. The old
Wi-Fi configuration was gone because p5 was replaced, so Wi-Fi was reconnected on the device.
This did **not** validate Wi-Fi provisioning through the installer. p6 was recreated and
labelled correctly but did not mount automatically at `/mnt/roms`: `nibos-mount-cards` exited
successfully while the partition's sysfs `uevent` lacked the `PARTNAME` field its detector
uses. This appears to be a separate nibOS mount issue; the manual mount is not a persistent
fix. The complete GUI write flow remains untested on hardware.

## Next work

1. Test Wi-Fi provisioning and the complete GUI write flow on hardware, then extend setup to
   time zone, login password, and TF1/TF2 data choice.
2. Resolve the separate nibOS p6 automount issue before treating the card as ready for games;
   add app-controlled safe eject and package the Linux app.
3. Run the remaining hardware matrix, including fresh install, plain nibOS, backup recovery,
   and failure handling, on a spare card before recommending it to others.
4. Compare a Raspberry Pi Imager custom catalog with the guided flow and perform user tests.

This project is licensed under GPL-3.0-or-later; see [LICENSE](LICENSE).

## Use of AI

I lead the engineering work on this project and make the design and release decisions. I use
AI coding assistants to help write and review code, develop tests, and draft documentation.
I decide what ships and take responsibility for each release.
