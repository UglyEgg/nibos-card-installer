# Pinned Imager catalog example

`v1.0.0-beta3.rpi-imager-manifest` is an experimental, version-pinned catalog for the two
upstream RG DS+ beta 3 card images. It contains metadata, not firmware or a destination.
Its download URLs point directly to `abradburne/nibos` GitHub Releases. Both compressed hashes
and expanded hashes/sizes were calculated from the matching published images.

It is not an automatically maintained latest-release feed, an upstream-endorsed catalog,
or proof that installation/first boot has been qualified. Use the generator in
`tools/imager_catalog.py` to reproduce it from the release JSON, SHA256SUMS and local images.
The [comparison report](../../docs/imager-comparison.md) records the observed Imager workflow,
Linux privilege boundary and the remaining tests. No Pi customization is enabled.
