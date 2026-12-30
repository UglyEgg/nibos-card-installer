#!/usr/bin/env python3
"""Assemble an ad-hoc signed development bundle; never registers or starts a helper."""
import argparse
import json
import os
from pathlib import Path, PurePosixPath
import plistlib
import shutil
import struct
import subprocess
import sys
import tempfile
import tomllib

APP_ID = 'io.github.uglyegg.nibos-card-installer'
SERVICE_ID = APP_ID + '.helper'
ROOT = Path(__file__).resolve().parents[1]


def macho_arch(path):
    if path.is_symlink() or not path.is_file():
        raise RuntimeError('bundle inputs must be regular native executables')
    with path.open('rb') as f:
        header = f.read(32)
    if len(header) != 32 or header[:4] != b'\xcf\xfa\xed\xfe':
        raise RuntimeError('bundle input is not a native 64-bit Mach-O executable')
    arch = struct.unpack_from('<I', header, 4)[0]
    if arch not in (0x1000007, 0x100000c):
        raise RuntimeError('unsupported native bundle architecture')
    return arch


def inspect_dependencies(binary):
    run = subprocess.run(['/usr/bin/otool', '-L', str(binary)], capture_output=True,
                         text=True, check=True, timeout=60)
    if len(run.stdout) > 1024 * 1024 or len(run.stderr) > 16384:
        raise RuntimeError('native dependency report exceeded its limit')
    lines = run.stdout.splitlines()
    if len(lines) < 2 or lines[0] != str(binary) + ':':
        raise RuntimeError('unrecognized native dependency report')
    for line in lines[1:]:
        dependency, separator, version = line.strip().partition(' (compatibility version ')
        if not separator or not version.endswith(')') or '..' in PurePosixPath(dependency).parts:
            raise RuntimeError('unrecognized native dependency entry')
        if not dependency.startswith(('/usr/lib/', '/System/Library/Frameworks/')):
            raise RuntimeError('bundle requires a non-system dynamic library; build with standalone-core')


def build(profile, output):
    if sys.platform != 'darwin':
        raise RuntimeError('macOS bootstrap assembly requires native macOS tools')
    binary = ROOT / 'target' / profile / 'nibos-card-installer'
    helper = ROOT / 'crates/native-helper/target' / profile / 'nibos-card-helper'
    version = tomllib.loads((ROOT / 'Cargo.toml').read_text())['package']['version']
    return assemble(binary, helper, output, version)


def assemble(binary, helper, output, version):
    """Unprivileged assembly shared by the shipped build and native fixtures."""
    if sys.platform != 'darwin':
        raise RuntimeError('macOS bootstrap assembly requires native macOS tools')
    if macho_arch(binary) != macho_arch(helper):
        raise RuntimeError('application and helper architectures differ')
    for executable in (binary, helper):
        inspect_dependencies(executable)
    output = output.absolute()
    if output.suffix != '.app' or os.path.lexists(output):
        raise RuntimeError('choose a new .app output; existing paths are never replaced')
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='.nibos-macos-build-', dir=output.parent) as directory:
        bundle = Path(directory) / output.name
        executable_dir = bundle / 'Contents/MacOS'
        daemon_dir = bundle / 'Contents/Library/LaunchDaemons'
        executable_dir.mkdir(parents=True)
        daemon_dir.mkdir(parents=True)
        shutil.copy2(binary, executable_dir / 'nibos-card-installer')
        shutil.copy2(helper, executable_dir / 'nibos-card-helper')
        info = {'CFBundleIdentifier': APP_ID, 'CFBundleExecutable': 'nibos-card-installer',
                'CFBundleName': 'nibOS Card Installer', 'CFBundlePackageType': 'APPL',
                'CFBundleShortVersionString': version, 'CFBundleVersion': '1',
                'LSMinimumSystemVersion': '13.0', 'NSHighResolutionCapable': True}
        daemon = {'Label': SERVICE_ID,
                  'BundleProgram': 'Contents/MacOS/nibos-card-helper',
                  'ProgramArguments': ['nibos-card-helper', '--native-operation-service'],
                  'MachServices': {SERVICE_ID: True}, 'ProcessType': 'Background'}
        (bundle / 'Contents/Info.plist').write_bytes(plistlib.dumps(info))
        (daemon_dir / (SERVICE_ID + '.plist')).write_bytes(plistlib.dumps(daemon))
        for path, identifier in [(executable_dir / 'nibos-card-helper', SERVICE_ID), (bundle, APP_ID)]:
            subprocess.run(['/usr/bin/codesign', '--force', '--sign', '-', '--options', 'runtime', '--identifier', identifier, str(path)], check=True, timeout=60)
        subprocess.run(['/usr/bin/codesign', '--verify', '--strict', '--deep', str(bundle)], check=True, timeout=60)
        # Reserve the destination exclusively before publishing this complete staging tree.
        output.mkdir()
        try:
            bundle.rename(output)
        except BaseException:
            output.rmdir()
            raise
    return output


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--profile', choices=['debug', 'release'], default='debug')
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    output = build(args.profile, args.output)
    print(json.dumps({'bundle': str(output), 'signing': 'ad-hoc-development-only',
                      'helper_registered': False, 'physical_operations_available': False,
                      'service_entry': '--native-operation-service',
                      'operation_service_activated': False,
                      'standalone_distribution_qualified': False}))


if __name__ == '__main__':
    main()
