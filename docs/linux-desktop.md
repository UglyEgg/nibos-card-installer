# Linux desktop identity and icon

The approved download-badge SVG is embedded in the application header/window and installed
as a scalable hicolor icon. Its attribution is in [assets/README.md](../assets/README.md).
The Wayland application ID, X11 startup identity, desktop filename and icon name all use
`io.github.UglyEgg.NibosCardInstaller`. This lets compliant KDE, GNOME and XFCE desktops
associate the running window with the launcher. Actual taskbar behavior still needs testing
on each supported desktop; those environments are not qualified merely by installing files.

After building, register a development preview without sudo:

```sh
cargo build --locked --features dev-self-helper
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

## Planned release formats

Linux distribution is **AppImage and Flatpak only**; see the
[accepted decision](decisions/0002-linux-distribution.md). The development registration above
is not either release format.

The [package workbench](linux-packaging.md) now stages AppImage inputs and a Flatpak source manifest. The GUI-free native helper and root-owned path checks are implemented; installed-host qualification and installed Flatpak host-broker qualification are pending. Neither prototype is a qualified binary release.

Both builders use the desktop template in `packaging/` and the SVG in `assets/`, while
adapting the launch command and export locations to their format. Keep the same application
ID for window grouping. AppImage needs its AppDir/AppRun integration; Flatpak needs exported
desktop/icon metadata and an explicitly designed, authorized host writer/helper interface.
A desktop file alone provides neither sandbox escape nor root authorization. Those package
and privilege paths remain release gates; no .deb, .rpm or other Linux artifact is planned.
