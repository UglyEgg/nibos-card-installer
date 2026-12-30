import copy
import hashlib
import importlib.util
import lzma
import http.server
from pathlib import Path
import subprocess
import tempfile
import threading
import unittest
import urllib.request
from unittest.mock import patch

spec = importlib.util.spec_from_file_location('current_release_probe', Path(__file__).parent / 'native/current_release_probe.py')
probe = importlib.util.module_from_spec(spec)
spec.loader.exec_module(probe)


class CurrentReleaseProbeTests(unittest.TestCase):
    def test_ci_credential_is_scoped_to_the_exact_metadata_request(self):
        class Reply:
            def geturl(self): return probe.API
        with patch.dict(probe.os.environ, {'NIBOS_RELEASE_API_TOKEN': 'owned-fake-token'}):
            with patch.object(probe.urllib.request, 'build_opener') as build:
                build.return_value.open.return_value = Reply()
                probe.response(probe.API)
                request = build.return_value.open.call_args.args[0]
                self.assertEqual(request.get_header('Authorization'), 'Bearer owned-fake-token')
                self.assertNotIn('Authorization', request.headers)
                self.assertIsInstance(build.call_args.args[0], probe.ReleaseApiRedirect)
            for url in (probe.BASE + 'v1.0.0-beta5/SHA256SUMS',
                        probe.API + '&other=1', 'https://api.github.com.example.invalid/releases'):
                with patch.object(probe.urllib.request, 'urlopen') as opened:
                    opened.return_value.geturl.return_value = url
                    probe.response(url)
                    self.assertIsNone(opened.call_args.args[0].get_header('Authorization'))

    def test_unauthenticated_metadata_still_works_without_a_ci_credential(self):
        with patch.dict(probe.os.environ, {}, clear=True), patch.object(probe.urllib.request, 'build_opener') as build:
            build.return_value.open.return_value.geturl.return_value = probe.API
            probe.response(probe.API)
            self.assertIsNone(build.return_value.open.call_args.args[0].get_header('Authorization'))

    def test_real_redirect_transport_cannot_forward_the_ci_credential(self):
        observed = []
        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *args): pass
            def do_GET(self):
                observed.append((self.path, self.headers.get('Authorization')))
                self.send_response(302 if self.path == '/releases' else 200)
                if self.path == '/releases': self.send_header('Location', '/redirected')
                self.end_headers()
        server = http.server.HTTPServer(('127.0.0.1', 0), Handler)
        thread = threading.Thread(target=lambda: server.serve_forever(poll_interval=0.01), daemon=True)
        thread.start()
        try:
            url = 'http://127.0.0.1:' + str(server.server_port) + '/releases'
            # Known-bad ordinary urllib transport really forwards a regular
            # Authorization header. The same local receiver must see no second
            # request when the actual probe uses its no-redirect API transport.
            request = urllib.request.Request(url, headers={'Authorization': 'Bearer owned-fake-token'})
            with urllib.request.urlopen(request, timeout=2): pass
            self.assertEqual(observed, [('/releases', 'Bearer owned-fake-token'),
                                        ('/redirected', 'Bearer owned-fake-token')])
            observed.clear()
            with patch.object(probe, 'API', url), patch.dict(probe.os.environ, {'NIBOS_RELEASE_API_TOKEN': 'owned-fake-token'}):
                with self.assertRaisesRegex(RuntimeError, 'metadata redirect refused'):
                    probe.response(url)
            self.assertEqual(observed, [('/releases', 'Bearer owned-fake-token')])
        finally:
            server.shutdown(); server.server_close(); thread.join(timeout=2)
        self.assertFalse(thread.is_alive())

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
        with patch.dict(probe.os.environ, {'NIBOS_RELEASE_API_TOKEN': 'owned-fake-token'}), patch.object(probe.subprocess, 'run', return_value=subprocess.CompletedProcess([], 1, b'', b'image SHA-256 does not match SHA256SUMS')) as run:
            probe.inspect(Path('app'), Path('image'), Path('wrong-sums'), successful=False)
            self.assertEqual(run.call_args.args[0], ['app', '--inspect', 'image', 'wrong-sums'])
            self.assertNotIn('NIBOS_RELEASE_API_TOKEN', run.call_args.kwargs['env'])


if __name__ == '__main__':
    unittest.main()
