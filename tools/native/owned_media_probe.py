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


def mac_device(attached, info, image, partitioned=False):
    expected = str(image.resolve())
    matches = [i for i in info.get('images', []) if i.get('image-path') == expected]
    if len(matches) != 1:
        raise RuntimeError('cannot establish ownership of newly attached image')
    entities = attached.get('system-entities', [])
    nodes = [e.get('dev-entry') for e in entities]
    expected_count = 2 if partitioned else 1
    whole = [n for n in nodes if isinstance(n, str) and re.fullmatch(r'/dev/disk(?:0|[1-9][0-9]*)', n)]
    if (len(nodes) != expected_count or len(whole) != 1
            or not all(isinstance(n, str) for n in nodes)
            or len(whole[0]) > 32 or int(whole[0].removeprefix('/dev/disk')) > 0xffffffff
            or (partitioned and set(nodes) != {whole[0], whole[0] + 's1'})):
        raise RuntimeError('unexpected owned-image attachment topology')
    owned = [e.get('dev-entry') for e in matches[0].get('system-entities', [])]
    # The two native projections need not order whole/child entities alike.
    # Require the same exact set and count; never accept a missing, duplicate or
    # foreign entity merely because one expected node happens to be present.
    mapping_equal = (len(owned) == len(nodes) and all(isinstance(n, str) for n in owned)
                     and set(owned) == set(nodes))
    mounted = any(e.get('mount-point') for e in entities)
    if not mapping_equal or mounted:
        detail = {'attachment_entities': len(nodes), 'image_entities': len(owned),
                  'exact_mapping_matches': mapping_equal, 'attachment_has_mount_point': bool(mounted)}
        raise RuntimeError('ambiguous or mounted owned image: ' + json.dumps(detail))
    return whole[0]


def validate_mac_partition(metadata, device, whole_device, whole_metadata):
    if not isinstance(whole_metadata, dict):
        raise RuntimeError('child observation requires independent whole-image metadata')
    validate_mac_metadata(whole_metadata, whole_device)
    detail = {'exact_child': device == whole_device + 's1',
              'node_matches': metadata.get('DeviceNode') == device,
              'whole_disk_false': metadata.get('WholeDisk') is False,
              'parent_key_present': 'ParentWholeDisk' in metadata,
              'parent_matches': metadata.get('ParentWholeDisk') == whole_device.removeprefix('/dev/'),
              'virtual_or_physical': (metadata.get('VirtualOrPhysical')
                                      if metadata.get('VirtualOrPhysical') in ('Virtual', 'Physical', 'Unknown', None)
                                      else '<invalid>'),
              'total_size': metadata.get('TotalSize') if type(metadata.get('TotalSize')) is int else None}
    if (not all(detail[key] for key in ('exact_child', 'node_matches', 'whole_disk_false', 'parent_matches'))
            # diskutil omits this whole-media property on an observed MBR child.
            # Parent ownership above is positive evidence; absence is not itself
            # virtual evidence. Explicitly contradictory/unknown values reject.
            or detail['virtual_or_physical'] not in ('Virtual', None)
            or detail['total_size'] is None or not 0 < detail['total_size'] < SIZE):
        raise RuntimeError('owned child filesystem identity or parent is inconsistent: ' + json.dumps(detail))


def validate_mac_identity(metadata, device):
    # diskutil's plist key is WholeDisk; the human-readable label "Whole" is not a key.
    observed = {'node_matches': metadata.get('DeviceNode') == device,
                'whole_disk': metadata.get('WholeDisk'),
                'virtual_or_physical': metadata.get('VirtualOrPhysical'),
                'total_size': metadata.get('TotalSize')}
    if (not observed['node_matches'] or observed['whole_disk'] is not True
            or observed['virtual_or_physical'] != 'Virtual'):
        raise RuntimeError('owned image metadata is inconsistent: ' + json.dumps(observed))
    return observed


def validate_mac_metadata(metadata, device):
    observed = validate_mac_identity(metadata, device)
    if observed['total_size'] != SIZE:
        raise RuntimeError('owned image metadata capacity is inconsistent: ' + json.dumps(observed))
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


BYTE_EDITS = [(1, b'nibos-byte-io'), (511, b'cross-sector-write'),
              (4093, b'provision-byte-write'), (SIZE - 37, b'last-sector-marker')]

