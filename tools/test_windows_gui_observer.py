import importlib.util
import json
from pathlib import Path
import subprocess
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location('windows_package_gui', Path(__file__).parent / 'native/windows_package_probe.py')
probe = importlib.util.module_from_spec(spec)
spec.loader.exec_module(probe)


def report():
    return dict(success=True, children_settled=True, normal_user_token_verified=True, visible_window_station_verified=True,
                cli_no_window_rejected=True, stable_visible_window=True, event_loop_responded=True,
                normal_close_exit_zero=True, width=860, height=788, error=None,
                physical_device_opened=False, standard_user_consent_qualified=False,
                pixels_or_interaction_qualified=False)


class WindowsGuiObserverTests(unittest.TestCase):
    def test_requires_native_child_and_window_proofs_not_just_exit_zero(self):
        mutations = [dict(success=False), dict(cli_no_window_rejected=False),
                     dict(normal_user_token_verified=False), dict(visible_window_station_verified=False), dict(stable_visible_window=False),
                     dict(event_loop_responded=False), dict(normal_close_exit_zero=False),
                     dict(width=699), dict(height=619), dict(width=True), dict(error='host lacks GUI')]
        for change in mutations:
            value = report() | change
            observer = probe.OwnedGui()
            with self.subTest(change=change), patch.object(probe.subprocess, 'run',
                    return_value=subprocess.CompletedProcess([], 0, json.dumps(value).encode(), b'')):
                with self.assertRaises(RuntimeError):
                    observer.observe()
                self.assertTrue(observer.settled)

    def test_unknown_worker_result_never_authorizes_uninstall(self):
        outcomes = [subprocess.TimeoutExpired('owned worker', 75),
                    subprocess.CompletedProcess([], 1, b'', b'crashed'),
                    subprocess.CompletedProcess([], 0, b'{}', b''),
                    subprocess.CompletedProcess([], 0, json.dumps(report() | {'children_settled': 'true'}).encode(), b''),
                    subprocess.CompletedProcess([], 0, json.dumps(report() | {'children_settled': False}).encode(), b''),
                    subprocess.CompletedProcess([], 0, json.dumps(report() | {'physical_device_opened': True}).encode(), b'')]
        for outcome in outcomes:
            observer = probe.OwnedGui()
            with self.subTest(outcome=outcome), patch.object(probe.subprocess, 'run') as run:
                if isinstance(outcome, Exception):
                    run.side_effect = outcome
                else:
                    run.return_value = outcome
                with self.assertRaises((RuntimeError, ValueError, subprocess.TimeoutExpired)):
                    observer.observe()
                self.assertFalse(observer.settled)

    def test_successful_host_preflight_is_not_installed_gui_evidence(self):
        value = report() | dict(cli_no_window_rejected=False, stable_visible_window=False,
                                event_loop_responded=False, normal_close_exit_zero=False,
                                width=0, height=0)
        observer = probe.OwnedGui()
        with patch.object(probe.subprocess, 'run', return_value=subprocess.CompletedProcess(
                [], 0, json.dumps(value).encode(), b'')):
            with self.assertRaisesRegex(RuntimeError, 'not qualified'):
                observer.observe()
        self.assertTrue(observer.settled)

    def test_complete_report_runs_only_fixed_worker_without_gui_arguments(self):
        observer = probe.OwnedGui()
        value = report()
        with patch.object(probe.subprocess, 'run',
                          return_value=subprocess.CompletedProcess([], 0, json.dumps(value).encode(), b'')) as run:
            self.assertEqual(observer.observe(), value)
        self.assertTrue(observer.settled)
        self.assertEqual(run.call_args.args[0],
                         [str(probe.ROOT / 'tools/native-worker/target/debug/nibos-native-io-worker.exe'),
                          '--ci-installed-gui-window'])


if __name__ == '__main__':
    unittest.main()
