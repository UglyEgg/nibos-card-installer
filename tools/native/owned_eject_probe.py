#!/usr/bin/env python3
"""Opt-in eject on new 64 MiB hosted virtual media. No existing target argument."""
import argparse
import ctypes as C
import errno
import hashlib
import json
import os
from pathlib import Path
import plistlib
import shutil
import sys
import tempfile
import time

import owned_media_probe as media


def validate_result(result):
    if not isinstance(result, dict) or 'os_error' not in result:
        raise RuntimeError('missing owned eject result fields')
    if (type(result.get('owned_virtual_bytes')) is not int or result['owned_virtual_bytes'] != media.SIZE
            or result.get('terminal_capability_consumed') is not True
            or type(result.get('raw_bytes_written')) is not int or result['raw_bytes_written'] != 0
            or result.get('production_admission_tested') is not False
            or result.get('physical_reader_qualified') is not False
            or type(result.get('eject_succeeded')) is not bool):
        raise RuntimeError('inconsistent owned eject result')
    error = result.get('os_error')
    if ((result['eject_succeeded'] and error is not None)
            or (not result['eject_succeeded'] and (type(error) is not int or error <= 0))):
        raise RuntimeError('eject result lacks a consistent terminal OS status')
    return result


def eject_worker(fd):
    name = 'nibos-native-io-worker.exe' if sys.platform == 'win32' else 'nibos-native-io-worker'
    worker = Path(__file__).resolve().parents[2] / 'tools/native-worker/target/release' / name
    if not worker.is_file():
        os.close(fd)
        raise RuntimeError('reviewed capability-only worker is missing')
    run = media._control_with_transferred_stdin([str(worker), '--owned-eject-capability'], fd)
    if run.returncode or len(run.stdout) > 16384:
        raise RuntimeError('owned eject worker failed: ' + run.stderr.decode(errors='replace')[-8192:])
    result = json.loads(run.stdout)
    try:
        return validate_result(result)
    except RuntimeError:
        # A native cleanup error may have no raw errno. Preserve its bounded
        # fixture-only diagnostic without treating it as a qualified OS result.
        detail = result.get('error_detail') if isinstance(result, dict) else None
        if isinstance(detail, str) and len(detail) <= 256:
            raise RuntimeError('owned eject result rejected: ' + detail) from None
        raise


def mac_probe(directory):
    image = directory / 'owned-eject.img'
    with image.open('xb') as stream:
        stream.truncate(media.SIZE)
    with image.open('rb') as stream:
        digest = hashlib.file_digest(stream, 'sha256').hexdigest()
    attached = plistlib.loads(media.command('/usr/bin/hdiutil', 'attach', '-imagekey',
        'diskimage-class=CRawDiskImage', '-nomount', '-nobrowse', '-readwrite', '-plist', str(image)))
    def ownership():
        info = plistlib.loads(media.command('/usr/bin/hdiutil', 'info', '-plist'))
        images = info.get('images')
        if not isinstance(images, list):
            raise RuntimeError('owned eject image inventory is incomplete')
        matches = [i for i in images if i.get('image-path') == str(image.resolve())]
        if not matches:
            return None
        device = media.mac_device(attached, info, image)
        return device
    failures, result = [], None
    try:
        device = ownership()
        if device is None:
            raise RuntimeError('new owned eject image disappeared before its test')
        media.validate_mac_metadata(plistlib.loads(media.command('/usr/sbin/diskutil', 'info', '-plist', device)), device)
        raw = '/dev/r' + device.removeprefix('/dev/')
        unproven = os.open(raw, os.O_RDONLY | os.O_CLOEXEC | os.O_NOFOLLOW)
        try:
            media.owned_control(unproven, 'macos_claimed_io::tests::owned_eject_rejects_unproven_exclusivity',
                b'NIBOS_EJECT_EXCLUSIVE_CONTROL=unproven-rejected,released')
        finally:
            os.close(unproven)
        # Transfer closes the preparation descriptor before the actual exclusive
        # data constructor. Verify arbitration teardown leaves kernel exclusion.
        media.owned_control(os.open(raw, os.O_RDONLY | os.O_CLOEXEC | os.O_NOFOLLOW),
            'macos_claimed_io::tests::owned_eject_handoff_retains_exclusive_data',
            b'NIBOS_EJECT_HANDOFF_CONTROL=claim-released,exclusive,contenders-rejected,data-closed',
            transfer_preparation=True)
        contender = os.open(raw, os.O_RDONLY | os.O_CLOEXEC | os.O_NOFOLLOW)
        try:
            busy = eject_worker(os.open(raw, os.O_RDONLY | os.O_CLOEXEC | os.O_NOFOLLOW))
            if busy['eject_succeeded'] or busy['os_error'] != errno.EBUSY or ownership() != device:
                raise RuntimeError('owned competing-open control did not reject eject as busy')
        finally:
            os.close(contender)
        # This is a separate fresh operation after removing the deliberate
        # contender, not a production retry or fallback on a failed capability.
        if ownership() != device:
            raise RuntimeError('owned image identity changed before fresh eject')
        ejected = eject_worker(os.open(raw, os.O_RDONLY | os.O_CLOEXEC | os.O_NOFOLLOW))
        if not ejected['eject_succeeded']:
            raise RuntimeError('owned fresh eject was refused with status ' + str(ejected['os_error']))
        until = time.monotonic() + 5
        while ownership() is not None:
            if time.monotonic() >= until:
                raise RuntimeError('successful eject did not detach the owned image')
            time.sleep(0.05)
        with image.open('rb') as stream:
            if hashlib.file_digest(stream, 'sha256').hexdigest() != digest:
                raise RuntimeError('eject altered the owned backing file')
        result = {'busy_rejected': True, 'fresh_eject': ejected, 'owned_image_detached': True,
                  'backing_file_unchanged': True, 'unproven_exclusivity_rejected': True,
                  'arbitration_handoff_retains_kernel_exclusion': True}
    except Exception as error:
        failures.append(error)
    try:
        # Refresh exact ownership before cleanup; never detach a reused BSD name
        # based merely on the old successful attachment or an eject response.
        remaining = ownership()
        if remaining is not None:
            media.command('/usr/bin/hdiutil', 'detach', remaining)
            if ownership() is not None:
                raise RuntimeError('owned eject image cleanup was not confirmed')
    except Exception as error:
        failures.append(error)
    if failures:
        raise ExceptionGroup('owned Mac eject or cleanup failed', failures)
    return result