def expected_worker_digest():
    result = hashlib.sha256()
    for index in range(SIZE // BLOCK):
        seed = hashlib.sha256(b'nibos-owned-media-v1' + index.to_bytes(4, 'big')).digest()
        data = bytearray(seed * (BLOCK // len(seed)))
        start = index * BLOCK
        for offset, patch in BYTE_EDITS:
            lo, hi = max(start, offset), min(start + BLOCK, offset + len(patch))
            if lo < hi: data[lo-start:hi-start] = patch[lo-offset:hi-offset]
        result.update(data)
    return result.hexdigest()


def rust_transfer(fd):
    name = 'nibos-native-io-worker.exe' if sys.platform == 'win32' else 'nibos-native-io-worker'
    worker = Path(__file__).resolve().parents[2] / 'tools/native-worker/target/release' / name
    if not worker.is_file(): raise RuntimeError('reviewed native Rust worker has not been built')
    run = subprocess.run([str(worker), '--owned-stdin-capability'], stdin=fd,
                         stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=180)
    if run.returncode != 0:
        raise RuntimeError('native Rust I/O worker failed: ' + run.stderr.decode('utf-8', errors='replace')[:8192])
    if len(run.stdout) > 16384: raise RuntimeError('oversized Rust worker result')
    result = json.loads(run.stdout)
    if (result.get('backend') != 'rust-sector-io' or result.get('bytes') != SIZE
            or result.get('unaligned_edits') != len(BYTE_EDITS)
            or result.get('sha256') != expected_worker_digest()):
        raise RuntimeError('Rust worker differs from independent byte-edit model')
    if sys.platform == 'darwin':
        if result.get('claimed_io_released') is not True:
            raise RuntimeError('native I/O did not retain and explicitly release its claim')
        owned_control(fd,
            'macos_media::tests::owned_native_facts_match_without_admitting_virtual_media',
            b'NIBOS_MAC_FACTS_CONTROL=identity-matched,capacity-matched,virtual-not-admitted')
        result['native_media_facts'] = {
            'identity_matches_opened_binding': True, 'capacity_matches_opened_binding': True,
            'virtual_medium_not_admitted': True, 'raw_data_io_performed': False}
        owned_control(fd,
            'macos_claimed_io::tests::owned_claimed_io_retains_guard_and_rejects_missing_guard',
            b'NIBOS_CLAIMED_IO_CONTROL=cancel-held,released,missing-guard-rejected,unchanged')
        # The ignored test consumes the same owned handle and corrupts only its
        # in-memory expected identity. It must reject geometry/read/write/flush.
        # The caller independently reads the disk again after this control.
        # Compile before entering the privileged owned-media step. Never run
        # Cargo/build scripts as root merely to exercise the prebuilt test.
        driver = binding_control_driver()
        control = subprocess.run([str(driver),
            'native_io::tests::changed_registry_binding_rejects_native_io',
            '--ignored', '--exact', '--nocapture'], stdin=fd,
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=180)
        if (control.returncode or len(control.stdout) > 16384
                or control.stdout.splitlines().count(b'NIBOS_BINDING_CONTROL=4') != 1):
            raise RuntimeError('registry binding negative control failed: ' +
                (control.stdout + control.stderr).decode(errors='replace')[-8192:])
        result['registry_binding_negative_checks'] = 4
        claim = subprocess.run([str(driver),
            'macos_claim::tests::owned_claim_rejects_contender_and_releases',
            '--ignored', '--exact', '--nocapture'], stdin=fd,
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=180)
        marker = b'NIBOS_CLAIM_CONTROL=exclusive,unmounted,cancel-held,released,reacquired'
        if (claim.returncode or len(claim.stdout) > 16384
                or claim.stdout.splitlines().count(marker) != 1):
            raise RuntimeError('owned Disk Arbitration claim proof failed: ' +
                (claim.stdout + claim.stderr).decode(errors='replace')[-8192:])
        result['disk_arbitration_claim'] = {
            'unexpected_identity_rejected': True, 'contender_rejected': True,
            'nonforced_unmount_callback': True, 'released_and_reacquired': True,
            'cancel_keeps_claim_until_cleanup': True,
            'mounted_busy_volume_qualified': False,
        }
    return result


def _control_with_transferred_stdin(command, fd, timeout=180):
    """Transfer the preparation descriptor, then signal that the parent closed it.

    Only the child owns a preparation handle after the gate. Mounted-media tests
    close their inherited stdin after preparing the claim and before data open.
    This does not rely on Darwin revoking aliases during filesystem unmount.
    """
    read_gate = write_gate = None
    process = None
    try:
        read_gate, write_gate = os.pipe()
        if os.name == 'nt':
            import msvcrt
            gate_handle = msvcrt.get_osfhandle(read_gate)
            startup = subprocess.STARTUPINFO()
            startup.lpAttributeList = {'handle_list': [gate_handle]}
            os.set_handle_inheritable(gate_handle, True)
            try:
                process = subprocess.Popen(command, stdin=fd, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                    close_fds=True, startupinfo=startup,
                    env=os.environ | {'NIBOS_TEST_PREPARATION_GATE': str(gate_handle)})
            finally:
                os.set_handle_inheritable(gate_handle, False)
        else:
            process = subprocess.Popen(command, stdin=fd, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                       pass_fds=(read_gate,),
                                       env=os.environ | {'NIBOS_TEST_PREPARATION_GATE': str(read_gate)})
        os.close(fd)
        fd = None
        os.close(read_gate)
        read_gate = None
        os.write(write_gate, b'C')
        os.close(write_gate)
        write_gate = None
        try:
            stdout, stderr = process.communicate(timeout=timeout)
        except subprocess.TimeoutExpired:
            process.kill()
            process.communicate()
            raise
        return subprocess.CompletedProcess(command, process.returncode, stdout, stderr)
    finally:
        for handle in (fd, read_gate, write_gate):
            if handle is not None:
                os.close(handle)
        if process is not None and process.poll() is None:
            process.kill()
            process.wait()


def owned_control(fd, test, marker, transfer_preparation=False):
    """Run a fixed prebuilt test with only the owned descriptor capability."""
    try:
        command = [str(binding_control_driver()), test, '--ignored', '--exact', '--nocapture']
    except BaseException:
        if transfer_preparation:
            os.close(fd)
        raise
    run = (_control_with_transferred_stdin(command, fd) if transfer_preparation
           else subprocess.run(command, stdin=fd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=180))
    if (run.returncode or len(run.stdout) > 16384
            or run.stdout.splitlines().count(marker) != 1):
        raise RuntimeError('owned Mac control failed: ' +
                           (run.stdout + run.stderr).decode(errors='replace')[-8192:])


def binding_control_driver():
    root = Path(__file__).resolve().parents[2]
    record = json.loads((root / 'out/native-owned-binding/control.json').read_text())
    candidate = root / record['executable']
    parent = root / 'tools/native-worker/target/debug/deps'
    if (candidate.is_symlink() or candidate.resolve().parent != parent.resolve()
            or not candidate.name.startswith('nibos_native_io_worker-')
            or not candidate.is_file()):
        raise RuntimeError('unexpected binding-control executable')
    with candidate.open('rb') as source:
        digest = hashlib.file_digest(source, 'sha256').hexdigest()
    if digest != record['sha256']:
        raise RuntimeError('binding-control executable changed after compilation')
    return candidate


def prepare_binding_control():
    require_hosted_runner(os.environ)
    if sys.platform != 'darwin' or os.geteuid() == 0:
        raise RuntimeError('prepare the Mac control as the ordinary hosted runner user')
    root = Path(__file__).resolve().parents[2]
    run = subprocess.run(['cargo', 'test', '--locked', '--manifest-path',
        str(root / 'tools/native-worker/Cargo.toml'), '--no-run', '--message-format=json'],
        check=True, capture_output=True, timeout=180)
    if len(run.stdout) > 1024 * 1024:
        raise RuntimeError('binding-control compiler output exceeds bound')
    artifacts = [json.loads(line) for line in run.stdout.splitlines() if line.strip()]
    drivers = [a['executable'] for a in artifacts if a.get('reason') == 'compiler-artifact'
               and a.get('target', {}).get('name') == 'nibos-native-io-worker'
               and a.get('profile', {}).get('test') is True and a.get('executable')]
    if len(drivers) != 1:
        raise RuntimeError('missing or ambiguous native worker test executable')
    executable = Path(drivers[0])
    with executable.open('rb') as source:
        digest = hashlib.file_digest(source, 'sha256').hexdigest()
    output = root / 'out/native-owned-binding'
    output.mkdir(parents=True, exist_ok=True)
    with (output / 'control.json').open('x') as record:
        json.dump({'executable': str(executable.relative_to(root)), 'sha256': digest}, record)
    binding_control_driver()
    print(json.dumps({'binding_control_prepared': True, 'raw_device_opened': False}))


def windows_readback(api, fd):
    import msvcrt
    os.lseek(fd, 0, os.SEEK_SET)
    # Independently read the same retained object through a separately aligned native buffer.
    storage = C.create_string_buffer(BLOCK + 65535)
    address = C.addressof(storage); aligned = address + (-address % 65536)
    result = hashlib.sha256()
    for _ in range(SIZE // BLOCK):
        count = U32()
        if not api['read'](msvcrt.get_osfhandle(fd), aligned, BLOCK, C.byref(count), None) or count.value != BLOCK:
            raise RuntimeError('independent native readback failed')
        result.update(C.string_at(aligned, BLOCK))
    return result.hexdigest()


def command(*args):
    run = subprocess.run(args, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=90)
    if run.returncode:
        # Preserve bounded provider stderr, never raw metadata stdout. Commands
        # here act on owned fixtures; this is not an export of host inventories.
        detail = run.stderr.decode(errors='replace')[-8192:]
        raise RuntimeError(f'{Path(args[0]).name} failed (status {run.returncode}): {detail}')
    return run.stdout


def mac_probe(directory, use_rust=False):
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
            rust_result = rust_transfer(fd) if use_rust else None
            digest = rust_result["sha256"] if use_rust else transfer(fd, os.fsync)
        finally:
            os.close(fd)
        result = {'bytes': SIZE, 'sha256': digest, 'owned_virtual_media': True, 'metadata': observation}
        if use_rust: result['rust_io'] = rust_result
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


def rust_mount_state(fd, partitioned=False):
    worker = Path(__file__).resolve().parents[2] / 'tools/native-worker/target/release/nibos-native-io-worker'
    mode = '--owned-partition-mount-state' if partitioned else '--owned-mount-state'
    run = subprocess.run([str(worker), mode], stdin=fd,
                         stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=30)
    if run.returncode or len(run.stdout) > 16384:
        raise RuntimeError('owned mount observation failed: ' + run.stderr.decode(errors='replace')[-8192:])
    return json.loads(run.stdout)


def validate_mac_mount(metadata, device, mount, mounted, native=None, whole_device=None, whole_metadata=None):
    if whole_device is None:
        validate_mac_identity(metadata, device)
    else:
        validate_mac_partition(metadata, device, whole_device, whole_metadata)
    if native is not None:
        points = native.get('mount_points')
        if (native.get('snapshot_complete') is not True or native.get('device') != (whole_device or device)
                or (whole_device is not None and native.get('filesystem_device') != device)
                or native.get('capacity') != SIZE
                or not isinstance(points, list) or len(points) > 1
                or any(not isinstance(p, str) or not p for p in points)):
            raise RuntimeError('incomplete or foreign owned mount observation')
        if bool(points) is not mounted:
            raise RuntimeError('kernel mount state differs from expected owned state')
        if points and Path(points[0]).resolve() != mount.resolve():
            raise RuntimeError('kernel reports an owned mount outside its private directory')
        # Missing diskutil keys are not negative evidence. The complete kernel
        # snapshot establishes state; any supplied provider key must agree.
        if 'Mounted' in metadata and metadata['Mounted'] is not mounted:
            raise RuntimeError('diskutil and kernel mount observations disagree')
    elif whole_device is not None:
        raise RuntimeError('partition observation requires complete native mount evidence')
    elif metadata.get('Mounted') is not mounted:
        observed = {'expected_mounted': mounted, 'mounted_key_present': 'Mounted' in metadata,
                    'mounted': metadata.get('Mounted') if type(metadata.get('Mounted')) in (bool, type(None)) else '<invalid>',
                    'mount_point_present': metadata.get('MountPoint') not in (None, ''),
                    'filesystem': str(metadata.get('FilesystemType', '<absent>'))[:64],
                    'content': str(metadata.get('Content', '<absent>'))[:64]}
        raise RuntimeError('owned filesystem mount state is unknown or unexpected: ' + json.dumps(observed))
    else:
        validate_mac_metadata(metadata, device)
    point = metadata.get('MountPoint')
    if mounted and (native is None or point not in (None, '')):
        if not isinstance(point, str) or not point or Path(point).resolve() != mount.resolve():
            raise RuntimeError('owned filesystem mounted outside its private directory')
    elif point not in (None, ''):
        raise RuntimeError('unmounted owned filesystem still reports a mount point')


def mac_opener_query(arguments):
    """Bounded process names/PIDs only; ignore file paths, argv and native stderr."""
    executable = Path('/usr/sbin/lsof')
    if not executable.is_file():
        return {'available': False, 'processes': []}
    try:
        run = subprocess.run([str(executable), '-nP', '-Fpc', *arguments],
                             stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=5)
        if len(run.stdout) > 16384:
            return {'available': True, 'output_truncated': True, 'processes': []}
        processes, pid = {}, None
        for line in run.stdout.decode(errors='replace').splitlines():
            if re.fullmatch(r'p[0-9]{1,10}', line):
                pid = int(line[1:])
            elif pid is not None and line.startswith('c') and len(processes) < 32:
                name = line[1:]
                processes[pid] = name if re.fullmatch(r'[A-Za-z0-9_.-]{1,64}', name) else '<other>'
        return {'available': True, 'status': run.returncode,
                'processes': [{'pid': pid, 'command': name} for pid, name in sorted(processes.items())]}
    except Exception:
        return {'available': False, 'processes': []}


def mac_fixture_openers(mount, device=None, partitioned=False):
    report = {'filesystem': mac_opener_query(['+f', '--', str(mount)]),
              'owned_devices': {'available': False, 'processes': []}}
    # The caller must freshly prove image ownership. Never widen to all devices,
    # parent buses, process arguments or a caller-supplied arbitrary pathname.
    if device is not None and re.fullmatch(r'/dev/disk[0-9]+', device):
        raw = '/dev/r' + device.removeprefix('/dev/')
        nodes = [device, raw]
        if partitioned:
            nodes += [device + 's1', raw + 's1']
        report['owned_devices'] = mac_opener_query(['--', *nodes])
    return report


def mac_kernel_busy_state(registry_id):
    """Observe only the already-bound IOMedia; no open, probe, wait or state change."""
    unavailable = {'available': False}
    if type(registry_id) is not int or not 0 < registry_id <= 0xffffffffffffffff:
        return unavailable
    try:
        library = C.CDLL('/System/Library/Frameworks/IOKit.framework/IOKit')
        signatures = {
            'IORegistryEntryIDMatching': ([U64], PTR),
            'IOServiceGetMatchingService': ([U32, PTR], U32),
            'IORegistryEntryGetRegistryEntryID': ([U32, C.POINTER(U64)], C.c_int32),
            'IOObjectConformsTo': ([U32, C.c_char_p], U32),
            'IOServiceGetBusyState': ([U32, C.POINTER(U32)], C.c_int32),
            'IOObjectRelease': ([U32], C.c_int32),
        }
        for name, (arguments, result) in signatures.items():
            function = getattr(library, name)
            function.argtypes, function.restype = arguments, result
        matching = library.IORegistryEntryIDMatching(registry_id)
        if not matching:
            return unavailable
        # MatchingService consumes the dictionary, including on failure.
        service = library.IOServiceGetMatchingService(0, matching)
    except Exception:
        return unavailable
    if not service:
        return unavailable
    observation = unavailable
    try:
        identity, busy = U64(), U32()
        code = library.IORegistryEntryGetRegistryEntryID(service, C.byref(identity))
        if code == 0 and identity.value == registry_id and library.IOObjectConformsTo(service, b'IOMedia'):
            code = library.IOServiceGetBusyState(service, C.byref(busy))
            observation = {'available': code == 0, 'status': code}
            if code == 0:
                observation.update(registry_id=registry_id, busy_count=busy.value)
    except Exception:
        observation = unavailable
    finally:
        try:
            code = library.IOObjectRelease(service)
            if code != 0:
                observation = {'available': False, 'release_status': code}
        except Exception:
            observation = unavailable
    return observation


def cleanup_mac_fixture(attached, image, device, partitioned, mount, verify_unmounted, registry_id=None):
    """One non-forced unmount, verified idle mount state, one detach; no retry."""
    def info():
        value = plistlib.loads(command('/usr/bin/hdiutil', 'info', '-plist'))
        if not isinstance(value.get('images'), list):
            raise RuntimeError('owned image inventory is incomplete during cleanup')
        return value
    before_detach = {'available': False}
    try:
        if mac_device(attached, info(), image, partitioned) != device:
            raise RuntimeError('owned filesystem mapping changed before unmount')
        command('/usr/sbin/diskutil', 'unmountDisk', device)
        verify_unmounted()
        if mac_device(attached, info(), image, partitioned) != device:
            raise RuntimeError('owned filesystem mapping changed before detach')
        before_detach = mac_kernel_busy_state(registry_id)
        command('/usr/bin/hdiutil', 'detach', device)
        if any(entry.get('image-path') == str(image.resolve()) for entry in info()['images']):
            raise RuntimeError('owned filesystem image remains attached after cleanup')
        return {'kernel_before_detach': before_detach}
    except Exception as error:
        # A BSD name may have been replaced since the failure. Re-establish the
        # exact owned-image mapping before observing any raw-device openers.
        owned = None
        try:
            if mac_device(attached, info(), image, partitioned) == device:
                owned = device
        except Exception:
            pass
        # Capture the kernel state before slower lsof scans can obscure a
        # short-lived registration/matching transition. Neither result gates
        # detach or changes this failure into success.
        kernel = mac_kernel_busy_state(registry_id if owned else None)
        observations = mac_fixture_openers(mount, owned, partitioned)
        observations.update(kernel_service=kernel, kernel_before_detach=before_detach)
        detail = json.dumps(observations, separators=(',', ':'))
        raise RuntimeError(f'owned filesystem cleanup failed: {error}; owned_openers={detail}') from error


def mac_busy_probe(directory, partitioned=False, operation='write'):
    """A second, new 64 MiB image. No existing image/device is accepted."""
    suffixes = {'write': '', 'nonexclusive_writer': '-nonexclusive-writer', 'readonly': '-readonly-data'}
    if operation not in suffixes:
        raise RuntimeError('unsupported owned fixture operation')
    import fcntl
    import struct
    scratch = directory / (('partitioned-volume' if partitioned else 'busy-volume')
                           + suffixes[operation])
    scratch.mkdir()  # Exclusive ownership; preserve any unexpected existing directory.
    image = scratch / 'owned.dmg'
    mount = scratch / 'mount'
    mount.mkdir()
    # Blank images use the default read/write format. -format is only accepted
    # with -srcfolder/-srcdevice; this fixture deliberately has neither.
    command('/usr/bin/hdiutil', 'create', '-size', '64m', '-layout', 'MBRSPUD' if partitioned else 'NONE',
            '-fs', 'FAT32', '-volname', 'NIBOSTEST', str(image))
    attached = plistlib.loads(command('/usr/bin/hdiutil', 'attach', '-nomount',
                                    '-nobrowse', '-readwrite', '-plist', str(image)))
    info = plistlib.loads(command('/usr/bin/hdiutil', 'info', '-plist'))
    device = mac_device(attached, info, image, partitioned)
    filesystem = device + 's1' if partitioned else device
    failures, result, fd = [], None, None
    kernel_identity = None

    def metadata():
        return plistlib.loads(command('/usr/sbin/diskutil', 'info', '-plist', device))

    def open_owned_observer():
        # Mounting this fixture invalidates a pre-mount raw descriptor on Darwin.
        # Re-establish ownership before every read-only observation open. This
        # is a harness mount boundary, never a reopen of the production data adapter.
        if mac_device(attached, plistlib.loads(command('/usr/bin/hdiutil', 'info', '-plist')), image, partitioned) != device:
            raise RuntimeError('owned fixture attachment changed')
        # Capacity comes from block geometry below, not mounted-volume TotalSize.
        validate_mac_identity(metadata(), device)
        raw = '/dev/r' + device.removeprefix('/dev/')
        observed = os.open(raw, os.O_RDONLY | os.O_CLOEXEC | os.O_NOFOLLOW)
        try:
            sector = struct.unpack('=I', fcntl.ioctl(observed, 0x40046418, bytes(4)))[0]
            count = struct.unpack('=Q', fcntl.ioctl(observed, 0x40086419, bytes(8)))[0]
            if sector not in (512, 4096) or sector * count != SIZE:
                raise RuntimeError('opened busy-image capacity mismatch')
            return observed
        except BaseException:
            os.close(observed)
            raise

    def observe_mount(mounted):
        nonlocal kernel_identity
        observed = open_owned_observer()
        try:
            state = rust_mount_state(observed, partitioned)
            identity = state.get('registry_id')
            if type(identity) is not int or not 0 < identity <= 0xffffffffffffffff:
                raise RuntimeError('owned kernel registry identity is missing')
            if kernel_identity is not None and identity != kernel_identity:
                raise RuntimeError('owned kernel registry identity changed across mount boundary')
            kernel_identity = identity
            filesystem_metadata = (plistlib.loads(command('/usr/sbin/diskutil', 'info', '-plist', filesystem))
                                   if partitioned else metadata())
            validate_mac_mount(filesystem_metadata, filesystem, mount, mounted, state,
                               device if partitioned else None, metadata() if partitioned else None)
        finally:
            os.close(observed)

    def mount_owned():
        observe_mount(False)
        if not mount.exists():
            mount.mkdir()  # Some OS versions remove a custom mount point on unmount.
        if mount.is_symlink() or not mount.is_dir() or mount.is_mount() or any(mount.iterdir()):
            raise RuntimeError('owned mount directory is occupied or unexpected')
        command('/usr/sbin/diskutil', 'mount', 'nobrowse', '-mountPoint', str(mount), filesystem)
        observe_mount(True)

    try:
        mount_owned()
        # Only now create the claim capability, after the harness's mount.
        # No raw data I/O occurs in this busy-filesystem proof.
        fd = open_owned_observer()
        sentinel = mount / 'owned-sentinel.bin'
        payload = b'nibOS owned busy-volume control\n' * 7
        with sentinel.open('xb') as output:
            output.write(payload)
            output.flush()
            os.fsync(output.fileno())
        with sentinel.open('rb') as busy:
            owned_control(fd, 'macos_claim::tests::owned_busy_volume_rejects_unmount',
                          b'NIBOS_BUSY_CONTROL=unmount-rejected')
            observe_mount(True)
            if busy.read() != payload or sentinel.read_bytes() != payload:
                raise RuntimeError('busy rejection altered the sentinel')
        # A separate preparation gets a fresh owned capability after the busy
        # attempt. No data writer is being resumed or transparently reopened.
        os.close(fd)
        fd = None
        fd = open_owned_observer()
        if operation == 'nonexclusive_writer':
            test = ('owned_partition_nonexclusive_whole_writer_control' if partitioned
                    else 'owned_nonexclusive_whole_writer_control')
            marker = b'NIBOS_NONEXCLUSIVE_WHOLE_WRITER_CONTROL=opened,released'
        elif operation == 'readonly':
            test = ('owned_partition_readonly_preparation_binds_fresh_data' if partitioned
                    else 'owned_readonly_preparation_binds_fresh_data')
            marker = b'NIBOS_READONLY_DATA_CONTROL=unmounted,exclusive,readonly-write-denied,read,unchanged,released'
        else:
            test = ('owned_partition_preparation_binds_exclusive_whole_data' if partitioned
                    else 'owned_mounted_preparation_binds_fresh_data')
            marker = b'NIBOS_MOUNTED_DATA_CONTROL=unmounted,nonexclusive-control-accepted,exclusive,contenders-rejected,mount-rejected,read,released'
        preparation, fd = fd, None  # The control consumes and closes this handle even on failure.
        owned_control(preparation, 'macos_claimed_io::tests::' + test, marker, transfer_preparation=True)
        if operation == 'nonexclusive_writer':
            # The deliberately deficient writer may trigger asynchronous child
            # reprobes. This image proves only that control; detach it instead
            # of using its transient state as the next positive lease oracle.
            result = {'nonexclusive_whole_writer_open': True, 'claim_released': True,
                      'owned_virtual_bytes': SIZE, 'adapter_raw_bytes_written': 0,
                      'partitioned_child_filesystem': partitioned}
        else:
            observe_mount(False)
            mount_owned()
            if sentinel.read_bytes() != payload:
                raise RuntimeError('sentinel did not survive unmount and remount')
            result = {'busy_unmount_rejected': True, 'mounted_state_preserved_while_busy': True,
                      'exclusive_data_open': True,
                      'unmounted_after_busy_file_closed': True, 'sentinel_verified_after_remount': True,
                      'owned_virtual_bytes': SIZE, 'adapter_raw_bytes_written': 0,
                      'partitioned_child_filesystem': partitioned}
            if operation == 'readonly':
                result.update({'readonly_write_denied': True, 'readonly_rejection_keeps_exclusivity': True,
                               'readonly_first_sector_unchanged': True})
            else:
                result.update({'nonexclusive_control_allows_contenders': True, 'mount_rejected_while_data_open': True,
                               'raw_and_block_contenders_rejected': True})
    except Exception as error:
        failures.append(error)
    finally:
        if fd is not None:
            try:
                os.close(fd)
            except Exception as error:
                failures.append(error)
        try:
            cleanup_observation = cleanup_mac_fixture(attached, image, device, partitioned, mount,
                                                       lambda: observe_mount(False), kernel_identity)
        except Exception as error:
            failures.append(error)
    if failures:
        raise ExceptionGroup('owned Mac busy-volume proof or cleanup failed', failures)
    return result | {'detached': True, 'operation': operation, 'cleanup_observation': cleanup_observation}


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
        'read': bind(kernel, 'ReadFile', [PTR, PTR, U32, C.POINTER(U32), PTR], C.c_int),
    }
    return api


def windows_probe(directory, use_rust=False):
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
        flags = 0xa0000080 if use_rust else 0x80  # NO_BUFFERING | WRITE_THROUGH for Rust adapter qualification.
        raw = api['open'](path.value, 0xc0000000, 3, None, 3, flags, None)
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
            if use_rust:
                worker_result = rust_transfer(fd)
                digest = windows_readback(api, fd)
                if digest != worker_result['sha256']: raise RuntimeError('independent raw readback differs from Rust result')
                result = {'bytes': SIZE, 'sha256': digest, 'owned_virtual_media': True, 'rust_io': worker_result, 'independent_raw_readback': True}
            else:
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
    parser.add_argument('--prepare-binding-control', action='store_true')
    parser.add_argument('--rust-worker', action='store_true', help='use the fixed, source-built CI worker with only the already-opened capability')
    parser.add_argument('--run-owned-media', action='store_true')
    parser.add_argument('--confirm-disposable-media', action='store_true')
    args = parser.parse_args()
    if args.prepare_binding_control and not any((args.compile_check, args.run_owned_media, args.confirm_disposable_media, args.rust_worker)):
        prepare_binding_control(); return
    if args.compile_check and not any((args.run_owned_media, args.confirm_disposable_media, args.rust_worker, args.prepare_binding_control)):
        if sys.platform == 'win32': windows_api()
        if sys.platform == 'darwin':
            abi = Path(__file__).with_name('darwin_disk_abi.c')
            subprocess.run(['/usr/bin/clang', '-std=c11', '-Werror', '-fsyntax-only', str(abi)], check=True, timeout=30)
        print(json.dumps({'compile_check': True, 'raw_device_opened': False})); return
    if not args.run_owned_media or not args.confirm_disposable_media or args.compile_check or args.prepare_binding_control:
        parser.error('explicit owned-media run and confirmation are required; no target argument is supported')
    require_hosted_runner(os.environ)
    if sys.platform not in ('darwin', 'win32'):
        raise RuntimeError('owned virtual-media probe supports only macOS and Windows')
    directory = Path(tempfile.mkdtemp(prefix='nibos-owned-media-')).resolve()
    # On any ambiguous failure leave the backing file for ephemeral runner teardown.
    # Never delete an image that might still be attached.
    result = mac_probe(directory, args.rust_worker) if sys.platform == 'darwin' else windows_probe(directory, args.rust_worker)
    if sys.platform == 'darwin' and args.rust_worker:
        result['busy_volume'] = mac_busy_probe(directory)
        result['partitioned_volume'] = mac_busy_probe(directory, partitioned=True)
        result['readonly_volume'] = mac_busy_probe(directory, operation='readonly')
        result['partitioned_readonly_volume'] = mac_busy_probe(directory, partitioned=True, operation='readonly')
        result['nonexclusive_whole_writer'] = mac_busy_probe(directory, operation='nonexclusive_writer')
        result['partitioned_nonexclusive_whole_writer'] = mac_busy_probe(directory, partitioned=True, operation='nonexclusive_writer')
    shutil.rmtree(directory)
    print(json.dumps(result | {'platform': sys.platform, 'commit': os.environ.get('GITHUB_SHA'), 'physical_usb_qualified': False}))

if __name__ == '__main__':
    main()
