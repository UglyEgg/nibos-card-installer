# Linux packaging workbench

Status: local prototypes; no binary release or blanket package safety claim.
Only AppImage and Flatpak are planned. See [the helper decision](decisions/0003-native-helper.md)
and [release gates](release-readiness.md). The native helper split and unprivileged Flatpak broker are implemented as prototypes.
Installed-host authorization, portal transport and card operations still need qualification.

## AppImage inputs

Build on the chosen oldest supported runtime baseline, with locked dependencies and the
the desktop feature for the GUI (never `dev-self-helper`) and isolated host-component
builds without desktop features. The current Fedora development build does not
establish a portable distribution baseline.

```sh
cargo build --release --locked --no-default-features --features desktop,standalone-core --bin nibos-card-installer
cargo build --release --locked --no-default-features --features standalone-core --bin nibos-card-helper --bin nibos-card-broker
python3 tools/package_linux.py appdir \
  --binary target/release/nibos-card-installer \
  --helper target/release/nibos-card-helper \
  --broker target/release/nibos-card-broker --output out/linux/AppDir
```

For a local debug staging smoke check, use `target/debug` and add `--preview`. This produces
an **unbundled AppDir**, not an AppImage or qualified package. Linux 5.11+ is required for child descriptor isolation. Input hashes and build metadata
are recorded inside it. Native components are payloads under
`usr/share/nibos-card-installer/host-helper`; the GUI never elevates that user-owned copy.
A system curl input is copied for bundling. lsblk, busctl, polkit and the native helper remain
host prerequisites and need a tested distribution matrix.

Supply verified linuxdeploy and appimagetool executables explicitly; the tool does not
silently download or install them:

```sh
python3 tools/package_linux.py image --appdir out/linux/AppDir \
  --linuxdeploy /path/to/verified/linuxdeploy \
  --appimagetool /path/to/verified/appimagetool \
  --runtime /path/to/verified/runtime-x86_64 \
  --output out/linux/nibos-card-installer-preview.AppImage
```

This bundles in a disposable AppDir copy, preserves the input stage and publishes the
completed artifact exclusively. Retain the printed SHA-256, exact tool identities, native
library inventory, build/runtime baselines and license audit. AppImage compression alone
does not prove portability. Tools/FUSE/graphics/desktop behavior remain to be qualified.

## Native helper setup (not performed by staging)

An administrator must review matched native-component provenance/hashes and install:

- `nibos-card-helper` and `nibos-card-broker` root-owned mode 0755 in `/usr/local/libexec`.
- The supplied `.policy` root-owned mode 0644 under `/usr/share/polkit-1/actions`.
- `io.github.UglyEgg.NibosCardHost1.service` root-owned mode 0644 under `/usr/share/dbus-1/services`.

The broker is activated on the user's session bus and runs as that user, never root. Parent directories must be root-owned and non-writable by
other users, with no symlinks. Do not add setuid bits, retain auth, or preserve GUI/library
environment variables. Removal deletes only those four application files, after operations stop and the broker exits.

No system installer is executed automatically here. Actual installation, SELinux policy,
desktop authorization and uninstall need owner-coordinated qualification before release.
A missing/untrusted helper fails before authorization. Default source GUI builds now use
this boundary too; opt into the development feature only for local source testing.

One explicitly approved Fedora KDE host setup has passed installed file hash/ownership/mode
checks, unprivileged session-service activation, and direct helper authorization with observed
UID 0 followed by malformed-request rejection. The uninstalled Flatpak client also passed
descriptor transfer through that activated broker, authorization and deliberate invalid-image
rejection before target validation. This used a disposable synthetic archive and an exact
temporary read-only fixture-directory permission; it does not qualify file-portal selection,
an installed Flatpak application or any card operation. An explicit Cancel test denied
authorization before image verification, propagated failure to the client and removed the
broker's temporary copies. Wider desktop/lifetime qualification remains open. The policy
has not been broadened.

## Flatpak source staging

