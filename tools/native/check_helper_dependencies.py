#!/usr/bin/env python3
"""Check the actual shipped helper dependency graph, without starting a helper."""
import json
from pathlib import Path
import subprocess

ROOT = Path(__file__).resolve().parents[2]

def main():
    result = subprocess.run([
        'cargo', 'tree', '--locked', '--manifest-path', 'crates/native-helper/Cargo.toml',
        '--edges', 'normal,build', '--prefix', 'none', '--format', '{p}'
    ], cwd=ROOT, check=True, capture_output=True, timeout=120)
    if len(result.stdout) > 1024 * 1024:
        raise RuntimeError('helper dependency observation exceeded bound')
    names = {line.split()[0] for line in result.stdout.decode().splitlines() if line.strip()}
    forbidden = {name for name in names if name.startswith('i-slint') or name in {
        'slint', 'slint-build', 'rfd', 'winit', 'fontique', 'fontconfig-sys', 'femtovg'
    }}
    if forbidden:
        raise RuntimeError('desktop dependencies entered native helper: ' + ', '.join(sorted(forbidden)))
    if 'nibos-card-installer' not in names:
        raise RuntimeError('helper is not using the shared installer core')
    print(json.dumps({'helper_uses_shared_core': True, 'desktop_dependencies_found': False,
                      'package_count': len(names), 'helper_started': False}))

if __name__ == '__main__':
    main()
