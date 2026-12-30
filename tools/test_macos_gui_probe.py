import importlib.util
from pathlib import Path
import subprocess
import sys
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

spec = importlib.util.spec_from_file_location('macos_gui_probe', Path(__file__).parent / 'native/macos_gui_probe.py')
gui = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gui)


class MacGuiProbeTests(unittest.TestCase):
    def test_successful_process_exit_is_not_window_evidence(self):
        observer = gui.WindowObserver(windows=lambda pid: None, deadline=2)
        with self.assertRaises(gui.NoWindow) as error:
            observer.observe([sys.executable, '-c', 'pass'])
        self.assertEqual(error.exception.status, 0)
        self.assertTrue(observer.settled)

    def test_startup_failure_retains_bounded_diagnostics_without_runner_identity(self):
        observer = gui.WindowObserver(windows=lambda pid: None, deadline=2)
        with self.assertRaises(gui.NoWindow) as error:
            observer.observe([sys.executable, '-c', "import sys;sys.stderr.write('/Users/example/failure [123:456] backend unavailable');sys.exit(3)"])
        self.assertEqual(error.exception.status, 3)
        self.assertIn('backend unavailable', str(error.exception))
        self.assertNotIn('/Users/example', str(error.exception))
        self.assertNotIn('[123:456]', str(error.exception))
        self.assertTrue(observer.settled)

    def test_owned_idle_process_is_stopped_after_observation_or_metadata_failure(self):
        # Fake provider tests process lifetime only, not native Mac window behavior.
        for fails in (False, True):
            def windows(pid):
                if fails: raise RuntimeError('provider failure')
                return {'width': 860, 'height': 760}
            observer = gui.WindowObserver(windows=windows, deadline=2, stable_seconds=0.01)
            with self.subTest(provider_fails=fails):
                if fails:
                    with self.assertRaisesRegex(RuntimeError, 'provider failure'):
                        observer.observe([sys.executable, '-c', 'import time; time.sleep(30)'])
                else:
                    self.assertEqual(observer.observe([sys.executable, '-c', 'import time; time.sleep(30)']),
                                     {'width': 860, 'height': 760})
                self.assertTrue(observer.settled)

    def test_unknown_child_exit_retains_the_cleanup_barrier_and_refuses_overlap(self):
        process = Mock(pid=123, poll=Mock(return_value=None),
                       wait=Mock(side_effect=subprocess.TimeoutExpired('owned child', 5)))
        observer = gui.WindowObserver(windows=lambda pid: {'width': 860, 'height': 760}, stable_seconds=0)
        with patch.object(gui.subprocess, 'Popen', return_value=process) as launch:
            with self.assertRaises(gui.GuiCleanupUnknown): observer.observe(['owned app'])
            self.assertFalse(observer.settled)
            with self.assertRaises(gui.GuiCleanupUnknown): observer.observe(['another app'])
            self.assertEqual(launch.call_count, 1)
            process.terminate.assert_called_once()
            process.kill.assert_called_once()

    def test_control_must_reach_successful_no_window_exit_and_claim_remains_narrow(self):
        observer = SimpleNamespace(settled=True, normal_close_tested=True, observe=Mock(side_effect=[gui.NoWindow(0), {'width': 860, 'height': 760}]))
        with patch.object(gui, 'guard'):
            result = gui.probe(Path('/owned/app'), observer)
            self.assertTrue(result['stable_native_window_observed'])
            self.assertIs(result['normal_application_quit_tested'], True)
            for key in ('rendered_pixels_tested', 'interactive_controls_tested', 'normal_window_close_tested',
                        'finder_launch_tested', 'setup_action_invoked', 'card_operation_requested'):
                self.assertIs(result[key], False)
            self.assertEqual(observer.observe.call_args_list[0].args[0], [Path('/owned/app'), '--build-info'])
            observer.observe.side_effect = gui.NoWindow(1)
            observer.observe.reset_mock()
            with self.assertRaisesRegex(RuntimeError, 'intended successful CLI exit'): gui.probe(Path('/owned/app'), observer)
            self.assertEqual(observer.observe.call_count, 1)

    def test_normal_quit_requires_request_and_exit_zero_not_forced_cleanup(self):
        # Owned Python children and fake windows/quit requests test state only.
        # They do not establish native Mac GUI behavior.
        for request_ok, code in ((True, 0), (True, 3), (False, 0)):
            closer = Mock(return_value=request_ok)
            observer = gui.WindowObserver(windows=lambda pid: {'width': 860, 'height': 760},
                                          stable_seconds=0, closer=closer)
            arguments = [sys.executable, '-c', f'import time;time.sleep(0.2);raise SystemExit({code})']
            with self.subTest(request=request_ok, code=code):
                if request_ok and code == 0:
                    observer.observe(arguments)
                    self.assertTrue(observer.normal_close_tested)
                else:
                    with self.assertRaisesRegex(RuntimeError, 'normal quit'):
                        observer.observe(arguments)
                    self.assertFalse(observer.normal_close_tested)
                self.assertTrue(observer.settled)
                closer.assert_called_once()

    def test_window_observation_without_normal_quit_cannot_pass_composed_probe(self):
        observer = SimpleNamespace(settled=True, normal_close_tested=False,
            observe=Mock(side_effect=[gui.NoWindow(0), {'width': 860, 'height': 760}]))
        with patch.object(gui, 'guard'), self.assertRaisesRegex(RuntimeError, 'normal owned GUI quit'):
            gui.probe(Path('/owned/app'), observer)

    def test_native_projection_rejects_foreign_hidden_and_small_windows(self):
        def row(owner, layer=0, alpha=1, width=860, height=760):
            return {'owner': (owner,), 'layer': (layer,), 'alpha': (alpha,),
                    'bounds': {'width': width, 'height': height}}
        rows = [row(999), row(123, layer=1), row(123, alpha=0), row(123, width=100), row(123)]
        def number(value, kind, output):
            output._obj.value = value[0]
            return 1
        def bounds(value, output):
            output._obj.size.x = value['width']; output._obj.size.y = value['height']
            return True
        native = gui.NativeWindowList.__new__(gui.NativeWindowList)
        native.keys = {'kCGWindowOwnerPID': 'owner', 'kCGWindowLayer': 'layer',
                       'kCGWindowAlpha': 'alpha', 'kCGWindowBounds': 'bounds'}
        native.cf = SimpleNamespace(CFArrayGetCount=len, CFArrayGetValueAtIndex=lambda a,i: a[i],
            CFDictionaryGetValue=lambda r,k: r.get(k), CFNumberGetValue=number, CFRelease=Mock())
        native.cg = SimpleNamespace(CGWindowListCopyWindowInfo=Mock(return_value=rows),
                                    CGRectMakeWithDictionaryRepresentation=bounds)
        self.assertEqual(native(123), {'width': 860, 'height': 760})
        native.cg.CGWindowListCopyWindowInfo.assert_called_once_with(17, 0)
        native.cf.CFRelease.assert_called_once_with(rows)
        native.cg.CGWindowListCopyWindowInfo.return_value = rows[:-1]
        self.assertIsNone(native(123))
        self.assertEqual(native.cf.CFRelease.call_count, 2)

    def test_wrong_host_stops_before_window_queries_or_child_launch(self):
        with (patch.object(gui, 'guard', side_effect=RuntimeError('wrong host')),
              patch.object(gui.subprocess, 'Popen') as child):
            with self.assertRaises(RuntimeError): gui.probe(Path('/owned/app'), gui.WindowObserver())
            child.assert_not_called()


if __name__ == '__main__': unittest.main()
