#!/usr/bin/env python3
"""Explicitly authorized hosted-VM helper lifecycle test. No device operations."""
import argparse
import ctypes as C
import hashlib
import json
import lzma
import os
from pathlib import Path
import plistlib
import re
import shutil
import subprocess
import sys
import tempfile
import time
import uuid

ROOT = Path(__file__).resolve().parents[2]
SERVICE = 'io.github.uglyegg.nibos-card-installer.helper'


def command(*args, allow_failure=False, timeout=45, environment=None):
    run = subprocess.run(list(map(str, args)), capture_output=True, timeout=timeout, env=environment)
    if not allow_failure and run.returncode:
        raise RuntimeError(f'{Path(str(args[0])).name} failed with status {run.returncode}')
    if len(run.stdout) > 1024 * 1024 or len(run.stderr) > 1024 * 1024:
        raise RuntimeError('helper test command exceeded observation bound')
    return run


def digest(path):
    with path.open('rb') as f:
        return hashlib.file_digest(f, 'sha256').hexdigest()


def validation_fixture(path, expanded_bytes):
    """An exclusive regular-file fixture; no expanded image or device is created."""
    if type(expanded_bytes) is not int or not 0 < expanded_bytes <= 8 * 1024 * 1024 * 1024:
        raise ValueError('validation fixture must expand to at most 8 GiB')
    zeros = bytes(1024 * 1024)
    with lzma.open(path, 'xb', preset=0) as output:
        remaining = expanded_bytes
        while remaining:
            size = min(remaining, len(zeros))
            output.write(zeros[:size])
            remaining -= size


def mac_test():
    if os.geteuid() == 0:
        raise RuntimeError('the client test must remain unprivileged')
    bundle = ROOT / 'out/macos-helper-test/nibos-card-installer.app'
    client = bundle / 'Contents/MacOS/nibos-card-installer'
    helper = bundle / 'Contents/MacOS/nibos-card-helper'
    command('/usr/bin/codesign', '--verify', '--strict', '--deep', bundle)
    expected = digest(helper)
    # Do not alter an existing system job or an existing helper directory.
    existing = command('sudo', '-n', '/bin/launchctl', 'print', 'system/' + SERVICE, allow_failure=True)
    if existing.returncode == 0:
        raise RuntimeError('a system job already uses the helper label')
    text = (existing.stdout + existing.stderr).decode(errors='replace')
    if 'Could not find service' not in text:
        raise RuntimeError('cannot establish absence of the system test job')
    parent = Path('/Library/PrivilegedHelperTools')
    directory = parent / (SERVICE + '.probe-' + uuid.uuid4().hex)
    destination = directory / 'nibos-card-helper'
    job = directory / 'helper.plist'
    created_parent = created_directory = installed = bootstrapped = False
    failures, observation = [], None
    with tempfile.TemporaryDirectory(prefix='nibos-helper-job-') as temporary:
        source_job = Path(temporary) / 'helper.plist'
        source_job.write_bytes(plistlib.dumps({'Label': SERVICE,
            'ProgramArguments': [str(destination), '--native-service'],
            'MachServices': {SERVICE: True}, 'ProcessType': 'Background'}))
        job_digest = digest(source_job)
        try:
            if not parent.exists():
                command('sudo', '-n', '/bin/mkdir', parent)
                created_parent = True
            st = parent.lstat()
            if parent.is_symlink() or not parent.is_dir() or st.st_uid != 0 or st.st_mode & 0o022:
                raise RuntimeError('unexpected privileged helper parent')
            command('sudo', '-n', '/bin/mkdir', directory)  # Exclusive creation; no -p.
            created_directory = True
            command('sudo', '-n', '/bin/chmod', '-N', directory)
            command('sudo', '-n', '/bin/chmod', '700', directory)
            command('sudo', '-n', '/usr/bin/install', '-o', 'root', '-g', 'wheel', '-m', '755', helper, destination)
            installed = True
            command('sudo', '-n', '/bin/chmod', '-N', destination)
            command('sudo', '-n', '/usr/bin/install', '-o', 'root', '-g', 'wheel', '-m', '600', source_job, job)
            command('sudo', '-n', '/bin/launchctl', 'bootstrap', 'system', job)
            bootstrapped = True

            def probe():
                value = json.loads(command(client, '--probe-native-helper').stdout)
                if (value.get('native_bootstrap_protocol') != 1
                        or value.get('kernel_peer_uid') != 0
                        or value.get('physical_operations_available') is not False):
                    raise RuntimeError('root-peer probe returned an invalid observation')

            probe()
            deadline = time.monotonic() + 45
            while True:
                state = command('sudo', '-n', '/bin/launchctl', 'print', 'system/' + SERVICE).stdout.decode(errors='replace')
                running = re.search(r'^\s*pid = [0-9]+\s*$', state, re.M)
                if not running and 'last exit code = 0' in state:
                    break
                if time.monotonic() >= deadline:
                    raise RuntimeError('helper did not exit cleanly after its idle deadline')
                time.sleep(0.5)
            probe()  # A new launchd process must serve this fresh connection.
            observation = {'root_peer_verified': True, 'idle_exit_observed': True,
                           'subsequent_probe_passed': True,
                           'managed_registration_ui_qualified': False}
        except Exception as error:
            failures.append(error)
        finally:
            if bootstrapped:
                try: command('sudo', '-n', '/bin/launchctl', 'bootout', 'system/' + SERVICE)
                except Exception as error: failures.append(error)
            if installed:
                try:
                    actual = command('sudo', '-n', '/usr/bin/shasum', '-a', '256', destination).stdout.decode().split()[0]
                    if actual != expected: raise RuntimeError('installed helper changed; refuse foreign cleanup')
                    command('sudo', '-n', '/bin/rm', destination)
                except Exception as error: failures.append(error)
            if created_directory:
                try:
                    actual = command('sudo', '-n', '/usr/bin/shasum', '-a', '256', job, allow_failure=True)
                    if actual.returncode == 0:
                        if actual.stdout.decode().split()[0] != job_digest: raise RuntimeError('installed job changed; refuse foreign cleanup')
                        command('sudo', '-n', '/bin/rm', job)
                    command('sudo', '-n', '/bin/rmdir', directory)
                except Exception as error: failures.append(error)
            if created_parent:
                try: command('sudo', '-n', '/bin/rmdir', parent)
                except Exception as error: failures.append(error)
    if failures: raise ExceptionGroup('owned macOS helper test or cleanup failed', failures)
    return observation


