import json
from pathlib import Path
import sys
import tempfile
import subprocess
import traceback
import unittest
from unittest.mock import patch

NATIVE = Path(__file__).resolve().parent / 'native'
sys.path.insert(0, str(NATIVE))
import macos_code_probe as probe
import macos_namespace_probe as namespace
import build_macos_code_fixtures as fixtures


class CodeGuardTests(unittest.TestCase):
    def test_unowned_platform_and_root_stop_before_commands(self):
        with patch.object(probe, 'command') as command:
            for platform, uid, environment in [
                ('darwin', 501, {}),
                ('linux', 501, {'GITHUB_ACTIONS': 'true', 'RUNNER_ENVIRONMENT': 'github-hosted'}),
                ('darwin', 0, {'GITHUB_ACTIONS': 'true', 'RUNNER_ENVIRONMENT': 'github-hosted'}),
            ]:
                with patch.object(namespace.sys, 'platform', platform), patch.object(namespace.os, 'geteuid', return_value=uid), patch.dict(namespace.os.environ, environment, clear=True):
                    with self.assertRaises(RuntimeError):
                        probe.probe()
            command.assert_not_called()

    def test_direct_authorizer_utility_rejects_unowned_host_before_spawn(self):
        with patch.dict(namespace.os.environ, {}, clear=True), patch.object(probe.subprocess, 'Popen') as popen:
            with self.assertRaises(RuntimeError):
                probe.authorized_operation(Path('/untrusted/controller'), '--invalid-xz')
            popen.assert_not_called()

    def test_existing_installation_stops_before_commands(self):
        with tempfile.TemporaryDirectory() as directory:
            with patch.object(probe, 'guard'), patch.object(probe, 'DOMAIN', Path(directory)), patch.object(probe, 'command') as command:
                with self.assertRaises(RuntimeError):
                    probe.probe()
                command.assert_not_called()

    def test_operation_diagnostics_do_not_echo_unrelated_output(self):
        raw = (b'private diagnostic that must never be returned\n'
            b'NIBOS_OPERATION_META={"stage":"operation_begin","code":80}\n')
        self.assertEqual(probe.operation_metadata(raw), [{'stage': 'operation_begin', 'code': 80}])

    def test_backup_diagnostics_accept_only_the_fixed_numeric_stages(self):
        raw = (b'NIBOS_OPERATION_META={"stage":"backup_receipt","code":0}\n'
            b'NIBOS_OPERATION_META={"stage":"backup_target_rejection","code":0}\n')
        self.assertEqual(probe.operation_metadata(raw), [
            {'stage': 'backup_receipt', 'code': 0}, {'stage': 'backup_target_rejection', 'code': 0}])
        for stage in ('backup_receipt', 'backup_target_rejection'):
            for payload in ({'stage': stage, 'code': True}, {'stage': stage, 'code': 0, 'extra': 'secret'}):
                with self.assertRaises(RuntimeError):
                    probe.operation_metadata(b'NIBOS_OPERATION_META=' + json.dumps(payload).encode())

    def test_operation_diagnostics_reject_unbounded_or_unqualified_observations(self):
        for raw in (
            b'x' * 16385,
            b'NIBOS_OPERATION_META=not-json',
            b'NIBOS_OPERATION_META={"stage":"secret-value","code":0}',
            b'NIBOS_OPERATION_META={"stage":"operation_begin","code":true}',
            b'NIBOS_OPERATION_META={"stage":"operation_begin","code":2147483648}',
            b'NIBOS_OPERATION_META={"stage":"operation_begin","code":0,"extra":"secret"}',
            b'NIBOS_OPERATION_META={"stage":"operation_begin","code":0}\n' * 33,
        ):
            with self.assertRaises(RuntimeError):
                probe.operation_metadata(raw)

    @unittest.skipIf(sys.platform == 'win32', 'Unix pipe select is a Mac fixture requirement')
    def test_real_child_pipes_revoke_origin_before_receiver_completes(self):
        self._pipe_lifecycle(False)

    @unittest.skipIf(sys.platform == 'win32', 'Unix pipe select is a Mac fixture requirement')
    def test_receiver_failure_still_closes_issuer_and_does_not_echo_output(self):
        self._pipe_lifecycle(True)

    def _pipe_lifecycle(self, broken):
        # Independent ordinary children model only pipe ownership/ordering.
        # No sudo, Authorization Services, installed namespace or device access.
        child = r"""
import os, sys
role = sys.argv[1]
form = b'not-a-real-credential'.ljust(32, b'x')
if role == 'issuer':
    os.write(1, form)
    if os.read(0, 1) != b'D':
        sys.exit(5)
    os.write(1, b'F')
elif role == 'broken':
    os.write(2, b'DO_NOT_ECHO_FAKE_CREDENTIAL')
    sys.exit(3)
else:
    received = b''
    while len(received) < 32:
        part = os.read(0, 32-len(received))
        assert part
        received += part
    assert received == form
    os.write(1, b'R')
    assert os.read(0, 1) == b'F'
    assert os.read(0, 1) == b''
"""
        native_popen = subprocess.Popen
        def ordinary_children(args, **kwargs):
            role = 'issuer' if args[0] == probe.SUDO else ('broken' if broken else 'receiver')
            return native_popen([sys.executable, '-c', child, role], **kwargs)
        with patch.object(probe, 'guard'), patch.object(probe.subprocess, 'Popen', side_effect=ordinary_children):
            if broken:
                with self.assertRaises(ExceptionGroup) as raised:
                    probe.authorized_byte_operation(Path('/fixture/controller'), False)
                diagnostic = ''.join(traceback.format_exception(raised.exception))
                self.assertIn('descriptor receiver failed', diagnostic)
                self.assertIn('right issuer failed', diagnostic)
                self.assertNotIn('DO_NOT_ECHO_FAKE_CREDENTIAL', diagnostic)
            else:
                probe.authorized_byte_operation(Path('/fixture/controller'), False)

    def test_fixture_builder_rejects_wrong_platform_before_output(self):
        with patch.object(fixtures.sys, 'platform', 'linux'), patch.object(Path, 'mkdir') as mkdir, patch.object(fixtures.subprocess, 'run') as run:
            with self.assertRaises(RuntimeError):
                fixtures.build()
            mkdir.assert_not_called()
            run.assert_not_called()


if __name__ == '__main__':
    unittest.main()
