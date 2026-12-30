#!/usr/bin/env python3
"""Owned installed-code fixture on approved disposable runners. Never device I/O."""
import argparse
import hashlib
import json
import os
import plistlib
import platform
import select
from pathlib import Path
import stat
import subprocess

from macos_namespace_probe import APP, DOMAIN, absent, command as namespace_command, guard, identity, ready

ROOT = Path(__file__).resolve().parents[2]
FIXTURES = ROOT / 'out/code-fixtures'
DRIVER = ROOT / 'out/native-owned-code/code-smoke'
SUDO = '/usr/bin/sudo'
SERVICE = 'io.github.uglyegg.nibos-card-installer.helper'


def command(*args):
    if Path(str(args[0])) != DRIVER:
        return namespace_command(*args)
    run = subprocess.run(list(map(str, args)), capture_output=True, timeout=30)
    if run.returncode or len(run.stdout) > 16384 or len(run.stderr) > 16384:
        diagnostic = []
        if len(run.stderr) <= 16384:
            diagnostic = [json.loads(line.split(b'=', 1)[1]) for line in run.stderr.splitlines()
                          if line.startswith(b'NIBOS_CODE_META=')]
        raise RuntimeError('owned code driver failed: ' + json.dumps(diagnostic))
    return run


def file_identity(path):
    value = path.lstat()
    if not stat.S_ISREG(value.st_mode) or value.st_uid != 0 or value.st_nlink != 1:
        raise RuntimeError('installed fixture file identity is unsafe')
    return value.st_dev, value.st_ino, hashlib.sha256(path.read_bytes()).hexdigest()


OPERATION_STAGES = frozenset({
    'hosted', 'code_open', 'code_self', 'code_release', 'authorization_create',
    'authorization_right', 'authorization_external', 'form_write', 'form_read',
    'issuer_ack', 'authorization_items_release', 'authorization_release',
    'operation_begin', 'operation_activate', 'echo_read', 'operation_finish',
    'operation_replay', 'monitor_release', 'issuer_release_request',
    'issuer_release_sent', 'issuer_release_read', 'wire_receipt', 'wire_ack',
    'source_receipt', 'source_error_kind', 'backup_receipt', 'backup_target_rejection',
    'eject_receipt', 'eject_target_rejection',
})


def operation_metadata(output):
    """Whitelist numeric fixture observations; never return raw process output."""
    if len(output) > 16384:
        raise RuntimeError('owned operation diagnostics exceeded their bound')
    result = []
    for line in output.splitlines():
        if not line.startswith(b'NIBOS_OPERATION_META='):
            continue
        try:
            value = json.loads(line.split(b'=', 1)[1])
            valid = (type(value) is dict and set(value) == {'stage', 'code'}
                and value['stage'] in OPERATION_STAGES and type(value['code']) is int
                and -(2**31) <= value['code'] < 2**31 and len(result) < 32)
        except (ValueError, TypeError):
            valid = False
        if not valid:
            raise RuntimeError('owned operation diagnostics failed validation')
        result.append(value)
    return result


def authorized_byte_operation(executable, abandon):
    return authorized_operation(executable,
        '--abandon-descriptor-operation' if abandon else '--descriptor-operation')


