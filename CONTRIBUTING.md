# Contributing

This is a community-maintained installer, separate from nibOS and DSlot. Installer UI,
distribution, disk discovery and writer defects belong here. OS and frontend defects belong
in their upstream repositories after reproducing the problem independently of the installer.
Do not send Wi-Fi credentials, SSH private keys or unredacted provisioning files in reports.

Start with the [v1 scope](docs/decisions/0001-scope.md) and
[release gates](docs/release-readiness.md). Keep changes focused and document user-visible
behavior, failure recovery and test limitations. Add a regression test for a bug where it can
be tested meaningfully. Preserve Linux-first, fresh-install-only behavior; data preservation
needs a separate design and spare-card qualification.

Run from a normal user account:

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
python3 -m unittest discover -s tools -p 'test_*.py'
```

Automated tests use regular files, synthetic metadata and disposable subprocesses (Python 3). Never point fault-injection tests
at a physical disk. Physical writes require the owner's explicit target selection and consent
to erase it. Record the source revision, image identity, reader/card, host distribution and
results for device tests; do not claim hardware validation from file fixtures.

Linux release artifacts are AppImage and Flatpak only; see the
[distribution decision](docs/decisions/0002-linux-distribution.md). For UI/documentation changes,
refresh the [screenshot gallery](docs/screenshots/README.md#regenerate) and inspect the resulting
images. Keep simulated states and hardware evidence clearly distinguished.

AI-assisted contributions are welcome. A human reviews and takes responsibility for changes;
describe material AI assistance and retain honest test evidence. Private development methods
and raw personal/device data do not belong in this repository.
