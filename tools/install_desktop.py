#!/usr/bin/env python3
"""Register a development build and its icon in the current user's Linux desktop."""
import argparse
import os
from pathlib import Path
import shutil
import tempfile

APP_ID = "io.github.UglyEgg.NibosCardInstaller"


def desktop_string(value):
    if any(ord(c) < 32 for c in value):
        raise ValueError("desktop paths cannot contain control characters")
    return value.replace("\\", "\\\\")


def exec_path(path):
    # Exec has an argument-unquoting layer after desktop string unescaping.
    value = str(path).replace("%", "%%")
    for character in ['\\', '"', '`', '$']:
        value = value.replace(character, '\\' + character)
    return desktop_string('"' + value + '"')


def publish(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    descriptor, temporary = tempfile.mkstemp(prefix=".installer-", dir=path.parent)
    try:
        with os.fdopen(descriptor, "wb") as stream:
            stream.write(data)
            os.fchmod(stream.fileno(), 0o644)
        os.replace(temporary, path)
    finally:
        Path(temporary).unlink(missing_ok=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--data-home", type=Path, default=Path(os.environ.get("XDG_DATA_HOME", str(Path.home() / ".local/share"))))
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    if not binary.is_file() or not os.access(binary, os.X_OK):
        parser.error("binary must be an executable regular file")
    root = Path(__file__).resolve().parent.parent
    entry = (root / "packaging" / f"{APP_ID}.desktop").read_text()
    entry = entry.replace("Name=nibOS Card Installer\n", "Name=nibOS Card Installer (development)\n")
    entry = entry.replace("Exec=nibos-card-installer\n", f"Exec={exec_path(binary)}\n", 1)
    entry = entry.replace("TryExec=nibos-card-installer\n", f"TryExec={desktop_string(str(binary))}\n", 1)
    icon = args.data_home / "icons/hicolor/scalable/apps" / f"{APP_ID}.svg"
    desktop = args.data_home / "applications" / f"{APP_ID}.desktop"
    publish(icon, (root / "assets" / f"{APP_ID}.svg").read_bytes())
    publish(desktop, entry.encode())
    updater = shutil.which("update-desktop-database")
    if updater:
        import subprocess
        subprocess.run([updater, str(desktop.parent)], check=True)
    print(f"Registered development launcher: {desktop}")
    print(f"Icon: {icon}")
    print(f"Binary remains at: {binary}")


if __name__ == "__main__":
    main()
