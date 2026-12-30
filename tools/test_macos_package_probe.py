import importlib.util
from pathlib import Path
import os
import hashlib
import json
import stat
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).parent / 'native'))
spec = importlib.util.spec_from_file_location('macos_package_probe', Path(__file__).parent / 'native/macos_package_probe.py')
probe = importlib.util.module_from_spec(spec)
spec.loader.exec_module(probe)


class MacPackageProbeTests(unittest.TestCase):
    def test_unknown_installer_transaction_cannot_start_concurrent_cleanup(self):
        for outcome in ('timeout', 'killed'):
            with self.subTest(outcome=outcome), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                inputs = root / 'input'; inputs.mkdir()
                (root / 'Cargo.toml').write_text('[package]\nversion="0.1.0"\n')
                filename = 'nibos-card-installer-0.1.0-macos-arm64.pkg'
                payload = b'owned unit-test package placeholder, never executable'
                (inputs / filename).write_bytes(payload)
                hashes = {}
                for name, path in [('nibos-card-installer', root / 'out/macos-package-input/nibos-card-installer.app/Contents/MacOS/nibos-card-installer'),
                                   ('nibos-card-helper', root / 'out/macos-package-input/nibos-card-installer.app/Contents/MacOS/nibos-card-helper')]:
                    path.parent.mkdir(parents=True, exist_ok=True); path.write_bytes(name.encode())
                    hashes[str(probe.package.PROTECTED_APP / 'Contents/MacOS' / name)] = hashlib.sha256(path.read_bytes()).hexdigest()
                (inputs / 'package.json').write_text(json.dumps({'package': filename,
                    'sha256': hashlib.sha256(payload).hexdigest(), 'payload_sha256': hashes,
                    'installed': False, 'service_registered': False, 'hardware_qualified': False}))
                original = Path.lstat
                def metadata(path):
                    if path in {Path('/Library'), Path('/Library/Application Support'), Path('/Applications')}:
                        return SimpleNamespace(st_dev=1, st_ino=42, st_uid=0, st_gid=0, st_mode=stat.S_IFDIR | 0o755)
                    return original(path)
                def expand(package, expanded, hashes, runner=None):
                    expanded.mkdir()
                with patch.object(probe, 'guard'), patch.object(probe, 'ROOT', root), patch.object(probe, 'INPUT', inputs), \
                     patch.object(probe, 'DOMAIN', root / 'domain'), patch.object(probe, 'LAUNCHER', root / 'launcher'), \
                     patch.object(probe, 'receipt_present', return_value=False), patch.object(Path, 'lstat', metadata), \
                     patch.object(probe.package, 'audit', side_effect=expand), patch.object(probe, 'command') as command, \
                     patch.object(probe.subprocess, 'run') as run:
                    if outcome == 'timeout':
                        run.side_effect = subprocess.TimeoutExpired('owned installer', 180)
                    else:
                        run.return_value = subprocess.CompletedProcess(['owned installer'], -9, b'', b'')
                    with self.assertRaises(ExceptionGroup) as error:
                        probe.probe()
                    self.assertTrue(any('no concurrent cleanup' in str(item) for item in error.exception.exceptions))
                    command.assert_not_called()
                    self.assertEqual(run.call_count, 1)

    def test_package_identity_uses_signed_bundle_and_rejects_unsigned_or_changed_payload(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            hashes = {}
            signed = root / 'out/macos-package-input/nibos-card-installer.app/Contents/MacOS'
            signed.mkdir(parents=True)
            for name in ('nibos-card-installer', 'nibos-card-helper'):
                (signed / name).write_bytes(b'signed non-executable unit fixture ' + name.encode())
                unsigned = root / 'target/debug' / name
                unsigned.parent.mkdir(parents=True, exist_ok=True)
                unsigned.write_bytes(b'pre-signing bytes ' + name.encode())
                hashes[str(probe.package.PROTECTED_APP / 'Contents/MacOS' / name)] = probe.file_record(signed / name)['sha256']
            report = {'payload_sha256': hashes}
            with patch.object(probe, 'ROOT', root):
                probe.verify_signed_source(report)
                key = str(probe.package.PROTECTED_APP / 'Contents/MacOS/nibos-card-installer')
                wrong = dict(hashes)
                wrong[key] = probe.file_record(root / 'target/debug/nibos-card-installer')['sha256']
                with self.assertRaises(RuntimeError):
                    probe.verify_signed_source({'payload_sha256': wrong})
                (signed / 'nibos-card-installer').write_bytes(b'changed after assembly')
                with self.assertRaises(RuntimeError):
                    probe.verify_signed_source(report)
                (signed / 'nibos-card-installer').unlink()
                (signed / 'nibos-card-installer').symlink_to(root / 'target/debug/nibos-card-installer')
                with self.assertRaises(RuntimeError):
                    probe.verify_signed_source(report)

    def test_unapproved_or_wrong_host_execution_cannot_reach_an_installer(self):
        script = Path(__file__).parent / 'native/macos_package_probe.py'
        environment = {k: v for k, v in os.environ.items() if k not in ('GITHUB_ACTIONS', 'RUNNER_ENVIRONMENT')}
        for arguments in ([], ['--run-owned-package-fixture'],
                          ['--run-owned-package-fixture', '--confirm-disposable-host'],
                          ['--run-owned-package-fixture', '--confirm-disposable-host', '--package', '/other.pkg']):
            result = subprocess.run([sys.executable, str(script), *arguments], env=environment,
                                    capture_output=True, timeout=5)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(result.stdout, b'')
        with patch.object(probe, 'guard', side_effect=RuntimeError('unapproved')), patch.object(probe, 'command') as command:
            with self.assertRaises(RuntimeError):
                probe.probe()
            command.assert_not_called()

    def test_cleanup_inventory_refuses_extra_changed_or_aliased_files(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            domain, launcher = root / 'domain', root / 'launcher.app'
            domain.mkdir(); launcher.mkdir()
            executable = domain / 'owned'
            executable.write_bytes(b'controlled package bytes')
            expected = {p: probe.file_record(p) for p in (domain, launcher, executable)}
            original = Path.lstat
            def as_root(path):
                data = original(path)
                return SimpleNamespace(st_uid=0, st_mode=data.st_mode)
            with patch.object(probe, 'DOMAIN', domain), patch.object(probe, 'LAUNCHER', launcher), patch.object(Path, 'lstat', as_root):
                self.assertEqual(probe.validate_owned_inventory(expected), expected.keys())
                foreign = domain / 'foreign'
                foreign.write_bytes(b'not ours')
                with self.assertRaises(RuntimeError):
                    probe.validate_owned_inventory(expected)
                foreign.unlink()
                executable.write_bytes(b'changed')
                with self.assertRaises(RuntimeError):
                    probe.validate_owned_inventory(expected)
                executable.unlink()
                executable.symlink_to(root / 'outside')
                with self.assertRaises(RuntimeError):
                    probe.validate_owned_inventory(expected)


if __name__ == '__main__':
    unittest.main()
