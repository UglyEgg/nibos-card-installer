import ctypes
import importlib.util
from pathlib import Path
import tempfile
import subprocess
import sys
import os
import unittest

spec = importlib.util.spec_from_file_location('owned_media_probe', Path(__file__).parent / 'native/owned_media_probe.py')
probe = importlib.util.module_from_spec(spec); spec.loader.exec_module(probe)

class OwnedMediaGuards(unittest.TestCase):
    def test_kernel_diagnostic_binds_the_exact_service_and_always_releases_it(self):
        from unittest.mock import Mock, patch
        library = Mock()
        library.IORegistryEntryIDMatching.return_value = 100
        library.IOServiceGetMatchingService.return_value = 200
        library.IOObjectConformsTo.return_value = 1
        library.IOObjectRelease.return_value = 0
        def identity(service, pointer):
            self.assertEqual(service, 200)
            ctypes.cast(pointer, ctypes.POINTER(probe.U64)).contents.value = 77
            return 0
        def busy(service, pointer):
            ctypes.cast(pointer, ctypes.POINTER(probe.U32)).contents.value = 3
            return 0
        library.IORegistryEntryGetRegistryEntryID.side_effect = identity
        library.IOServiceGetBusyState.side_effect = busy
        with patch.object(probe.C, 'CDLL', return_value=library) as loader:
            self.assertEqual(probe.mac_kernel_busy_state(77),
                             {'available': True, 'status': 0, 'registry_id': 77, 'busy_count': 3})
            library.IOObjectRelease.assert_called_once_with(200)
            library.reset_mock()
            # A different retained registry service must never be observed.
            self.assertEqual(probe.mac_kernel_busy_state(78), {'available': False})
            library.IOServiceGetBusyState.assert_not_called()
            library.IOObjectRelease.assert_called_once_with(200)
            loader.reset_mock()
            for invalid in (None, True, 0, -1, 1 << 64):
                self.assertEqual(probe.mac_kernel_busy_state(invalid), {'available': False})
            loader.assert_not_called()

    def test_opener_diagnostics_query_only_fresh_owned_nodes_and_export_no_file_data(self):
        from types import SimpleNamespace
        from unittest.mock import patch
        packet = b'p42\ncfsck_msdos\nf3\nn/private/never-export\np43\ncunexpected command arguments\n'
        with patch.object(Path, 'is_file', return_value=True), patch.object(probe.subprocess, 'run',
                return_value=SimpleNamespace(stdout=packet, stderr=b'never-export-error', returncode=0)) as run:
            report = probe.mac_fixture_openers(Path('/owned/mount'), '/dev/disk7', True)
            self.assertEqual(run.call_args_list[0].args[0],
                             ['/usr/sbin/lsof', '-nP', '-Fpc', '+f', '--', '/owned/mount'])
            self.assertEqual(run.call_args_list[1].args[0],
                             ['/usr/sbin/lsof', '-nP', '-Fpc', '--', '/dev/disk7', '/dev/rdisk7', '/dev/disk7s1', '/dev/rdisk7s1'])
            self.assertEqual(report['owned_devices']['processes'],
                             [{'pid': 42, 'command': 'fsck_msdos'}, {'pid': 43, 'command': '<other>'}])
            self.assertNotIn('never-export', str(report))
            run.reset_mock()
            probe.mac_fixture_openers(Path('/owned/mount'), '/dev/disk7/../disk0', True)
            self.assertEqual(run.call_count, 1)  # No raw-device query on an invalid scope.

    def test_cleanup_requires_unmount_verification_before_one_detach(self):
        import plistlib
        from unittest.mock import patch
        with tempfile.TemporaryDirectory() as directory:
            image = Path(directory) / 'owned.dmg'
            attached = {'system-entities': [{'dev-entry': '/dev/disk7'}]}
            snapshot = {'images': [{'image-path': str(image.resolve()), **attached}]}
            events, detached = [], False
            def command(*args):
                nonlocal detached
                if args[1] == 'info':
                    events.append('info')
                    return plistlib.dumps({'images': []} if detached else snapshot)
                events.append(args[1])
                if args[1] == 'detach': detached = True
                return b''
            with patch.object(probe, 'command', side_effect=command):
                probe.cleanup_mac_fixture(attached, image, '/dev/disk7', False, Path(directory),
                                          lambda: events.append('verify-unmounted'))
            self.assertEqual(events, ['info', 'unmountDisk', 'verify-unmounted', 'info', 'detach', 'info'])

    def test_cleanup_refuses_foreign_mapping_and_never_detaches_after_unmount_failure(self):
        import plistlib
        from unittest.mock import patch
        with tempfile.TemporaryDirectory() as directory:
            image = Path(directory) / 'owned.dmg'
            attached = {'system-entities': [{'dev-entry': '/dev/disk7'}]}
            for foreign in (True, False):
                snapshot = {'images': [{'image-path': str(image.resolve()), 'system-entities':
                    [{'dev-entry': '/dev/disk8' if foreign else '/dev/disk7'}]}]}
                mutations = []
                def command(*args):
                    if args[1] == 'info': return plistlib.dumps(snapshot)
                    mutations.append(args[1])
                    raise RuntimeError('fixture busy; no retry allowed')
                with patch.object(probe, 'command', side_effect=command), patch.object(probe, 'mac_fixture_openers',
                        return_value={'available': False, 'processes': []}):
                    with self.assertRaises(RuntimeError):
                        probe.cleanup_mac_fixture(attached, image, '/dev/disk7', False, Path(directory),
                            lambda: self.fail('failed unmount reached verification'))
                self.assertEqual(mutations, [] if foreign else ['unmountDisk'])

    def test_unknown_operation_rejects_before_creating_native_media(self):
        from unittest.mock import patch
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            with patch.object(probe, 'command', side_effect=AssertionError('native command reached')):
                with self.assertRaisesRegex(RuntimeError, 'unsupported owned fixture operation'):
                    probe.mac_busy_probe(root, operation='invalid')
            self.assertEqual(list(root.iterdir()), [])
    @unittest.skipUnless(os.name in ('posix', 'nt'), 'descriptor transfer needs native inherited pipes')
    def test_preparation_transfer_closes_parent_before_acknowledging_child(self):
        with tempfile.TemporaryFile() as source:
            source.write(b'owned disposable file')
            source.seek(0)
            fd = os.dup(source.fileno())
            gate_conversion = ("import msvcrt; gate=msvcrt.open_osfhandle(gate,os.O_RDONLY); " if os.name == 'nt' else '')
            code = ("import os; gate=int(os.environ['NIBOS_TEST_PREPARATION_GATE']); " + gate_conversion +
                    "assert os.read(gate,2)==b'C'; assert os.read(gate,1)==b''; "
                    "assert os.read(0,100)==b'owned disposable file'; "
                    "os.close(0); os.close(gate); print('transferred')")
            result = probe._control_with_transferred_stdin([sys.executable, '-c', code], fd)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(result.stdout.strip(), b'transferred')
            with self.assertRaises(OSError): os.fstat(fd)
    @unittest.skipUnless(os.name in ('posix', 'nt'), 'descriptor transfer needs native inherited pipes')
    def test_preparation_transfer_closes_parent_on_spawn_failure_and_timeout(self):
        with tempfile.TemporaryFile() as source:
            fd = os.dup(source.fileno())
            with self.assertRaises(FileNotFoundError):
                probe._control_with_transferred_stdin(['/nibos-no-such-owned-test-command'], fd)
            with self.assertRaises(OSError): os.fstat(fd)
            fd = os.dup(source.fileno())
            with self.assertRaises(subprocess.TimeoutExpired):
                probe._control_with_transferred_stdin([sys.executable, '-c', 'import time; time.sleep(10)'], fd, timeout=0.03)
            with self.assertRaises(OSError): os.fstat(fd)
    def test_command_failure_retains_bounded_stderr_without_exporting_stdout(self):
        with self.assertRaises(RuntimeError) as caught:
            probe.command(sys.executable, '-c',
                          "import sys; print('withheld-stdout'); sys.stderr.write('x'*10000+'fixture-rejection'); sys.exit(7)")
        detail = str(caught.exception)
        self.assertIn('status 7', detail)
        self.assertIn('fixture-rejection', detail)
        self.assertNotIn('withheld-stdout', detail)
        self.assertLess(len(detail), 8400)
    def test_binding_control_rejects_changed_or_foreign_executable_without_running_it(self):
        import hashlib
        import json
        from unittest.mock import patch
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            candidate = root / 'tools/native-worker/target/debug/deps/nibos_native_io_worker-fixture'
            candidate.parent.mkdir(parents=True)
            candidate.write_bytes(b'regular file, never executed')
            record = root / 'out/native-owned-binding/control.json'
            record.parent.mkdir(parents=True)
            packet = {'executable': str(candidate.relative_to(root)),
                      'sha256': hashlib.sha256(candidate.read_bytes()).hexdigest()}
            record.write_text(json.dumps(packet))
            with patch.object(probe, '__file__', str(root / 'tools/native/owned_media_probe.py')):
                self.assertEqual(probe.binding_control_driver(), candidate)
                candidate.write_bytes(b'changed')
                with self.assertRaisesRegex(RuntimeError, 'changed after compilation'):
                    probe.binding_control_driver()
                record.write_text(json.dumps(packet | {'executable': '../nibos_native_io_worker-escape'}))
                with self.assertRaisesRegex(RuntimeError, 'unexpected binding-control executable'):
                    probe.binding_control_driver()
    def test_no_live_probe_without_both_hosted_runner_markers(self):
        for env in [{}, {'GITHUB_ACTIONS':'true'}, {'RUNNER_ENVIRONMENT':'github-hosted'}, {'GITHUB_ACTIONS':'true','RUNNER_ENVIRONMENT':'self-hosted'}]:
            with self.assertRaises(RuntimeError): probe.require_hosted_runner(env)
        probe.require_hosted_runner({'GITHUB_ACTIONS':'true','RUNNER_ENVIRONMENT':'github-hosted'})
    def test_owned_image_mapping_rejects_foreign_mounted_or_ambiguous_device(self):
        with tempfile.TemporaryDirectory() as directory:
            image = Path(directory) / 'owned.img'
            entity = {'dev-entry':'/dev/disk7'}
            attached = {'system-entities':[entity]}
            info = {'images':[{'image-path':str(image.resolve()),'system-entities':[entity]}]}
            self.assertEqual(probe.mac_device(attached, info, image), '/dev/disk7')
            for bad in [{}, {'system-entities':[{'dev-entry':'/dev/disk0s1'}]}, {'system-entities':[entity,entity]}, {'system-entities':[entity | {'mount-point':'/'}]}]:
                with self.assertRaises(RuntimeError): probe.mac_device(bad,info,image)
            with self.assertRaises(RuntimeError): probe.mac_device(attached, {'images':[]}, image)
    def test_diskutil_whole_disk_key_is_exact_and_unknown_values_reject(self):
        good = {'DeviceNode':'/dev/disk7', 'WholeDisk':True, 'VirtualOrPhysical':'Virtual', 'TotalSize':probe.SIZE}
        self.assertTrue(probe.validate_mac_metadata(good, '/dev/disk7')['whole_disk'])
        invalid = [good | {'WholeDisk':False}, good | {'WholeDisk':'true'},
                   good | {'DeviceNode':'/dev/disk0'}, good | {'VirtualOrPhysical':'Physical'},
                   good | {'TotalSize':probe.SIZE+512},
                   {k:v for k,v in good.items() if k!='WholeDisk'} | {'Whole':True}]
        for metadata in invalid:
            with self.assertRaises(RuntimeError): probe.validate_mac_metadata(metadata, '/dev/disk7')
    def test_partitioned_attachment_requires_only_owned_whole_and_exact_s1_child(self):
        with tempfile.TemporaryDirectory() as directory:
            image = Path(directory) / 'owned.dmg'
            whole = {'dev-entry': '/dev/disk7'}
            child = {'dev-entry': '/dev/disk7s1'}
            attached = {'system-entities': [whole, child]}
            info = {'images': [{'image-path': str(image.resolve()), 'system-entities': [whole, child]}]}
            self.assertEqual(probe.mac_device(attached, info, image, True), '/dev/disk7')
            reversed_info = {'images': [info['images'][0] | {'system-entities': [child, whole]}]}
            self.assertEqual(probe.mac_device(attached, reversed_info, image, True), '/dev/disk7')
            for nodes in [[whole], [whole, whole], [whole, child, child],
                          [whole, {'dev-entry': '/dev/disk70s1'}],
                          [whole, {'dev-entry': '/dev/disk7s2'}],
                          [whole, {'dev-entry': {}}],
                          [whole, child | {'mount-point': '/'}],
                          [{'dev-entry':'/dev/disk4294967296'}, {'dev-entry':'/dev/disk4294967296s1'}]]:
                with self.assertRaises(RuntimeError):
                    probe.mac_device({'system-entities': nodes}, info, image, True)
            with self.assertRaises(RuntimeError): probe.mac_device(attached, info, image)
            with self.assertRaises(RuntimeError):
                probe.mac_device(attached, {'images': [info['images'][0] | {'system-entities': [whole]}]}, image, True)
    def test_child_mount_requires_parent_identity_and_complete_kernel_observation(self):
        with tempfile.TemporaryDirectory() as directory:
            mount = Path(directory) / 'mount'
            mount.mkdir()
            whole, child = '/dev/disk7', '/dev/disk7s1'
            parent = {'DeviceNode': whole, 'WholeDisk': True, 'VirtualOrPhysical': 'Virtual', 'TotalSize': probe.SIZE}
            metadata = {'DeviceNode': child, 'WholeDisk': False, 'ParentWholeDisk': 'disk7',
                        'VirtualOrPhysical': 'Virtual', 'TotalSize': probe.SIZE - 1048576}
            native = {'device': whole, 'filesystem_device': child, 'snapshot_complete': True,
                      'capacity': probe.SIZE, 'mount_points': []}
            probe.validate_mac_mount(metadata, child, mount, False, native, whole, parent)
            probe.validate_mac_mount(metadata | {'Mounted': True, 'MountPoint': str(mount)}, child, mount,
                                     True, native | {'mount_points': [str(mount)]}, whole, parent)
            # Observed Intel MBR/FAT child: this whole-media property is absent.
            missing_kind = {key:value for key,value in metadata.items() if key != 'VirtualOrPhysical'}
            probe.validate_mac_mount(missing_kind | {'TotalSize': 67108352}, child, mount, False, native, whole, parent)
            for change in [{'DeviceNode':'/dev/disk0s1'}, {'WholeDisk':True},
                           {'ParentWholeDisk':'disk0'}, {'ParentWholeDisk':None},
                           {'VirtualOrPhysical':'Physical'}, {'VirtualOrPhysical':'Unknown'}, {'TotalSize':0},
                           {'TotalSize':probe.SIZE}, {'TotalSize':True}]:
                with self.assertRaises(RuntimeError):
                    probe.validate_mac_mount(metadata | change, child, mount, False, native, whole, parent)
            for change in [{'device':'/dev/disk0'}, {'filesystem_device':'/dev/disk0s1'},
                           {'filesystem_device':None}, {'snapshot_complete':False},
                           {'mount_points':[str(mount)]}]:
                with self.assertRaises(RuntimeError):
                    probe.validate_mac_mount(metadata, child, mount, False, native | change, whole, parent)
            with self.assertRaises(RuntimeError):
                probe.validate_mac_mount(metadata, child, mount, False, None, whole, parent)
            for wrong_parent in [None, {}, parent | {'VirtualOrPhysical':None}, parent | {'VirtualOrPhysical':'Physical'},
                                 parent | {'DeviceNode':'/dev/disk0'}, parent | {'WholeDisk':False},
                                 parent | {'TotalSize':probe.SIZE-512}]:
                with self.assertRaises(RuntimeError):
                    probe.validate_mac_mount(missing_kind, child, mount, False, native, whole, wrong_parent)
    def test_owned_busy_mount_requires_exact_state_path_and_virtual_identity(self):
        with tempfile.TemporaryDirectory() as directory:
            mount = Path(directory) / 'mount'
            mount.mkdir()
            base = {'DeviceNode': '/dev/disk7', 'WholeDisk': True,
                    'VirtualOrPhysical': 'Virtual', 'TotalSize': probe.SIZE}
            probe.validate_mac_mount(base | {'Mounted': True, 'MountPoint': str(mount)}, '/dev/disk7', mount, True)
            probe.validate_mac_mount(base | {'Mounted': False}, '/dev/disk7', mount, False)
            for invalid in [base, base | {'Mounted': 'true', 'MountPoint': str(mount)},
                            base | {'Mounted': True, 'MountPoint': str(mount.parent)},
                            base | {'Mounted': True, 'MountPoint': str(mount), 'VirtualOrPhysical': 'Physical'},
                            base | {'Mounted': True, 'MountPoint': str(mount), 'DeviceNode': '/dev/disk0'}]:
                with self.assertRaises(RuntimeError):
                    probe.validate_mac_mount(invalid, '/dev/disk7', mount, True)
            with self.assertRaises(RuntimeError):
                probe.validate_mac_mount(base | {'Mounted': False, 'MountPoint': str(mount)}, '/dev/disk7', mount, False)
    def test_vhd_path_and_native_abi_are_explicit(self):
        self.assertEqual(probe.windows_number(r'\\.\PhysicalDrive7'),7)
        for bad in [r'\\server\disk',r'\\.\C:',r'\\.\PhysicalDrive7\partition',r'\\.\PhysicalDrive4294967296']:
            with self.assertRaises(RuntimeError): probe.windows_number(bad)
        if ctypes.sizeof(ctypes.c_void_p) == 8:
            self.assertEqual(ctypes.sizeof(probe.CreateV1),56)
            self.assertEqual(probe.CreateV1.identifier.offset,8)
            self.assertEqual(ctypes.sizeof(probe.StorageType),20)
    def test_complete_kernel_snapshot_is_required_for_missing_diskutil_mount_key(self):
        with tempfile.TemporaryDirectory() as directory:
            mount = Path(directory) / 'mount'
            mount.mkdir()
            metadata = {'DeviceNode': '/dev/disk7', 'WholeDisk': True,
                        'VirtualOrPhysical': 'Virtual', 'TotalSize': probe.SIZE}
            native = {'device': '/dev/disk7', 'snapshot_complete': True, 'mount_points': [], 'capacity': probe.SIZE}
            with self.assertRaises(RuntimeError):
                probe.validate_mac_mount(metadata, '/dev/disk7', mount, False)
            probe.validate_mac_mount(metadata, '/dev/disk7', mount, False, native)
            mounted = native | {'mount_points': [str(mount)]}
            probe.validate_mac_mount(metadata, '/dev/disk7', mount, True, mounted)
            # Captured FAT fixture: mounted volume space differs from whole media.
            probe.validate_mac_mount(metadata | {'TotalSize': 66059776}, '/dev/disk7', mount, True, mounted)
            for invalid in [native | {'snapshot_complete': False}, native | {'device': '/dev/disk0'},
                            native | {'capacity': probe.SIZE - 512}, native | {'capacity': None},
                            native | {'mount_points': None}, native | {'mount_points': ['']},
                            native | {'mount_points': [str(mount), str(mount)]},
                            native | {'mount_points': [str(mount.parent)]}, mounted]:
                with self.assertRaises(RuntimeError):
                    probe.validate_mac_mount(metadata, '/dev/disk7', mount, False, invalid)
            for contradiction in [metadata | {'Mounted': True}, metadata | {'Mounted': 'false'},
                                  metadata | {'MountPoint': str(mount)}]:
                with self.assertRaises(RuntimeError):
                    probe.validate_mac_mount(contradiction, '/dev/disk7', mount, False, native)
            with self.assertRaises(RuntimeError):
                probe.validate_mac_mount(metadata, '/dev/disk7', mount, True,
                                         native | {'mount_points': [str(mount.parent)]})
    def test_cli_rejects_an_existing_target_before_any_live_operation(self):
        script = Path(__file__).parent / 'native/owned_media_probe.py'
        result = subprocess.run([sys.executable, str(script), '--run-owned-media', '--confirm-disposable-media', '--target', '/dev/disk0'], capture_output=True, timeout=5)
        self.assertEqual(result.returncode, 2)
        self.assertIn(b'unrecognized arguments', result.stderr)
    def test_corruption_and_truncated_readback_do_not_report_success(self):
        for short in [False, True]:
            with tempfile.TemporaryFile() as f:
                def corrupt(fd):
                    if short: os.ftruncate(fd, 512)
                    else:
                        os.lseek(fd, 0, os.SEEK_SET)
                        os.write(fd, b'corrupted')
                with self.assertRaisesRegex(RuntimeError, 'readback mismatch|short native readback'):
                    probe.transfer(f.fileno(), corrupt)
    def test_rust_worker_digest_model_matches_independent_file_edits(self):
        import hashlib
        with tempfile.TemporaryFile() as f:
            f.truncate(probe.SIZE)
            probe.transfer(f.fileno(), lambda fd:None)
            for offset, data in probe.BYTE_EDITS:
                os.lseek(f.fileno(), offset, os.SEEK_SET)
                os.write(f.fileno(), data)
            os.lseek(f.fileno(), 0, os.SEEK_SET)
            digest = hashlib.sha256()
            while True:
                data = os.read(f.fileno(), probe.BLOCK)
                if not data: break
                digest.update(data)
            self.assertEqual(digest.hexdigest(), probe.expected_worker_digest())
    def test_transfer_proves_full_file_readback_without_reopening_path(self):
        with tempfile.TemporaryFile() as f:
            f.truncate(probe.SIZE)
            digest = probe.transfer(f.fileno(), lambda fd:None)
            self.assertEqual(len(digest),64)
            self.assertEqual(f.tell(),probe.SIZE)

if __name__ == '__main__': unittest.main()