def authorized_operation(executable, mode, authorizer=None):
    """A fresh root fixture grant, anonymous-pipe transfer, then explicit revoke.

    Never read the external form into Python, print issuer stdout, write it to a
    file, or pass it through argv/environment. This is not a user consent test.
    """
    guard()  # Even direct utility calls must not execute root outside an owned Mac runner.
    issuer = subprocess.Popen([SUDO, '-n', '/usr/bin/env', 'GITHUB_ACTIONS=true',
        'RUNNER_ENVIRONMENT=github-hosted', str(authorizer or executable), '--issue-fixture-right'],
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    receiver = None
    failures = []
    try:
        receiver = subprocess.Popen([str(executable), mode],
            stdin=issuer.stdout, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        issuer.stdout.close()  # Only the pinned receiver retains the read end.
        # The receiver requests issuer revocation only after its helper session
        # has completed. Read one public control byte, never the form pipe.
        readable, _, _ = select.select([receiver.stdout], [], [], 30)
        if not readable:
            raise RuntimeError('owned descriptor receiver did not reach issuer cleanup')
        request = receiver.stdout.read(1)
        if request == b'R':
            issuer.stdin.write(b'D'); issuer.stdin.flush()
        elif request:
            raise RuntimeError('unexpected owned descriptor control message')
        output, errors = receiver.communicate(timeout=30)
        metadata = operation_metadata(errors)
        if receiver.returncode or output:
            raise RuntimeError('owned descriptor receiver failed: ' + json.dumps({
                'exit': receiver.returncode, 'observations': metadata}))
        if request != b'R':
            raise RuntimeError('owned descriptor receiver skipped issuer cleanup')
    except Exception as error:
        failures.append(error)
    finally:
        if receiver is not None and receiver.poll() is None:
            try:
                receiver.terminate()  # Byte-only controller, never the helper.
                try:
                    receiver.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    receiver.kill(); receiver.wait(timeout=5)
            except Exception as error:
                failures.append(error)
        # Each cleanup is attempted even when an earlier pipe close failed.
        for stream in (issuer.stdout, issuer.stdin):
            try:
                stream.close()  # EOF also requests issuer revocation on failure.
            except Exception as error:
                failures.append(error)
        try:
            issuer.wait(timeout=70)  # Issuer's own revocation deadline is 60s.
            metadata = operation_metadata(issuer.stderr.read(16385))
            if issuer.returncode:
                raise RuntimeError('owned fixture right issuer failed: ' + json.dumps({
                    'exit': issuer.returncode, 'observations': metadata}))
        except Exception as error:
            failures.append(error)
        finally:
            issuer.stderr.close()
    if failures:
        raise ExceptionGroup('owned descriptor operation or revocation failed', failures)



def probe():
    guard()  # Must precede any administrator command or mutation.
    absent(DOMAIN)
    bundle = FIXTURES / 'nibos-card-installer.app'
    relative_directories = [Path('.'), Path('Contents'), Path('Contents/MacOS'),
                            Path('Contents/Library'), Path('Contents/Library/LaunchDaemons'),
                            Path('Contents/_CodeSignature')]
    relative_files = [Path('Contents/MacOS/nibos-card-installer'),
                      Path('Contents/MacOS/nibos-card-helper'), Path('Contents/Info.plist'),
                      Path('Contents/Library/LaunchDaemons/io.github.uglyegg.nibos-card-installer.helper.plist'),
                      Path('Contents/_CodeSignature/CodeResources')]
    # Refuse unknown, absent or aliased inputs before creating a root-owned tree.
    if DRIVER.is_symlink() or not DRIVER.is_file() or bundle.is_symlink():
        raise RuntimeError('build the fixed native code fixtures first')
    expected = set(relative_directories[1:] + relative_files)
    actual = {path.relative_to(bundle) for path in bundle.rglob('*')}
    if actual != expected:
        raise RuntimeError('sealed fixture has an unexpected inventory')
    for path in relative_directories:
        source = bundle / path
        if source.is_symlink() or not source.is_dir():
            raise RuntimeError('unsafe fixture directory')
    sources = [bundle / path for path in relative_files]
    for path in sources:
        if path.is_symlink() or not path.is_file():
            raise RuntimeError('unsafe fixture file')
    directories = [DOMAIN, *[APP / path for path in relative_directories]]
    installed_files = [APP / path for path in relative_files]
    files = installed_files[:2]
    held = files[0].with_name('controller-held')
    resource = APP / 'Contents/_CodeSignature/CodeResources'
    held_resource = resource.with_name('CodeResources-held')
    directory_ids = {}
    file_ids = set()
    process = None
    bootstrapped = False
    bootstrap_attempted = False
    job_unloaded = True
    failures = []
    try:
        for path in directories:
            command(SUDO, '-n', '/bin/mkdir', '-m', '755', path)
            directory_ids[path] = identity(path)
        for index, (source, destination) in enumerate(zip(sources, installed_files)):
            command(SUDO, '-n', '/usr/bin/install', '-o', 'root', '-g', 'wheel', '-m', '755' if index < 2 else '644', source, destination)
            value = file_identity(destination)
            file_ids.add(value)
            if value[2] != hashlib.sha256(source.read_bytes()).hexdigest():
                raise RuntimeError('installed fixture content differs from the signed source')
        command(DRIVER, '--installed-pair')
        for executable in files:
            command(executable)  # Ordinary user; assert own role and reject other role.
        # Pure setup preflight only: neither command calls SMAppService, changes
        # registration or requests an authorization right. Matching code alone
        # must not authorize registration from a user-writable bundle copy.
        command(files[0], '--registration-preflight')
        command(bundle / relative_files[0], '--reject-registration-copy')
        # Regression control for the original malformed fixture: all executable
        # metadata remains safe, but removing the resource seal must reject.
        absent(held_resource)
        original_resource = file_identity(resource)
        command(SUDO, '-n', '/bin/mv', resource, held_resource)
        if file_identity(held_resource) != original_resource:
            raise RuntimeError('resource seal changed while renaming')
        command(DRIVER, '--reject-installed-code')
        command(SUDO, '-n', '/bin/mv', held_resource, resource)
        if file_identity(resource) != original_resource:
            raise RuntimeError('resource seal was not restored')
        command(DRIVER, '--installed-pair')
        # Signatures do not cover POSIX permissions. Configuration and seals
        # must be protected too, without changing their signed bytes.
        for metadata in installed_files[2:]:
            original_mode = stat.S_IMODE(metadata.lstat().st_mode)
            command(SUDO, '-n', '/bin/chmod', '666', metadata)
            command(DRIVER, '--reject-installed-code')
            command(SUDO, '-n', '/bin/chmod', format(original_mode, 'o'), metadata)
            command(DRIVER, '--installed-pair')
        # POSIX ownership and a valid signature cannot hide unsafe mode or ACL.
        command(SUDO, '-n', '/bin/chmod', '777', files[0])
        command(DRIVER, '--reject-installed-code')
        command(SUDO, '-n', '/bin/chmod', '755', files[0])
        command(SUDO, '-n', '/bin/chmod', '+a', 'everyone allow write', files[0])
        if stat.S_IMODE(files[0].lstat().st_mode) != 0o755:
            raise RuntimeError('write ACL control changed POSIX mode')
        command(DRIVER, '--reject-installed-code')
        command(SUDO, '-n', '/bin/chmod', '-N', files[0])
        command(DRIVER, '--installed-pair')
        process = subprocess.Popen([str(DRIVER), '--hold-payload'], stdin=subprocess.PIPE,
                                   stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        ready(process, b'code-held\n')
        absent(held)
        original = file_identity(files[0])
        command(SUDO, '-n', '/bin/mv', files[0], held)
        if file_identity(held) != original:
            raise RuntimeError('held code file changed while renaming')
        # A symlink to the original signed file must still be refused.
        command(SUDO, '-n', '/bin/ln', '-s', held.name, files[0])
        command(DRIVER, '--reject-installed-code')
        if not files[0].is_symlink() or os.readlink(files[0]) != held.name:
            raise RuntimeError('fixture alias changed before removal')
        command(SUDO, '-n', '/bin/rm', files[0])
        command(SUDO, '-n', '/usr/bin/install', '-o', 'root', '-g', 'wheel', '-m', '755', sources[0], files[0])
        replacement = file_identity(files[0])
        file_ids.add(replacement)
        if replacement[:2] == original[:2]:
            raise RuntimeError('replacement reused retained file identity')
        process.stdin.write(b'C'); process.stdin.flush()
        ready(process, b'code-stale\n')
        if file_identity(files[0]) != replacement:
            raise RuntimeError('replacement changed before removal')
        command(SUDO, '-n', '/bin/rm', files[0])
        command(SUDO, '-n', '/bin/mv', held, files[0])
        if file_identity(files[0]) != original:
            raise RuntimeError('original code file was not restored')
        command(DRIVER, '--installed-pair')
        process.stdin.write(b'D'); process.stdin.flush()
        output, errors = process.communicate(timeout=30)
        if process.returncode or output or errors:
            raise RuntimeError('held code owner did not reject restoration and close')
        # Same separately approved root helper lifecycle scope; the fixture can
        # echo a nonce and reject a deliberately invalid right. Its worker factory
        # aborts if admission is reached; no valid grant, prompt or disk operation.
        existing = subprocess.run([SUDO, '-n', '/bin/launchctl', 'print', 'system/' + SERVICE],
                                  capture_output=True, timeout=30)
        if len(existing.stdout) + len(existing.stderr) > 16384 or existing.returncode == 0 or b'Could not find service' not in existing.stdout + existing.stderr:
            raise RuntimeError('cannot establish absence of the owned peer service')
        source_job = FIXTURES / 'owned-peer-job.plist'
        with source_job.open('xb') as stream:
            stream.write(plistlib.dumps({'Label': SERVICE,
                'ProgramArguments': [str(files[1]), '--native-service'],
                'MachServices': {SERVICE: True}, 'ProcessType': 'Background'}))
        job = DOMAIN / 'owned-peer-job.plist'
        absent(job)
        # Public job metadata contains only the fixed fixture path and service label.
        command(SUDO, '-n', '/usr/bin/install', '-o', 'root', '-g', 'wheel', '-m', '644', source_job, job)
        file_ids.add(file_identity(job)); installed_files.append(job)
        if file_identity(job)[2] != hashlib.sha256(source_job.read_bytes()).hexdigest():
            raise RuntimeError('installed peer job differs from its owned source')
        bootstrap_attempted = True
        job_unloaded = False
        command(SUDO, '-n', '/bin/launchctl', 'bootstrap', 'system', job)
        bootstrapped = True
        command(files[0], '--authenticated-probe')
        command(files[0], '--reject-invalid-operation')
        command(FIXTURES / 'peer-stranger')
        command(files[0], '--authenticated-probe')

        # Switch only the owned, nonce-only fixture service to a byte-only
        # worker. The packaged helper and its launchd plist are unchanged.
        command(SUDO, '-n', '/bin/launchctl', 'bootout', 'system/' + SERVICE)
        bootstrapped = False; job_unloaded = True
        source_byte_job = FIXTURES / 'owned-byte-job.plist'
        with source_byte_job.open('xb') as stream:
            stream.write(plistlib.dumps({'Label': SERVICE,
                'ProgramArguments': [str(files[1]), '--byte-operation-service'],
                'MachServices': {SERVICE: True}, 'ProcessType': 'Background',
                'EnvironmentVariables': {'GITHUB_ACTIONS': 'true',
                    'RUNNER_ENVIRONMENT': 'github-hosted'}}))
        if file_identity(job) not in file_ids:
            raise RuntimeError('owned job changed before replacing it')
        command(SUDO, '-n', '/usr/bin/install', '-o', 'root', '-g', 'wheel', '-m', '644', source_byte_job, job)
        file_ids.add(file_identity(job))
        if file_identity(job)[2] != hashlib.sha256(source_byte_job.read_bytes()).hexdigest():
            raise RuntimeError('installed byte job differs from its owned source')
        job_unloaded = False
        command(SUDO, '-n', '/bin/launchctl', 'bootstrap', 'system', job)
        bootstrapped = True
        authorized_byte_operation(files[0], False)
        authorized_byte_operation(files[0], True)
        command(files[0], '--authenticated-probe')

    except Exception as error:
        failures.append(error)
    finally:
        if bootstrapped:
            try:
                command(SUDO, '-n', '/bin/launchctl', 'bootout', 'system/' + SERVICE)
                job_unloaded = True
            except Exception as error:
                failures.append(error)
        if process is not None:
            try:
                if process.poll() is None:
                    process.kill()  # Only our metadata/signature test driver, never writer/helper.
                    process.wait(timeout=10)
            except Exception as error:
                failures.append(error)
            for stream in (process.stdin, process.stdout, process.stderr):
                if stream is not None:
                    try:
                        stream.close()
                    except Exception as error:
                        failures.append(error)
        try:
            if bootstrap_attempted and not job_unloaded:
                raise RuntimeError('peer job cleanup is uncertain; retain owned files for VM teardown')
            # Root-owned ancestors must still be exactly the ones we created.
            for path, expected in directory_ids.items():
                if identity(path) != expected:
                    raise RuntimeError('foreign fixture ancestor; refuse cleanup')
            for path in [*installed_files, held, held_resource]:
                try:
                    value = file_identity(path)
                except FileNotFoundError:
                    continue
                if value not in file_ids:
                    raise RuntimeError('unknown installed fixture file; refuse cleanup')
                command(SUDO, '-n', '/bin/rm', path)
            for path in reversed(directories):
                if path in directory_ids:
                    command(SUDO, '-n', '/bin/rmdir', path)  # Nonempty/foreign contents fail.
        except Exception as error:
            failures.append(error)
    if failures:
        raise ExceptionGroup('owned code proof or cleanup failed', failures)
    return {'commit': os.environ.get('GITHUB_SHA'), 'architecture': platform.machine(), 'installed_pair_verified': True, 'sealed_bundle_fixture': True, 'code_descriptor_counts_stable': True, 'authenticated_peer_echo_verified': True,
            'same_identifier_unrelated_sender_rejected': True,
            'unrelated_running_code_rejected': True, 'installed_running_roles_verified': True, 'unsafe_mode_rejected': True, 'unsafe_signed_metadata_mode_rejected': True,
            'protected_registration_preflight_verified': True,
            'matching_writable_copy_registration_preflight_rejected': True,
            'managed_registration_requested': False,
            'write_acl_rejected': True, 'missing_resource_seal_rejected': True, 'symlink_rejected': True,
            'held_file_replacement_rejected': True, 'restoration_does_not_revive_owner': True,
            'owned_namespace_removed': True, 'authorization_services_called': True,
            'invalid_authorization_operation_rejected': True, 'valid_authorization_granted': True,
            'authorization_source': 'ephemeral-root-owned-fixture', 'standard_user_consent_tested': False,
            'authorized_descriptor_handoff_verified': True, 'activation_required_before_worker_io': True,
            'running_operation_survives_bootstrap_deadline': True, 'control_loss_cleanup_verified': True,
            'completed_and_abandoned_form_replay_rejected': True,
            'issuer_reference_revoked_before_replay': True,
            'physical_operations_available': False, 'host_block_devices_opened': False}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--run-owned-code-fixture', action='store_true')
    parser.add_argument('--confirm-disposable-host', action='store_true')
    args = parser.parse_args()
    if not args.run_owned_code_fixture or not args.confirm_disposable_host:
        parser.error('explicit owned-helper fixture confirmation is required')
    print(json.dumps(probe()))


if __name__ == '__main__':
    main()
