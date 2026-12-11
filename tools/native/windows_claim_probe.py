#!/usr/bin/env python3
"""Create one owned 64 MiB VHD and qualify native exclusive/volume claims.

No existing target, path, disk number or image argument is accepted. The owning
virtual-disk handle stays live through formatting, the Rust proof and detach.
"""
import argparse
import ctypes as C
import json
import os
from pathlib import Path
import queue
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time

from owned_media_probe import (AttachV1, CreateV1, Guid, PTR, SIZE, StorageType,
                               U32, U64, require_hosted_runner, windows_api,
                               windows_number)

ROOT = Path(__file__).resolve().parents[2]


def validate_volume(value, number):
    if (not isinstance(value, dict) or set(value) != {'number', 'path'}
            or type(value['number']) is not int or value['number'] != number
            or not isinstance(value['path'], str)
            or not re.fullmatch(r'\\\\\?\\Volume\{[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}\}\\', value['path'])):
        raise RuntimeError('owned partition did not yield one volume GUID')
    return value['path']


def prepare_volume(number):
    kernel = C.WinDLL('kernel32', use_last_error=True)
    get = kernel.GetSystemWindowsDirectoryW
    get.argtypes = [C.c_wchar_p, U32]; get.restype = U32
    buffer = C.create_unicode_buffer(32768)
    length = get(buffer, len(buffer))
    if not 0 < length < len(buffer):
        raise RuntimeError('cannot locate protected native Windows tools')
    system = Path(buffer.value)
    shell = system / 'System32/WindowsPowerShell/v1.0/powershell.exe'
    module = system / 'System32/WindowsPowerShell/v1.0/Modules/Storage/Storage.psd1'
    # Fixed protected cmdlets act only on the number independently obtained from
    # our newly created VHD handle. Never accept a caller-supplied target number.
    script = r"""
$ErrorActionPreference='Stop'
$PSModuleAutoloadingPreference='None'
Import-Module ($PSHOME + '\Modules\Microsoft.PowerShell.Utility\Microsoft.PowerShell.Utility.psd1') -ErrorAction Stop
Import-Module $args[0] -ErrorAction Stop
$n=[uint32]$args[1]
$d=Get-Disk -Number $n
if ($d.Number -ne $n -or $d.Size -ne 67108864 -or $d.IsBoot -or $d.IsSystem -or
    $d.PartitionStyle -ne 'RAW' -or $d.BusType -notin @('Virtual','File Backed Virtual','FileBackedVirtual')) {
    throw 'new owned VHD metadata changed before initialization'
}
$d | Initialize-Disk -PartitionStyle GPT -ErrorAction Stop | Out-Null
$p=New-Partition -DiskNumber $n -UseMaximumSize -AssignDriveLetter:$false -ErrorAction Stop
Format-Volume -Partition $p -FileSystem FAT32 -Confirm:$false -ErrorAction Stop | Out-Null
$v=Get-Volume -Partition $p -ErrorAction Stop
if (@($v).Count -ne 1) { throw 'owned partition has ambiguous volume backing' }
@{number=$n;path=$v.Path} | ConvertTo-Json -Compress
"""
    # Pass arguments through the environment rather than -Command command-line
    # concatenation. This is test supervision, never the production helper path.
    script = script.replace('$args[0]', '$env:NIBOS_OWNED_STORAGE_MODULE').replace(
        '$args[1]', '$env:NIBOS_OWNED_DISK_NUMBER')
    env = {'SystemRoot': str(system), 'WINDIR': str(system),
           'NIBOS_OWNED_STORAGE_MODULE': str(module),
           'NIBOS_OWNED_DISK_NUMBER': str(number)}
    result = subprocess.run([str(shell), '-NoProfile', '-NonInteractive', '-Command', script],
                            env=env, check=True, capture_output=True, timeout=90)
    if len(result.stdout) > 4096:
        raise RuntimeError('oversized owned volume observation')
    return validate_volume(json.loads(result.stdout.decode('utf-8-sig')), number)


def test_executable():
    run = subprocess.run(['cargo', 'test', '--locked', '--manifest-path',
                          str(ROOT / 'tools/native-worker/Cargo.toml'),
                          '--no-run', '--message-format=json'],
                         check=True, capture_output=True, timeout=180)
    found = []
    for line in run.stdout.splitlines():
        value = json.loads(line)
        if (value.get('reason') == 'compiler-artifact'
                and value.get('target', {}).get('name') == 'nibos-native-io-worker'
                and value.get('profile', {}).get('test') is True
                and value.get('executable')):
            found.append(value['executable'])
    if len(found) != 1:
        raise RuntimeError('expected exactly one source-built claim test executable')
    return found[0]


