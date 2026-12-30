#!/usr/bin/env python3
"""Verify current official images with the real app CLI and an independent XZ/SHA oracle.

Only temporary regular files are written. No discovery, helper, device or mounting command.
"""
import argparse
import hashlib
import json
import lzma
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import urllib.request

API = 'https://api.github.com/repos/abradburne/nibos/releases?per_page=10'
BASE = 'https://github.com/abradburne/nibos/releases/download/'
MAX_PACKED = 1024 * 1024 * 1024
MAX_RAW = 32 * 1024 * 1024 * 1024
CHUNK = 1024 * 1024


class ReleaseApiRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        raise RuntimeError('release metadata redirect refused')


def response(url):
    request = urllib.request.Request(url, headers={'User-Agent': 'nibos-card-installer-compatibility',
                                                  'Accept': 'application/vnd.github+json'})
    if url == API:
        # Workflow-provided read-only credential, never an ambient developer
        # token. Keep it on this exact metadata request, not asset/CDN requests.
        token = os.environ.get('NIBOS_RELEASE_API_TOKEN')
        if token:
            request.add_unredirected_header('Authorization', 'Bearer ' + token)
        result = urllib.request.build_opener(ReleaseApiRedirect()).open(request, timeout=30)
        if result.geturl() != API:
            result.close()
            raise RuntimeError('release metadata endpoint changed')
    else:
        result = urllib.request.urlopen(request, timeout=30)
    if not result.geturl().startswith('https://'):
        result.close()
        raise RuntimeError('download left HTTPS')
    return result


def metadata(url, limit):
    with response(url) as stream:
        data = stream.read(limit + 1)
    if len(data) > limit:
        raise RuntimeError('release metadata exceeds its bound')
    return data


def select(document):
    if not isinstance(document, list):
        raise ValueError('release API must return a list')
    for release in document:
        if release.get('draft') is not False:
            continue
        tag = release.get('tag_name', '')
        if not re.fullmatch(r'v[0-9]+\.[0-9]+\.[0-9]+(?:-[A-Za-z0-9][A-Za-z0-9.-]*)?', tag):
            raise ValueError('unexpected official release tag')
        names = [('dslot-' + tag[1:] + '-rg-ds-plus.img.xz', 'nibOS + DSlot'),
                 ('nibos-' + tag[1:] + '-rg-ds-plus.img.xz', 'plain nibOS'), ('SHA256SUMS', None)]
        found = []
        for name, label in names:
            matches = [a for a in release.get('assets', []) if a.get('name') == name]
            if len(matches) != 1:
                raise ValueError('current release lacks an unambiguous image/checksum pair')
            asset = matches[0]
            if (asset.get('browser_download_url') != BASE + tag + '/' + name
                    or type(asset.get('size')) is not int or not 0 < asset['size'] <= MAX_PACKED):
                raise ValueError('unexpected official asset location or size')
            found.append((asset, label))
        return tag, found
    raise ValueError('no published release found')


def expected_hash(contents, name):
    matches = []
    for line in contents.decode('utf-8').splitlines():
        match = re.fullmatch(r'([0-9a-fA-F]{64}) [ *](.+)', line)
        if match and match[2] == name:
            matches.append(match[1].lower())
    if len(matches) != 1:
        raise ValueError('missing or ambiguous official image checksum')
    return matches[0]


def download(asset, path, expected):
    digest, count = hashlib.sha256(), 0
    with response(asset['browser_download_url']) as stream, path.open('xb') as output:
        while chunk := stream.read(CHUNK):
            count += len(chunk)
            if count > asset['size']:
                raise RuntimeError('asset exceeded its reported size')
            output.write(chunk)
            digest.update(chunk)
    if count != asset['size'] or digest.hexdigest() != expected:
        raise RuntimeError('official asset download size or SHA-256 mismatch')


