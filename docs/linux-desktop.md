# Linux desktop identity and icon

The approved download-badge SVG is embedded in the application header/window and installed
as a scalable hicolor icon. Its attribution is in [assets/README.md](../assets/README.md).
The Wayland application ID, X11 startup identity, desktop filename and icon name all use
`io.github.UglyEgg.NibosCardInstaller`. This lets compliant KDE, GNOME and XFCE desktops
associate the running window with the launcher. Actual taskbar behavior still needs testing
on each supported desktop; those environments are not qualified merely by installing files.

After building, register a development preview without sudo:

```sh
cargo build --locked
python3 tools/install_desktop.py --binary target/debug/nibos-card-installer
```

The launcher uses the absolute build path and is labelled **nibOS Card Installer (development)**.
It does not copy the binary, grant privileges or install dependencies. Keep that checkout and
binary in place. Restart an older open preview to load new embedded artwork. The script uses
`XDG_DATA_HOME` (default `~/.local/share`), or `--data-home` for a disposable staging directory.
Desktop menus may need a refresh; this is development registration, not release packaging.

To remove only this development registration, delete these app-specific files under the
same data directory:

- `applications/io.github.UglyEgg.NibosCardInstaller.desktop`
- `icons/hicolor/scalable/apps/io.github.UglyEgg.NibosCardInstaller.svg`

For distribution packages, install the template from `packaging/` and the SVG in the matching
system desktop/icon directories. The executable must be named `nibos-card-installer` on PATH.
Do not claim a distro package exists based on this template.
