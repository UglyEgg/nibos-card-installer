#!/usr/bin/env python3
"""Opt-in hosted-runner native I/O probe. Never accepts an existing disk or image path."""
import argparse
import ctypes as C
import hashlib
import json
import os
from pathlib import Path
import plistlib
import re
import shutil
import subprocess
import sys
import tempfile

SIZE = 64 * 1024 * 1024
BLOCK = 1024 * 1024
U32, U64, PTR = C.c_uint32, C.c_uint64, C.c_void_p

class Guid(C.Structure):
    _fields_ = [('a', U32), ('b', C.c_uint16), ('c', C.c_uint16), ('d', C.c_ubyte * 8)]
class StorageType(C.Structure):
    _fields_ = [('device', U32), ('vendor', Guid)]
class CreateV1(C.Structure):
    _fields_ = [('version', U32), ('_union_alignment', U32), ('identifier', Guid), ('size', U64),
                ('block', U32), ('sector', U32), ('parent', PTR), ('source', PTR)]
class AttachV1(C.Structure):
    _fields_ = [('version', U32), ('reserved', U32)]


def require_hosted_runner(env):
    if env.get('GITHUB_ACTIONS') != 'true' or env.get('RUNNER_ENVIRONMENT') != 'github-hosted':
        raise RuntimeError('live probe is limited to a GitHub-hosted disposable runner')


def mac_device(attached, info, image):
    expected = str(image.resolve())
    matches = [i for i in info.get('images', []) if i.get('image-path') == expected]
    if len(matches) != 1:
        raise RuntimeError('cannot establish ownership of newly attached image')
    entities = attached.get('system-entities', [])
    nodes = [e.get('dev-entry') for e in entities]
    if len(nodes) != 1 or not isinstance(nodes[0], str) or not re.fullmatch(r'/dev/disk[0-9]+', nodes[0]):
        raise RuntimeError('unexpected owned-image attachment topology')
    owned = [e.get('dev-entry') for e in matches[0].get('system-entities', [])]
    if owned != nodes or any(e.get('mount-point') for e in entities):
        raise RuntimeError('ambiguous or mounted owned image')
    return nodes[0]


def validate_mac_metadata(metadata, device):
    # diskutil's plist key is WholeDisk; the human-readable label "Whole" is not a key.
    observed = {'node_matches': metadata.get('DeviceNode') == device,
                'whole_disk': metadata.get('WholeDisk'),
                'virtual_or_physical': metadata.get('VirtualOrPhysical'),
                'total_size': metadata.get('TotalSize')}
    if (not observed['node_matches'] or observed['whole_disk'] is not True
            or observed['virtual_or_physical'] != 'Virtual' or observed['total_size'] != SIZE):
        raise RuntimeError('owned image metadata is inconsistent: ' + json.dumps(observed))
    return observed


def windows_number(path):
    match = re.fullmatch(r'\\\\\.\\PhysicalDrive([0-9]+)', path, re.IGNORECASE)
    if not match or int(match[1]) > 0xffffffff:
        raise RuntimeError('unexpected owned virtual-disk path')
    return int(match[1])


