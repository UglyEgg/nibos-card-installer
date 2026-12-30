#!/usr/bin/env python3
"""Build an unsigned development PKG; never install or register a service."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import plistlib
import shutil
import subprocess
import sys
import tempfile
import tomllib
import xml.etree.ElementTree as ET

from build_macos_bootstrap import APP_ID, SERVICE_ID, ROOT, inspect_dependencies, macho_arch

PROTECTED_APP = Path('Library/Application Support') / APP_ID / 'nibos-card-installer.app'
LAUNCHER_APP = Path('Applications/nibOS Card Installer.app')


def component_policy(path):
    if path not in (PROTECTED_APP, LAUNCHER_APP):
        raise ValueError('unknown package component')
    return [{'RootRelativeBundlePath': path.name, 'BundleIsRelocatable': False,
             'BundleHasStrictIdentifier': True, 'BundleIsVersionChecked': True,
             'BundleOverwriteAction': 'upgrade'}]


def validate_bundle(info, daemon, version):
    if (info.get('CFBundleIdentifier') != APP_ID or info.get('CFBundleExecutable') != 'nibos-card-installer'
            or info.get('CFBundleShortVersionString') != version
            or info.get('LSMinimumSystemVersion') != '13.0'):
        raise ValueError('package requires the matching native application bundle')
    if daemon != {'Label': SERVICE_ID, 'BundleProgram': 'Contents/MacOS/nibos-card-helper',
                  'ProgramArguments': ['nibos-card-helper', '--native-operation-service'],
                  'MachServices': {SERVICE_ID: True}, 'ProcessType': 'Background'}:
        raise ValueError('package requires the fixed authenticated operation service')


def run(*args):
    return subprocess.run(list(map(str, args)), check=True, timeout=180)


def probe(binary, argument):
    result = subprocess.run([str(binary), argument], check=True, capture_output=True, timeout=20)
    if len(result.stdout) > 16384 or len(result.stderr) > 16384:
        raise ValueError('package identity response exceeds its limit')
    return json.loads(result.stdout)


def validate_identity(gui, helper, version, architecture):
    rust_arch = {'arm64': 'aarch64', 'x86_64': 'x86_64'}[architecture]
    if (gui.get('version') != version or gui.get('os') != 'macos' or gui.get('arch') != rust_arch
            or gui.get('dev_self_helper') is not False or gui.get('physical_cards_available') is not False):
        raise ValueError('development package requires the matching disabled native GUI')
    if (helper.get('kind') != 'nibos-native-helper' or helper.get('version') != version
            or helper.get('native_install_protocol') != 2):
        raise ValueError('package requires the matching isolated operation helper')


def package_component(contents):
    info = ET.fromstring(contents)
    allowed = {APP_ID + '.application': PROTECTED_APP, APP_ID + '.launcher': LAUNCHER_APP}
    path = allowed.get(info.get('identifier'))
    if (info.tag != 'pkg-info' or path is None or info.get('auth') != 'root'
            or info.get('install-location') != '/' + str(path.parent)
            or info.find('scripts') is not None):
        raise ValueError('package contains an unexpected install location, privilege or script')
    return path


def audit(package, expanded, expected_hashes, runner=None):
    runner = runner or run
    runner('/usr/sbin/pkgutil', '--expand-full', package, expanded)
    observations = set()
    for metadata in expanded.rglob('PackageInfo'):
        relative = package_component(metadata.read_bytes())
        if relative in observations:
            raise ValueError('duplicate package component')
        observations.add(relative)
        payload = metadata.parent / 'Payload'
        expected_entries = {relative.name} | ({'LICENSE.txt'} if relative == PROTECTED_APP else set())
        if not payload.is_dir() or {p.name for p in payload.iterdir()} != expected_entries:
            raise ValueError('package payload contains unexpected top-level files')
        if any(p.is_symlink() for p in payload.rglob('*')):
            raise ValueError('package payload contains an unexpected symlink')
        if (metadata.parent / 'Scripts').exists():
            raise ValueError('package contains installer scripts')
        runner('/usr/bin/codesign', '--verify', '--strict', '--deep', payload / relative.name)
        for path, expected in expected_hashes.items():
            path = Path(path)
            if path.is_relative_to(relative):
                extracted = payload / path.relative_to(relative.parent)
                if hashlib.sha256(extracted.read_bytes()).hexdigest() != expected:
                    raise ValueError('packaged executable differs from the checked payload')
    if observations != {PROTECTED_APP, LAUNCHER_APP}:
        raise ValueError('package does not contain exactly both required components')


def build(bundle, output):
    if sys.platform != 'darwin':
        raise RuntimeError('PKG assembly requires native macOS tools')
    version = tomllib.loads((ROOT / 'Cargo.toml').read_text())['package']['version']
    if bundle.is_symlink() or not bundle.is_dir() or bundle.suffix != '.app':
        raise ValueError('choose a regular native application bundle')
    if any(path.is_symlink() for path in bundle.rglob('*')):
        raise ValueError('development input bundle cannot contain symlinks')
    output = output.absolute()
    if os.path.lexists(output):
        raise ValueError('choose a new package output directory; existing paths are never replaced')
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='.nibos-pkg-', dir=output.parent) as temporary:
        stage = Path(temporary)
        payload = stage / 'payload'
        installed = payload / PROTECTED_APP
        installed.parent.mkdir(parents=True)
        shutil.copytree(bundle, installed)
        shutil.copyfile(ROOT / 'LICENSE', installed.parent / 'LICENSE.txt')
        info = plistlib.loads((installed / 'Contents/Info.plist').read_bytes())
        daemon = plistlib.loads((installed / 'Contents/Library/LaunchDaemons' / (SERVICE_ID + '.plist')).read_bytes())
        validate_bundle(info, daemon, version)
        gui = installed / 'Contents/MacOS/nibos-card-installer'
        helper = installed / 'Contents/MacOS/nibos-card-helper'
        arch = macho_arch(gui)
        if macho_arch(helper) != arch:
            raise ValueError('application and helper architectures differ')
        for executable in (gui, helper):
            inspect_dependencies(executable)
        launcher = payload / LAUNCHER_APP
        executable_dir = launcher / 'Contents/MacOS'
        executable_dir.mkdir(parents=True)
        launcher_binary = executable_dir / 'nibos-card-launcher'
        architecture = {0x1000007: 'x86_64', 0x100000c: 'arm64'}[arch]
        run('/usr/bin/clang', '-Werror', '-arch', architecture, '-mmacosx-version-min=13.0',
            ROOT / 'tools/macos_launcher.c', '-o', launcher_binary)
        if macho_arch(launcher_binary) != arch:
            raise ValueError('Finder launcher architecture differs from the application')
        inspect_dependencies(launcher_binary)
        launcher_info = {'CFBundleIdentifier': APP_ID + '.launcher', 'CFBundleName': 'nibOS Card Installer',
                         'CFBundleExecutable': 'nibos-card-launcher', 'CFBundlePackageType': 'APPL',
                         'CFBundleShortVersionString': version, 'CFBundleVersion': '1',
                         'LSMinimumSystemVersion': '13.0'}
        (launcher / 'Contents/Info.plist').write_bytes(plistlib.dumps(launcher_info))
        # Normalize only this new staging payload. No inherited ACL or set-ID mode
        # should become privileged package state. Installed ownership is recorded
        # by pkgbuild; no chown/admin access is needed during assembly.
        run('/bin/chmod', '-RN', payload)
        executables = {gui, helper, launcher_binary}
        for path in (payload, *payload.rglob('*')):
            if path.is_symlink():
                raise ValueError('package staging contains an unexpected symlink')
            path.chmod(0o755 if path.is_dir() or path in executables else 0o644)
        run('/usr/bin/codesign', '--verify', '--strict', '--deep', installed)
        validate_identity(probe(gui, '--build-info'), probe(helper, '--native-operation-version'), version, architecture)
        run('/usr/bin/codesign', '--force', '--sign', '-', '--options', 'runtime',
            '--identifier', APP_ID + '.launcher', launcher)
        run('/usr/bin/codesign', '--verify', '--strict', '--deep', launcher)
        # Each component starts inside its own install directory. Shared system
        # ancestors (Library, Application Support, Applications) are not payload
        # entries whose ownership/modes this package might reset.
        components = []
        for role, relative in [('application', PROTECTED_APP), ('launcher', LAUNCHER_APP)]:
            policy = stage / (role + '.plist')
            policy.write_bytes(plistlib.dumps(component_policy(relative)))
            component = stage / (role + '.pkg')
            run('/usr/bin/pkgbuild', '--root', payload / relative.parent, '--component-plist', policy,
                '--identifier', APP_ID + '.' + role, '--version', version,
                '--install-location', '/' + str(relative.parent), '--ownership', 'recommended', component)
            components.append(component)
        requirements = stage / 'requirements.plist'
        requirements.write_bytes(plistlib.dumps({'os': ['13.0'], 'arch': [architecture]}))
        complete = stage / 'complete'
        complete.mkdir()
        package = complete / ('nibos-card-installer-' + version + '-macos-' + architecture + '.pkg')
        run('/usr/bin/productbuild', '--product', requirements, '--package', components[0],
            '--package', components[1], '--identifier', APP_ID + '.pkg', '--version', version, package)
        if not package.is_file() or package.stat().st_size < 4096:
            raise RuntimeError('native builder did not produce a complete package')
        payload_hashes = {str(path.relative_to(payload)): hashlib.sha256(path.read_bytes()).hexdigest()
                          for path in sorted(executables)}
        audit(package, stage / 'expanded', payload_hashes)
        report = {'package': package.name, 'sha256': hashlib.sha256(package.read_bytes()).hexdigest(),
                  'version': version, 'arch': architecture, 'signing': 'unsigned-development-only',
                  'installed': False, 'service_registered': False, 'hardware_qualified': False,
                  'protected_application': '/' + str(PROTECTED_APP),
                  'finder_launcher': '/' + str(LAUNCHER_APP),
                  'payload_sha256': payload_hashes, 'expanded_components_verified': 2}
        (complete / 'package.json').write_text(json.dumps(report, indent=2) + '\n')
        output.mkdir()  # Exclusive reservation before publishing the complete directory.
        try:
            complete.rename(output)
        except BaseException:
            output.rmdir()
            raise
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--bundle', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    print(json.dumps(build(args.bundle, args.output)))


if __name__ == '__main__':
    main()
