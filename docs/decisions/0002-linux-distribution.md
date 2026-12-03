# Decision 0002: Linux distribution formats

Status: accepted, 2026-12-03.

## Decision

Distribute Linux releases as **AppImage and Flatpak only**. Do not build .deb, .rpm or another
Linux package format. Source builds and the user-only development desktop registration
remain contributor workflows, not additional release artifact formats.

## Implementation and release requirements

Both formats must preserve the community-maintained identity, fresh-install-only scope,
backup reminder, explicit device identity/confirmation and complete write/readback contract.
Use the approved icon and `io.github.UglyEgg.NibosCardInstaller` desktop/application ID.

AppImage requires a reproducible bundled runtime, desktop integration and a reviewed way
to invoke a trustworthy narrow writer helper. Flatpak requires a reproducible manifest,
exported application/icon metadata, declared permissions and an explicit host-side writer
and authorization design. Raw block-device access and elevation do not follow automatically
from Flatpak packaging. Do not substitute broad permissions or arbitrary host execution for
the reviewed helper boundary.

Qualify install, launch, authorization, cancel/close, device removal, write/readback, desktop
integration and removal separately for each format on the supported Linux baseline. Publish
checksums and installation/recovery instructions with the release. Neither format is built
or qualified by the current desktop-registration script.

macOS and Windows follow the Linux release and have separate adapter/distribution decisions.
Game transfer remains after both desktop platforms are supported.