def windows_probe(directory):
    import msvcrt
    api = media.windows_api()
    def checked(status, phase):
        if status:
            raise RuntimeError(f'{phase} failed with Windows status {status}')
    vendor = media.Guid(0xec984aec, 0xa0f9, 0x47e9, (C.c_ubyte * 8)(0x90, 0x1f, 0x71, 0x41, 0x5a, 0x66, 0x34, 0x5b))
    storage = media.StorageType(2, vendor)
    params = media.CreateV1(); params.version = 1; params.size = media.SIZE; params.sector = 512
    handle = media.PTR()
    checked(api['create'](C.byref(storage), str(directory / 'owned-eject.vhd'), 0x3f0000,
        None, 0, 0, C.byref(params), None, C.byref(handle)), 'CreateVirtualDisk')
    failures, attached, result = [], False, None
    def physical_path():
        path = C.create_unicode_buffer(1024); length = media.U32(C.sizeof(path))
        status = api['path'](handle, C.byref(length), path)
        if status == 55:  # ERROR_DEV_NOT_EXIST: owned virtual disk is not attached.
            return None
        checked(status, 'GetVirtualDiskPhysicalPath')
        media.windows_number(path.value)
        return path.value
    try:
        attach = media.AttachV1(1, 0)
        checked(api['attach'](handle, None, 2, 0, C.byref(attach), None), 'AttachVirtualDisk')
        attached = True
        path = physical_path()
        if path is None:
            raise RuntimeError('new owned VHD is not attached')
        raw = api['open'](path, 0x80000000, 3, None, 3, 0x80, None)  # Read only.
        if raw == media.PTR(-1).value:
            raise RuntimeError('cannot open new owned VHD')
        try:
            returned, capacity = media.U32(), media.U64()
            if (not api['ioctl'](raw, 0x7405c, None, 0, C.byref(capacity), 8, C.byref(returned), None)
                    or returned.value != 8 or capacity.value != media.SIZE):
                raise RuntimeError('opened owned eject VHD capacity mismatch')
            number = (media.U32 * 3)()
            if (not api['ioctl'](raw, 0x2d1080, None, 0, number, C.sizeof(number), C.byref(returned), None)
                    or returned.value != 12 or number[0] != 7
                    or number[1] != media.windows_number(path) or number[2] not in (0, 0xffffffff)):
                raise RuntimeError('opened eject capability differs from owned VHD')
            fd = msvcrt.open_osfhandle(raw, os.O_RDONLY | os.O_BINARY); raw = None
            ejected = eject_worker(fd)
        finally:
            if raw is not None:
                if not api['close'](raw):
                    failures.append(RuntimeError('close owned scratch capability failed'))
        if not ejected['eject_succeeded'] and ejected['os_error'] not in (1, 50):
            raise RuntimeError('unexpected VHD eject refusal: ' + str(ejected['os_error']))
        remaining = physical_path()
        if remaining not in (None, path):
            raise RuntimeError('owned VHD identity changed after eject')
        result = {'eject_control': ejected, 'virtual_container_detached_by_eject': remaining is None,
            'unsupported_driver_refusal': not ejected['eject_succeeded'], 'physical_reader_qualified': False}
    except Exception as error:
        failures.append(error)
    try:
        if attached and physical_path() is not None:
            checked(api['detach'](handle, 0, 0), 'DetachVirtualDisk')
            if physical_path() is not None:
                raise RuntimeError('owned eject VHD remains attached after cleanup')
    except Exception as error:
        failures.append(error)
    if not api['close'](handle):
        failures.append(RuntimeError('close owned eject VHD handle failed'))
    if failures:
        raise ExceptionGroup('owned Windows eject or cleanup failed', failures)
    return result | {'owned_container_cleanup_confirmed': True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--compile-check', action='store_true')
    parser.add_argument('--run-owned-media', action='store_true')
    parser.add_argument('--confirm-disposable-media', action='store_true')
    args = parser.parse_args()
    if args.compile_check and not args.run_owned_media and not args.confirm_disposable_media:
        print(json.dumps({'compile_check': True, 'device_opened': False})); return
    if not args.run_owned_media or not args.confirm_disposable_media or args.compile_check:
        parser.error('explicit owned-media run and confirmation are required; no target is accepted')
    media.require_hosted_runner(os.environ)
    if sys.platform not in ('darwin', 'win32'):
        raise RuntimeError('owned eject supports only native Mac and Windows runners')
    directory = Path(tempfile.mkdtemp(prefix='nibos-owned-eject-')).resolve()
    result = mac_probe(directory) if sys.platform == 'darwin' else windows_probe(directory)
    shutil.rmtree(directory)  # Only after successful explicit detach/cleanup.
    print(json.dumps(result | {'commit': os.environ.get('GITHUB_SHA'), 'platform': sys.platform,
        'owned_virtual_bytes': media.SIZE, 'physical_reader_qualified': False, 'production_admission_tested': False}))


if __name__ == '__main__':
    main()
