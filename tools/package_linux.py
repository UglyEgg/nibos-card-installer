#!/usr/bin/env python3
"""Stage Linux packaging without installing host files or granting privileges."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
APP_ID = "io.github.UglyEgg.NibosCardInstaller"
FLATPAK_RUNTIME_REPO = "https://dl.flathub.org/repo/flathub.flatpakrepo"


def run(argv, **kwargs):
    return subprocess.run([str(a) for a in argv], check=True, timeout=600, **kwargs)


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def appdir(binary, helper, broker, output, preview=False):
    """Create exclusive unbundled input for linuxdeploy/appimagetool, never a release."""
    binary, helper, broker, output = binary.resolve(), helper.resolve(), broker.resolve(), output.absolute()
    info = json.loads(run([binary, "--build-info"], capture_output=True, text=True).stdout)
    if info.get("os") != "linux" or info.get("dev_self_helper") is not False:
        raise ValueError("packages require a native Linux build without dev-self-helper")
    if info.get("debug") and not preview:
        raise ValueError("debug input requires --preview; release staging needs a release build")
    for component in [helper, broker]:
        dynamic = run(["readelf", "-d", component], capture_output=True, text=True).stdout
        if "(RPATH)" in dynamic or "(RUNPATH)" in dynamic:
            raise ValueError("native host components must use system libraries, without embedded RPATH/RUNPATH")
        protocol = run([component, "--protocol-version"], capture_output=True, text=True).stdout.strip()
        if protocol != info.get("protocol"):
            raise ValueError("GUI/helper/broker protocol mismatch")
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".appdir-", dir=output.parent) as directory:
        stage = Path(directory) / "AppDir"
        stage.mkdir()
        curl = shutil.which("curl")
        if not curl: raise ValueError("curl is required as a bundled AppImage input")
        copies = {
            f"usr/share/doc/{APP_ID}/LICENSE": ROOT / "LICENSE",
            "usr/bin/curl": Path(curl),
            "usr/share/nibos-card-installer/host-helper/nibos-card-broker": broker,
            "usr/share/nibos-card-installer/host-helper/io.github.UglyEgg.NibosCardHost1.service": ROOT / "packaging/host/io.github.UglyEgg.NibosCardHost1.service",
            "usr/bin/nibos-card-installer": binary,
            "AppRun": ROOT / "packaging/appimage/AppRun",
            f"{APP_ID}.desktop": ROOT / f"packaging/{APP_ID}.desktop",
            f"{APP_ID}.svg": ROOT / f"assets/{APP_ID}.svg",
            f"{APP_ID}.png": ROOT / f"assets/{APP_ID}.png",
            ".DirIcon": ROOT / f"assets/{APP_ID}.png",
            f"usr/share/applications/{APP_ID}.desktop": ROOT / f"packaging/{APP_ID}.desktop",
            f"usr/share/icons/hicolor/scalable/apps/{APP_ID}.svg": ROOT / f"assets/{APP_ID}.svg",
            f"usr/share/icons/hicolor/256x256/apps/{APP_ID}.png": ROOT / f"assets/{APP_ID}.png",
            f"usr/share/metainfo/{APP_ID}.metainfo.xml": ROOT / f"packaging/{APP_ID}.metainfo.xml",
            "usr/share/nibos-card-installer/host-helper/nibos-card-helper": helper,
            f"usr/share/nibos-card-installer/host-helper/{APP_ID}.policy": ROOT / f"packaging/host/{APP_ID}.policy",
        }
        for name, source in copies.items():
            target = stage / name
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(source, target)
            target.chmod(0o755 if name in ["AppRun", "usr/bin/nibos-card-installer", "usr/bin/curl"] or name.endswith(("/nibos-card-helper", "/nibos-card-broker")) else 0o644)
        metadata = {"build": info, "preview": preview, "stage": "unbundled AppDir, not a distributable AppImage",
                    "inputs": {name: sha(source) for name, source in copies.items()}}
        (stage / "packaging-inputs.json").write_text(json.dumps(metadata, indent=2) + "\n")
        # mkdir is exclusive: never overwrite an earlier artifact or follow its symlink.
        output.mkdir()
        try:
            for item in stage.iterdir(): shutil.move(str(item), output / item.name)
        except BaseException:
            shutil.rmtree(output)
            raise
    return metadata


def image(appdir_path, linuxdeploy, appimagetool, output, runtime):
    """Use caller-provided, verified build tools; no automatic tool download/install."""
    stage = appdir_path.resolve()
    metadata = json.loads((stage / "packaging-inputs.json").read_text())
    for name, expected in metadata["inputs"].items():
        if sha(stage / name) != expected: raise ValueError(f"staged input changed: {name}")
    output = output.absolute()
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".appimage-", dir=output.parent) as directory:
        work = Path(directory)
        copy = work / "AppDir"
        shutil.copytree(stage, copy)
        # These are explicitly supplied trusted tool paths, not fetched executable code.
        run([linuxdeploy.resolve(), "--appdir", copy, "--executable", copy / "usr/bin/curl"],
            env=os.environ | {"NO_STRIP": "1"}, capture_output=True, text=True)
        artifact = work / "installer.AppImage"
        run([appimagetool.resolve(), "--runtime-file", runtime.resolve(),
             "--mksquashfs-opt=-processors", "--mksquashfs-opt=1", copy, artifact],
            capture_output=True, text=True)
        # Exclusive publication; failed builders leave no completed artifact behind.
        os.link(artifact, output)
    return {"file": output.name, "sha256": sha(output), "build": metadata["build"], "preview": metadata["preview"]}


def flatpak_source(output):
    """Freeze source and vendor locked crates; no SDK install or host permission change."""
    output = output.absolute()
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".flatpak-", dir=output.parent) as directory:
        stage = Path(directory)
        source = stage / "source"
        source.mkdir()
        for name in ["Cargo.toml", "Cargo.lock", "build.rs", "LICENSE", "README.md"]:
            shutil.copyfile(ROOT / name, source / name)
        for name in ["src", "ui", "assets", "packaging"]:
            shutil.copytree(ROOT / name, source / name)
        result = run(["cargo", "vendor", "--locked", "--offline", "cargo-vendor"], cwd=source,
                     capture_output=True, text=True)
        (source / ".cargo").mkdir()
        (source / ".cargo/config.toml").write_text(result.stdout)
        manifest = ROOT / f"packaging/flatpak/{APP_ID}.json"
        shutil.copyfile(manifest, stage / manifest.name)
        output.mkdir()
        try:
            for item in stage.iterdir(): shutil.move(str(item), output / item.name)
        except BaseException:
            shutil.rmtree(output)
            raise
    return {"manifest": str(output / manifest.name), "status": "source staging only; installed host bridge and package qualification pending"}


def flatpak_bundle(repo, output):
    """Export a development bundle with its runtime hint, without installing it."""
    repo, output = repo.resolve(strict=True), output.absolute()
    if not repo.is_dir(): raise ValueError("Flatpak input must be a repository directory")
    if output.suffix != ".flatpak": raise ValueError("Flatpak output must end in .flatpak")
    if os.path.lexists(output): raise FileExistsError(f"preserve existing output: {output}")
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".flatpak-bundle-", dir=output.parent) as directory:
        artifact = Path(directory) / "installer.flatpak"
        run(["flatpak", "build-bundle", repo, artifact, APP_ID, "master",
             "--runtime-repo=" + FLATPAK_RUNTIME_REPO], capture_output=True, text=True)
        if artifact.is_symlink() or not artifact.is_file() or not artifact.stat().st_size:
            raise ValueError("Flatpak builder did not produce a nonempty regular artifact")
        # Same-filesystem, exclusive publication. A failed export stays private.
        os.link(artifact, output)
    return {"file": output.name, "sha256": sha(output), "application": APP_ID,
            "branch": "master", "runtime_repo": FLATPAK_RUNTIME_REPO,
            "distribution": "development-only", "installed": False,
            "hardware_qualified": False}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="action", required=True)
    app = commands.add_parser("appdir")
    app.add_argument("--binary", type=Path, required=True)
    app.add_argument("--helper", type=Path, required=True)
    app.add_argument("--broker", type=Path, required=True)
    app.add_argument("--output", type=Path, required=True)
    app.add_argument("--preview", action="store_true")
    img = commands.add_parser("image")
    img.add_argument("--appdir", type=Path, required=True)
    img.add_argument("--linuxdeploy", type=Path, required=True)
    img.add_argument("--appimagetool", type=Path, required=True)
    img.add_argument("--output", type=Path, required=True)
    img.add_argument("--runtime", type=Path, required=True)
    fp = commands.add_parser("flatpak-source")
    fp.add_argument("--output", type=Path, required=True)
    bundle = commands.add_parser("flatpak-bundle")
    bundle.add_argument("--repo", type=Path, required=True)
    bundle.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    try:
        if args.action == "appdir": result = appdir(args.binary, args.helper, args.broker, args.output, args.preview)
        elif args.action == "image": result = image(args.appdir, args.linuxdeploy, args.appimagetool, args.output, args.runtime)
        elif args.action == "flatpak-source": result = flatpak_source(args.output)
        else: result = flatpak_bundle(args.repo, args.output)
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        details = getattr(error, "stderr", None) or ""
        if isinstance(details, bytes): details = details.decode("utf-8", errors="replace")
        parser.exit(1, f"Packaging failed: {error}\n{details[-4096:]}")
    print(json.dumps(result, indent=2))


if __name__ == "__main__": main()
