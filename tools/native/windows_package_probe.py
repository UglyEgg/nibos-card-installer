#!/usr/bin/env python3
"""Approved, fixed-path MSI install/remove on a disposable hosted Windows VM. No media I/O."""
import argparse
import ctypes as C
from ctypes import wintypes as W
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tomllib
import uuid

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'tools'))
import build_windows_package as package


def digest(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def command(*args, timeout=30):
    result = subprocess.run(list(map(str, args)), capture_output=True, timeout=timeout)
    if result.returncode or len(result.stdout) > 65536 or len(result.stderr) > 65536:
        raise RuntimeError('owned package observation failed or exceeded its bound')
    return result


def guard():
    if (sys.platform != 'win32' or C.sizeof(C.c_void_p) != 8
            or os.environ.get('GITHUB_ACTIONS') != 'true'
            or os.environ.get('RUNNER_ENVIRONMENT') != 'github-hosted'):
        raise RuntimeError('requires the separately approved disposable Windows x64 runner')
    shell = C.WinDLL('shell32', use_last_error=True)
    shell.IsUserAnAdmin.restype = W.BOOL
    if not shell.IsUserAnAdmin():
        raise RuntimeError('requires the disposable runner administrator; never requests elevation')


class Native:
    def __init__(self):
        self.msi = C.WinDLL('msi', use_last_error=True)
        signatures = {
            'MsiEnumRelatedProductsW': ([W.LPCWSTR, W.DWORD, W.DWORD, W.LPWSTR], W.UINT),
            'MsiQueryProductStateW': ([W.LPCWSTR], C.c_int),
            'MsiOpenDatabaseW': ([W.LPCWSTR, W.LPCWSTR, C.POINTER(W.UINT)], W.UINT),
            'MsiDatabaseOpenViewW': ([W.UINT, W.LPCWSTR, C.POINTER(W.UINT)], W.UINT),
            'MsiViewExecute': ([W.UINT, W.UINT], W.UINT),
            'MsiViewFetch': ([W.UINT, C.POINTER(W.UINT)], W.UINT),
            'MsiRecordGetStringW': ([W.UINT, W.UINT, W.LPWSTR, C.POINTER(W.DWORD)], W.UINT),
            'MsiCloseHandle': ([W.UINT], W.UINT),
            'MsiGetShortcutTargetW': ([W.LPCWSTR, W.LPWSTR, W.LPWSTR, W.LPWSTR], W.UINT),
            'MsiGetComponentPathW': ([W.LPCWSTR, W.LPCWSTR, W.LPWSTR, C.POINTER(W.DWORD)], C.c_int),
        }
        for name, (args, result) in signatures.items():
            function = getattr(self.msi, name)
            function.argtypes, function.restype = args, result

    def related_absent(self):
        code = C.create_unicode_buffer(39)
        status = self.msi.MsiEnumRelatedProductsW('{' + package.UPGRADE + '}', 0, 0, code)
        if status != 259:  # ERROR_NO_MORE_ITEMS; any installed family member is preserved.
            raise RuntimeError('cannot establish absence of the installed MSI family')

    def property(self, path, name):
        if name not in {'ProductCode', 'UpgradeCode', 'ProductVersion'}:
            raise ValueError('only fixed read-only MSI properties may be queried')
        database, view, record = W.UINT(), W.UINT(), W.UINT()
        try:
            # A null persist argument opens the database read-only; no install session.
            if self.msi.MsiOpenDatabaseW(str(path), None, C.byref(database)):
                raise RuntimeError('cannot open candidate MSI read-only')
            query = "SELECT `Value` FROM `Property` WHERE `Property`='" + name + "'"
            if (self.msi.MsiDatabaseOpenViewW(database, query, C.byref(view))
                    or self.msi.MsiViewExecute(view, 0)
                    or self.msi.MsiViewFetch(view, C.byref(record))):
                raise RuntimeError('cannot query candidate MSI property')
            value, length = C.create_unicode_buffer(128), W.DWORD(128)
            if self.msi.MsiRecordGetStringW(record, 1, value, C.byref(length)):
                raise RuntimeError('invalid or oversized MSI property')
            return value.value
        finally:
            for handle in (record, view, database):
                if handle.value:
                    self.msi.MsiCloseHandle(handle)

    def shortcut(self, path, product_code, gui):
        product, feature, component = (C.create_unicode_buffer(39) for _ in range(3))
        if (self.msi.MsiGetShortcutTargetW(str(path), product, feature, component)
                or product.value.upper() != product_code.upper() or feature.value != 'Complete'):
            raise RuntimeError('Start menu shortcut does not belong to this MSI entry point')
        target, length = C.create_unicode_buffer(32768), W.DWORD(32768)
        if (self.msi.MsiGetComponentPathW(product.value, component.value, target, C.byref(length)) != 3
                or Path(target.value) != gui):  # INSTALLSTATE_LOCAL
            raise RuntimeError('advertised shortcut does not resolve to the installed GUI')


def known_folder(value):
    shell, ole = C.WinDLL('shell32'), C.WinDLL('ole32')
    class Guid(C.Structure):
        _fields_ = [('bytes', C.c_ubyte * 16)]
    identifier = Guid((C.c_ubyte * 16).from_buffer_copy(uuid.UUID(value).bytes_le))
    pointer = C.c_void_p()
    shell.SHGetKnownFolderPath.argtypes = [C.POINTER(Guid), W.DWORD, C.c_void_p, C.POINTER(C.c_void_p)]
    shell.SHGetKnownFolderPath.restype = C.c_int32
    ole.CoTaskMemFree.argtypes = [C.c_void_p]
    ole.CoTaskMemFree.restype = None
    try:
        if shell.SHGetKnownFolderPath(C.byref(identifier), 0, None, C.byref(pointer)) or not pointer:
            raise RuntimeError('cannot resolve the native install directory')
        return Path(C.wstring_at(pointer))
    finally:
        ole.CoTaskMemFree(pointer)


def inventory(directory, menu, hashes):
    """Before native uninstall, reject changed, missing, extra or aliased payloads."""
    expected = {directory: None, menu: None, menu / 'nibOS Card Installer.lnk': None}
    expected.update({directory / name: value for name, value in hashes.items()})
    actual = set()
    for root in (directory, menu):
        actual.add(root)
        actual.update(root.rglob('*'))
    if actual != expected.keys():
        raise RuntimeError('foreign or missing installed payload; refuse cleanup')
    identities = {}
    for path, value in expected.items():
        data = path.lstat()
        if (path.is_symlink() or getattr(data, 'st_file_attributes', 0) & 0x400
                or (not path.is_dir() and data.st_nlink != 1)
                or (not path.is_dir() and not path.is_file())):
            raise RuntimeError('aliased or unsupported installed object; refuse cleanup')
        if value is not None and (not path.is_file() or digest(path) != value):
            raise RuntimeError('installed payload changed; refuse cleanup')
        identities[path] = (data.st_dev, data.st_ino)
    return identities


def transaction(msiexec, operation, subject, log):
    # A timed-out client does not prove that Windows Installer stopped. The caller
    # must not race it with uninstall, kill the service or retry the install.
    try:
        result = subprocess.run([str(msiexec), operation, str(subject), '/qn', '/norestart',
                                 'REBOOT=ReallySuppress', '/L*v', str(log)],
                                capture_output=True, timeout=180)
    except subprocess.TimeoutExpired as error:
        raise RuntimeError('MSI transaction completion unknown; no concurrent cleanup') from error
    if result.returncode < 0 or result.returncode >= 0x80000000:
        raise RuntimeError('MSI transaction completion unknown; no concurrent cleanup')
    return result.returncode



class OwnedInstaller:
    """One known-completion bit covers every mutation, including repair/peer refusal."""
    def __init__(self, executable):
        self.executable = executable
        self.completed = False

    def run(self, operation, subject, log):
        self.completed = False
        status = transaction(self.executable, operation, subject, log)
        self.completed = True
        return status


class OwnedGui:
    """An unknown worker/child outcome prohibits removing its installed image."""
    def __init__(self):
        self.settled = True

    def observe(self):
        self.settled = False
        worker = ROOT / 'tools/native-worker/target/debug/nibos-native-io-worker.exe'
        result = subprocess.run([str(worker), '--ci-installed-gui-window'],
                                capture_output=True, timeout=75)
        if len(result.stdout) > 16384 or len(result.stderr) > 16384:
            raise RuntimeError('GUI observer output exceeded its bound; cleanup state unknown')
        report = json.loads(result.stdout)
        # Only this exact bounded worker report may establish that no child remains.
        expected = {'success', 'children_settled', 'normal_user_token_verified', 'visible_window_station_verified',
                    'cli_no_window_rejected', 'stable_visible_window', 'event_loop_responded',
                    'normal_close_exit_zero', 'width', 'height', 'error',
                    'physical_device_opened', 'standard_user_consent_qualified',
                    'pixels_or_interaction_qualified'}
        if (not isinstance(report, dict) or set(report) != expected
                or any(type(report[name]) is not bool for name in expected - {'width', 'height', 'error'})
                or any(report[name] is not False for name in
                       ('physical_device_opened', 'standard_user_consent_qualified', 'pixels_or_interaction_qualified'))):
            raise RuntimeError('invalid GUI observer report; cleanup state unknown')
        self.settled = report['children_settled']
        if (result.returncode or report['error'] is not None
                or not all(report[name] for name in
                           ('success', 'children_settled', 'normal_user_token_verified', 'visible_window_station_verified',
                            'cli_no_window_rejected', 'stable_visible_window',
                            'event_loop_responded', 'normal_close_exit_zero'))
                or type(report['width']) is not int or type(report['height']) is not int
                or not (700 <= report['width'] <= 8192 and 620 <= report['height'] <= 8192)):
            error = report['error'] if isinstance(report['error'], str) else 'incomplete observation'
            raise RuntimeError('owned GUI startup was not qualified: ' + error[:512]
                               + '; observation=' + json.dumps(report, sort_keys=True)[:2048])
        return report


def package_input(directory, native, hashes, version):
    report_path = directory / 'package.json'
    if directory.is_symlink() or report_path.is_symlink() or report_path.stat().st_size > 16384:
        raise RuntimeError('unexpected owned package report')
    report = json.loads(report_path.read_text())
    filename = 'nibos-card-installer-' + version + '-windows-x64.msi'
    msi = directory / filename
    if (msi.is_symlink() or report.get('package') != filename or report.get('sha256') != digest(msi)
            or report.get('payload_sha256') != hashes or report.get('version') != version
            or report.get('installed_or_elevated') is not False or report.get('hardware_qualified') is not False):
        raise RuntimeError('package does not match the current candidate and unqualified build report')
    code = native.property(msi, 'ProductCode')
    if (not re.fullmatch(r'\{[0-9A-Fa-f]{8}(?:-[0-9A-Fa-f]{4}){3}-[0-9A-Fa-f]{12}\}', code)
            or native.property(msi, 'UpgradeCode').upper() != '{' + package.UPGRADE + '}'
            or native.property(msi, 'ProductVersion') != version
            or native.msi.MsiQueryProductStateW(code) != -1):
        raise RuntimeError('unexpected or already installed MSI identity')
    return msi, code


def observe_installed(native, directory, menu, hashes, version, code):
    identities = inventory(directory, menu, hashes)
    gui = directory / 'nibos-card-installer.exe'
    info = json.loads(command(gui, '--build-info').stdout)
    package.validate_identity(info,
        json.loads(command(directory / 'nibos-card-helper.exe', '--native-bootstrap-version').stdout), version)
    if info.get('physical_cards_available') is not False:
        raise RuntimeError('this package fixture expects the gated native GUI')
    native.shortcut(menu / 'nibOS Card Installer.lnk', code, gui)
    worker = ROOT / 'tools/native-worker/target/debug/nibos-native-io-worker.exe'
    trust = json.loads(command(worker, '--installed-helper-trust').stdout)
    if trust != {'installed_helper_identity_verified': True, 'helper_launched': False,
                 'physical_operations_available': False}:
        raise RuntimeError('invalid installed helper trust observation')
    if inventory(directory, menu, hashes) != identities:
        raise RuntimeError('installed payload identity changed during observations')
    return identities


def same_version_refusal(status, log):
    if log.is_symlink() or log.stat().st_size > 2 * 1024 * 1024:
        raise RuntimeError('unexpected peer installer log')
    data = log.read_bytes()
    text = data.decode('utf-16' if data.startswith((b'\xff\xfe', b'\xfe\xff')) else 'utf-8')
    # An unrelated MSI error is not proof of the same-version launch condition.
    if status != 1603 or 'Uninstall the existing same-version development package first.' not in text:
        raise RuntimeError('peer was not rejected by the expected same-version condition')


def probe():
    guard()  # Must precede all native queries and mutations.
    native = Native()
    directory = known_folder('905e63b6-c1bf-494e-b29c-65b732d3d21a') / 'nibOS Card Installer'
    menu = known_folder('0139d44e-6afe-49f2-8690-3dafcae6ffb8') / 'nibOS Card Installer'
    if any(os.path.lexists(path) for path in (directory, menu)):
        raise RuntimeError('preserve an existing application or Start menu directory')
    native.related_absent()
    inputs = ROOT / 'out/windows-package'
    version = package.version_number(tomllib.loads((ROOT / 'Cargo.toml').read_text())['package']['version'])
    hashes = {name: digest(path) for name, path in {
        'nibos-card-installer.exe': ROOT / 'target/x86_64-pc-windows-msvc/release/nibos-card-installer.exe',
        'nibos-card-helper.exe': ROOT / 'crates/native-helper/target/x86_64-pc-windows-msvc/release/nibos-card-helper.exe',
        'LICENSE.txt': ROOT / 'LICENSE',
    }.items()}
    msi, code = package_input(inputs, native, hashes, version)
    peer, peer_code = package_input(ROOT / 'out/windows-package-peer', native, hashes, version)
    if code.upper() == peer_code.upper():
        raise RuntimeError('same-version control requires a different MSI product identity')
    # Fixed system tool resolved by the kernel, not PATH or caller-selected input.
    kernel = C.WinDLL('kernel32')
    kernel.GetSystemDirectoryW.argtypes = [W.LPWSTR, W.UINT]
    kernel.GetSystemDirectoryW.restype = W.UINT
    buffer = C.create_unicode_buffer(32768)
    length = kernel.GetSystemDirectoryW(buffer, len(buffer))
    if not 0 < length < len(buffer):
        raise RuntimeError('cannot resolve Windows Installer executable')
    msiexec = Path(buffer.value) / 'msiexec.exe'
    installer = OwnedInstaller(msiexec)
    gui = OwnedGui()
    failures = []
    try:
        status = installer.run('/i', msi, inputs / 'install.log')
        if status or native.msi.MsiQueryProductStateW(code) != 5:  # INSTALLSTATE_DEFAULT
            raise RuntimeError(f'owned MSI installation did not complete successfully ({status})')
        identities = observe_installed(native, directory, menu, hashes, version, code)
        gui_startup = gui.observe()
        peer_log = inputs / 'same-version-refusal.log'
        status = installer.run('/i', peer, peer_log)
        same_version_refusal(status, peer_log)
        if (native.msi.MsiQueryProductStateW(peer_code) != -1
                or native.msi.MsiQueryProductStateW(code) != 5
                or inventory(directory, menu, hashes) != identities):
            raise RuntimeError('same-version refusal changed the existing installation')
        # The only deliberate damage is this verified owned license component,
        # never a helper executable, shared ancestor, user file or device.
        license_file = directory / 'LICENSE.txt'
        if (license_file.lstat().st_dev, license_file.lstat().st_ino) != identities[license_file]:
            raise RuntimeError('owned license identity changed before repair control')
        license_file.unlink()
        if installer.run('/fomus', code, inputs / 'repair.log') or native.msi.MsiQueryProductStateW(code) != 5:
            raise RuntimeError('native MSI repair did not complete')
        observe_installed(native, directory, menu, hashes, version, code)
    except Exception as error:
        failures.append(error)
    finally:
        if installer.completed and gui.settled:
            try:
                if native.msi.MsiQueryProductStateW(peer_code) != -1:
                    raise RuntimeError('peer registration is ambiguous; refuse cleanup')
                state = native.msi.MsiQueryProductStateW(code)
                if state == 5:
                    inventory(directory, menu, hashes)
                    native.shortcut(menu / 'nibOS Card Installer.lnk', code,
                                    directory / 'nibos-card-installer.exe')
                    if installer.run('/x', code, inputs / 'uninstall.log'):
                        raise RuntimeError('owned MSI uninstall failed')
                elif state != -1:
                    raise RuntimeError('unknown MSI install state; refuse cleanup')
                native.related_absent()
                if any(os.path.lexists(path) for path in (directory, menu)):
                    raise RuntimeError('owned MSI left payload behind; no recursive cleanup attempted')
            except Exception as error:
                failures.append(error)
        elif not gui.settled:
            failures.append(RuntimeError('GUI child completion unknown; refuse concurrent uninstall'))
    if failures:
        raise ExceptionGroup('owned Windows package lifecycle failed', failures)
    return {'commit': os.environ.get('GITHUB_SHA'), 'package_sha256': digest(msi),
            'peer_package_sha256': digest(peer),
            'installed_payload_verified': True, 'installed_helper_trust_verified': True,
            'advertised_shortcut_target_verified': True, 'uninstall_verified': True,
            'same_version_peer_refused': True, 'missing_license_repaired': True,
            'installed_gui_startup': gui_startup,
            'standard_user_consent_qualified': False, 'shortcut_launch_qualified': False,
            'upgrade_rollback_qualified': False, 'physical_device_opened': False,
            'hardware_qualified': False}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--run-owned-package-fixture', action='store_true', required=True)
    parser.add_argument('--confirm-disposable-host', action='store_true', required=True)
    parser.parse_args()
    print(json.dumps(probe(), sort_keys=True))


if __name__ == '__main__':
    main()
