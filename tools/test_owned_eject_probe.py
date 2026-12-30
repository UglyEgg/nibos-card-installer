import copy
import json
import os
from pathlib import Path
import subprocess
import sys
import unittest

sys.path.insert(0, str(Path(__file__).parent / 'native'))
import owned_eject_probe as probe


class OwnedEjectGuards(unittest.TestCase):
    def result(self):
        return {'owned_virtual_bytes': 64 * 1024 * 1024,
            'terminal_capability_consumed': True, 'eject_succeeded': True, 'os_error': None,
            'raw_bytes_written': 0, 'production_admission_tested': False, 'physical_reader_qualified': False}

    def test_incomplete_or_contradictory_worker_evidence_cannot_pass(self):
        result = self.result()
        self.assertEqual(probe.validate_result(result), result)
        for field in result:
            broken = copy.deepcopy(result); del broken[field]
            with self.subTest(missing=field), self.assertRaises(RuntimeError):
                probe.validate_result(broken)
        for key, value in [('owned_virtual_bytes', True), ('raw_bytes_written', False),
                ('raw_bytes_written', 1), ('physical_reader_qualified', True),
                ('eject_succeeded', 1), ('os_error', 16)]:
            broken = result | {key: value}
            with self.subTest(key=key, value=value), self.assertRaises(RuntimeError):
                probe.validate_result(broken)

    def test_driver_failure_needs_an_explicit_positive_os_error(self):
        for error in (None, 0, -1, True, 'busy'):
            with self.subTest(error=error), self.assertRaises(RuntimeError):
                probe.validate_result(self.result() | {'eject_succeeded': False, 'os_error': error})
        self.assertEqual(probe.validate_result(self.result() | {'eject_succeeded': False, 'os_error': 16})['os_error'], 16)

    def test_cleanup_diagnostic_is_retained_without_accepting_an_unqualified_result(self):
        import tempfile
        from unittest.mock import patch
        packet = self.result() | {'eject_succeeded': False, 'error_detail': 'fixture claim was lost'}
        with tempfile.TemporaryFile() as source:
            fd = os.dup(source.fileno())
            def control(command, capability):
                os.close(capability)
                return subprocess.CompletedProcess(command, 0, json.dumps(packet).encode(), b'')
            with patch.object(Path, 'is_file', return_value=True), patch.object(probe.media, '_control_with_transferred_stdin', side_effect=control):
                with self.assertRaisesRegex(RuntimeError, 'fixture claim was lost'):
                    probe.eject_worker(fd)

    def test_cli_rejects_existing_targets_and_unapproved_execution(self):
        script = Path(__file__).parent / 'native/owned_eject_probe.py'
        env = {k: v for k, v in os.environ.items() if k not in ('GITHUB_ACTIONS', 'RUNNER_ENVIRONMENT')}
        for args in [[], ['--run-owned-media'], ['--run-owned-media', '--confirm-disposable-media'],
                ['--run-owned-media', '--confirm-disposable-media', '--target', '/dev/never']]:
            run = subprocess.run([sys.executable, str(script), *args], env=env,
                stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=5)
            self.assertNotEqual(run.returncode, 0)
            self.assertEqual(run.stdout, b'')
        run = subprocess.run([sys.executable, str(script), '--compile-check'], env=env,
            capture_output=True, check=True, timeout=5)
        self.assertIs(json.loads(run.stdout)['device_opened'], False)


if __name__ == '__main__':
    unittest.main()
