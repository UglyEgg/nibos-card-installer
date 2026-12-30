from pathlib import Path
import sys
import tempfile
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

    def test_existing_installation_stops_before_commands(self):
        with tempfile.TemporaryDirectory() as directory:
            with patch.object(probe, 'guard'), patch.object(probe, 'DOMAIN', Path(directory)), patch.object(probe, 'command') as command:
                with self.assertRaises(RuntimeError):
                    probe.probe()
                command.assert_not_called()

    def test_fixture_builder_rejects_wrong_platform_before_output(self):
        with patch.object(fixtures.sys, 'platform', 'linux'), patch.object(Path, 'mkdir') as mkdir, patch.object(fixtures.subprocess, 'run') as run:
            with self.assertRaises(RuntimeError):
                fixtures.build()
            mkdir.assert_not_called()
            run.assert_not_called()


if __name__ == '__main__':
    unittest.main()