def windows_test():
    shell = C.WinDLL('shell32', use_last_error=True)
    ole = C.WinDLL('ole32', use_last_error=True)
    kernel = C.WinDLL('kernel32', use_last_error=True)
    class Guid(C.Structure):
        _fields_ = [('bytes', C.c_ubyte * 16)]
    get = shell.SHGetKnownFolderPath
    get.argtypes = [C.POINTER(Guid), C.c_uint32, C.c_void_p, C.POINTER(C.c_void_p)]
    get.restype = C.c_int32
    ole.CoTaskMemFree.argtypes = [C.c_void_p]
    ole.CoTaskMemFree.restype = None
    folder_id = Guid((C.c_ubyte * 16).from_buffer_copy(uuid.UUID('905e63b6-c1bf-494e-b29c-65b732d3d21a').bytes_le))
    pointer = C.c_void_p()
    status = get(C.byref(folder_id), 0, None, C.byref(pointer))
    try:
        if status != 0 or not pointer: raise RuntimeError('cannot resolve native Program Files')
        parent = Path(C.wstring_at(pointer))
    finally:
        ole.CoTaskMemFree(pointer)
    buffer = C.create_unicode_buffer(32768)
    kernel.GetSystemWindowsDirectoryW.argtypes = [C.c_wchar_p, C.c_uint32]
    kernel.GetSystemWindowsDirectoryW.restype = C.c_uint32
    length = kernel.GetSystemWindowsDirectoryW(buffer, len(buffer))
    if not 0 < length < len(buffer): raise RuntimeError('cannot resolve native Windows tools')
    icacls = Path(buffer.value) / 'System32/icacls.exe'
    directory = parent / 'nibOS Card Installer'
    destination = directory / 'nibos-card-helper.exe'
    helper = ROOT / 'crates/native-helper/target/x86_64-pc-windows-msvc/release/nibos-card-helper.exe'
    worker = ROOT / 'tools/native-worker/target/debug/nibos-native-io-worker.exe'
    version = json.loads(command(helper, '--native-bootstrap-version').stdout)
    if (version.get('crt_static') is not True or version.get('physical_operations_available') is not True
            or version.get('native_install_protocol') != 2):
        raise RuntimeError('the test requires the isolated static-CRT helper')
    if os.path.lexists(directory): raise RuntimeError('preserve the existing helper installation')
    expected = digest(helper)
    created = copied = False
    failures, observation = [], None
    try:
        directory.mkdir()  # Exclusive, no replacement or recursive creation.
        created = True
        command(icacls, directory, '/setowner', '*S-1-5-32-544')
        command(icacls, directory, '/inheritance:r')
        command(icacls, directory, '/grant:r', '*S-1-5-18:(OI)(CI)F', '*S-1-5-32-544:(OI)(CI)F', '*S-1-5-32-545:(OI)(CI)RX')
        shutil.copyfile(helper, destination)
        copied = True
        command(icacls, destination, '/setowner', '*S-1-5-32-544')
        if digest(destination) != expected: raise RuntimeError('installed helper digest mismatch')
        value = json.loads(command(worker, '--ci-helper-elevation-proof').stdout)
        if value.get('verified_native_child') is not True or value.get('physical_operations_available') is not False:
            raise RuntimeError('invalid native child observation')
        channel = json.loads(command(worker, '--ci-helper-control-proof').stdout)
        if channel.get('kernel_peer_bound') is not True or channel.get('physical_operations_available') is not False:
            raise RuntimeError('invalid process-bound control observation')
        # The test-only launcher shares the production launch/IPC/cleanup core.
        # The controller sends deliberately invalid input and a nonexistent card;
        # no admissible image or physical disk identifier is supplied.
        with tempfile.TemporaryDirectory(prefix='nibos-validation-test-') as temporary:
            fixture = Path(temporary) / 'validation.img.xz'
            validation_fixture(fixture, 8 * 1024 * 1024 * 1024)
            operation = command('cargo', 'test', '--locked', '--lib', '--no-default-features',
                'platform::windows_install::tests::installed_controller_rejects_source_and_cancels_upload',
                '--', '--ignored', '--exact', '--nocapture', allow_failure=True, timeout=180,
                environment=os.environ | {'NIBOS_VALIDATION_FIXTURE': str(fixture)})
        if operation.returncode:
            detail = (operation.stdout + operation.stderr).decode(errors='replace')[-16384:]
            raise RuntimeError('installed operation test failed:\n' + detail)
        prefix = 'NIBOS_OPERATION_RESULT='
        results = [json.loads(line[len(prefix):]) for line in operation.stdout.decode().splitlines()
                   if line.startswith(prefix)]
        if len(results) != 1:
            raise RuntimeError('missing or ambiguous installed operation evidence')
        evidence = results[0]
        if (evidence.get('source_rejections') != 2 or evidence.get('upload_cancellation') is not True
                or evidence.get('validation_cancellation') is not True
                or evidence.get('terminal_receipts_and_child_exits_verified') is not True
                or evidence.get('private_snapshot_cleanup_verified') is not True
                or evidence.get('concurrent_operation_rejected') is not True
                or evidence.get('precancelled_startup_rejected') is not True
                or evidence.get('successive_sessions') != 4
                or evidence.get('physical_device_opened') is not False
                or evidence.get('standard_user_consent_ui_qualified') is not False
                or evidence.get('full_image_installation_qualified') is not False):
            raise RuntimeError('invalid installed operation evidence')
        observation = {'process_bound_control_verified': True,
                       'retained_child_image_and_exit_verified': True,
                       'standard_user_consent_ui_qualified': False,
                       'installation_rejection_and_cancellation': evidence}
    except Exception as error:
        failures.append(error)
    finally:
        if copied:
            try:
                if digest(destination) != expected: raise RuntimeError('helper changed; refuse foreign cleanup')
                destination.unlink()
            except Exception as error: failures.append(error)
        if created:
            try: directory.rmdir()
            except Exception as error: failures.append(error)
    if failures: raise ExceptionGroup('owned Windows helper test or cleanup failed', failures)
    return observation


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--run-owned-helper-test', action='store_true')
    parser.add_argument('--confirm-disposable-host', action='store_true')
    args = parser.parse_args()
    if (not args.run_owned_helper_test or not args.confirm_disposable_host
            or os.environ.get('GITHUB_ACTIONS') != 'true'
            or os.environ.get('RUNNER_ENVIRONMENT') != 'github-hosted'):
        parser.error('separate operator approval and disposable hosted-runner confirmation are required')
    if sys.platform == 'darwin': result = mac_test()
    elif sys.platform == 'win32': result = windows_test()
    else: raise RuntimeError('helper lifecycle test supports native macOS and Windows only')
    print(json.dumps(result | {'platform': sys.platform, 'commit': os.environ.get('GITHUB_SHA'),
                              'cleanup_completed': True, 'physical_operations_available': False,
                              'physical_device_opened': False}))


if __name__ == '__main__':
    main()
