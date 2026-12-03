# Raspberry Pi Imager comparison prototype

Status: catalog selection demonstrated; writer/boot comparison incomplete. This is not a
hosted latest-release feed or a replacement decision.
Compared against official Imager 2.0.12, using its published desktop AppImage digest.

## Reproduce the catalog

Obtain the release JSON from the upstream GitHub API, that release's `SHA256SUMS`, and its
official local images. Generate metadata without expanding an image to a temporary disk file:

```sh
python3 tools/imager_catalog.py --release release.json --checksums SHA256SUMS \
  --image /path/to/dslot-VERSION-rg-ds-plus.img.xz \
  --image /path/to/nibos-VERSION-rg-ds-plus.img.xz \
  --output nibos.rpi-imager-manifest
rpi-imager --repo /absolute/path/to/nibos.rpi-imager-manifest
```

The generator binds filenames, versions, board and URLs to one release; verifies compressed
checksums and asset sizes; streams decompression for expanded hashes/lengths; then publishes
the complete catalog. It does not inspect GPT or establish bootability. The backup/write
engine remains separate. Its tests reject duplicate editions/checksums, wrong releases and
foreign URLs, and preserve an existing catalog if a later input is rejected.

The top-level catalog defines an RG DS+ hardware entry and matching image tags. Without the
hardware metadata, a standalone OS sublist is insufficient for this version's device-selection
page. Both edition entries use `init_format: none` and no Raspberry Pi capabilities: Imager's
setup formats do not implement nibOS `provision.toml`. Never enable those options by borrowing
a Raspberry Pi profile. See the pinned [schema](https://github.com/raspberrypi/rpi-imager/blob/v2.0.12/doc/json-schema/os-list-schema.json)
and [device model](https://github.com/raspberrypi/rpi-imager/blob/v2.0.12/src/hwlistmodel.cpp).

## Current beta 3 comparison

On 2026-12-03, upstream release metadata still identified beta 3 as the newest published
RG DS+ images. The official Imager latest-stable API identified version 2.0.12. Its AppImage
matched the published SHA-256:
`9589b1619b12008de8d2ed9e928d8d58901c1013f3305091c5cc238a5c9691e5`.

The [pinned beta 3 example](../examples/imager/v1.0.0-beta3.rpi-imager-manifest) was generated
from both published images and matching SHA256SUMS. Both expanded images were
7,265,583,104 bytes. The generator verified compressed sizes/hashes and calculated expanded
hashes through Python's streaming lzma/hashlib path. The catalog is metadata
only: no firmware is bundled, no drive is selected and no OS setup capability is advertised.

Imager fetched the exact 2,015-byte manifest. In a manual walkthrough, Rich confirmed that
**Anbernic RG DS+** appeared on the device page and that **both DSlot and plain nibOS beta 3**
appeared on the following Operating System page. This establishes device/profile and image
selection, beyond the earlier offscreen fetch. Storage selection, download/write/readback,
first boot and a representative-user comparison remain unqualified. No physical drive was
selected, written, mounted or unmounted for this comparison.

### Observed Linux privilege boundary

The normal unprivileged launch stopped at an **Insufficient Permissions** modal offering
**Install Authorization** or **Exit** before the device/OS walkthrough could proceed.
The tagged [entry point](https://github.com/raspberrypi/rpi-imager/blob/v2.0.12/src/main.cpp)
checks effective UID and triggers this dialog; the
[dialog](https://github.com/raspberrypi/rpi-imager/blob/v2.0.12/src/main.qml) installs an elevation
policy and restarts the application with elevated privileges. The
[Linux implementation](https://github.com/raspberrypi/rpi-imager/blob/v2.0.12/src/linux/platformquirks_linux.cpp)
creates an application-path-specific policy in a system polkit action directory. Its defaults
require administrator authentication; this is not a passwordless-root claim.

The resulting privilege applies to the GUI process, rather than a separate narrow card helper.
This is an architectural trade-off observed in **Linux Imager 2.0.12**, not a demonstrated
exploit or a conclusion about every Imager platform/version. A catalog alone cannot change
that boundary. The host policy was not installed in this experiment.

The manual device/OS walkthrough instead ran the verified binary in an unprivileged user
namespace with a mapped UID 0, no block-device nodes, empty sysfs and no host system D-Bus.
That let the unmodified UI operate without granting host root or exposing physical storage.
The empty device environment deliberately does not qualify real storage or authorization.

### Provisioning and user guidance

Both catalog entries use `init_format: none`. In the tagged implementation, that disables
Pi OS customization. Imager's Wi-Fi/SSH setup formats do not implement nibOS provision.toml;
using those forms would require a separate adapter or companion workflow. Backup advice,
TF1 placement and first-boot instructions also need catalog text or external guidance.
These gaps do not establish that a separate writer is cheaper to maintain.

## Decision at this checkpoint

The catalog is a working image-selection option and remains a useful small upstream-facing
artifact. It has **not** been ruled out as the best low-maintenance installation route.

For this installer, keep the unprivileged-GUI/narrow-helper boundary as an explicit release
requirement. Unmodified Linux Imager 2.0.12 does not meet that requirement. Continue the
community prototype and retain the catalog as an alternative; do not claim the prototype is
more secure overall. Its packaged helper trust model, AppImage/Flatpak authorization paths
and complete GUI/hardware behavior still need qualification.

A final comparison needs an explicitly authorized disposable target, both editions through
write/readback/first boot, stale-data behavior on reflash, provisioning/recovery tasks and
representative-user feedback. Evaluate a catalog plus a small provisioning companion against
the maintenance and privilege costs of the separate application. No end-to-end or usability
winner has been established by this bounded walkthrough.

## Earlier beta 2 experiment

The original offscreen experiment used the two already-downloaded official beta 2 editions
matched to their published checksums. It established bounded startup/catalog ingestion only.
Those historical files remain under ignored `out/imager-prototype/`; they are not the
current-release example and are not bundled as an install default. Required schema fields
were checked, but no full JSON Schema validator was installed. The beta 3 walkthrough above
supersedes its image-selection observation, not its unqualified storage/write/boot claims.
