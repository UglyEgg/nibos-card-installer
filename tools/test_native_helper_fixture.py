import importlib.util
import lzma
from pathlib import Path
import tempfile
import unittest

spec = importlib.util.spec_from_file_location('helper_install_probe', Path(__file__).parent / 'native/helper_install_probe.py')
probe = importlib.util.module_from_spec(spec)
spec.loader.exec_module(probe)


class ValidationFixtureTests(unittest.TestCase):
    def test_streamed_fixture_has_expected_expansion_and_refuses_replacement(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'validation.img.xz'
            size = 2 * 1024 * 1024 + 17
            probe.validation_fixture(path, size)
            packed = path.read_bytes()
            self.assertLess(len(packed), 4096)
            self.assertEqual(lzma.decompress(packed), bytes(size))
            with self.assertRaises(FileExistsError):
                probe.validation_fixture(path, 1)
            self.assertEqual(path.read_bytes(), packed)
            for invalid in (0, -1, True, 8 * 1024 * 1024 * 1024 + 1):
                with self.assertRaises(ValueError):
                    probe.validation_fixture(path, invalid)
            self.assertEqual(path.read_bytes(), packed)
