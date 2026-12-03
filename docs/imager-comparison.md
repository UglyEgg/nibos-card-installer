# Raspberry Pi Imager comparison prototype

Status: bounded experiment, not a hosted catalog or a replacement for this installer.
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

## Observations and limits

The local experiment used the two already-downloaded official **beta 2** editions, matched
to their published release checksums. That is a historical comparison dataset, not a current
release recommendation. Both expanded images were 7,265,583,104 bytes. Generated files remain
under ignored `out/imager-prototype/`; no firmware image or historical catalog is bundled
as an installation default.

The pinned Imager binary accepted `--repo` and fetched the local manifest during a bounded
offscreen launch. Required schema fields were checked; no full JSON Schema validator was
installed. This establishes startup/catalog ingestion, not that every wizard step or hardware
write works. The actual parser and schema support the custom hardware entry. No write,
format, mount, elevation or physical-card experiment was performed.

Catalog strengths: a small metadata deliverable, explicit edition names, official download
URLs, compressed/expanded digests and Imager's existing cross-platform writer.

Remaining fit questions: the wizard still uses Raspberry Pi device wording; nibOS provisioning
needs a separate path; backup advice fits in description text rather than a dedicated review;
TF1 placement and nibOS first-boot guidance remain external. Disk-selection and end-to-end
write behavior require actual user/hardware qualification. No usability study has been run.

Decision for now: retain the generator as an optional comparison route. Continue the guided
installer, which can own the nibOS-specific review and finish experience. Revisit with a
current-release catalog and a real user walkthrough before adopting or rejecting Imager.
