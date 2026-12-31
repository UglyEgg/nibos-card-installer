import ctypes as C
from contextlib import redirect_stderr
from io import StringIO
import importlib.util
import json
import os
from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

spec = importlib.util.spec_from_file_location('owned_debug_events', Path(__file__).parent / 'native/windows_debug_events.py')
debug = importlib.util.module_from_spec(spec)
spec.loader.exec_module(debug)

SCOPE = {'GITHUB_ACTIONS': 'true', 'RUNNER_ENVIRONMENT': 'github-hosted',
         'NIBOS_CI_STANDARD_USER_APPROVED': 'true', 'NIBOS_CI_DESKTOP_ACCESS_APPROVED': 'true',
         'NIBOS_CI_READ_SECURITY_APPROVED': 'true', 'NIBOS_CI_OWNED_LOADER_DEBUG_ENABLED': 'true'}


def event(kind, pid=21, tid=31):
    value = debug.Event(kind=kind, pid=pid, tid=tid)
    if kind == 3:
        value.data.created.process, value.data.created.thread = 101, 102
        value.data.created.base, value.data.created.file = 0x10000, 201
    return value


class DebugEventTests(unittest.TestCase):
    def test_debugging_is_opt_in_and_keeps_existing_scopes(self):
        self.assertFalse(debug.enabled({}))
        self.assertFalse(debug.enabled({'NIBOS_CI_OWNED_LOADER_DEBUG_ENABLED': 'false'}))
        self.assertTrue(debug.enabled(SCOPE))
        for key in SCOPE:
            invalid = SCOPE.copy(); invalid.pop(key)
            if key == 'NIBOS_CI_OWNED_LOADER_DEBUG_ENABLED':
                self.assertFalse(debug.enabled(invalid))
            else:
                with self.assertRaises(RuntimeError): debug.enabled(invalid)
        for value in (True, 'TRUE', 'yes', '1'):
            with self.assertRaises(RuntimeError):
                debug.enabled(SCOPE | {'NIBOS_CI_OWNED_LOADER_DEBUG_ENABLED': value})

    def test_sdk_layout_must_match_exactly_and_have_real_integer_types(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'abi.json'
            path.write_text(json.dumps(debug.abi()))
            debug.verify_abi(path)
            for report in (debug.abi() | {'event': 1}, debug.abi() | {'pointer': 8.0},
                           debug.abi() | {'unexpected': 1}, {}):
                path.write_text(json.dumps(report))
                with self.assertRaises(RuntimeError): debug.verify_abi(path)
        self.assertEqual(debug.Event.data.offset % C.alignment(debug.Payload), 0)

    def test_metadata_never_echoes_arbitrary_paths_credentials_or_addresses(self):
        secret = r'C:\Users\private-user\password-SECRET'
        record = debug.string_observation(secret + ' user32.dll NtUserProcessConnect '
                                          'failed status 0xC0000022 arbitrary 0x12345678')
        self.assertEqual(record['status_codes'], ['0xc0000022'])
        self.assertEqual(record['functions'], ['NtUserProcessConnect'])
        self.assertTrue(record['unrecognized_code_observed'])
        self.assertNotIn('SECRET', json.dumps(record))
        self.assertNotIn('private-user', json.dumps(record))
        self.assertEqual(debug.module_name(secret + r'\user32.dll'), 'user32.dll')
        self.assertEqual(debug.module_name(secret + r'\unlisted.dll'), 'other')

    def test_foreign_unknown_duplicate_and_post_exit_events_are_rejected(self):
        for value in (event(3, pid=22), event(3, tid=32), event(8), event(10)):
            with self.assertRaises(RuntimeError): debug.State(21, 31).accept(value)
        state = debug.State(21, 31); state.accept(event(3))
        with self.assertRaises(RuntimeError): state.accept(event(3))
        with self.assertRaises(RuntimeError): state.accept(event(6, tid=999))
        state.accept(event(5))
        with self.assertRaises(RuntimeError): state.accept(event(6))

    def test_only_first_initial_breakpoint_is_handled_and_parameters_are_not_logged(self):
        state = debug.State(21, 31); state.accept(event(3))
        value = event(1); value.data.exception.first_chance = 1
        value.data.exception.record.code = 0x80000003
        value.data.exception.record.count = 1
        value.data.exception.record.parameters[0] = 0xdeadbeef
        record, action = state.accept(value)
        self.assertEqual(action, debug.CONTINUE)
        self.assertNotIn('parameters', record)
        self.assertEqual(state.accept(value)[1], debug.NOT_HANDLED)
        value.data.exception.record.code = 0xc0000142
        self.assertEqual(state.accept(value)[1], debug.NOT_HANDLED)
        value.data.exception.record.count = 16
        with self.assertRaises(RuntimeError): state.accept(value)

    def test_thread_lifecycle_and_event_budget_are_bounded(self):
        state = debug.State(21, 31); state.accept(event(3))
        state.accept(event(2, tid=32)); state.accept(event(4, tid=32))
        with self.assertRaises(RuntimeError): state.accept(event(6, tid=32))
        while state.count < 128: state.accept(event(7))
        with self.assertRaises(RuntimeError): state.accept(event(7))

    def native(self):
        native = Mock()
        native.context_safe = True
        native.check = lambda ok, label: None if ok else (_ for _ in ()).throw(RuntimeError(label))
        native.token_identity.return_value = ('owned', False)
        native.kernel.GetCurrentThreadId.return_value = 99
        def handle(value): return value.value if hasattr(value, 'value') else value
        native.kernel.GetProcessId.side_effect = lambda value: {11: 21, 41: 21, 101: 21}.get(handle(value), 0)
        native.kernel.GetThreadId.side_effect = lambda value: {12: 31, 102: 31, 202: 32}.get(handle(value), 0)
        native.kernel.GetProcessIdOfThread.return_value = 21
        native.kernel.DebugSetProcessKillOnExit.return_value = True
        native.kernel.GetCurrentProcess.return_value = 999
        def duplicate(parent, source, destination, result, rights, inherit, options):
            self.assertEqual((parent, source, destination, rights, inherit, options), (999, 11, 999, 0, False, 2))
            result._obj.value = 41
            return True
        native.kernel.DuplicateHandle.side_effect = duplicate
        native.kernel.GetFileType.return_value = 1
        def filename(file, output, size, flags):
            self.assertEqual((size, flags), (32768, 0))
            output.value = (r'D:\owned\loader-control.exe' if file == 201 else r'C:\Windows\System32\user32.dll')
            return len(output.value)
        native.kernel.GetFinalPathNameByHandleW.side_effect = filename
        native.kernel.ContinueDebugEvent.return_value = True
        native.kernel.WaitForSingleObject.return_value = 0
        def exit_code(process, result):
            self.assertEqual(handle(process), 41); result._obj.value = 1114
            return True
        native.kernel.GetExitCodeProcess.side_effect = exit_code
        native.kernel.CloseHandle.return_value = True
        return native

    def trace(self, native):
        info = SimpleNamespace(process=11, thread=12, pid=21, tid=31)
        with patch.object(debug.sys, 'platform', 'win32'), patch.dict(os.environ, SCOPE, clear=True), \
                patch.object(debug, 'verify_abi') as checked:
            trace = debug.OwnedTrace(native, info, 'owned')
        checked.assert_called_once()
        native.kernel.DebugSetProcessKillOnExit.assert_called_once_with(False)
        return trace

    def feed(self, native, events):
        remaining = iter(events)
        def wait(result, milliseconds):
            self.assertEqual(milliseconds, 100)
            value = next(remaining)
            C.memmove(result, C.byref(value), C.sizeof(value))
            return True
        native.kernel.WaitForDebugEventEx.side_effect = wait

    def test_kernel_exit_must_match_event_and_retained_handle_before_return(self):
        native = self.native(); trace = self.trace(native)
        exited = event(5); exited.data.exit.code = 1114
        self.feed(native, [event(3), exited])
        with redirect_stderr(StringIO()): self.assertEqual(trace.wait(), 1114)
        native.kernel.WaitForSingleObject.assert_called_once()
        self.assertEqual(native.kernel.ContinueDebugEvent.call_count, 2)
        trace.close()
        self.assertEqual(native.kernel.CloseHandle.call_args.args[0].value, 41)
        native.kernel.TerminateProcess.assert_not_called()
        native.kernel.DebugActiveProcess.assert_not_called()

    def test_foreign_event_is_rejected_before_memory_read_continue_or_file_close(self):
        native = self.native(); trace = self.trace(native)
        self.feed(native, [event(3, pid=22)])
        with self.assertRaises(RuntimeError): trace.wait()
        native.kernel.ReadProcessMemory.assert_not_called()
        native.kernel.GetFinalPathNameByHandleW.assert_not_called()
        native.kernel.CloseHandle.assert_not_called()
        native.kernel.ContinueDebugEvent.assert_not_called()

    def test_failed_exit_continuation_is_not_terminal_evidence(self):
        native = self.native(); trace = self.trace(native)
        exited = event(5); exited.data.exit.code = 1114
        self.feed(native, [event(3), exited])
        native.kernel.ContinueDebugEvent.side_effect = [True, False]
        with redirect_stderr(StringIO()), self.assertRaises(RuntimeError): trace.wait()
        native.kernel.WaitForSingleObject.assert_not_called()
        native.kernel.GetExitCodeProcess.assert_not_called()
        native.kernel.TerminateProcess.assert_not_called()

    def test_exit_disagreement_timeout_and_thread_change_never_force_cleanup(self):
        native = self.native(); trace = self.trace(native)
        exited = event(5); exited.data.exit.code = 0
        self.feed(native, [event(3), exited])
        with redirect_stderr(StringIO()), self.assertRaisesRegex(RuntimeError, 'disagree'): trace.wait()
        native.kernel.TerminateProcess.assert_not_called()
        native = self.native(); trace = self.trace(native)
        native.kernel.WaitForDebugEventEx.return_value = False
        with patch.object(debug.C, 'get_last_error', return_value=121, create=True), \
                patch.object(debug.time, 'monotonic', side_effect=[0, 0.1, 31]):
            with self.assertRaisesRegex(RuntimeError, 'deadline'): trace.wait()
        native.kernel.TerminateProcess.assert_not_called()
        native.kernel.ContinueDebugEvent.assert_not_called()
        native.kernel.GetCurrentThreadId.return_value = 100
        with self.assertRaisesRegex(RuntimeError, 'thread changed'): trace.wait()

    def test_debug_string_reads_only_bounded_owned_child_memory_and_filters_output(self):
        native = self.native(); trace = self.trace(native)
        text = 'SECRET private-user user32.dll NtUserProcessConnect 0xc0000022\0'
        raw = text.encode('utf-16-le')
        value = event(8); value.data.string.address = 0x9000
        value.data.string.unicode, value.data.string.length = 1, len(text)
        def read(process, address, output, size, returned):
            self.assertEqual((process.value, address, size), (41, 0x9000, len(raw)))
            C.memmove(output, raw, len(raw)); returned._obj.value = len(raw)
            return True
        native.kernel.ReadProcessMemory.side_effect = read
        exited = event(5); exited.data.exit.code = 1114
        self.feed(native, [event(3), value, exited])
        output = StringIO()
        with redirect_stderr(output): self.assertEqual(trace.wait(), 1114)
        self.assertIn('0xc0000022', output.getvalue())
        self.assertNotIn('SECRET', output.getvalue())
        self.assertNotIn('private-user', output.getvalue())
        self.assertNotIn('0x9000', output.getvalue())

    def test_image_handle_aliases_and_nonfiles_are_not_closed(self):
        native = self.native(); trace = self.trace(native)
        with self.assertRaises(RuntimeError): trace._file(11)
        native.kernel.CloseHandle.assert_not_called()
        native.kernel.GetFileType.return_value = 0
        with self.assertRaises(RuntimeError): trace._file(102)
        native.kernel.CloseHandle.assert_not_called()

    def test_invalid_abi_or_child_identity_precedes_debug_mode_mutation(self):
        native = self.native()
        with patch.object(debug.sys, 'platform', 'win32'), patch.dict(os.environ, SCOPE, clear=True), \
                patch.object(debug, 'verify_abi', side_effect=RuntimeError('wrong SDK')):
            with self.assertRaisesRegex(RuntimeError, 'wrong SDK'):
                debug.OwnedTrace(native, SimpleNamespace(process=11, thread=12, pid=21, tid=31), 'owned')
        self.assertEqual(native.mock_calls, [])
        for identity in (('foreign', False), ('owned', True)):
            native = self.native(); native.token_identity.return_value = identity
            with self.assertRaisesRegex(RuntimeError, 'foreign or elevated'): self.trace(native)
            native.kernel.DebugSetProcessKillOnExit.assert_not_called()
            native.kernel.DuplicateHandle.assert_not_called()

    def test_failed_non_killing_mode_never_retains_or_resumes_child(self):
        native = self.native(); native.kernel.DebugSetProcessKillOnExit.return_value = False
        with self.assertRaisesRegex(RuntimeError, 'non-killing'): self.trace(native)
        native.kernel.DuplicateHandle.assert_not_called()
        native.kernel.ResumeThread.assert_not_called()

    def test_auto_closed_event_handle_aliases_are_transferred_not_stale_closed(self):
        native = self.native(); trace = self.trace(native)
        created = event(3); created.data.created.process, created.data.created.thread = 11, 12
        exited = event(5); exited.data.exit.code = 1114
        self.feed(native, [created, exited])
        with redirect_stderr(StringIO()): self.assertEqual(trace.wait(), 1114)
        self.assertIsNone(trace.info.process)
        self.assertIsNone(trace.info.thread)
        trace.close()
        closed = [call.args[0].value if hasattr(call.args[0], 'value') else call.args[0]
                  for call in native.kernel.CloseHandle.call_args_list]
        self.assertEqual(closed, [201, 41])

    def test_oversized_or_short_debug_string_stops_before_continuation(self):
        native = self.native(); trace = self.trace(native)
        value = event(8); value.data.string.address = 0x9000
        value.data.string.length, value.data.string.unicode = 2049, 1
        self.feed(native, [event(3), value])
        with redirect_stderr(StringIO()), self.assertRaisesRegex(RuntimeError, 'bound'): trace.wait()
        native.kernel.ReadProcessMemory.assert_not_called()
        self.assertEqual(native.kernel.ContinueDebugEvent.call_count, 1)
        native = self.native(); trace = self.trace(native)
        value.data.string.length = 10
        native.kernel.ReadProcessMemory.return_value = True
        self.feed(native, [event(3), value])
        with redirect_stderr(StringIO()), self.assertRaisesRegex(RuntimeError, 'short'): trace.wait()
        self.assertEqual(native.kernel.ContinueDebugEvent.call_count, 1)
        native.kernel.TerminateProcess.assert_not_called()


if __name__ == '__main__':
    unittest.main()