The prototype uses Freedesktop 26.08, its SDK and Rust SDK extension, plus vendored locked
Cargo sources and pinned curl source. No SDK/runtime/dependency is installed automatically.
The tool stages only known source directories, not `.git`, `out`, card images or private data.

```sh
python3 tools/package_linux.py flatpak-source --output out/linux/flatpak-input
flatpak-builder --user --jobs=1 --force-clean --state-dir=out/linux/flatpak-state --repo=out/linux/flatpak-repo \
  out/linux/flatpak-build \
  out/linux/flatpak-input/io.github.UglyEgg.NibosCardInstaller.json
python3 tools/package_linux.py flatpak-bundle --repo out/linux/flatpak-repo \
  --output out/linux/nibos-card-installer-preview.flatpak
```

Build containers without `/dev/fuse` can add `--disable-rofiles-fuse` to
flatpak-builder. That changes build-cache handling, not the app's sandbox grants.

The bundle command includes the official Flathub runtime-repository hint,
following [Flatpak's bundle guidance](https://docs.flatpak.org/en/latest/first-build.html).
It does not install the app, add a remote or download a runtime. The completed
bundle is published exclusively after export succeeds, and stdout contains its
JSON checksum report. An existing output is preserved; a failed export leaves no
completed package at that path. Fresh-host runtime resolution still needs its
own qualification; a hint does not establish that the runtime was installed.

Offline vendoring fails clearly if locked crates are absent; populate a build cache explicitly
before retrying. Missing SDKs/extensions are build blockers, not reasons to install silently.
The runtime may update within its branch; retain exact runtime/SDK commits and compiler
version for each artifact. The native helper and broker are not built or installed inside this sandbox.

Do not call this preview a qualified card writer. The narrow host broker is implemented;
installed authorization, actual portal descriptor transfer, inventory and eject still need
qualification. The manifest must not be broadened to bypass that work. Keep the resulting
preview private/local until those release requirements are met.

## Hosted AppImage construction gate

The Linux development package workflow builds the release GUI and isolated
helper/broker on Ubuntu 24.04, stages an AppDir, then assembles an AppImage.
`packaging/appimage/build-tools.json` pins versioned official release URLs,
SHA-256 digests and sizes for linuxdeploy, appimagetool and the type-2 runtime.
The hosted-only preparation tool verifies all bytes before making an input
executable or extracting it. It rejects moving `continuous` tags, foreign tool
origins, unbounded inputs and extracted entry points outside their owned tree.
No build tool or native helper is installed on the user's host by this workflow.

The resulting AppImage must execute its own `--build-info` entry point and pass
both current official image inspections, independent XZ/raw-hash comparison and
wrong-checksum controls. These checks use extract-and-run mode without FUSE and
perform no discovery, helper authorization, card writes or mounts. The workflow
retains exact tool identities, final AppImage hash and actual ELF/glibc metadata.
It publishes a development workflow artifact only, never a GitHub Release.

For a read-only packaged startup check when FUSE is unavailable, use the
runtime's extract-and-run mode:

```sh
APPIMAGE_EXTRACT_AND_RUN=1 ./nibos-card-installer-linux-x86_64-development.AppImage --build-info
```

The current packaged CLI has passed this mode in the Fedora development
environment. Normal FUSE startup and graphical desktop behavior require their
own checks.

This construction gate passed for `976b4a1` in
[run 52745351555](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52745351555).
The downloaded workflow artifact digest and enclosed AppImage checksum were
verified independently. The packaged entry point inspected both beta 5 editions
and rejected wrong checksums. Ubuntu 24.04 is its build
baseline, not a claim of support for older glibc installations or a complete
Linux desktop matrix. FUSE execution, graphical desktop integration, license and
bundled-library audit, installation of the narrow host components, interactive
polkit and physical readers remain release qualification gates. Flatpak remains
the second Linux distribution format; no .deb, .rpm or other packages are built.

Candidate `2df19ac` subsequently passed
[AppImage construction and packaged CLI/image checks](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52759920377).
The downloaded archive digest and enclosed AppImage checksum were verified before
execution. On Fedora 45, its `--build-info` entry point also passed through the
normal AppImage runtime without extraction overrides, new dependencies or helper
installation. That is CLI startup evidence, not a graphical desktop, reader or
card-operation qualification.

The retained `3df07a8` AppImage also passed normal `--build-info` startup on
Fedora 45 without extraction overrides. Its SHA-256 is
`cd36f5217cee598c862d61fc677fe3f9582094b0790f887bee548087b66962bb`,
and its returned build report matched the packaged report. A preceding run
inside the command sandbox failed before application startup because FUSE was
unavailable there; the same artifact succeeded outside that sandbox. This
distinguishes the test environment limitation from host runtime behavior and
does not establish GUI, helper, reader or card-operation qualification.

The earlier Flatpak bundle whose staged sources matched `4af5435` also passed a
native install/run/uninstall smoke check on Fedora 45 with Flatpak 1.18.6. It used
an isolated per-user installation through the documented
[`FLATPAK_USER_DIR`](https://docs.flatpak.org/en/latest/flatpak-command-reference.html#environment),
the already installed Freedesktop 26.08 runtime, and disabled dependency/related-ref
installation. The installed application returned the expected release build report;
its exact app commit was rechecked before uninstall and the owned app ref was
removed. App data was preserved. This does not qualify the current UI source,
default desktop registration, file portals, host-helper authorization or a card.

## Refreshed Flatpak checkpoint

Frozen application sources at `3df07a8` have also built successfully with the
existing Freedesktop 26.08 SDK and Rust extension. The resulting development
bundle has SHA-256
`236cdc316831a2d5d092e080a31cab6c2a46162848949b5b85fd03b8b6f9e2af`.
Native import of that exact bundle reproduced application commit
`208c3a0938124cf967c1a1b83c73e4b09dd0b4496fef7cebf22fbbffec13e032`.
An isolated user installation passed its installed `--build-info` entry point
with network, device access and session/system buses disabled. Dependency and
related-ref installation were disabled; the existing system runtime was used.
The application commit was checked again before uninstall, and the owned app
ref was removed without deleting app data. The temporary build memory policy
was also removed. A subsequent isolated install of the same bundle inspected
both official beta 5 editions through temporary read-only document grants.
Independent strict XZ expansion matched each complete 7,265,583,104-byte image;
wrong checksums were rejected at the checksum boundary. All eight grants were
revoked and checked for loss of access, temporary image inputs were removed,
and the exact owned app ref was uninstalled. This qualifies package construction,
installed CLI startup and image inspection through document access. File-picker
UI, normal consent, helper and physical-card qualification remain separate.

Application sources frozen at `1dfedaf` subsequently built and exported with the
already installed Freedesktop 26.08 SDK and Rust extension. The bundle exporter
at `ec67bbd` produced a development bundle with SHA-256
`2986d27f56ac3674709fa24d900a70e030e42ac57098bc4f60f10423641a1dbc`.
Native Flatpak metadata parsing verified the app identity, branch, application
commit and embedded official runtime-repository URL.

An isolated user installation passed its actual CLI startup and deployed-binary
hash checks. Direct host-file access was denied; an explicitly shared document
was readable while writes were refused, and removing its grant revoked access.
The installed application's real `--inspect` entry point then accepted both beta 5
editions through read-only document-portal paths. Independent Python expansion
matched both complete 7,265,583,104-byte images and their raw hashes; wrong
checksums were rejected at the checksum boundary. All eight temporary document
grants and temporary image inputs were removed, and the exact owned app ref was
uninstalled. No dependencies were installed, existing app data was preserved,
and the system runtime commit was unchanged.

These results cover package construction, isolated installation and document-file
access. They do not qualify the file-picker UI, default desktop registration,
host-helper authorization, card discovery/writing/ejection or handheld boot.
