import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location('windows_package_probe', Path(__file__).parent / 'native/windows_package_probe.py')
probe = importlib.util.module_from_spec(spec)
spec.loader.exec_module(probe)


class WindowsPackageProbeTests(unittest.TestCase):
    def test_wrong_host_or_missing_approval_never_reaches_native_installer(self):
        script = Path(__file__).parent / 'native/windows_package_probe.py'
        environment = {k: v for k, v in os.environ.items() if k not in ('GITHUB_ACTIONS', 'RUNNER_ENVIRONMENT')}
        for args in ([], ['--run-owned-package-fixture'],
                     ['--run-owned-package-fixture', '--confirm-disposable-host'],
                     ['--run-owned-package-fixture', '--confirm-disposable-host', '--package', 'other.msi']):
            result = subprocess.run([sys.executable, str(script), *args], env=environment,
                                    capture_output=True, timeout=5)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(result.stdout, b'')
        with patch.object(probe, 'guard', side_effect=RuntimeError('unapproved')), \
             patch.object(probe, 'Native') as native, patch.object(probe.subprocess, 'run') as run:
            with self.assertRaises(RuntimeError):
                probe.probe()
            native.assert_not_called()
            run.assert_not_called()

    def test_unknown_transaction_completion_is_not_retried_or_uninstalled(self):
        for outcome in ('timeout', 'killed', 'windows_crash'):
            with self.subTest(outcome=outcome), patch.object(probe.subprocess, 'run') as run:
                if outcome == 'timeout':
                    run.side_effect = subprocess.TimeoutExpired('owned MSI', 180)
                else:
                    run.return_value = subprocess.CompletedProcess(['owned MSI'], -9 if outcome == 'killed' else 0xC0000005, b'', b'')
                with self.assertRaisesRegex(RuntimeError, 'no concurrent cleanup'):
                    probe.transaction(Path('msiexec.exe'), '/i', Path('owned.msi'), Path('owned.log'))
                self.assertEqual(run.call_count, 1)
                args = run.call_args.args[0]
                self.assertIn('/qn', args)
                self.assertIn('REBOOT=ReallySuppress', args)
                self.assertNotIn('/x', args)

    def test_inventory_rejects_extra_missing_changed_and_aliased_payload(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory, menu = Path(temporary) / 'owned', Path(temporary) / 'menu'
            directory.mkdir(); menu.mkdir()
            gui = directory / 'gui.exe'
            gui.write_bytes(b'owned non-executable test fixture')
            shortcut = menu / 'nibOS Card Installer.lnk'
            shortcut.write_bytes(b'owned test placeholder')
            hashes = {'gui.exe': probe.digest(gui)}
            baseline = probe.inventory(directory, menu, hashes)
            self.assertEqual(len(baseline), 4)
            foreign = directory / 'foreign'
            foreign.write_bytes(b'not ours')
            with self.assertRaises(RuntimeError):
                probe.inventory(directory, menu, hashes)
            foreign.unlink()
            shortcut.unlink()
            with self.assertRaises(RuntimeError):
                probe.inventory(directory, menu, hashes)
            shortcut.write_bytes(b'owned test placeholder')
            gui.write_bytes(b'changed')
            with self.assertRaises(RuntimeError):
                probe.inventory(directory, menu, hashes)
            gui.unlink(); gui.symlink_to(shortcut)
            with self.assertRaises(RuntimeError):
                probe.inventory(directory, menu, hashes)


if __name__ == '__main__':
    unittest.main()
