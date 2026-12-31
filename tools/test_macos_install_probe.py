from pathlib import Path
import hashlib
import lzma
import re
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent / 'native'))
import macos_install_probe as probe
import macos_namespace_probe as namespace
import build_macos_install_fixture as fixtures


class InstalledRustGuardTests(unittest.TestCase):
    def test_native_layout_rejection_input_is_independently_valid_xz_with_invalid_mbr(self):
        source = (probe.ROOT / 'crates/native-helper/examples/macos-install-fixture.rs').read_text()
        array = re.search(r'const INVALID_LAYOUT_XZ: &\[u8\] = &\[(.*?)\];', source, re.S)
        digest = re.search(r'const INVALID_LAYOUT_HASH: &str =\s*"([a-f0-9]{64})";', source)
        self.assertIsNotNone(array)
        self.assertIsNotNone(digest)
        encoded = bytes(int(item, 16) for item in re.findall(r'0x([a-f0-9]{2})', array[1]))
        self.assertLess(len(encoded), 16384)
        self.assertEqual(hashlib.sha256(encoded).hexdigest(), digest[1])
        decoder = lzma.LZMADecompressor(format=lzma.FORMAT_XZ)
        raw = decoder.decompress(encoded, max_length=8*1024*1024 + 1)
        self.assertTrue(decoder.eof)
        self.assertEqual(decoder.unused_data, b'')
        self.assertEqual(raw, bytes(8*1024*1024))
        self.assertEqual(len(raw) % 512, 0)
        self.assertNotEqual(raw[510:512], b'\x55\xaa')
        with self.assertRaises(lzma.LZMAError):
            lzma.decompress(encoded[:len(encoded)//2])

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
