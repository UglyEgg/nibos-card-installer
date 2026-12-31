import ctypes as C
from contextlib import redirect_stderr
from io import StringIO
import importlib.util
import json
from pathlib import Path
import stat
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

spec = importlib.util.spec_from_file_location('standard_control', Path(__file__).parent / 'native/windows_standard_user.py')
fixture = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fixture)


class NativeStartupControlTests(unittest.TestCase):
    def diagnostics(self):
        return {'observer_registered': True, 'observer_removed': True,
            'self_test_before_caught': True, 'self_test_after_caught': True,
            'module_loaded': False, 'load_status': 1114, 'unload_attempted': False,
            'unload_status': 0, 'total': 3, 'samples': [
                {'code': 0xe0424e49, 'flags': 0, 'phase': 0},
                {'code': 0xc0000022, 'flags': 0, 'phase': 1},
                {'code': 0xe0424e4a, 'flags': 0, 'phase': 0}]}

    def test_exception_sensor_requires_both_observations_and_normal_seh_handling(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'owned-diagnostic.json'
            self.assertEqual(fixture.native_loader_diagnostics(path), {'state': 'absent'})
            report = self.diagnostics(); path.write_text(json.dumps(report))
            result = fixture.native_loader_diagnostics(path)
            self.assertTrue(result['sensor_self_test_passed'])
            self.assertTrue(result['records_snapshot_complete'])
            self.assertEqual(result['load_status'], 1114)
            for key in ('observer_registered', 'self_test_before_caught', 'self_test_after_caught'):
                path.write_text(json.dumps(report | {key: False}))
                self.assertFalse(fixture.native_loader_diagnostics(path)['sensor_self_test_passed'])
            bad_order = report | {'samples': list(reversed(report['samples']))}
            path.write_text(json.dumps(bad_order))
            self.assertFalse(fixture.native_loader_diagnostics(path)['sensor_self_test_passed'])
            path.write_text(json.dumps(report | {'total': 17}))
            partial = fixture.native_loader_diagnostics(path)
            self.assertTrue(partial['records_truncated'])
            self.assertFalse(partial['records_snapshot_complete'])

    def test_sensor_preserves_system_flags_and_checks_only_documented_continuability(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'owned-diagnostic.json'
            for flags in (0, 0x80, 0x80000000):
                report = self.diagnostics()
                for index in (0, 2): report['samples'][index]['flags'] = flags
                path.write_text(json.dumps(report))
                observed = fixture.native_loader_diagnostics(path)
                self.assertTrue(observed['sensor_self_test_passed'])
                self.assertEqual(observed['samples'][0]['flags'], flags)
                for index in (0, 2):
                    report['samples'][index]['flags'] = flags | 1
                    path.write_text(json.dumps(report))
                    self.assertFalse(fixture.native_loader_diagnostics(path)['sensor_self_test_passed'])
                    report['samples'][index]['flags'] = flags

    def test_two_known_exceptions_do_not_invent_a_loader_exception(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'owned-diagnostic.json'
            report = self.diagnostics()
            report['samples'] = [report['samples'][0], report['samples'][2]]
            report['total'] = 2
            for sample in report['samples']: sample['flags'] = 0x80
            path.write_text(json.dumps(report))
            observed = fixture.native_loader_diagnostics(path)
            self.assertTrue(observed['sensor_self_test_passed'])
            self.assertTrue(observed['records_snapshot_complete'])
            self.assertEqual(observed['load_status'], 1114)
            self.assertFalse(observed['module_loaded'])
            self.assertEqual([s for s in observed['samples'] if s['phase'] == 1], [])

    def test_invalid_exception_diagnostics_are_never_echoed_or_normalized_to_success(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'owned-diagnostic.json'
            for report in (self.diagnostics() | {'SECRET': 'private'},
                           self.diagnostics() | {'total': True},
                           self.diagnostics() | {'samples': [{'code': 'SECRET', 'phase': 1, 'flags': 0}]},
                           self.diagnostics() | {'samples': [{'code': 1, 'phase': 3, 'flags': 0}]}):
                path.write_text(json.dumps(report))
                self.assertEqual(fixture.native_loader_diagnostics(path), {'state': 'invalid'})
            path.write_bytes(b'x' * 4097)
            self.assertEqual(fixture.native_loader_diagnostics(path), {'state': 'invalid'})

    def test_diagnostic_success_cannot_settle_unknown_native_child(self):
        native = self.native(wait=258)
        with patch.object(fixture, 'native_loader_diagnostics', return_value={
                'state': 'observed', 'sensor_self_test_passed': True}):
            with self.assertRaisesRegex(RuntimeError, 'completion unknown'):
                self.invoke(native, mode='loader')
        self.assertFalse(self.state['settled'])
        native.kernel.TerminateProcess.assert_not_called()

    def test_failed_kernel_exit_query_cannot_settle_control(self):
        native = self.native()
        native.kernel.GetExitCodeProcess.side_effect = lambda *_: False
        with self.assertRaisesRegex(RuntimeError, 'native-control exit'): self.invoke(native)
        self.assertFalse(self.state['settled'])
        native.kernel.TerminateProcess.assert_not_called()

    def test_loader_progress_is_bounded_fixed_labels_and_never_a_receipt(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'owned-marker'
            self.assertEqual(fixture.native_loader_observation(path), {'state': 'absent'})
            path.write_bytes(b'entered\nbefore-user32-load\nuser32-lo')
            self.assertEqual(fixture.native_loader_observation(path),
                             {'state': 'observed', 'last_stage': 'before-user32-load'})
            for data in (b'private-unexpected-text\n', b'entered\ndone\n', b'x' * 1025, b''):
                path.write_bytes(data)
                self.assertEqual(fixture.native_loader_observation(path), {'state': 'invalid'})

    def test_dynamic_load_success_does_not_claim_window_or_desktop_qualification(self):
        native = self.native()
        marker = b'entered\nbefore-user32-load\nuser32-load-returned\nuser32-loaded\ndone\n'
        with patch.object(fixture, 'native_loader_observation', return_value={'state': 'observed', 'last_stage': 'done'}):
            result = self.invoke(native, marker=marker, mode='loader')
        self.assertTrue(result['user32_dynamic_load_completed'])
        self.assertFalse(result['current_visible_desktop_verified'])
        self.assertFalse(result['known_folder_query_completed'])
        self.assertFalse(result['installed_gui_tested'])
        self.assertTrue(self.state['settled'])

    def test_loader_progress_cannot_authorize_unknown_child_cleanup(self):
        native = self.native(wait=258)
        with patch.object(fixture, 'native_loader_observation', return_value={'state': 'observed', 'last_stage': 'done'}) as observation:
            with self.assertRaisesRegex(RuntimeError, 'completion unknown'):
                self.invoke(native, mode='loader')
        observation.assert_called_once()
        self.assertFalse(self.state['settled'])
        native.kernel.TerminateProcess.assert_not_called()

    def test_loader_native_error_is_retained_from_the_settled_kernel_child(self):
        native = self.native()
        def exited(process, result):
            self.assertEqual(process, 101)
            result._obj.value = 1114
            return True
        native.kernel.GetExitCodeProcess.side_effect = exited
        with patch.object(fixture, 'native_loader_observation', return_value={
                'state': 'observed', 'last_stage': 'before-user32-load'}):
            with self.assertRaisesRegex(RuntimeError, 'native-control exit status 1114'):
                self.invoke(native, mode='loader')
        self.assertTrue(self.state['settled'])
        native.kernel.TerminateProcess.assert_not_called()

    def native(self, wait=0, identity=('owned-sid', False)):
        native = fixture.Native.__new__(fixture.Native)
        native.context_safe = True
        native.kernel, native.adv = Mock(), Mock()
        native.token_identity = Mock(return_value=identity)
        native.observer_access = Mock(return_value={'new_user_read_execute_access_verified': True,
            'new_user_station_metadata_access_verified': True, 'new_user_desktop_window_access_verified': True})
        native.read_security_access = Mock(return_value={'station_read_control_verified': False, 'station_status': 5,
                                                        'desktop_read_control_verified': False, 'desktop_status': 5})
        native.check = lambda ok, label: None if ok else (_ for _ in ()).throw(RuntimeError(label))
        def created(*args):
            info = args[-1]._obj
            info.process, info.thread, info.pid, info.tid = 101, 102, 103, 104
            self.assertEqual(args[7]._obj.desktop, 'WinSta0\\Default')
            return True
        native.adv.CreateProcessWithTokenW.side_effect = created
        native.kernel.ResumeThread.return_value = 1
        native.kernel.WaitForSingleObject.return_value = wait
        native.kernel.GetExitCodeProcess.return_value = True
        return native

    def invoke(self, native, marker=b'entered\ndesktop\nknown-folder\ndone\n', alias=False, existing=False, mode='full'):
        grant, state = Mock(), {'settled': True}
        grant.launch_desktop.return_value = 'WinSta0\\Default'
        grant.startup_metadata.return_value = {'child_integrity_rid': 8192, 'mitigation_query_status': 0,
            'win32k_syscalls_disabled': False, 'system_call_policy_flags': 0, 'interactive_object_labels': {}}
        self.grant, self.state = grant, state
        info = SimpleNamespace(st_mode=stat.S_IFREG | 0o600, st_nlink=1, st_size=len(marker), st_file_attributes=0)
        with redirect_stderr(StringIO()), patch.object(fixture, 'profile_unloaded', return_value=False) as profile, \
                patch.object(Path, 'is_symlink', return_value=alias), patch.object(Path, 'is_file', return_value=True), \
                patch.object(Path, 'stat', return_value=info), patch.object(Path, 'lstat', return_value=info), \
                patch.object(Path, 'read_bytes', return_value=marker), patch.object(fixture.os.path, 'lexists', return_value=existing):
            result = native.native_startup_control(1, None, 'C:/Windows', 'owned-sid', grant,
                                                   Path('owned-profile/Temp'), 'a' * 32, state, mode)
            profile.assert_called_once_with('owned-sid')
            return result

    def test_control_variants_are_fixed_and_do_not_overclaim_ui_from_kernel_only(self):
        for mode, marker, filename in [('kernel', b'entered\nkernel-only\ndone\n', 'kernel-control.exe'),
                                        ('desktop', b'entered\ndesktop\ndone\n', 'desktop-control.exe')]:
            native = self.native()
            result = self.invoke(native, marker=marker, mode=mode)
            self.assertEqual(result['native_control_kind'], mode)
            self.assertEqual(result['current_visible_desktop_verified'], mode == 'desktop')
            self.assertFalse(result['known_folder_query_completed'])
            self.assertEqual(Path(native.adv.CreateProcessWithTokenW.call_args.args[2]),
                             fixture.ROOT / 'out/windows-logon-control' / filename)
        for mode in [None, True, '../other', 'unknown']:
            native = self.native()
            with self.assertRaisesRegex(RuntimeError, 'unsupported fixed'): self.invoke(native, mode=mode)
            native.adv.CreateProcessWithTokenW.assert_not_called()

    def test_complete_native_marker_actual_child_and_explicit_same_desktop_are_required(self):
        native = self.native()
        result = self.invoke(native)
        self.assertTrue(result['native_c_control_completed'])
        self.assertFalse(result['installed_gui_tested'])
        self.assertTrue(self.state['settled'])
        self.grant.verify_child.assert_called_once_with(101, 'owned-sid')
        self.grant.startup_metadata.assert_called_once_with(101, 103, 'owned-sid')
        native.read_security_access.assert_called_once_with(1)
        native.kernel.TerminateProcess.assert_not_called()
        self.assertEqual(native.kernel.CloseHandle.call_count, 2)
        arguments = native.adv.CreateProcessWithTokenW.call_args.args
        self.assertEqual(arguments[4], 0x08000404)
        self.assertEqual(Path(arguments[2]), fixture.ROOT / 'out/windows-logon-control/control.exe')

    def test_fixed_dependency_controls_do_not_qualify_user32_or_a_window(self):
        source = (fixture.ROOT / 'tools/native/windows_logon_control.c').read_text()
        self.assertIn('L"win32u.dll"', source)
        self.assertIn('L"gdi32.dll"', source)
        self.assertIn('NULL, LOAD_LIBRARY_SEARCH_SYSTEM32', source)
        for mode in ('win32u', 'gdi32', 'gdi32_gui'):
            native = self.native()
            result = self.invoke(native, marker=b'entered\nmodule-loaded\ndone\n', mode=mode)
            self.assertTrue(result['native_c_control_completed'])
            self.assertFalse(result['user32_dynamic_load_completed'])
            self.assertFalse(result['current_visible_desktop_verified'])
            self.assertFalse(result['installed_gui_tested'])
            args = native.adv.CreateProcessWithTokenW.call_args.args
            self.assertEqual(Path(args[2]).name, mode.replace('_', '-') + '-control.exe')
            self.assertEqual(args[4], 0x08000404)
            native.kernel.TerminateProcess.assert_not_called()

    def test_dependency_timeout_cannot_settle_child_or_reach_later_controls(self):
        for mode in ('win32u', 'gdi32', 'gdi32_gui'):
            native = self.native(wait=258)
            with self.assertRaisesRegex(RuntimeError, 'completion unknown'):
                self.invoke(native, mode=mode)
            self.assertFalse(self.state['settled'])
            native.kernel.TerminateProcess.assert_not_called()

    def test_arbitrary_dependency_name_is_rejected_before_process_creation(self):
        native = self.native()
        with self.assertRaisesRegex(RuntimeError, 'unsupported fixed native'):
            self.invoke(native, mode='arbitrary.dll')
        native.adv.CreateProcessWithTokenW.assert_not_called()

    def test_unknown_resumed_native_control_never_kills_or_claims_completion(self):
        native = self.native(wait=258)
        with self.assertRaisesRegex(RuntimeError, 'completion unknown'): self.invoke(native)
        self.assertFalse(self.state['settled'])
        native.kernel.TerminateProcess.assert_not_called()
        self.assertEqual(native.kernel.CloseHandle.call_count, 2)

    def test_foreign_or_elevated_control_never_resumes(self):
        for identity in [('foreign-sid', False), ('owned-sid', True)]:
            native = self.native(identity=identity)
            with self.assertRaisesRegex(RuntimeError, 'SID or elevation'): self.invoke(native)
            native.kernel.ResumeThread.assert_not_called()
            self.grant.verify_child.assert_not_called()
            native.kernel.TerminateProcess.assert_called_once_with(101, 1)
            self.assertTrue(self.state['settled'])
            self.assertFalse(native.context_safe)

    def test_partial_or_unexpected_marker_is_not_native_startup_evidence(self):
        for marker in [b'entered\n', b'entered\ndesktop\nknown-folder\ndoneX', b'']:
            native = self.native()
            with self.assertRaisesRegex(RuntimeError, 'exact complete observation'): self.invoke(native, marker)
            self.assertTrue(self.state['settled'])
            native.kernel.TerminateProcess.assert_not_called()

    def test_aliased_executable_or_preexisting_marker_never_starts_a_process(self):
        for alias, existing in [(True, False), (False, True)]:
            native = self.native()
            with self.assertRaisesRegex(RuntimeError, 'identity is invalid'):
                self.invoke(native, alias=alias, existing=existing)
            native.adv.CreateProcessWithTokenW.assert_not_called()
            self.assertTrue(self.state['settled'])

    def test_new_control_read_execute_or_desktop_denial_prevents_process_creation(self):
        for key in ('new_user_read_execute_access_verified', 'new_user_station_metadata_access_verified',
                    'new_user_desktop_window_access_verified'):
            native = self.native()
            native.observer_access.return_value[key] = False
            with self.assertRaisesRegex(RuntimeError, 'effective native-control'): self.invoke(native)
            native.adv.CreateProcessWithTokenW.assert_not_called()
            self.assertTrue(self.state['settled'])


if __name__ == '__main__': unittest.main()
