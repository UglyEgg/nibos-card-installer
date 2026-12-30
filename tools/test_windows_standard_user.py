import copy
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch

spec = importlib.util.spec_from_file_location('windows_standard_user', Path(__file__).parent / 'native/windows_standard_user.py')
fixture = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fixture)


class StandardUserTests(unittest.TestCase):
    def test_actual_child_context_queries_sessions_without_impersonation(self):
        native=self.control_native()
        native.kernel.GetCurrentProcess.return_value=303
        native.process_session_id=Mock(side_effect=[4,4]); native.token_session_id=Mock(return_value=0)
        native.observer_access=Mock()
        result=native.child_token_context(101,201,'owned-sid')
        self.assertEqual(result,{'caller_token_session_id':4,'child_token_session_id':4,
            'original_token_session_id':0,'child_in_caller_session':True,'original_and_child_session_match':False})
        self.assertEqual([c.args for c in native.process_session_id.call_args_list],[(303,),(101,)])
        native.token_session_id.assert_called_once_with(201)
        native.token_identity.assert_called_once_with(101)
        native.observer_access.assert_not_called(); native.adv.ImpersonateLoggedOnUser.assert_not_called()

    def test_process_session_query_requires_no_duplicate_or_adjustment_access(self):
        native=self.control_native(); native.token_session_id=Mock(return_value=4)
        def opened(process,rights,result):
            result._obj.value=202
            return True
        native.adv.OpenProcessToken.side_effect=opened
        self.assertEqual(native.process_session_id(101),4)
        self.assertEqual(native.adv.OpenProcessToken.call_args.args[:2],(101,0x8))
        actual_token=native.token_session_id.call_args.args[0]
        self.assertEqual(actual_token.value,202)
        native.kernel.CloseHandle.assert_called_once_with(actual_token)
        native.token_session_id.side_effect=RuntimeError('query unavailable')
        native.kernel.CloseHandle.reset_mock()
        with self.assertRaisesRegex(RuntimeError,'query unavailable'):
            native.process_session_id(101)
        native.kernel.CloseHandle.assert_called_once()

    def test_token_session_query_requires_exact_native_dword_response(self):
        for returned in (0,2,4,8):
            native=self.control_native()
            def information(token,kind,value,size,length):
                self.assertEqual((token,kind,size),(201,12,4))
                value._obj.value=7; length._obj.value=returned
                return True
            native.adv.GetTokenInformation.side_effect=information
            if returned==4:self.assertEqual(native.token_session_id(201),7)
            else:
                with self.assertRaisesRegex(RuntimeError,'response size'):
                    native.token_session_id(201)

    def test_foreign_or_elevated_child_never_reaches_session_observation(self):
        for identity in [('foreign-sid',False),('owned-sid',True)]:
            native=self.control_native(identity=identity)
            native.process_session_id=Mock(); native.token_session_id=Mock()
            with self.assertRaisesRegex(RuntimeError,'foreign or elevated'):
                native.child_token_context(101,201,'owned-sid')
            native.adv.OpenProcessToken.assert_not_called()
            native.process_session_id.assert_not_called(); native.token_session_id.assert_not_called()

    def test_read_execute_access_does_not_imply_interactive_object_access(self):
        for station,desktop in ((0,105),(104,0),(0,0)):
            native=self.control_native()
            native.adv.ImpersonateLoggedOnUser.return_value=True; native.adv.RevertToSelf.return_value=True
            native.kernel.CreateFileW.return_value=103
            native.user.OpenWindowStationW.return_value=station; native.user.OpenDesktopW.return_value=desktop
            with patch.object(fixture.C,'get_last_error',return_value=5,create=True):
                result=native.observer_access(1,Path('fixed-built-observer.exe'))
            self.assertTrue(result['new_user_read_execute_access_verified'])
            self.assertEqual(result['new_user_station_metadata_access_verified'],bool(station))
            self.assertEqual(result['new_user_desktop_window_access_verified'],bool(desktop))
            self.assertTrue(native.context_safe)
            native.user.OpenWindowStationW.assert_called_once_with('WinSta0',False,3)
            native.user.OpenDesktopW.assert_called_once_with('Default',0,False,0x87)
            if station: native.user.CloseWindowStation.assert_called_once_with(station)
            else: native.user.CloseWindowStation.assert_not_called()
            if desktop: native.user.CloseDesktop.assert_called_once_with(desktop)
            else: native.user.CloseDesktop.assert_not_called()

    def test_new_user_access_observation_reverts_identity_without_acl_changes(self):
        for allowed in (False,True):
            native=self.control_native()
            native.adv.ImpersonateLoggedOnUser.return_value=True
            native.adv.RevertToSelf.return_value=True
            native.kernel.CreateFileW.return_value=103 if allowed else fixture.PTR(-1).value
            with patch.object(fixture.C,'get_last_error',return_value=5,create=True):
                result=native.observer_access(1,Path('fixed-built-observer.exe'))
            self.assertEqual(result['new_user_read_execute_access_verified'],allowed)
            self.assertTrue(native.context_safe)
            native.adv.RevertToSelf.assert_called_once_with()
            native.kernel.CreateFileW.assert_called_once_with('fixed-built-observer.exe',0x1200a9,7,None,3,0x80,None)
            if allowed: native.kernel.CloseHandle.assert_called_once_with(103)
            else: native.kernel.CloseHandle.assert_not_called()
        native=self.control_native(); native.adv.ImpersonateLoggedOnUser.return_value=True
        native.adv.RevertToSelf.return_value=False; native.kernel.CreateFileW.return_value=103
        with self.assertRaisesRegex(RuntimeError,'context restoration unknown'):
            native.observer_access(1,Path('fixed-built-observer.exe'))
        self.assertFalse(native.context_safe)

    def control_native(self,wait=0,identity=('owned-sid',False)):
        native=fixture.Native.__new__(fixture.Native)
        native.kernel=Mock(); native.adv=Mock(); native.user=Mock(); native.token_identity=Mock(return_value=identity)
        native.desktop_names=Mock(return_value=('WinSta0','Default'))
        native.user.OpenWindowStationW.return_value=104; native.user.OpenDesktopW.return_value=105
        def created(*arguments):
            process=arguments[-1]._obj; process.process=101; process.thread=102
            return True
        native.adv.CreateProcessWithTokenW.side_effect=created
        native.kernel.ResumeThread.return_value=1
        native.kernel.WaitForSingleObject.return_value=wait
        native.kernel.GetExitCodeProcess.return_value=True
        return native

    def test_fixed_system_control_verifies_actual_child_and_never_kills_after_resume(self):
        with patch.object(Path,'is_symlink',return_value=False),patch.object(Path,'is_file',return_value=True):
            native=self.control_native()
            report=native.system_startup_control(1,None,'C:/Windows','owned-sid')
            self.assertTrue(report['owned_windows_system_command_completed'])
            self.assertFalse(report['installed_gui_tested'])
            native.token_identity.assert_called_once_with(101)
            native.kernel.TerminateProcess.assert_not_called()
            self.assertEqual(native.kernel.CloseHandle.call_count,2)
            native=self.control_native(wait=258)
            with self.assertRaisesRegex(RuntimeError,'observer not launched'):
                native.system_startup_control(1,None,'C:/Windows','owned-sid')
            native.kernel.TerminateProcess.assert_not_called()
            self.assertEqual(native.kernel.CloseHandle.call_count,2)

    def test_foreign_identity_cannot_resume_system_control(self):
        native=self.control_native(identity=('foreign-sid',False))
        with patch.object(Path,'is_symlink',return_value=False),patch.object(Path,'is_file',return_value=True):
            with self.assertRaisesRegex(RuntimeError,'SID/elevation differs'):
                native.system_startup_control(1,None,'C:/Windows','owned-sid')
        native.kernel.ResumeThread.assert_not_called()
        native.kernel.TerminateProcess.assert_called_once_with(101,1)

    def test_startup_metadata_is_bounded_ordered_and_not_a_receipt(self):
        with tempfile.TemporaryDirectory() as temporary:
            path=Path(temporary)/'owned.startup'
            self.assertEqual(fixture.startup_observation(path),{'state':'absent'})
            for count in range(1,len(fixture.STARTUP_STAGES)+1):
                data='\n'.join(fixture.STARTUP_STAGES[:count])+'\n'
                path.write_bytes(data.encode('ascii'))
                self.assertEqual(fixture.startup_observation(path),{'state':'observed','last_stage':fixture.STARTUP_STAGES[count-1]})
                path.write_bytes((data+'partially-written').encode('ascii'))
                self.assertEqual(fixture.startup_observation(path)['last_stage'],fixture.STARTUP_STAGES[count-1])
            for value in ('arbitrary-sensitive-content\n','own-token-verified\n','X'*1025):
                path.write_bytes(value.encode('ascii'))
                self.assertEqual(fixture.startup_observation(path),{'state':'invalid'})
            path.unlink(); path.symlink_to(Path(temporary)/'elsewhere')
            self.assertEqual(fixture.startup_observation(path),{'state':'invalid'})

    def test_no_approval_or_wrong_host_cannot_reach_account_apis(self):
        with patch.object(fixture, 'host_guard', side_effect=RuntimeError('wrong host')), patch.object(fixture, 'Native') as native:
            with self.assertRaisesRegex(RuntimeError, 'wrong host'): fixture.probe()
            native.assert_not_called()
        with patch.object(fixture, 'host_guard'), patch.dict(os.environ, {}, clear=True), patch.object(fixture, 'Native') as native:
            with self.assertRaisesRegex(RuntimeError, 'approval'): fixture.probe()
            native.assert_not_called()
        for arguments in ([], ['--run-approved-standard-user-preflight'], ['--account', 'existing']):
            environment = {k:v for k,v in os.environ.items() if k not in ('GITHUB_ACTIONS','RUNNER_ENVIRONMENT','NIBOS_CI_STANDARD_USER_APPROVED')}
            result = subprocess.run([sys.executable, str(Path(fixture.__file__)), *arguments], env=environment, capture_output=True, timeout=5)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(result.stdout, b'')

    def receipt(self):
        positive = {'success', 'children_settled', 'normal_user_token_verified', 'visible_window_station_verified'}
        negative = {'cli_no_window_rejected', 'stable_visible_window', 'event_loop_responded',
                    'normal_close_exit_zero', 'physical_device_opened', 'standard_user_consent_qualified', 'pixels_or_interaction_qualified'}
        return {'sid':'owned-sid', 'nonce':'owned-nonce', 'pid':123, 'worker_returncode':0,
                'report':dict.fromkeys(positive, True) | dict.fromkeys(negative, False) | {'width':0,'height':0,'error':None}}

    def test_host_without_visible_station_cannot_reach_account_apis(self):
        with patch.object(fixture, 'host_guard'), patch.dict(os.environ, {'NIBOS_CI_STANDARD_USER_APPROVED':'true'}), \
             patch.object(fixture,'host_build_preflight'), \
             patch.object(fixture, 'host_station_preflight', side_effect=RuntimeError('no station')), patch.object(fixture, 'Native') as native:
            with self.assertRaisesRegex(RuntimeError, 'no station'): fixture.probe()
            native.assert_not_called()
        for report in ({'visible_window_station_verified':False, 'physical_device_opened':False},
                       {'visible_window_station_verified':1, 'physical_device_opened':False},
                       {'visible_window_station_verified':True, 'physical_device_opened':True}):
            result = subprocess.CompletedProcess([], 1, json.dumps(report).encode(), b'')
            with patch.object(fixture.subprocess,'run',return_value=result), self.assertRaisesRegex(RuntimeError,'no account created'):
                fixture.host_station_preflight()
        report = {'visible_window_station_verified':True, 'normal_user_token_verified':False,
                  'physical_device_opened':False,'error':'no own split token'}
        result = subprocess.CompletedProcess([], 1, json.dumps(report).encode(), b'')
        with patch.object(fixture.subprocess,'run',return_value=result):
            self.assertEqual(fixture.host_station_preflight(),report)

    def test_dynamic_crt_or_overclaimed_binary_is_rejected_before_any_account(self):
        good={'kind':'ci-only-opened-capability-worker','platform':'windows','production_helper':False,'crt_static':True}
        for key,value in [('crt_static',False),('crt_static',1),('production_helper',True),('platform','linux')]:
            bad=good|{key:value}
            result=subprocess.CompletedProcess([],0,json.dumps(bad).encode(),b'')
            with patch.object(fixture.subprocess,'run',return_value=result),self.assertRaisesRegex(RuntimeError,'no account created'):
                fixture.host_build_preflight()
        with patch.object(fixture,'host_guard'),patch.dict(os.environ,{'NIBOS_CI_STANDARD_USER_APPROVED':'true'}), \
                patch.object(fixture,'host_build_preflight',side_effect=RuntimeError('wrong build')),patch.object(fixture,'Native') as native:
            with self.assertRaisesRegex(RuntimeError,'wrong build'): fixture.probe()
            native.assert_not_called()

    def test_wrong_identity_failure_or_excessive_claim_is_not_a_preflight_pass(self):
        value = self.receipt()
        self.assertEqual(fixture.validate_receipt(value, 'owned-sid', 'owned-nonce',123), value['report'])
        for key, changed in [('sid','foreign'), ('nonce','old'), ('pid',124), ('pid',True), ('worker_returncode',False), ('worker_returncode',1)]:
            bad = copy.deepcopy(value); bad[key] = changed
            with self.assertRaises(RuntimeError): fixture.validate_receipt(bad,'owned-sid','owned-nonce',123)
        for key, changed in [('success',False), ('children_settled',False), ('visible_window_station_verified',False),
                             ('normal_user_token_verified',1), ('physical_device_opened',True),
                             ('stable_visible_window',True), ('width',False), ('height',788), ('error','failed')]:
            bad = copy.deepcopy(value); bad['report'][key] = changed
            with self.assertRaises(RuntimeError): fixture.validate_receipt(bad,'owned-sid','owned-nonce',123)

    def test_unknown_child_never_queries_or_deletes_an_account_or_profile(self):
        native = Mock()
        with self.assertRaisesRegex(RuntimeError, 'completion unknown'):
            fixture.cleanup(native, 'owned-name', 'owned-sid', Path('owned-profile'), (1,2), False)
        self.assertEqual(native.mock_calls, [])

    def test_changed_sid_or_profile_cannot_be_deleted(self):
        for observed_sid, observed_profile, identity in [('foreign',Path('owned-profile'),(1,2)), ('owned-sid',Path('foreign-profile'),(1,2)), ('owned-sid',Path('owned-profile'),(1,3))]:
            native = Mock(); native.account_sid.return_value = observed_sid
            with patch.object(fixture, 'registry_value', return_value=observed_profile), patch.object(fixture, 'profile_identity', return_value=identity), self.assertRaisesRegex(RuntimeError, 'identity changed'):
                fixture.cleanup(native,'owned-name','owned-sid',Path('owned-profile'),(1,2),True)
            native.net.NetUserDel.assert_not_called()
            native.userenv.DeleteProfileW.assert_not_called()

    def test_only_original_sid_bound_profile_then_account_can_be_removed(self):
        native = Mock(); native.account_sid.side_effect = ['owned-sid','owned-sid',None]
        native.userenv.DeleteProfileW.return_value = True; native.net.NetUserDel.return_value = 0
        with patch.object(fixture, 'registry_value', side_effect=[Path('owned-profile'),None]), \
             patch.object(fixture, 'profile_identity', return_value=(1,2)), \
             patch.object(fixture, 'profile_unloaded', return_value=True), patch.object(fixture.os.path, 'lexists', return_value=False):
            fixture.cleanup(native,'owned-name','owned-sid',Path('owned-profile'),(1,2),True)
        native.userenv.DeleteProfileW.assert_called_once_with('owned-sid',None,None)
        native.net.NetUserDel.assert_called_once_with(None,'owned-name')

    def test_loaded_or_failed_profile_cleanup_cannot_delete_the_account(self):
        for loaded in (True, False):
            native = Mock(); native.account_sid.return_value = 'owned-sid'
            native.check.side_effect = RuntimeError('profile deletion failed')
            with patch.object(fixture, 'registry_value', return_value=Path('owned-profile')), \
                 patch.object(fixture, 'profile_identity', return_value=(1,2)), \
                 patch.object(fixture, 'profile_unloaded', return_value=not loaded), \
                 patch.object(fixture.time, 'monotonic', side_effect=[0,6]), self.assertRaises(RuntimeError):
                fixture.cleanup(native,'owned-name','owned-sid',Path('owned-profile'),(1,2),True)
            native.net.NetUserDel.assert_not_called()
            if loaded: native.userenv.DeleteProfileW.assert_not_called()


if __name__ == '__main__': unittest.main()
