#!/usr/bin/env python3
"""Generate a pinned comparison catalog from local images and official release metadata."""
import argparse
import datetime
import hashlib
import json
import lzma
from pathlib import Path
import tempfile
import os


def build(release, sums, images):
    tag = release["tag_name"]
    if release.get("draft") or not tag.startswith("v"):
        raise ValueError("expected a published versioned release")
    date = release["published_at"][:10]
    datetime.date.fromisoformat(date)
    assets = {a["name"]: a for a in release["assets"]}
    entries = []
    editions = set()
    for path in images:
        if not path.is_file(): raise ValueError("image must be a regular file")
        name = path.name
        edition = name.split("-", 1)[0]
        if edition not in ["dslot", "nibos"] or name != f"{edition}-{tag[1:]}-rg-ds-plus.img.xz":
            raise ValueError("image edition, release and board must match")
        if edition in editions:
            raise ValueError("duplicate edition")
        editions.add(edition)
        asset = assets[name]
        url = f"https://github.com/abradburne/nibos/releases/download/{tag}/{name}"
        if asset["browser_download_url"] != url:
            raise ValueError("unexpected release asset URL")
        matching = [line.split()[0] for line in sums.splitlines()
                    if len(line.split()) == 2 and line.split()[1].lstrip("*") == name]
        if len(matching) != 1 or len(matching[0]) != 64:
            raise ValueError("missing or duplicate release checksum")
        compressed = hashlib.sha256()
        with path.open("rb") as stream:
            while chunk := stream.read(1024 * 1024): compressed.update(chunk)
        if compressed.hexdigest() != matching[0].lower() or path.stat().st_size != asset["size"]:
            raise ValueError("compressed image differs from the official release")
        expanded, length = hashlib.sha256(), 0
        with lzma.open(path, "rb") as stream:
            while chunk := stream.read(1024 * 1024):
                expanded.update(chunk)
                length += len(chunk)
                if length > 32 * 1024**3: raise ValueError("expanded image exceeds installer limit")
        if not length or length % 512: raise ValueError("invalid image length")
        entries.append(dict(
            name=("nibOS + DSlot — recommended" if edition == "dslot" else "Plain nibOS — advanced") + f" ({tag[1:]})",
            description=("RG DS+ TF1. Play games and contribute." if edition == "dslot" else "RG DS+ TF1. Shell and custom frontend.") + " Fresh install: back up games, saves and settings first.",
            icon="https://github.com/abradburne.png", website="https://github.com/abradburne/nibos",
            url=url, release_date=date, extract_size=length, extract_sha256=expanded.hexdigest(),
            image_download_size=path.stat().st_size, image_download_sha256=compressed.hexdigest(),
            devices=["rg-ds-plus"], init_format="none", architecture="armv8",
        ))
    if not entries: raise ValueError("at least one verified image is required")
    entries.sort(key=lambda e: not e["name"].startswith("nibOS +"))
    return {"imager":{"devices":[dict(name="Anbernic RG DS+", description="TF1 firmware card — community catalog; back up before writing",
            tags=["rg-ds-plus"], matching_type="exclusive", architecture="armv8", capabilities=[])]},
            "os_list": entries}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--release", type=Path, required=True)
    parser.add_argument("--checksums", type=Path, required=True)
    parser.add_argument("--image", type=Path, action="append", required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    catalog = build(json.loads(args.release.read_text()), args.checksums.read_text(), args.image)
    # Publish only after every selected image has passed both streaming hash passes.
    with tempfile.NamedTemporaryFile(mode="w", dir=args.output.parent, delete=False) as stream:
        temporary = Path(stream.name)
        try:
            json.dump(catalog, stream, indent=2)
            stream.write("\n")
            stream.flush()
            os.fsync(stream.fileno())
            stream.close()
            os.replace(temporary, args.output)
        finally:
            temporary.unlink(missing_ok=True)
    print(f"Verified {len(catalog['os_list'])} entries; wrote {args.output}")


if __name__ == "__main__":
    main()
