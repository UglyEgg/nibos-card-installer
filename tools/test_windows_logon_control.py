import ctypes as C
from contextlib import redirect_stderr
from io import StringIO
import importlib.util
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
    def test_debug_mode_is_limited_to_loader_and_confirmed_exit(self):
        module = Mock()
        traced = module.OwnedTrace.return_value
        traced.wait.return_value = 0
        traced.process = fixture.PTR(333)
        native = self.native()
        with patch.object(fixture, 'owned_debug_enabled', return_value=True), \
                patch.object(fixture, 'owned_debug_module', return_value=module):
            self.invoke(native, mode='loader', marker=b'entered\nbefore-user32-load\nuser32-loaded\ndone\n')
        self.assertEqual(native.adv.CreateProcessWithTokenW.call_args.args[4], 0x08000406)
        self.assertTrue(self.state['settled'])
        traced.close.assert_called_once()
        native.kernel.TerminateProcess.assert_not_called()
        module.reset_mock()
        native = self.native()
        with patch.object(fixture, 'owned_debug_enabled', return_value=True), \
                patch.object(fixture, 'owned_debug_module', return_value=module):
            self.invoke(native, mode='kernel', marker=b'entered\nkernel-only\ndone\n')
        self.assertEqual(native.adv.CreateProcessWithTokenW.call_args.args[4], 0x08000404)
        module.OwnedTrace.assert_not_called()

    def test_debugger_failure_or_disagreeing_exit_cannot_settle_control(self):
        for failed in (False, True):
            module = Mock(); traced = module.OwnedTrace.return_value
            traced.process = fixture.PTR(333)
            traced.wait.return_value = 1114
            if failed: traced.wait.side_effect = RuntimeError('owned debug continuation unknown')
            native = self.native()
            with patch.object(fixture, 'owned_debug_enabled', return_value=True), \
                    patch.object(fixture, 'owned_debug_module', return_value=module):
                with self.assertRaises(RuntimeError): self.invoke(native, mode='loader')
            self.assertFalse(self.state['settled'])
            native.kernel.TerminateProcess.assert_not_called()
            traced.close.assert_called_once()

    def test_debugger_handle_cleanup_failure_marks_context_unsafe(self):
        module = Mock(); traced = module.OwnedTrace.return_value
        traced.process, traced.wait.return_value = fixture.PTR(333), 0
        traced.close.side_effect = RuntimeError('owned debug handle unknown')
        native = self.native()
        with patch.object(fixture, 'owned_debug_enabled', return_value=True), \
                patch.object(fixture, 'owned_debug_module', return_value=module):
            with self.assertRaisesRegex(RuntimeError, 'handle unknown'):
                self.invoke(native, mode='loader', marker=b'entered\nbefore-user32-load\nuser32-loaded\ndone\n')
        self.assertFalse(native.context_safe)
        native.kernel.TerminateProcess.assert_not_called()

    def test_sdk_abi_rejection_precedes_account_creation_at_real_entry(self):
        module = Mock(); module.enabled.return_value = True
        module.verify_abi.side_effect = RuntimeError('SDK mismatch')
        with patch.object(fixture, 'host_guard'), patch.dict(fixture.os.environ, {
                'NIBOS_CI_STANDARD_USER_APPROVED': 'true', 'NIBOS_CI_READ_SECURITY_APPROVED': 'true',
                'NIBOS_CI_DESKTOP_ACCESS_APPROVED': 'true', 'NIBOS_CI_OWNED_LOADER_DEBUG_ENABLED': 'true'}, clear=True), \
                patch.object(fixture, 'owned_debug_module', return_value=module), \
                patch.object(fixture, 'host_build_preflight'), patch.object(fixture, 'host_station_preflight'), \
                patch.object(fixture, 'Native') as native:
            with self.assertRaisesRegex(RuntimeError, 'SDK mismatch'): fixture.probe()
        native.assert_not_called()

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
        marker = b'entered\nbefore-user32-load\nuser32-loaded\ndone\n'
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
