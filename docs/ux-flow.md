# Guided Linux installation flow

The native Slint app now presents five stages:

1. **Experience:** DSlot recommended for gaming and contributing; plain nibOS is advanced.
2. **Image:** official download and verification first; local image/checksum inputs are optional.
3. **Card and setup:** explicit card selection and backup reminder; optional backup and Wi-Fi/SSH
   sections are collapsed until requested. Hidden setup fields are not applied.
4. **Review:** exact verified image and selected card, data-loss warning, backup/loss acknowledgement
   and typed `ERASE`. Writing requires all gates plus an idle app; changing image/card invalidates
   confirmation. The helper independently revalidates the reviewed image and target.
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

Manual keyboard/screen-reader use, native platform behavior and the complete installed GUI
through polkit and physical media remain release gates. Download progress/cancellation,
file-picker ergonomics, automatic eject and distribution packaging remain separate work.
