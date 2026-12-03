# Guided Linux installation flow

The native Slint app presents five stages. See the [screenshot tour](screenshots/README.md)
for the current screens and example failure states.

1. **Experience:** DSlot recommended for gaming and contributing; plain nibOS is advanced.
2. **Image:** current official release is checked by default for the chosen edition. Load recent
   published RG DS+ images before download; uncheck the default to choose another edition/release
   or enable local image/checksum inputs. Show the exact filename and compressed download size.
   Lookup, checksum fetch, cache verification, transfer bytes/percentage and expanded-image
   verification have separate states. Progress appears near the top, including at minimum size.
   Continue stays blocked until verification succeeds.
3. **Card and setup:** external USB/MMC inventory includes unavailable devices and reasons.
   Explicit eligible card selection and backup reminder; optional backup and Wi-Fi/SSH
   sections are collapsed until requested. Hidden setup fields are not applied.
4. **Review:** exact verified image and selected card, data-loss warning, backup/loss acknowledgement
   and typed `ERASE`. Writing requires all gates plus an idle app; changing image/card invalidates
   confirmation. Drives over 64 GiB require an additional acknowledgement, enforced again by
   the helper. Missing stable identifiers prevent writing rather than hiding the entire inventory.
   The helper independently revalidates the reviewed image and target.
5. **Finish:** live write/cancel state, followed by an explicit success or failure result.
   Success explains manual safe eject, TF1 insertion and first boot. Failure requires renewed
   card selection/review; it never presents a verified success state.

The view's `can-write` condition is also checked by the Rust callback. The backend validates
the current verified image flag and matching input paths. Image inspection updates the edition
to match the actual local image; it cannot silently label a DSlot image as plain nibOS.

Software-rendered fixtures exercise all five pages, failure/progress and expanded setup at
860×760 and the 700×620 minimum. Their gate assertions cover missing/unverified images,
missing/out-of-range targets, missing acknowledgement, incorrect confirmation, wrong stage
and busy operations. They start no discovery, authorization or writer. Set
`NIBOS_UX_SNAPSHOT_DIR` when running `cargo test --locked guided_pages_render` to export PPM
renderings. Fixture screenshots are not evidence of a real successful card write.

The same test sends pointer and keyboard events through the actual view at 860×760.
It exercises Continue with an unverified image or missing card, partial/exact typed
confirmation, backup acknowledgement, busy-state activation blocking, Back invalidation
and failed-write retry requiring a new card selection. Service callbacks are inert fixtures:
this does not execute the Rust service wiring, authorization, cancellation or a card write.

The download service returns its inspected image to the UI, avoiding a second complete
verification pass. Transfer reads are bounded by the release size, slow-transfer and overall
timeouts; errors reap the owned curl child. Failed transfers or verification discard staging
and retain the previous cache. Checksums have a 30-second request limit; image downloads have
a two-hour overall cap and 30-second low-speed limit. Expanded-image verification reports bytes checked with an indeterminate bar rather than
a guessed completion percentage; compressed checksum verification has a byte-based percentage. Download cancellation remains unimplemented.

Manual keyboard/screen-reader use, native platform behavior and the complete installed GUI
through polkit and physical media remain release gates. Download cancellation,
file-picker ergonomics, automatic eject and distribution packaging remain separate work.

Cached and local image checks now report compressed bytes/percentage, expanded bytes checked
and layout validation separately. Expanded checking has no guessed completion percentage.
SHA-256 is optimized in the development profile to avoid making full-image checks excessively
slow in previews; release builds already optimize dependencies. Verification still hashes the
whole compressed file, streams/hashes the expanded image and validates its layout.

The device inventory is broader than write eligibility. Read-only/mounted/large USB disks can
be visible with reasons, while writing retains the existing removable-media, capacity, stable
identity, disk sequence and occupancy requirements. A missing `/dev/disk/by-id` is an empty
identity set, never permission to use `/dev/sdX` directly. Restricted launch environments
can hide that directory; testing actual media requires a normal desktop process with those
device links available. Use `cargo run --locked -- --list-devices` for metadata-only diagnostics. It never
opens a target block device, mounts or unmounts anything.
