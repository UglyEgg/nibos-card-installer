from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

NATIVE = Path(__file__).resolve().parent / 'native'
sys.path.insert(0, str(NATIVE))
import macos_namespace_probe as probe


class NamespaceGuardTests(unittest.TestCase):
    def test_unowned_environment_platform_and_root_stop_before_commands(self):
        with patch.object(probe, 'command') as command:
            for platform, uid, environment in [
                ('darwin', 501, {}),
                ('linux', 501, {'GITHUB_ACTIONS': 'true', 'RUNNER_ENVIRONMENT': 'github-hosted'}),
                ('darwin', 0, {'GITHUB_ACTIONS': 'true', 'RUNNER_ENVIRONMENT': 'github-hosted'}),
            ]:
                with patch.object(probe.sys, 'platform', platform), patch.object(probe.os, 'geteuid', return_value=uid), patch.dict(probe.os.environ, environment, clear=True):
                    with self.assertRaises(RuntimeError):
                        probe.probe()
            command.assert_not_called()

    def test_existing_directory_file_and_dangling_alias_are_never_absent(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            folder = base / 'folder'; folder.mkdir()
            file = base / 'file'; file.write_bytes(b'keep')
            alias = base / 'alias'
            alias.symlink_to(base / 'missing')
            for path in (folder, file, alias):
                with self.assertRaises(RuntimeError):
                    probe.absent(path)
            probe.absent(base / 'absent')
            self.assertEqual(file.read_bytes(), b'keep')
            self.assertTrue(alias.is_symlink())

    def test_unknown_absence_does_not_turn_into_permission_to_create(self):
        with patch.object(Path, 'lstat', side_effect=PermissionError('unobservable')):
            with self.assertRaises(PermissionError):
                probe.absent(Path('/unobservable'))


if __name__ == '__main__':
    unittest.main()
