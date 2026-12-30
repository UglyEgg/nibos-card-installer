#!/usr/bin/env python3
"""Assemble matched hosted Rust/controller fixtures; never install or authorize."""
from pathlib import Path
import platform
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]
OUTPUT = ROOT / 'out/install-fixtures'


def build():
    if sys.platform != 'darwin':
        raise RuntimeError('installed Rust fixtures require native macOS tools')
    sys.path.insert(0, str(ROOT / 'tools'))
    from build_macos_bootstrap import assemble, inspect_dependencies, macho_arch
    controller = ROOT / 'crates/native-helper/target/debug/examples/macos-install-fixture'
    helper = ROOT / 'crates/native-helper/target/debug/nibos-card-helper'
    OUTPUT.mkdir(parents=True)  # Exclusive; a stale fixture is never reused.
    authorizer = OUTPUT / 'authorizer'
    subprocess.run(['/usr/bin/clang', '-Werror', '-mmacosx-version-min=13.0',
        str(ROOT / 'tools/native/macos_fixture_authorizer.c'), '-framework', 'Security',
        '-o', str(authorizer)], check=True, timeout=60)
    expected = {'x86_64': 0x1000007, 'arm64': 0x100000c}.get(platform.machine())
    if expected is None or any(macho_arch(path) != expected for path in (controller, helper, authorizer)):
        raise RuntimeError('Rust fixture executables do not match the native runner architecture')
    inspect_dependencies(authorizer)
    subprocess.run(['/usr/bin/codesign', '--force', '--sign', '-', '--options', 'runtime',
        '--identifier', 'io.github.uglyegg.nibos-card-installer.fixture-authorizer',
        str(authorizer)], check=True, timeout=60)
    subprocess.run(['/usr/bin/codesign', '--verify', '--strict', str(authorizer)], check=True, timeout=60)
    assemble(controller, helper, OUTPUT / 'nibos-card-installer.app', '0.1.0')


if __name__ == '__main__':
    build()