def transfer(fd, flush):
    """Write and read back this already validated owned handle; no path reopen."""
    expected = hashlib.sha256()
    for index in range(SIZE // BLOCK):
        seed = hashlib.sha256(b'nibos-owned-media-v1' + index.to_bytes(4, 'big')).digest()
        data = seed * (BLOCK // len(seed))
        expected.update(data)
        view = memoryview(data)
        while view:
            n = os.write(fd, view)
            if n <= 0:
                raise RuntimeError('short native write')
            view = view[n:]
    flush(fd)
    os.lseek(fd, 0, os.SEEK_SET)
    observed = hashlib.sha256()
    remaining = SIZE
    while remaining:
        data = os.read(fd, min(BLOCK, remaining))
        if not data:
            raise RuntimeError('short native readback')
        observed.update(data)
        remaining -= len(data)
    if observed.digest() != expected.digest():
        raise RuntimeError('native readback mismatch')
    return observed.hexdigest()


def command(*args):
    return subprocess.run(args, check=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=90).stdout


def mac_probe(directory):
    import fcntl
    import struct
    image = directory / 'owned.img'
    with image.open('xb') as f:
        f.truncate(SIZE)
    attached = plistlib.loads(command('/usr/bin/hdiutil', 'attach', '-imagekey',
        'diskimage-class=CRawDiskImage', '-nomount', '-nobrowse', '-readwrite', '-plist', str(image)))
    # Establish the image-to-device relation independently before opening or detaching a device.
    info = plistlib.loads(command('/usr/bin/hdiutil', 'info', '-plist'))
    device = mac_device(attached, info, image)
    failures = []
    result = None
    try:
        metadata = plistlib.loads(command('/usr/sbin/diskutil', 'info', '-plist', device))
        observation = validate_mac_metadata(metadata, device)
        raw = '/dev/r' + device.removeprefix('/dev/')
        fd = os.open(raw, os.O_RDWR | os.O_CLOEXEC | os.O_NOFOLLOW)
        try:
            # Darwin sys/disk.h: _IOR('d',24,uint32_t), _IOR('d',25,uint64_t).
            sector = struct.unpack('=I', fcntl.ioctl(fd, 0x40046418, bytes(4)))[0]
            count = struct.unpack('=Q', fcntl.ioctl(fd, 0x40086419, bytes(8)))[0]
            if sector not in (512, 4096) or sector * count != SIZE:
                raise RuntimeError('opened owned image capacity mismatch')
            digest = transfer(fd, os.fsync)
        finally:
            os.close(fd)
        result = {'bytes': SIZE, 'sha256': digest, 'owned_virtual_media': True, 'metadata': observation}
    except Exception as error:
        failures.append(error)
    try:
        command('/usr/bin/hdiutil', 'detach', device)  # No forced detach fallback.
    except Exception as error:
        failures.append(error)
    if failures:
        raise ExceptionGroup('owned macOS image probe or cleanup failed', failures)
    # Independent backing-file observation after detach, not only a cached raw-handle read.
    if hashlib.sha256(image.read_bytes()).hexdigest() != result['sha256']:
        raise RuntimeError('detached backing image does not match native readback')
    return result | {'detached': True, 'backing_file_verified': True}


def windows_api():
    if C.sizeof(CreateV1) != 56 or CreateV1.identifier.offset != 8 or C.sizeof(StorageType) != 20 or C.sizeof(AttachV1) != 8:
        raise RuntimeError('unsupported native virtual-disk ABI')
    disk, kernel = C.WinDLL('virtdisk', use_last_error=True), C.WinDLL('kernel32', use_last_error=True)
    def bind(dll, name, args, result=U32):
        fn = getattr(dll, name); fn.argtypes = args; fn.restype = result; return fn
    api = {
        'create': bind(disk, 'CreateVirtualDisk', [C.POINTER(StorageType), C.c_wchar_p, U32, PTR, U32, U32, C.POINTER(CreateV1), PTR, C.POINTER(PTR)]),
        'attach': bind(disk, 'AttachVirtualDisk', [PTR, PTR, U32, U32, C.POINTER(AttachV1), PTR]),
        'path': bind(disk, 'GetVirtualDiskPhysicalPath', [PTR, C.POINTER(U32), C.c_wchar_p]),
        'detach': bind(disk, 'DetachVirtualDisk', [PTR, U32, U32]),
        'close': bind(kernel, 'CloseHandle', [PTR], C.c_int),
        'open': bind(kernel, 'CreateFileW', [C.c_wchar_p, U32, U32, PTR, U32, U32, PTR], PTR),
        'ioctl': bind(kernel, 'DeviceIoControl', [PTR, U32, PTR, U32, PTR, U32, C.POINTER(U32), PTR], C.c_int),
        'flush': bind(kernel, 'FlushFileBuffers', [PTR], C.c_int),
    }
    return api


def windows_probe(directory):
    import msvcrt
    api = windows_api()
    def checked(status, phase):
        if status != 0:
            raise RuntimeError(f'{phase} failed with Windows status {status}')
    # Microsoft VHD provider; no parent/source image, no existing media argument.
    vendor = Guid(0xec984aec, 0xa0f9, 0x47e9, (C.c_ubyte * 8)(0x90,0x1f,0x71,0x41,0x5a,0x66,0x34,0x5b))
    storage = StorageType(2, vendor)
    params = CreateV1(); params.version = 1; params.size = SIZE; params.sector = 512
    image = directory / 'owned.vhd'
    handle = PTR()
    checked(api['create'](C.byref(storage), str(image), 0x3f0000, None, 0, 0, C.byref(params), None, C.byref(handle)), 'CreateVirtualDisk')
    failures, attached, result = [], False, None
    try:
        attach = AttachV1(1, 0)
        checked(api['attach'](handle, None, 2, 0, C.byref(attach), None), 'AttachVirtualDisk')  # NO_DRIVE_LETTER
        attached = True
        path = C.create_unicode_buffer(1024); length = U32(C.sizeof(path))
        checked(api['path'](handle, C.byref(length), path), 'GetVirtualDiskPhysicalPath')
        expected_number = windows_number(path.value)
        raw = api['open'](path.value, 0xc0000000, 3, None, 3, 0x80, None)
        if raw == PTR(-1).value:
            raise RuntimeError(f'open owned virtual disk failed: {C.get_last_error()}')
        fd = None
        try:
            returned, capacity = U32(), U64()
            if not api['ioctl'](raw, 0x7405c, None, 0, C.byref(capacity), 8, C.byref(returned), None) or returned.value != 8 or capacity.value != SIZE:
                raise RuntimeError('opened owned VHD capacity mismatch')
            number = (U32 * 3)()
            if not api['ioctl'](raw, 0x2d1080, None, 0, number, C.sizeof(number), C.byref(returned), None) or returned.value != 12 or number[1] != expected_number:
                raise RuntimeError('opened VHD identity differs from owning handle')
            fd = msvcrt.open_osfhandle(raw, os.O_RDWR | os.O_BINARY); raw = None
            def flush(descriptor):
                if not api['flush'](msvcrt.get_osfhandle(descriptor)):
                    raise RuntimeError(f'native flush failed: {C.get_last_error()}')
            result = {'bytes': SIZE, 'sha256': transfer(fd, flush), 'owned_virtual_media': True}
        finally:
            if fd is not None: os.close(fd)
            elif raw is not None: api['close'](raw)
    except Exception as error:
        failures.append(error)
    if attached:
        try: checked(api['detach'](handle, 0, 0), 'DetachVirtualDisk')
        except Exception as error: failures.append(error)
    if not api['close'](handle): failures.append(RuntimeError('close owned virtual-disk handle failed'))
    if failures:
        raise ExceptionGroup('owned Windows VHD probe or cleanup failed', failures)
    return result | {'detached': True, 'backing_file_verified': False}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--compile-check', action='store_true')
    parser.add_argument('--run-owned-media', action='store_true')
    parser.add_argument('--confirm-disposable-media', action='store_true')
    args = parser.parse_args()
    if args.compile_check and not args.run_owned_media and not args.confirm_disposable_media:
        if sys.platform == 'win32': windows_api()
        print(json.dumps({'compile_check': True, 'raw_device_opened': False})); return
    if not args.run_owned_media or not args.confirm_disposable_media or args.compile_check:
        parser.error('explicit owned-media run and confirmation are required; no target argument is supported')
    require_hosted_runner(os.environ)
    if sys.platform not in ('darwin', 'win32'):
        raise RuntimeError('owned virtual-media probe supports only macOS and Windows')
    directory = Path(tempfile.mkdtemp(prefix='nibos-owned-media-')).resolve()
    # On any ambiguous failure leave the backing file for ephemeral runner teardown.
    # Never delete an image that might still be attached.
    result = mac_probe(directory) if sys.platform == 'darwin' else windows_probe(directory)
    shutil.rmtree(directory)
    print(json.dumps(result | {'platform': sys.platform, 'commit': os.environ.get('GITHUB_SHA'), 'physical_usb_qualified': False}))

if __name__ == '__main__':
    main()
