from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent / 'native'))
import macos_install_probe as probe
import macos_namespace_probe as namespace
import build_macos_install_fixture as fixtures


class InstalledRustGuardTests(unittest.TestCase):
    def test_unowned_host_rejects_before_any_root_command_or_target_observation(self):
        with patch.dict(namespace.os.environ, {}, clear=True), patch.object(probe, 'command') as command, patch.object(probe, 'absent_targets') as targets:
            with self.assertRaises(RuntimeError):
                probe.probe()
            command.assert_not_called()
            targets.assert_not_called()

    def test_existing_namespace_is_not_replaced(self):
        with tempfile.TemporaryDirectory() as directory:
            with patch.object(probe, 'guard'), patch.object(probe, 'DOMAIN', Path(directory)), patch.object(probe, 'command') as command:
                with self.assertRaises(RuntimeError):
                    probe.probe()
                command.assert_not_called()

    def test_assembly_rejects_wrong_platform_before_build_or_output(self):
        with patch.object(fixtures.sys, 'platform', 'linux'), patch.object(Path, 'mkdir') as mkdir, patch.object(fixtures.subprocess, 'run') as run:
            with self.assertRaises(RuntimeError):
                fixtures.build()
            mkdir.assert_not_called()
            run.assert_not_called()