def run_rust(fd, executable, release_busy):
    child = subprocess.Popen([executable, '--exact',
        'platform::windows_media::tests::owned_volume_claim_proof', '--ignored', '--nocapture'],
        stdin=fd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    lines = queue.Queue()
    def drain():
        try:
            for line in child.stdout:
                lines.put(line[:8192])
        finally:
            lines.put(None)
    reader = threading.Thread(target=drain, daemon=True); reader.start()
    busy_rejected = False
    result = None
    history = []
    until = time.monotonic() + 60
    try:
        while True:
            remaining = until - time.monotonic()
            if remaining <= 0:
                raise RuntimeError('owned Rust claim proof timed out')
            line = lines.get(timeout=remaining)
            if line is None:
                break
            text = line.decode('utf-8', errors='replace').strip()
            history.append(text); history = history[-20:]
            if text == 'NIBOS_CLAIM_BUSY_REJECTED':
                if busy_rejected: raise RuntimeError('duplicate busy observation')
                busy_rejected = True
                release_busy()
            elif text.startswith('NIBOS_CLAIM_RESULT:'):
                if result is not None: raise RuntimeError('duplicate claim result')
                result = json.loads(text.removeprefix('NIBOS_CLAIM_RESULT:'))
        status = child.wait(timeout=5)
        if status != 0 or not busy_rejected or result != {
                'owned_virtual_bytes': SIZE, 'busy_rejected': True,
                'exclusive_disk_contender_rejected': True,
                'volume_lock_contender_rejected': True,
                'locked_extents_revalidated': True, 'released': True,
                'rust_raw_bytes_written': 0}:
            raise RuntimeError('owned claim proof failed: ' + '\n'.join(history))
        return result
    finally:
        if child.poll() is None:
            # Only this owned, metadata/claim test process may be terminated.
            # This is never a production writer or a host process.
            child.kill(); child.wait(timeout=10)
        child.stdout.close(); reader.join(timeout=5)


def probe(directory, executable):
    import msvcrt
    api = windows_api()
    def checked(status, phase):
        if status != 0: raise RuntimeError(f'{phase} failed with Windows status {status}')
    vendor = Guid(0xec984aec, 0xa0f9, 0x47e9,
                  (C.c_ubyte * 8)(0x90,0x1f,0x71,0x41,0x5a,0x66,0x34,0x5b))
    storage = StorageType(2, vendor)
    params = CreateV1(); params.version = 1; params.size = SIZE; params.sector = 512
    image = directory / 'owned-claims.vhd'
    handle = PTR()
    checked(api['create'](C.byref(storage), str(image), 0x3f0000, None, 0, 0,
                         C.byref(params), None, C.byref(handle)), 'CreateVirtualDisk')
    attached, busy, fd, raw, result = False, None, None, None, None
    failures = []
    def release_busy():
        nonlocal busy
        if busy is not None:
            value, busy = busy, None
            if not api['close'](value): raise RuntimeError('close owned busy-file fixture failed')
    try:
        attach = AttachV1(1, 0)
        checked(api['attach'](handle, None, 2, 0, C.byref(attach), None), 'AttachVirtualDisk')
        attached = True
        path = C.create_unicode_buffer(1024); length = U32(C.sizeof(path))
        checked(api['path'](handle, C.byref(length), path), 'GetVirtualDiskPhysicalPath')
        number = windows_number(path.value)
        volume = prepare_volume(number)
        busy = api['open'](volume + 'nibos-owned-busy', 0xc0000000, 3, None, 1, 0x80, None)
        if busy == PTR(-1).value: busy = None; raise RuntimeError('create owned busy-file fixture failed')
        raw = api['open'](path.value, 0xc0000000, 0, None, 3, 0xa0000080, None)
        if raw == PTR(-1).value: raw = None; raise RuntimeError('exclusive open of owned VHD failed')
        returned, capacity = U32(), U64()
        if not api['ioctl'](raw, 0x7405c, None, 0, C.byref(capacity), 8, C.byref(returned), None) or returned.value != 8 or capacity.value != SIZE:
            raise RuntimeError('owned opened capacity mismatch')
        identity = (U32 * 3)()
        if not api['ioctl'](raw, 0x2d1080, None, 0, identity, C.sizeof(identity), C.byref(returned), None) or returned.value != 12 or identity[0] != 7 or identity[1] != number:
            raise RuntimeError('owned opened disk differs from retained VHD handle')
        fd = msvcrt.open_osfhandle(raw, os.O_RDWR | os.O_BINARY); raw = None
        result = run_rust(fd, executable, release_busy)
    except Exception as error:
        failures.append(error)
    finally:
        try: release_busy()
        except Exception as error: failures.append(error)
        if fd is not None:
            try: os.close(fd)
            except Exception as error: failures.append(error)
        elif raw is not None and not api['close'](raw): failures.append(RuntimeError('close owned raw handle failed'))
        if attached:
            try: checked(api['detach'](handle, 0, 0), 'DetachVirtualDisk')
            except Exception as error: failures.append(error)
        if not api['close'](handle): failures.append(RuntimeError('close VHD owner failed'))
    if failures: raise ExceptionGroup('owned volume-claim proof or cleanup failed', failures)
    return result | {'detached': True, 'physical_device_opened': False,
                     'owned_virtual_formatted': True,
                     'commit': os.environ.get('GITHUB_SHA')}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--run-owned-media', action='store_true')
    parser.add_argument('--confirm-disposable-media', action='store_true')
    args = parser.parse_args()
    if not args.run_owned_media or not args.confirm_disposable_media:
        parser.error('explicit owned-media approval is required')
    require_hosted_runner(os.environ)
    if sys.platform != 'win32': raise RuntimeError('this owned claim proof requires Windows')
    executable = test_executable()
    directory = Path(tempfile.mkdtemp(prefix='nibos-owned-claims-')).resolve()
    result = probe(directory, executable)
    shutil.rmtree(directory)  # Only after confirmed detach and handle cleanup.
    print(json.dumps(result))


if __name__ == '__main__':
    main()
