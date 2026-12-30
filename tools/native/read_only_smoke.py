#!/usr/bin/env python3
"""Hosted native metadata smoke check. No device opens, elevation or mutations."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

LIMIT = 4 * 1024 * 1024


def document(data):
    if len(data) > LIMIT:
        raise RuntimeError('metadata output exceeds smoke-test bound')
    result = json.loads(data)
    if not isinstance(result, dict):
        raise RuntimeError('metadata result is not an object')
    return result


def disabled_report(data, collection):
    value = document(data)
    if value.get('physical_operations_available') is not False:
        raise RuntimeError('diagnostic unexpectedly claims physical operations')
    if not isinstance(value.get(collection), list):
        raise RuntimeError('diagnostic lacks its expected collection')
    return len(value[collection])


def protected_system_report(data):
    value = document(data)
    count = value.get('protected_whole_disks')
    if (type(value.get('report_schema')) is not int or value.get('report_schema') != 1
            or type(value.get('critical_paths_observed')) is not int or value.get('critical_paths_observed') != 3
            or type(count) is not int or not 1 <= count <= 256
            or any(value.get(flag) is not False for flag in
                   ('physical_operations_available', 'raw_device_opened', 'host_identifiers_published'))):
        raise RuntimeError('invalid or unsafe system protection observation')
    return count


def disabled_desktop_inventory(devices, cards):
    if len(devices) > LIMIT or len(cards) > LIMIT:
        raise RuntimeError('desktop inventory exceeds smoke-test bound')
    rows = devices.decode('utf-8').splitlines()
    if cards.strip() or any('[Unavailable: ' not in row for row in rows):
        raise RuntimeError('native desktop inventory exposed a selectable target')
    return len(rows)


def main():
    if (sys.platform not in ('darwin', 'win32')
            or os.environ.get('GITHUB_ACTIONS') != 'true'
            or os.environ.get('RUNNER_ENVIRONMENT') != 'github-hosted'):
        raise RuntimeError('metadata smoke test requires a disposable hosted native runner')
    name = 'nibos-card-installer.exe' if sys.platform == 'win32' else 'nibos-card-installer'
    binary = Path(__file__).resolve().parents[2] / 'target/debug' / name

    def run(*args, structured=True):
        # Invoke only the fixed built application and explicit read-only commands.
        result = subprocess.run([str(binary), *map(str, args)],
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=150)
        if result.returncode:
            # Raw exports and provider diagnostics may contain host identifiers.
            raise RuntimeError(f'{args[0]} failed (status {result.returncode}, '
                               f'{len(result.stderr)} diagnostic bytes withheld)')
        if len(result.stdout) > LIMIT:
            raise RuntimeError("read-only command output exceeds smoke-test bound")
        if structured:
            document(result.stdout)
        return result.stdout

    with tempfile.TemporaryDirectory(prefix='nibos-native-metadata-') as directory:
        directory = Path(directory)
        desktop_entries = disabled_desktop_inventory(
            run('--list-devices', structured=False), run('--list-cards', structured=False))
        inventory = run('--native-inventory')
        (directory / 'inventory.json').write_bytes(inventory)
        entries = disabled_report(run('--inspect-native-inventory', directory / 'inventory.json'), 'entries')
        source = run('--native-topology-source')
        (directory / 'source.json').write_bytes(source)
        topology = run('--normalize-native-topology', directory / 'source.json')
        if document(topology).get('collection_complete') is not False:
            raise RuntimeError('metadata-only collector unexpectedly claims complete topology')
        (directory / 'topology.json').write_bytes(topology)
        media = disabled_report(run('--inspect-native-topology', directory / 'topology.json'), 'media')
        protected = protected_system_report(run('--native-system-protection')) if sys.platform == 'darwin' else None
    print(json.dumps({'platform': sys.platform, 'inventory_entries': entries,
                      'topology_roots': media, 'desktop_inventory_entries': desktop_entries,
                      'selectable_targets': False, 'physical_operations_available': False,
                      'raw_device_opened': False, 'host_identifiers_published': False,
                      'protected_system_whole_disks': protected}))


if __name__ == '__main__':
    main()
