import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from types import SimpleNamespace
from unittest.mock import call, patch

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

    def test_caller_does_not_inspect_or_uninstall_an_unknown_transaction(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / 'Cargo.toml').write_text('[package]\nversion="0.1.0"\n')
            inputs = root / 'out/windows-package'; inputs.mkdir(parents=True)
            hashes = {}
            for name, relative in {
                'nibos-card-installer.exe': 'target/x86_64-pc-windows-msvc/release/nibos-card-installer.exe',
                'nibos-card-helper.exe': 'crates/native-helper/target/x86_64-pc-windows-msvc/release/nibos-card-helper.exe',
                'LICENSE.txt': 'LICENSE',
            }.items():
                path = root / relative; path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(b'owned unit fixture, never executable')
                hashes[name] = probe.digest(path)
            filename = 'nibos-card-installer-0.1.0-windows-x64.msi'
            msi = inputs / filename; msi.write_bytes(b'non-executable unit MSI placeholder')
            (inputs / 'package.json').write_text(json.dumps({'package': filename, 'version': '0.1.0',
                'sha256': probe.digest(msi), 'payload_sha256': hashes,
                'installed_or_elevated': False, 'hardware_qualified': False}))
            peer_inputs = root / 'out/windows-package-peer'; peer_inputs.mkdir()
            peer = peer_inputs / filename; peer.write_bytes(b'different non-executable unit MSI placeholder')
            (peer_inputs / 'package.json').write_text(json.dumps({'package': filename, 'version': '0.1.0',
                'sha256': probe.digest(peer), 'payload_sha256': hashes,
                'installed_or_elevated': False, 'hardware_qualified': False}))
            code = '{11111111-1111-1111-1111-111111111111}'
            peer_code = '{22222222-2222-2222-2222-222222222222}'
            def system_directory(buffer, size):
                buffer.value = str(root / 'System32')
                return len(buffer.value)
            with patch.object(probe, 'guard'), patch.object(probe, 'ROOT', root), \
                 patch.object(probe, 'Native') as native_class, \
                 patch.object(probe, 'known_folder', side_effect=[root / 'Programs', root / 'Menu']), \
                 patch.object(probe.C, 'WinDLL', create=True, return_value=SimpleNamespace(GetSystemDirectoryW=system_directory)), \
                 patch.object(probe, 'transaction', side_effect=RuntimeError('completion unknown; no concurrent cleanup')) as transaction, \
                 patch.object(probe, 'command') as command, patch.object(probe, 'inventory') as inventory:
                native = native_class.return_value
                native.property.side_effect = [code, '{' + probe.package.UPGRADE + '}', '0.1.0',
                                               peer_code, '{' + probe.package.UPGRADE + '}', '0.1.0']
                native.msi.MsiQueryProductStateW.return_value = -1
                with self.assertRaises(ExceptionGroup):
                    probe.probe()
                self.assertEqual(transaction.call_count, 1)
                self.assertEqual(transaction.call_args.args[1], '/i')
                native.related_absent.assert_called_once()
                self.assertEqual(native.msi.MsiQueryProductStateW.call_args_list, [call(code), call(peer_code)])
                native.shortcut.assert_not_called()
                command.assert_not_called()
                inventory.assert_not_called()

    def test_later_uncertain_repair_cannot_reuse_an_earlier_install_completion(self):
        owner = probe.OwnedInstaller(Path('owned-msiexec'))
        with patch.object(probe, 'transaction', side_effect=[0, 1603, RuntimeError('unknown repair')]) as transaction:
            self.assertEqual(owner.run('/i', Path('owned.msi'), Path('install.log')), 0)
            self.assertTrue(owner.completed)
            self.assertEqual(owner.run('/i', Path('peer.msi'), Path('peer.log')), 1603)
            self.assertTrue(owner.completed)
            with self.assertRaisesRegex(RuntimeError, 'unknown repair'):
                owner.run('/fomus', '{11111111-1111-1111-1111-111111111111}', Path('repair.log'))
            self.assertFalse(owner.completed, 'an unknown repair must prohibit cleanup even after a successful install')
            self.assertEqual(transaction.call_count, 3)
            self.assertTrue(all(c.args[1] != '/x' for c in transaction.call_args_list))

    def test_peer_oracle_rejects_success_unrelated_failures_and_wrong_reason(self):
        with tempfile.TemporaryDirectory() as temporary:
            log = Path(temporary) / 'owned.log'
            message = 'Uninstall the existing same-version development package first.'
            for encoding in ('utf-8', 'utf-16'):
                log.write_text(message, encoding=encoding)
                probe.same_version_refusal(1603, log)
                for status in (0, 1625, 3010):
                    with self.assertRaises(RuntimeError): probe.same_version_refusal(status, log)
            log.write_text('a different failure')
            with self.assertRaises(RuntimeError): probe.same_version_refusal(1603, log)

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
