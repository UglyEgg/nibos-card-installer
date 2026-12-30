import copy
import hashlib
import importlib.util
import lzma
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location('current_release_probe', Path(__file__).parent / 'native/current_release_probe.py')
probe = importlib.util.module_from_spec(spec)
spec.loader.exec_module(probe)


class CurrentReleaseProbeTests(unittest.TestCase):
    def catalog(self):
        tag = 'v1.0.0-beta5'
        names = ['dslot-1.0.0-beta5-rg-ds-plus.img.xz', 'nibos-1.0.0-beta5-rg-ds-plus.img.xz', 'SHA256SUMS']
        return [{'tag_name': tag, 'draft': False, 'assets': [{'name': n, 'size': 100,
            'browser_download_url': probe.BASE + tag + '/' + n} for n in names]}]

    def test_selection_requires_both_exact_editions_and_official_asset_origins(self):
        catalog = self.catalog()
        self.assertEqual(probe.select(catalog)[0], 'v1.0.0-beta5')
        for change in ('missing', 'duplicate', 'foreign', 'wrong_size', 'foreign_tag'):
            bad = copy.deepcopy(catalog)
            if change == 'missing': bad[0]['assets'].pop(0)
            elif change == 'duplicate': bad[0]['assets'].append(bad[0]['assets'][0])
            elif change == 'foreign': bad[0]['assets'][0]['browser_download_url'] = 'https://example.org/image.xz'
            elif change == 'wrong_size': bad[0]['assets'][0]['size'] = True
            else: bad[0]['tag_name'] = '../other'
            with self.subTest(change=change), self.assertRaises(ValueError):
                probe.select(bad)

    def test_official_checksum_is_exact_and_unambiguous(self):
        name = 'image.img.xz'
        value = 'a' * 64
        for marker in ('  ', ' *'):
            self.assertEqual(probe.expected_hash((value + marker + name + '\n').encode(), name), value)
        for contents in (b'', (value + '  image.img.xz.other').encode(),
                         ((value + '  ' + name + '\n') * 2).encode()):
            with self.assertRaises(ValueError):
                probe.expected_hash(contents, name)

    def test_independent_decoder_rejects_truncation_trailing_data_and_oversized_expansion(self):
        raw = b'owned fixture bytes' * 1024
        packed = lzma.compress(raw)
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / 'owned.xz'; path.write_bytes(packed)
            self.assertEqual(probe.independent_expansion(path), (len(raw), hashlib.sha256(raw).hexdigest()))
            for contents in (packed[:-8], packed + b'foreign', packed + packed):
                path.write_bytes(contents)
                with self.assertRaises((RuntimeError, lzma.LZMAError)):
                    probe.independent_expansion(path)
            path.write_bytes(packed)
            with patch.object(probe, 'MAX_RAW', len(raw) - 1), self.assertRaises(RuntimeError):
                probe.independent_expansion(path)

    def test_negative_control_requires_rejection_at_checksum_boundary(self):
        for result in (subprocess.CompletedProcess([], 0, b'accepted', b''),
                       subprocess.CompletedProcess([], 1, b'', b'unrelated failure')):
            with patch.object(probe.subprocess, 'run', return_value=result), self.assertRaises(RuntimeError):
                probe.inspect(Path('app'), Path('image'), Path('wrong-sums'), successful=False)
        with patch.object(probe.subprocess, 'run', return_value=subprocess.CompletedProcess([], 1, b'', b'image SHA-256 does not match SHA256SUMS')) as run:
            probe.inspect(Path('app'), Path('image'), Path('wrong-sums'), successful=False)
            self.assertEqual(run.call_args.args[0], ['app', '--inspect', 'image', 'wrong-sums'])


if __name__ == '__main__':
    unittest.main()
