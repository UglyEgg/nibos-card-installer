#!/usr/bin/env python3
"""Render documentation screenshots from the actual Slint UI with inert example services."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import struct
import subprocess
import zlib

SCREENS = [
    (0, "01-experience"), (12, "02-plain-nibos"), (17, "03-release-lookup"),
    (1, "04-official-image"), (16, "05-other-release"), (13, "06-local-image"),
    (8, "07-download"), (14, "08-compressed-checksum"), (9, "09-expanded-check"),
    (18, "10-layout-check"), (15, "11-download-error"), (2, "12-card-selection"),
    (11, "13-unavailable-device"), (7, "14-backup-and-setup"), (3, "15-review"),
    (10, "16-large-drive-warning"), (6, "17-writing"), (19, "18-cancelling"),
    (4, "19-success"), (5, "20-failure"),
    (22, "21-ejecting"), (21, "22-eject-failure"), (20, "23-ejected"),
    (23, "24-cancel-download"), (24, "25-backup-progress"), (25, "26-cancel-backup"),
]


def chunk(kind, data):
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)


def convert_ppm(source, destination):
    with source.open("rb") as stream:
        assert stream.readline() == b"P6\n"
        width, height = map(int, stream.readline().split())
        assert stream.readline() == b"255\n"
        pixels = stream.read()
    assert len(pixels) == width * height * 3
    rows = b"".join(b"\0" + pixels[y * width * 3:(y + 1) * width * 3] for y in range(height))
    data = b"\x89PNG\r\n\x1a\n"
    data += chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
    data += chunk(b"tEXt", b"Description\0Software-rendered compiled Slint UI; illustrative data; no card accessed.")
    data += chunk(b"IDAT", zlib.compress(rows, 9)) + chunk(b"IEND", b"")
    destination.write_bytes(data)
    return {"file": destination.name, "width": width, "height": height, "sha256": hashlib.sha256(data).hexdigest()}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--test-binary", type=Path, help="Use an already compiled, matched UI test binary instead of invoking Cargo")
    args = parser.parse_args()
    root = Path(__file__).resolve().parent.parent
    render_dir = root / "out/documentation-renders"
    destination = root / "docs/screenshots"
    environment = os.environ | {"NIBOS_UX_SNAPSHOT_DIR": str(render_dir), "NIBOS_UX_DOCUMENTATION": "1"}
    command = [str(args.test_binary.resolve()), "guided_pages_render", "--nocapture"] if args.test_binary else ["cargo", "test", "--locked", "guided_pages_render", "--", "--nocapture"]
    subprocess.run(command, cwd=root, env=environment, check=True)
    destination.mkdir(parents=True, exist_ok=True)
    images = [convert_ppm(render_dir / f"step-{index}-1000.ppm", destination / f"{name}.png") for index, name in SCREENS]
    manifest = {
        "kind": "Compiled Slint UI, software-rendered with synthetic fixtures; no physical device or native desktop capture",
        "renderer": "Slint 1.19.1 software renderer",
        "sources": {name: hashlib.sha256((root / name).read_bytes()).hexdigest() for name in ["ui/app.slint", "src/ux_tests.rs", "Cargo.lock", "assets/io.github.UglyEgg.NibosCardInstaller.svg"]},
        "images": images,
    }
    (destination / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
    print(f"Wrote {len(images)} screenshots under {destination.relative_to(root)}")


if __name__ == "__main__":
    main()
