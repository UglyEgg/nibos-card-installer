import copy
import io
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
import prepare_appimage_tools as prepare


class AppImageToolsTests(unittest.TestCase):
    def manifest(self):
        return json.loads((prepare.ROOT / 'packaging/appimage/build-tools.json').read_text())

    def test_checked_in_pins_reject_mutable_foreign_or_unbounded_tools(self):
        document = self.manifest()
        prepare.validate(document)
        for change in ('mutable', 'foreign', 'size', 'digest', 'missing'):
            value = copy.deepcopy(document)
            entry = value['tools']['appimagetool']
            if change == 'mutable': entry['url'] = entry['url'].replace('/1.9.1/', '/continuous/')
            elif change == 'foreign': entry['url'] = entry['url'].replace('github.com', 'example.org')
            elif change == 'size': entry['size'] = True
            elif change == 'digest': entry['sha256'] = 'not-a-digest'
            else: value['tools'].pop('runtime')
            with self.subTest(change=change), self.assertRaises(ValueError):
                prepare.validate(value)

    def test_unapproved_host_cannot_download_or_execute_tools(self):
        with patch.object(prepare, 'guard', side_effect=RuntimeError('wrong host')), \
             patch.object(prepare.urllib.request, 'urlopen') as request, \
             patch.object(prepare.subprocess, 'run') as run:
            with self.assertRaises(RuntimeError): prepare.prepare()
            request.assert_not_called(); run.assert_not_called()
        result = subprocess.run([sys.executable, str(prepare.ROOT / 'tools/prepare_appimage_tools.py')], capture_output=True, timeout=5)
        self.assertNotEqual(result.returncode, 0)

    def test_failed_download_never_executes_or_publishes_a_toolchain(self):
        document = self.manifest()
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            manifest = root / 'packaging/appimage/build-tools.json'
            manifest.parent.mkdir(parents=True); manifest.write_text(json.dumps(document))
            destination = root / 'output'
            with patch.object(prepare, 'guard'), patch.object(prepare, 'ROOT', root), \
                 patch.object(prepare, 'DESTINATION', destination), \
                 patch.object(prepare, 'download', side_effect=RuntimeError('checksum mismatch')), \
                 patch.object(prepare.subprocess, 'run') as run:
                with self.assertRaisesRegex(RuntimeError, 'checksum mismatch'): prepare.prepare()
                run.assert_not_called()
                self.assertFalse(destination.exists())
            self.assertEqual(sorted(p.name for p in root.iterdir()), ['packaging'])

    def test_download_refuses_truncated_corrupted_or_excess_bytes(self):
        entry = self.manifest()['tools']['runtime'] | {'size': 8}
        for data in (b'short', b'wrongxxx', b'longer than expected'):
            stream = io.BytesIO(data)
            stream.geturl = lambda: entry['url']
            with tempfile.TemporaryDirectory() as temporary, patch.object(prepare.urllib.request, 'urlopen', return_value=stream):
                path = Path(temporary) / 'input'
                with self.assertRaises(RuntimeError): prepare.download(entry, path)
                self.assertEqual(path.stat().st_mode & 0o111, 0, 'unverified bytes must not become executable')

    def test_extracted_entry_cannot_escape_its_owned_directory(self):
        document = self.manifest()
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            manifest = root / 'packaging/appimage/build-tools.json'
            manifest.parent.mkdir(parents=True); manifest.write_text(json.dumps(document))
            foreign = root / 'foreign'; foreign.write_bytes(b'never executable')
            def download(value, path): path.write_bytes(b'never executable')
            def extraction(args, **kwargs):
                bundle = kwargs['cwd'] / 'squashfs-root'; bundle.mkdir()
                (bundle / 'AppRun').symlink_to(foreign)
                return subprocess.CompletedProcess(args, 0, b'', b'')
            destination = root / 'output'
            with patch.object(prepare, 'guard'), patch.object(prepare, 'ROOT', root), \
                 patch.object(prepare, 'DESTINATION', destination), \
                 patch.object(prepare, 'download', side_effect=download), \
                 patch.object(prepare.subprocess, 'run', side_effect=extraction):
                with self.assertRaisesRegex(RuntimeError, 'escaped'): prepare.prepare()
                self.assertFalse(destination.exists())
                self.assertEqual(foreign.read_bytes(), b'never executable')


if __name__ == '__main__': unittest.main()