def independent_expansion(path):
    decoder = lzma.LZMADecompressor(format=lzma.FORMAT_XZ, memlimit=256 * 1024 * 1024)
    count, digest = 0, hashlib.sha256()
    with path.open('rb') as stream:
        while not decoder.eof:
            chunk = stream.read(CHUNK) if decoder.needs_input else b''
            if decoder.needs_input and not chunk:
                raise RuntimeError('truncated official XZ source')
            raw = decoder.decompress(chunk, max_length=CHUNK)
            count += len(raw)
            if count > MAX_RAW:
                raise RuntimeError('expanded image exceeds its bound')
            digest.update(raw)
        if decoder.unused_data or stream.read(1):
            raise RuntimeError('unexpected bytes after official XZ stream')
    return count, digest.hexdigest()


def inspect(binary, image, sums, successful=True):
    result = subprocess.run([str(binary), '--inspect', str(image), str(sums)],
                            capture_output=True, timeout=300,
                            env={key: value for key, value in os.environ.items()
                                 if key != 'NIBOS_RELEASE_API_TOKEN'})
    if len(result.stdout) > 16384 or len(result.stderr) > 16384:
        raise RuntimeError('inspection output exceeds its bound')
    if successful:
        if result.returncode:
            detail = result.stderr.decode('utf-8', errors='replace').replace(str(image.parent), '<fixture>')[-2048:]
            raise RuntimeError(f'current official image rejected by real CLI (status {result.returncode}): {detail}')
    elif (result.returncode == 0 or result.stdout
          or b'SHA-256 does not match' not in result.stderr):
        raise RuntimeError('known-bad checksum was not rejected at the checksum boundary')
    return result.stdout.decode('utf-8').strip()


def probe(binary, scratch_parent=None):
    # The caller selects an ordinary application executable, never a helper or
    # installation target. All data paths are owned by this regular-file fixture.
    if binary.is_symlink() or not binary.is_file():
        raise ValueError('build the real application executable first')
    tag, assets = select(json.loads(metadata(API, 2 * 1024 * 1024)))
    sums_asset = assets[-1][0]
    sums_bytes = metadata(sums_asset['browser_download_url'], 4 * 1024 * 1024)
    if len(sums_bytes) != sums_asset['size']:
        raise RuntimeError('checksum asset size changed during collection')
    observations = []
    with tempfile.TemporaryDirectory(prefix='nibos-current-release-', dir=scratch_parent) as temporary:
        root = Path(temporary)
        sums = root / 'SHA256SUMS'; sums.write_bytes(sums_bytes)
        for asset, label in assets[:-1]:
            name = asset['name']
            expected = expected_hash(sums_bytes, name)
            image = root / name
            print(json.dumps({'release': tag, 'image': name, 'compressed_sha256': expected,
                              'reported_bytes': asset['size']}), file=sys.stderr, flush=True)
            download(asset, image, expected)
            observed = inspect(binary, image, sums)
            match = re.fullmatch(re.escape(label + ' ' + tag[1:]) + r': ([0-9]+) expanded bytes, SHA-256 ([0-9a-f]{64})', observed)
            if not match:
                raise RuntimeError('application returned an unexpected image identity')
            count, digest = independent_expansion(image)
            if (count, digest) != (int(match[1]), match[2]):
                raise RuntimeError('independent expanded-byte oracle disagrees with application')
            bad = root / (name + '.wrong-sums')
            wrong = ('0' if expected[0] != '0' else '1') + expected[1:]
            bad.write_text(wrong + '  ' + name + '\n')
            inspect(binary, image, bad, successful=False)
            observations.append({'image': name, 'compressed_bytes': asset['size'],
                'compressed_sha256': expected, 'raw_bytes': count, 'raw_sha256': digest,
                'independent_expansion_matched': True, 'wrong_checksum_rejected': True})
    return {'commit': os.environ.get('GITHUB_SHA'), 'release': tag,
            'source': BASE + tag, 'images': observations, 'physical_device_opened': False,
            'helper_launched': False, 'hardware_qualified': False}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, required=True)
    parser.add_argument('--scratch-parent', type=Path, help='parent for an exclusively created temporary regular-file directory')
    args = parser.parse_args()
    print(json.dumps(probe(args.binary.absolute(), args.scratch_parent), sort_keys=True))


if __name__ == '__main__':
    main()
