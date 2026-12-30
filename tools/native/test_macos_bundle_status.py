#!/usr/bin/env python3
"""Challenge the real C bridge using only its owned, unregistered CI fixture bundle."""
import json
import os
from pathlib import Path
import plistlib
import subprocess
import sys
import uuid


def main():
    if (sys.platform != 'darwin' or os.environ.get('GITHUB_ACTIONS') != 'true'
            or os.environ.get('RUNNER_ENVIRONMENT') != 'github-hosted'):
        raise RuntimeError('bundle mutation tests require the owned hosted fixture')
    root = Path(__file__).resolve().parents[2]
    bundle = root / 'out/macos-provider-fixture/nibos-card-installer.app'
    binary = bundle / 'Contents/MacOS/nibos-card-installer'
    helper = bundle / 'Contents/MacOS/nibos-card-helper'
    plist = bundle / 'Contents/Library/LaunchDaemons/io.github.uglyegg.nibos-card-installer.helper.plist'
    original = plist.read_bytes()
    if plist.is_symlink() or helper.is_symlink() or not helper.is_file():
        raise RuntimeError('unexpected fixture resource ownership')

    def check(accepted):
        result = subprocess.run([str(binary)], capture_output=True, timeout=15)
        if len(result.stdout) > 4096:
            raise RuntimeError('oversized fixture observation')
        value = json.loads(result.stdout)
        code = value['status_code']
        if accepted:
            assert result.returncode == 0 and code in (0, 3), value
        else:
            assert result.returncode != 0 and code < 0, value
        assert value['registration_requested'] is False

    check(True)
    preflight = subprocess.run([str(binary), '--registration-preflight'], capture_output=True, check=True, timeout=15)
    observed = json.loads(preflight.stdout)
    assert observed['registration_preflight_code'] != 0 and observed['registration_requested'] is False
    replacements = [b'not a property list', b' ' * 4097]
    for field, value in [('BundleProgram', '../outside-helper'),
                         ('Label', 'other.service'),
                         ('EnvironmentVariables', {'OTHER': 'value'}),
                         ('ProgramArguments', ['nibos-card-helper', '--unexpected'])]:
        changed = plistlib.loads(original)
        changed[field] = value
        replacements.append(plistlib.dumps(changed))
    # A legacy bootstrap-only plist cannot silently pass as an operation bundle.
    changed = plistlib.loads(original)
    changed['ProgramArguments'] = ['nibos-card-helper', '--native-service']
    replacements.append(plistlib.dumps(changed))
    for data in replacements:
        try:
            plist.write_bytes(data)
            check(False)
        finally:
            plist.write_bytes(original)
    held = helper.with_name(helper.name + '-held-' + uuid.uuid4().hex)
    helper.rename(held)
    try:
        check(False)
        helper.symlink_to(held.name)
        try:
            check(False)
        finally:
            helper.unlink()
    finally:
        held.rename(helper)
    check(True)
    print(json.dumps({'invalid_resource_cases_rejected': len(replacements) + 2,
                      'baseline_restored': True, 'registration_requested': False}))


if __name__ == '__main__':
    main()
