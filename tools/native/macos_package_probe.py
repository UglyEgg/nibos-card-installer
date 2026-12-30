#!/usr/bin/env python3
"""Owned native package install/remove fixture; no service setup or media access."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import plistlib
import stat
import subprocess
import sys
import tempfile
import tomllib

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import build_macos_package as package
import macos_gui_probe
from macos_namespace_probe import absent, guard

ROOT = Path(__file__).resolve().parents[2]
INPUT = ROOT / 'out/macos-package-fixture'
DOMAIN = Path('/') / package.PROTECTED_APP.parent
APP = Path('/') / package.PROTECTED_APP
LAUNCHER = Path('/') / package.LAUNCHER_APP
RECEIPTS = (package.APP_ID + '.application', package.APP_ID + '.launcher')
SUDO = '/usr/bin/sudo'


def command(*args, timeout=30):
    result = subprocess.run(list(map(str, args)), capture_output=True, timeout=timeout)
    if result.returncode or len(result.stdout) > 65536 or len(result.stderr) > 65536:
        raise RuntimeError(f'owned package command {Path(str(args[0])).name} failed ({result.returncode})')
    return result


def receipt_present(identifier):
    result = subprocess.run(['/usr/sbin/pkgutil', '--pkg-info-plist', identifier], capture_output=True, timeout=15)
    if result.returncode:
        # Exact receipt-file absence distinguishes missing receipt from query failure.
        for suffix in ('.plist', '.bom'):
            absent(Path('/var/db/receipts') / (identifier + suffix))
        return False
    if len(result.stdout) > 16384 or plistlib.loads(result.stdout).get('pkgid') != identifier:
        raise RuntimeError('unexpected package receipt identity')
    return True


def file_record(path):
    value = path.lstat()
    if stat.S_ISLNK(value.st_mode) or not (stat.S_ISDIR(value.st_mode) or stat.S_ISREG(value.st_mode)):
        raise RuntimeError('unexpected installed package file type')
    return {'directory': stat.S_ISDIR(value.st_mode), 'mode': stat.S_IMODE(value.st_mode),
            'sha256': None if stat.S_ISDIR(value.st_mode) else hashlib.sha256(path.read_bytes()).hexdigest()}


def validate_owned_inventory(expected):
    actual = set()
    for root in (DOMAIN, LAUNCHER):
        if not os.path.lexists(root):
            continue
        if root.is_symlink() or not root.is_dir():
            raise RuntimeError('installed root was replaced; refuse cleanup')
        actual.add(root)
        actual.update(root.rglob('*'))
    if not actual <= expected.keys():
        raise RuntimeError('foreign installed contents encountered; refuse cleanup')
    for path in actual:
        if path.lstat().st_uid != 0 or file_record(path) != expected[path]:
            raise RuntimeError('installed package identity/content/mode changed; refuse cleanup')
    return actual


def verify_signed_source(report):
    # codesign transforms executable bytes. The package contains the freshly
    # assembled, signed bundle, not the pre-signing Cargo outputs. Assembly's
    # exclusive output guard and this fixed path bind it to this job's build.
    bundle = ROOT / 'out/macos-package-input/nibos-card-installer.app'
    if bundle.is_symlink() or not bundle.is_dir() or any(p.is_symlink() for p in bundle.rglob('*')):
        raise RuntimeError('build the fixed signed package input bundle first')
    for name in ('nibos-card-installer', 'nibos-card-helper'):
        path = bundle / 'Contents/MacOS' / name
        relative = str(package.PROTECTED_APP / 'Contents/MacOS' / name)
        if not path.is_file() or hashlib.sha256(path.read_bytes()).hexdigest() != report['payload_sha256'][relative]:
            raise RuntimeError('package does not contain the current signed bundle executables')


def probe():
    guard()  # Host/platform/user confirmation BEFORE any installer/receipt mutation.
    absent(DOMAIN)
    absent(LAUNCHER)
    for identifier in RECEIPTS:
        if receipt_present(identifier):
            raise RuntimeError('refuse an existing package receipt')
    if INPUT.is_symlink() or not INPUT.is_dir():
        raise RuntimeError('build the fixed owned package input first')
    report_path = INPUT / 'package.json'
    if report_path.is_symlink() or report_path.stat().st_size > 16384:
        raise RuntimeError('unexpected package report')
    report = json.loads(report_path.read_bytes())
    filename = report.get('package')
    version = tomllib.loads((ROOT / 'Cargo.toml').read_text())['package']['version']
    if filename not in (f'nibos-card-installer-{version}-macos-arm64.pkg',
                        f'nibos-card-installer-{version}-macos-x86_64.pkg'):
        raise RuntimeError('unexpected package filename')
    source = INPUT / filename
    if source.is_symlink() or not source.is_file() or hashlib.sha256(source.read_bytes()).hexdigest() != report['sha256']:
        raise RuntimeError('package bytes differ from their audited build')
    if report.get('installed') is not False or report.get('service_registered') is not False or report.get('hardware_qualified') is not False:
        raise RuntimeError('package report has unexpected qualification claims')
    verify_signed_source(report)
    shared = [Path('/Library'), Path('/Library/Application Support'), Path('/Applications')]
    def parent_record(path):
        data = path.lstat()
        return data.st_dev, data.st_ino, data.st_uid, data.st_gid, stat.S_IMODE(data.st_mode)
    parents = {path: parent_record(path) for path in shared}
    with tempfile.TemporaryDirectory(prefix='nibos-owned-package-') as temporary:
        expanded = Path(temporary) / 'expanded'
        package.audit(source, expanded, report['payload_sha256'], runner=command)
        expected = {DOMAIN: {'directory': True, 'mode': 0o755, 'sha256': None}}
        for metadata in expanded.rglob('PackageInfo'):
            relative = package.package_component(metadata.read_bytes())
            payload = metadata.parent / 'Payload'
            for node in payload.rglob('*'):
                installed = Path('/') / relative.parent / node.relative_to(payload)
                expected[installed] = file_record(node)
        failures, install_attempted, installer_finished, owned_ids = [], False, False, None
        gui_observer = None
        try:
            install_attempted = True
            result = subprocess.run([SUDO, '-n', '/usr/sbin/installer', '-pkg', str(source), '-target', '/'],
                                    capture_output=True, timeout=180)
            # A killed/timed-out client does not prove installerd has stopped.
            # Never race file removal against an uncertain installer transaction.
            installer_finished = result.returncode >= 0
            if installer_finished:
                current = validate_owned_inventory(expected)
                owned_ids = {p: (p.lstat().st_dev, p.lstat().st_ino) for p in current}
            if result.returncode or len(result.stdout) > 65536 or len(result.stderr) > 65536:
                raise RuntimeError('owned installer transaction did not complete normally')
            if validate_owned_inventory(expected) != expected.keys():
                raise RuntimeError('installation did not produce the complete audited payload')
            if any(parent_record(path) != value for path, value in parents.items()):
                raise RuntimeError('installer changed shared system ancestor ownership/mode')
            for identifier in RECEIPTS:
                if not receipt_present(identifier):
                    raise RuntimeError('installed component receipt is missing')
            gui = APP / 'Contents/MacOS/nibos-card-installer'
            info = json.loads(command(gui, '--build-info').stdout)
            if info.get('os') != 'macos' or info.get('physical_cards_available') is not False or info.get('dev_self_helper') is not False:
                raise RuntimeError('installed GUI capability report is unexpected')
            preflight = json.loads(command(gui, '--native-helper-registration-preflight').stdout)
            if preflight != {'protected_setup_source_verified': True, 'registration_requested': False,
                             'service_management_queried': False, 'physical_operations_available': False}:
                raise RuntimeError('installed GUI source preflight did not verify the protected payload')
            status = json.loads(command(gui, '--native-helper-status').stdout)
            if status.get('state') not in ('not_registered', 'not_found'):
                raise RuntimeError('package unexpectedly activated or requested a managed service')
            command('/usr/bin/codesign', '--verify', '--strict', '--deep', APP)
            command('/usr/bin/codesign', '--verify', '--strict', '--deep', LAUNCHER)
            gui_observer = macos_gui_probe.WindowObserver()
            gui_startup = macos_gui_probe.probe(gui, gui_observer)
            status_after_gui = json.loads(command(gui, '--native-helper-status').stdout)
            if status_after_gui.get('state') not in ('not_registered', 'not_found'):
                raise RuntimeError('idle GUI unexpectedly changed managed helper setup state')
        except Exception as error:
            failures.append(error)
        finally:
            if install_attempted and not installer_finished:
                failures.append(RuntimeError('installer completion is unknown; no concurrent cleanup attempted'))
            if install_attempted and installer_finished:
                try:
                    if gui_observer is not None and not gui_observer.settled:
                        raise RuntimeError('owned GUI process exit is unknown; no package cleanup attempted')
                    if owned_ids is None:
                        raise RuntimeError('no verified installed identity; refuse cleanup')
                    actual = validate_owned_inventory(expected)
                    if actual != owned_ids.keys():
                        raise RuntimeError('installed inventory changed before cleanup')
                    # Remove only audited, unchanged owned entries. No recursive
                    # privileged deletion and no shared ancestor modification.
                    for path in sorted(actual, key=lambda p: len(p.parts), reverse=True):
                        data = path.lstat()
                        if (data.st_dev, data.st_ino) != owned_ids[path]:
                            raise RuntimeError('installed entry was replaced before cleanup')
                        command(SUDO, '-n', '/bin/rmdir' if expected[path]['directory'] else '/bin/rm', path)
                    for identifier in RECEIPTS:
                        if receipt_present(identifier):
                            command(SUDO, '-n', '/usr/sbin/pkgutil', '--forget', identifier)
                    absent(DOMAIN)
                    absent(LAUNCHER)
                    if any(receipt_present(identifier) for identifier in RECEIPTS):
                        raise RuntimeError('owned package receipt remains after removal')
                    if any(parent_record(path) != value for path, value in parents.items()):
                        raise RuntimeError('shared ancestor changed through package cleanup')
                except Exception as error:
                    failures.append(error)
        if failures:
            raise ExceptionGroup('owned package installation proof or cleanup failed', failures)
    return {'commit': os.environ.get('GITHUB_SHA'), 'package_sha256': report['sha256'],
            'debug_payload': info.get('debug'), 'installed_gui_startup': gui_startup,
            'native_package_installed': True, 'installed_payload_verified': True,
            'protected_setup_source_verified': True, 'shared_ancestor_identity_and_modes_unchanged': True,
            'owned_payload_and_receipts_removed': True, 'managed_registration_requested': False,
            'finder_launch_tested': False, 'standard_user_consent_tested': False,
            'physical_reader_qualified': False, 'host_block_devices_opened': False}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--run-owned-package-fixture', action='store_true')
    parser.add_argument('--confirm-disposable-host', action='store_true')
    args = parser.parse_args()
    if not args.run_owned_package_fixture or not args.confirm_disposable_host:
        parser.error('explicit owned package fixture confirmation is required')
    print(json.dumps(probe()))


if __name__ == '__main__':
    main()
