#!/usr/bin/env python3
"""Approved owned-helper namespace fixture on disposable Mac runners; no device I/O."""
import argparse
import json
import os
from pathlib import Path
import select
import stat
import subprocess
import sys

from owned_media_probe import require_hosted_runner

ROOT = Path(__file__).resolve().parents[2]
DOMAIN = Path('/Library/Application Support/io.github.uglyegg.nibos-card-installer')
APP = DOMAIN / 'nibos-card-installer.app'
HELD = DOMAIN / 'held.app'
DRIVER = ROOT / 'out/native-owned-namespace/namespace-smoke'


def command(*args):
    run = subprocess.run(list(map(str, args)), capture_output=True, timeout=30)
    if run.returncode or len(run.stdout) > 16384 or len(run.stderr) > 16384:
        if Path(str(args[0])) == DRIVER and len(run.stderr) <= 16384:
            diagnostic = [json.loads(line.split(b'=', 1)[1]) for line in run.stderr.splitlines()
                          if line.startswith(b'NIBOS_NAMESPACE_META=')]
            if diagnostic:
                raise RuntimeError('owned namespace predicate failed: ' + json.dumps(diagnostic))
        raise RuntimeError(f'owned namespace command {Path(str(args[0])).name} failed')
    return run


def guard():
    require_hosted_runner(os.environ)
    if sys.platform != 'darwin' or os.geteuid() == 0:
        raise RuntimeError('namespace fixture needs an ordinary user on an owned Mac runner')


def identity(path):
    value = path.lstat()
    if not stat.S_ISDIR(value.st_mode) or value.st_uid != 0:
        raise RuntimeError('namespace fixture directory is not owned as expected')
    return value.st_dev, value.st_ino


def absent(path):
    try:
        path.lstat()
    except FileNotFoundError:
        return
    raise RuntimeError('refuse to replace an existing installed namespace')


def ready(process, expected):
    readable, _, _ = select.select([process.stdout], [], [], 30)
    if not readable or process.stdout.readline(128) != expected:
        raise RuntimeError('owned namespace holder did not reach its expected boundary')


def probe():
    guard()  # No filesystem mutation or administrator command precedes this gate.
    if DRIVER.is_symlink() or not DRIVER.is_file():
        raise RuntimeError('build the fixed owned namespace driver first')
    absent(DOMAIN)
    leaves = set()
    domain_id = None
    created = False
    process = None
    failures = []
    sudo = '/usr/bin/sudo'
    try:
        command(sudo, '-n', '/bin/mkdir', '-m', '755', DOMAIN)
        created = True
        domain_id = identity(DOMAIN)
        command(sudo, '-n', '/bin/mkdir', '-m', '755', APP)
        original = identity(APP)
        leaves.add(original)
        command(DRIVER, '--expect-available')
        mode = stat.S_IMODE(APP.lstat().st_mode)
        if mode != 0o755:
            raise RuntimeError('owned namespace fixture has unexpected mode')
        command(sudo, '-n', '/bin/chmod', '+a', 'everyone allow add_file', APP)
        if stat.S_IMODE(APP.lstat().st_mode) != mode:
            raise RuntimeError('ACL fixture changed POSIX mode; rejection would be ambiguous')
        command(DRIVER, '--expect-rejected')
        command(sudo, '-n', '/bin/chmod', '-N', APP)
        command(DRIVER, '--expect-available')
        process = subprocess.Popen([str(DRIVER), '--hold-replacement'], stdin=subprocess.PIPE,
                                   stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        ready(process, b'namespace-ready\n')
        absent(HELD)
        command(sudo, '-n', '/bin/mv', APP, HELD)
        if identity(HELD) != original:
            raise RuntimeError('owned namespace rename changed identity')
        command(sudo, '-n', '/bin/mkdir', '-m', '755', APP)
        replacement = identity(APP)
        leaves.add(replacement)
        if replacement == original:
            raise RuntimeError('replacement fixture reused the held identity')
        process.stdin.write(b'C'); process.stdin.flush()
        ready(process, b'namespace-replaced\n')
        if identity(APP) != replacement:
            raise RuntimeError('replacement changed before cleanup')
        command(sudo, '-n', '/bin/rmdir', APP)
        command(sudo, '-n', '/bin/mv', HELD, APP)
        if identity(APP) != original:
            raise RuntimeError('original namespace was not restored')
        # A fresh owner succeeds; the old owner must remain invalidated.
        command(DRIVER, '--expect-available')
        process.stdin.write(b'D'); process.stdin.flush()
        stdout, stderr = process.communicate(timeout=30)
        if process.returncode or stdout or stderr:
            raise RuntimeError('held namespace did not reject restoration and release cleanly')
    except Exception as error:
        failures.append(error)
    finally:
        if process is not None:
            try:
                if process.poll() is None:
                    process.kill()  # Only this metadata-only test process, never a writer.
                    process.wait(timeout=10)
            except Exception as error:
                failures.append(error)
            for stream in (process.stdin, process.stdout, process.stderr):
                if stream is not None:
                    try:
                        stream.close()
                    except Exception as error:
                        failures.append(error)
        if created:
            try:
                if domain_id is None or identity(DOMAIN) != domain_id:
                    raise RuntimeError('installed namespace ownership is uncertain; refuse cleanup')
                for path in (APP, HELD):
                    try:
                        current = identity(path)
                    except FileNotFoundError:
                        continue
                    if current not in leaves:
                        raise RuntimeError('foreign namespace directory encountered; refuse cleanup')
                    command(sudo, '-n', '/bin/chmod', '-N', path)
                    command(sudo, '-n', '/bin/rmdir', path)  # Refuses nonempty/foreign contents.
                if identity(DOMAIN) != domain_id:
                    raise RuntimeError('namespace domain changed before cleanup')
                command(sudo, '-n', '/bin/rmdir', DOMAIN)
            except Exception as error:
                failures.append(error)
    if failures:
        raise ExceptionGroup('owned namespace proof or cleanup failed', failures)
    return {'commit': os.environ.get('GITHUB_SHA'), 'empty_namespace_fixture': True,
            'installed_namespace_validated': True,
            'acl_write_grant_rejected_with_readonly_posix_mode': True,
            'held_replacement_rejected': True, 'restoration_does_not_revive_owner': True,
            'descriptor_counts_stable': True, 'owned_namespace_removed': True,
            'code_signatures_verified': False, 'authorization_services_called': False,
            'physical_operations_available': False, 'host_block_devices_opened': False}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--run-owned-namespace-fixture', action='store_true')
    parser.add_argument('--confirm-disposable-host', action='store_true')
    args = parser.parse_args()
    if not args.run_owned_namespace_fixture or not args.confirm_disposable_host:
        parser.error('explicit owned-helper fixture confirmation is required')
    print(json.dumps(probe()))


if __name__ == '__main__':
    main()
