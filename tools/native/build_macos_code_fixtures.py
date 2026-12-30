#!/usr/bin/env python3
"""Build harmless signature-policy controls; no installation or authorization."""
from pathlib import Path
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]
OUTPUT = ROOT / 'out/code-fixtures'
IDENTIFIER = 'io.github.uglyegg.nibos-card-installer'


def build():
    if sys.platform != 'darwin':
        raise RuntimeError('signature fixtures require native macOS tools')
    OUTPUT.mkdir(parents=True)  # Never replace an existing fixture directory.
    for name, result in [('a.c', 0), ('b.c', 1)]:
        (OUTPUT / name).write_text(f'int main(void) {{ return {result}; }}\n')
    def run(*args):
        subprocess.run(list(map(str, args)), check=True, timeout=60)
    run('/usr/bin/clang', OUTPUT / 'a.c', '-o', OUTPUT / 'base')
    run('/usr/bin/clang', OUTPUT / 'b.c', '-o', OUTPUT / 'controller-other-version')
    for name in ('controller', 'helper', 'unsigned', 'wrong-id', 'no-runtime', 'entitled'):
        shutil.copyfile(OUTPUT / 'base', OUTPUT / name)
    for role, name in enumerate(('controller', 'helper')):
        run('/usr/bin/clang', '-fobjc-arc', '-fblocks', '-Werror', '-mmacosx-version-min=13.0',
            f'-DNIBOS_TEST_ROLE={role}', ROOT / 'src/platform/macos_namespace.m',
            ROOT / 'src/platform/macos_code.m', ROOT / 'src/platform/macos_service.m',
            ROOT / 'src/platform/macos_authorization.m',
            ROOT / 'tools/native/macos_code_role_main.m',
            '-framework', 'Foundation', '-framework', 'Security', '-framework', 'ServiceManagement', '-o', OUTPUT / name)
    run('/usr/bin/clang', '-fobjc-arc', '-fblocks', '-Werror', '-mmacosx-version-min=13.0',
        ROOT / 'tools/native/macos_peer_stranger.m', '-framework', 'Foundation', '-o', OUTPUT / 'peer-stranger')
    entitlements = OUTPUT / 'debug.plist'
    entitlements.write_text('<plist version="1.0"><dict><key>com.apple.security.get-task-allow</key><true/></dict></plist>\n')
    for name, identifier, options in [
        ('controller', IDENTIFIER, ['--options', 'runtime']),
        ('peer-stranger', IDENTIFIER, ['--options', 'runtime']),
        ('helper', IDENTIFIER + '.helper', ['--options', 'runtime']),
        ('controller-other-version', IDENTIFIER, ['--options', 'runtime']),
        ('wrong-id', 'unrelated', ['--options', 'runtime']),
        ('no-runtime', IDENTIFIER, []),
        ('entitled', IDENTIFIER, ['--options', 'runtime', '--entitlements', str(entitlements)]),
        ('unsigned', 'unrelated', []),
    ]:
        run('/usr/bin/codesign', '--force', '--sign', '-', '--identifier', identifier, *options, OUTPUT / name)
    # Apple Silicon linkers may supply an ad-hoc signature automatically.
    run('/usr/bin/codesign', '--remove-signature', OUTPUT / 'unsigned')
    sys.path.insert(0, str(ROOT / 'tools'))
    from build_macos_bootstrap import assemble
    assemble(OUTPUT / 'controller', OUTPUT / 'helper',
             OUTPUT / 'nibos-card-installer.app', '0.1.0')



if __name__ == '__main__':
    build()
