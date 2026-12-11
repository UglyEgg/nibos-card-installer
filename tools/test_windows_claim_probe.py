import importlib.util
from pathlib import Path
import subprocess
import sys
import unittest
from unittest.mock import patch

directory = Path(__file__).parent / 'native'
spec = importlib.util.spec_from_file_location('owned_media_probe', directory / 'owned_media_probe.py')
owned = importlib.util.module_from_spec(spec); spec.loader.exec_module(owned)
spec = importlib.util.spec_from_file_location('windows_claim_probe', directory / 'windows_claim_probe.py')
probe = importlib.util.module_from_spec(spec)
with patch.dict(sys.modules, {'owned_media_probe': owned}):
    spec.loader.exec_module(probe)


class WindowsClaimGuards(unittest.TestCase):
    def test_owned_partition_requires_exact_number_and_volume_guid(self):
        good = {'number': 7, 'path': '\\\\?\\Volume{12345678-1234-1234-1234-123456789abc}\\'}
        self.assertEqual(probe.validate_volume(good, 7), good['path'])
        for value in [{}, good | {'number': 0}, good | {'extra': True},
                      good | {'path': 'C:\\'}, good | {'path': good['path'] + 'file'},
                      good | {'path': '\\\\server\\share\\'}]:
            with self.assertRaises(RuntimeError): probe.validate_volume(value, 7)

    def test_existing_targets_are_rejected_by_the_cli_before_native_access(self):
        for flag in ['--disk', '--target', '--image']:
            result = subprocess.run([sys.executable, str(directory / 'windows_claim_probe.py'),
                '--run-owned-media', '--confirm-disposable-media', flag, 'existing'],
                capture_output=True, timeout=5)
            self.assertEqual(result.returncode, 2)
            self.assertIn(b'unrecognized arguments', result.stderr)

    def test_claim_probe_requires_separate_explicit_owned_media_flags(self):
        result = subprocess.run([sys.executable, str(directory / 'windows_claim_probe.py')],
                                capture_output=True, timeout=5)
        self.assertEqual(result.returncode, 2)
        self.assertIn(b'explicit owned-media approval is required', result.stderr)


if __name__ == '__main__':
    unittest.main()
