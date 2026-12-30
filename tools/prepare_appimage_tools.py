#!/usr/bin/env python3
"""Prepare pinned build tools only on a disposable hosted Linux x64 runner. No host install."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import tempfile
import urllib.request

ROOT = Path(__file__).resolve().parents[1]
DESTINATION = ROOT / 'out/linux-appimage-tools'
ORIGINS = {'linuxdeploy': ('linuxdeploy/linuxdeploy', 'linuxdeploy-x86_64.AppImage', 'appimage'),
           'appimagetool': ('AppImage/appimagetool', 'appimagetool-x86_64.AppImage', 'appimage'),
           'runtime': ('AppImage/type2-runtime', 'runtime-x86_64', 'runtime')}


def guard():
    if (sys.platform != 'linux' or platform.machine() != 'x86_64' or os.geteuid() == 0
            or os.environ.get('GITHUB_ACTIONS') != 'true'
            or os.environ.get('RUNNER_ENVIRONMENT') != 'github-hosted'):
        raise RuntimeError('requires an unprivileged disposable hosted Linux x64 runner')


def validate(document):
    tools = document.get('tools')
    if not isinstance(tools, dict) or tools.keys() != ORIGINS.keys():
        raise ValueError('require exactly the three pinned AppImage build inputs')
    for name, (repository, filename, kind) in ORIGINS.items():
        value = tools[name]
        prefix = 'https://github.com/' + repository + '/releases/download/'
        url = value.get('url', '')
        if (not url.startswith(prefix) or not url.endswith('/' + filename)
                or not re.fullmatch(r'[A-Za-z0-9._-]+', url[len(prefix):-(len(filename) + 1)])
                or '/continuous/' in url or value.get('kind') != kind
                or not re.fullmatch(r'[0-9a-f]{64}', value.get('sha256', ''))
                or type(value.get('size')) is not int or not 0 < value['size'] <= 64 * 1024 * 1024):
            raise ValueError('unexpected tool origin, mutable tag, size or checksum')
    return tools


def download(value, path):
    request = urllib.request.Request(value['url'], headers={'User-Agent': 'nibos-card-installer-packaging'})
    digest, count = hashlib.sha256(), 0
    with urllib.request.urlopen(request, timeout=30) as stream, path.open('xb') as output:
        if not stream.geturl().startswith('https://'):
            raise RuntimeError('build-tool download left HTTPS')
        while chunk := stream.read(1024 * 1024):
            count += len(chunk)
            if count > value['size']:
                raise RuntimeError('build-tool download exceeded pinned size')
            output.write(chunk); digest.update(chunk)
    if count != value['size'] or digest.hexdigest() != value['sha256']:
        raise RuntimeError('build-tool bytes do not match the pinned release')


def prepare():
    guard()  # Before network access, executable permissions or third-party code.
    tools = validate(json.loads((ROOT / 'packaging/appimage/build-tools.json').read_text()))
    output = DESTINATION
    if os.path.lexists(output):
        raise ValueError('preserve the existing build-tool directory')
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='.appimage-tools-', dir=output.parent) as temporary:
        stage = Path(temporary)
        entries = {}
        for name, value in tools.items():
            directory = stage / name; directory.mkdir()
            archive = directory / 'input'
            download(value, archive)  # Full hash/size verification BEFORE chmod/exec.
            archive.chmod(0o755)
            if value['kind'] == 'appimage':
                result = subprocess.run([str(archive), '--appimage-extract'], cwd=directory,
                                        capture_output=True, timeout=120)
                if result.returncode or len(result.stdout) > 1024 * 1024 or len(result.stderr) > 65536:
                    raise RuntimeError('verified tool extraction failed')
                bundle = directory / 'squashfs-root'
                entry = bundle / 'AppRun'
                if not entry.resolve(strict=True).is_relative_to(bundle) or not entry.is_file():
                    raise RuntimeError('tool entry point escaped its owned extraction')
                entries[name] = str(entry.relative_to(stage))
            else:
                entries[name] = str(archive.relative_to(stage))
        (stage / 'verified-inputs.json').write_text(json.dumps({'tools': tools, 'entries': entries}, indent=2) + '\n')
        output.mkdir()  # Exclusive publication; do not replace a prior directory/alias.
        try:
            for item in stage.iterdir():
                shutil.move(str(item), output / item.name)
        except BaseException:
            shutil.rmtree(output)
            raise
    return {'directory': str(output), 'tools_installed_on_host': False, 'entries': entries}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--prepare-hosted-tools', action='store_true', required=True)
    args = parser.parse_args()
    print(json.dumps(prepare(), sort_keys=True))


if __name__ == '__main__':
    main()
