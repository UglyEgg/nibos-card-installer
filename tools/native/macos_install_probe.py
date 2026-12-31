#!/usr/bin/env python3
"""Owned installed Rust rejection/cancel proof. No admissible image or device I/O."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import plistlib
import platform
import stat
import subprocess

from macos_namespace_probe import APP, DOMAIN, absent, guard, identity
from macos_code_probe import authorized_operation, file_identity, command, SERVICE, SUDO

ROOT = Path(__file__).resolve().parents[2]
SOURCES = ROOT / 'out/install-fixtures'
DRIVER = ROOT / 'out/native-owned-code/code-smoke'
DIRECTORIES = [Path('.'), Path('Contents'), Path('Contents/MacOS'), Path('Contents/Library'),
    Path('Contents/Library/LaunchDaemons'), Path('Contents/_CodeSignature')]
FILES = [Path('Contents/MacOS/nibos-card-installer'), Path('Contents/MacOS/nibos-card-helper'),
    Path('Contents/Info.plist'), Path('Contents/Library/LaunchDaemons') / (SERVICE + '.plist'),
    Path('Contents/_CodeSignature/CodeResources')]


def absent_targets():
    # Fixed deliberately nonexistent names, lstat only. Never open any /dev node.
    for path in (Path('/dev/disk4294967295'), Path('/dev/rdisk4294967295')):
        absent(path)


def inputs():
    bundle = SOURCES / 'nibos-card-installer.app'
    if bundle.is_symlink() or not bundle.is_dir():
        raise RuntimeError('build the fixed Rust fixture bundle first')
    expected = set(DIRECTORIES[1:] + FILES)
    if {p.relative_to(bundle) for p in bundle.rglob('*')} != expected:
        raise RuntimeError('unexpected Rust bundle inventory')
    for relative in DIRECTORIES:
        path = bundle / relative
        if path.is_symlink() or not path.is_dir():
            raise RuntimeError('unsafe Rust fixture directory')
    leaves = [bundle / p for p in FILES] + [SOURCES / 'authorizer', DRIVER]
    for path in leaves:
        info = path.lstat()
        if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1:
            raise RuntimeError('unsafe Rust fixture input')
    return bundle


def probe():
    guard()  # Must precede mutation, administrator commands or target observation.
    absent(DOMAIN)
    absent_targets()
    bundle = inputs()
    directory_ids = {}
    file_ids = set()
    directories = [DOMAIN, *[APP / p for p in DIRECTORIES]]
    authorizer = DOMAIN / 'owned-fixture-authorizer'
    job = DOMAIN / 'owned-install-job.plist'
    installed = [APP / p for p in FILES] + [authorizer, job]
    bootstrapped = False
    bootstrap_attempted = False
    unloaded = True
    failures = []
    try:
        for path in directories:
            command(SUDO, '-n', '/bin/mkdir', '-m', '755', path)
            directory_ids[path] = identity(path)
        copies = [(bundle / relative, APP / relative, '755' if index < 2 else '644')
            for index, relative in enumerate(FILES)]
        copies.append((SOURCES / 'authorizer', authorizer, '755'))
        for source, destination, mode in copies:
            absent(destination)
            command(SUDO, '-n', '/usr/bin/install', '-o', 'root', '-g', 'wheel', '-m', mode, source, destination)
            value = file_identity(destination)
            file_ids.add(value)
            if value[2] != hashlib.sha256(source.read_bytes()).hexdigest() or stat.S_IMODE(destination.lstat().st_mode) != int(mode, 8):
                raise RuntimeError('installed Rust fixture differs from checked input')
        # Read-only actual policy validates protected ancestors, inherited ACL
        # policy and this exact signed pair before any auxiliary root execution.
        command(DRIVER, '--installed-pair')
        existing = subprocess.run([SUDO, '-n', '/bin/launchctl', 'print', 'system/' + SERVICE],
            capture_output=True, timeout=30)
        if (len(existing.stdout) + len(existing.stderr) > 16384 or existing.returncode == 0
            or b'Could not find service' not in existing.stdout + existing.stderr):
            raise RuntimeError('owned Rust helper service absence is unknown')
        source_job = SOURCES / 'owned-install-job.plist'
        with source_job.open('xb') as stream:
            stream.write(plistlib.dumps({'Label': SERVICE,
                'ProgramArguments': [str(APP / FILES[1]), '--native-operation-service'],
                'MachServices': {SERVICE: True}, 'ProcessType': 'Background'}))
        absent(job)
        command(SUDO, '-n', '/usr/bin/install', '-o', 'root', '-g', 'wheel', '-m', '644', source_job, job)
        file_ids.add(file_identity(job))
        if file_identity(job)[2] != hashlib.sha256(source_job.read_bytes()).hexdigest():
            raise RuntimeError('owned Rust job differs from its checked source')
        bootstrap_attempted = True; unloaded = False
        command(SUDO, '-n', '/bin/launchctl', 'bootstrap', 'system', job)
        bootstrapped = True
        expected_domain = {APP.name, authorizer.name, job.name}
        for case in ('--wrong-digest', '--invalid-xz', '--invalid-layout', '--cancel-upload', '--backup-absent-target', '--eject-absent-target'):
            absent_targets()
            if file_identity(authorizer) not in file_ids or stat.S_IMODE(authorizer.lstat().st_mode) != 0o755:
                raise RuntimeError('owned authorizer changed before use')
            if {p.name for p in DOMAIN.iterdir()} != expected_domain:
                raise RuntimeError('unexpected private staging entry before operation')
            try:
                authorized_operation(APP / FILES[0], case, authorizer)
            except Exception as error:
                # Case is from the fixed tuple above; never print credentials or wire data.
                raise RuntimeError('owned Rust fixed case failed: ' + case) from error
            if {p.name for p in DOMAIN.iterdir()} != expected_domain:
                raise RuntimeError('private staging entry remained after operation')
        command(DRIVER, '--installed-pair')
    except Exception as error:
        failures.append(error)
    finally:
        if bootstrapped:
            try:
                command(SUDO, '-n', '/bin/launchctl', 'bootout', 'system/' + SERVICE)
                unloaded = True
            except Exception as error:
                failures.append(error)
        try:
            if bootstrap_attempted and not unloaded:
                raise RuntimeError('owned Rust service cleanup is unknown; retain files for VM teardown')
            for path, expected in directory_ids.items():
                if identity(path) != expected:
                    raise RuntimeError('foreign Rust fixture ancestor; refuse cleanup')
            for path in installed:
                try:
                    value = file_identity(path)
                except FileNotFoundError:
                    continue
                if value not in file_ids:
                    raise RuntimeError('foreign Rust fixture file; refuse cleanup')
                command(SUDO, '-n', '/bin/rm', path)
            for path in reversed(directories):
                if path in directory_ids:
                    command(SUDO, '-n', '/bin/rmdir', path)
        except Exception as error:
            failures.append(error)
    if failures:
        raise ExceptionGroup('owned Rust operation proof or cleanup failed', failures)
    return {'commit': os.environ.get('GITHUB_SHA'), 'architecture': platform.machine(), 'production_rust_helper': True,
        'production_gui_controller': False, 'source_digest_rejection_verified': True,
        'malformed_source_rejection_verified': True, 'valid_xz_invalid_layout_rejection_verified': True,
        'partial_upload_cancellation_verified': True,
        'backup_absent_target_rejection_verified': True,
        'eject_absent_target_rejection_verified': True,
        'terminal_receipts_and_owned_finish_verified': True, 'published_staging_leftovers': False,
        'fixed_nonexistent_targets_verified': True, 'owned_namespace_removed': True,
        'authorization_source': 'ephemeral-root-owned-fixture', 'standard_user_consent_tested': False,
        'physical_operations_available': False, 'host_block_devices_opened': False}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--run-owned-install-fixture', action='store_true')
    parser.add_argument('--confirm-disposable-host', action='store_true')
    args = parser.parse_args()
    if not args.run_owned_install_fixture or not args.confirm_disposable_host:
        parser.error('explicit owned helper fixture confirmation is required')
    print(json.dumps(probe()))


if __name__ == '__main__':
    main()
