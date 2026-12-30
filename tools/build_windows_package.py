#!/usr/bin/env python3
"""Build an unsigned development MSI without installing or launching the GUI/helper service."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import tomllib
import xml.etree.ElementTree as ET

ROOT = Path(__file__).resolve().parents[1]
NS = 'http://schemas.microsoft.com/wix/2006/wi'
UPGRADE = '3F787398-19DD-46F8-9AD6-ECC82750CB58'
ET.register_namespace('', NS)


def version_number(value):
    if not re.fullmatch(r'(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)', value):
        raise ValueError('MSI requires an explicit three-part numeric release version')
    parts = tuple(map(int, value.split('.')))
    if any(value > maximum for value, maximum in zip(parts, (255, 255, 65535))):
        raise ValueError('version exceeds Windows Installer limits')
    return value


def pe_x64(path):
    if path.is_symlink() or not path.is_file():
        raise ValueError('package inputs must be regular PE executables')
    with path.open('rb') as f:
        dos = f.read(64)
        if len(dos) != 64 or dos[:2] != b'MZ':
            raise ValueError('package input is not a PE executable')
        offset = struct.unpack_from('<I', dos, 60)[0]
        if not 64 <= offset <= 1024 * 1024:
            raise ValueError('invalid PE header offset')
        f.seek(offset)
        header = f.read(94)
    if (len(header) != 94 or header[:4] != b'PE\0\0'
            or struct.unpack_from('<H', header, 4)[0] != 0x8664
            or header[24:26] != b'\x0b\x02' or header[92:94] != b'\x02\x00'):
        raise ValueError('package inputs must be native x64 PE32+ GUI-subsystem executables')


def validate_identity(gui, helper, version):
    if (gui.get('version') != version or gui.get('os') != 'windows' or gui.get('arch') != 'x86_64'
            or gui.get('dev_self_helper') is not False or gui.get('crt_static') is not True):
        raise ValueError('GUI is not the matching isolated static-CRT Windows build')
    if (helper.get('version') != version or helper.get('kind') != 'nibos-native-helper'
            or helper.get('crt_static') is not True or helper.get('native_install_protocol') != 2):
        raise ValueError('helper is not the matching isolated static-CRT protocol build')


def source(version):
    """Fixed native Program Files layout consumed by InstalledHelper::open()."""
    version_number(version)
    def add(parent, tag, **attrs):
        return ET.SubElement(parent, '{' + NS + '}' + tag, attrs)
    root = ET.Element('{' + NS + '}Wix')
    product = add(root, 'Product', Id='*', Name='nibOS Card Installer', Language='1033',
                  Version=version, Manufacturer='nibOS Card Installer community', UpgradeCode=UPGRADE)
    add(product, 'Package', InstallerVersion='500', Compressed='yes', InstallScope='perMachine')
    add(product, 'MajorUpgrade', Schedule='afterInstallInitialize',
        DowngradeErrorMessage='A newer version of nibOS Card Installer is already installed.')
    # Also block a second differently identified MSI at the same version. Do not
    # silently downgrade/reinstall another development candidate with that version.
    upgrade = add(product, 'Upgrade', Id=UPGRADE)
    add(upgrade, 'UpgradeVersion', Minimum=version, Maximum=version,
        IncludeMinimum='yes', IncludeMaximum='yes', OnlyDetect='yes', Property='SAMEVERSIONFOUND')
    condition = add(product, 'Condition', Message='Uninstall the existing same-version development package first.')
    condition.text = 'Installed OR NOT SAMEVERSIONFOUND'
    condition = add(product, 'Condition', Message='This package requires 64-bit Windows.')
    condition.text = 'Installed OR VersionNT64'
    add(product, 'MediaTemplate', EmbedCab='yes')
    target = add(product, 'Directory', Id='TARGETDIR', Name='SourceDir')
    program_files = add(target, 'Directory', Id='ProgramFiles64Folder')
    installed = add(program_files, 'Directory', Id='INSTALLFOLDER', Name='nibOS Card Installer')
    programs = add(target, 'Directory', Id='ProgramMenuFolder')
    add(programs, 'Directory', Id='ApplicationProgramsFolder', Name='nibOS Card Installer')
    for name, identifier in [('nibos-card-installer.exe', 'Gui'), ('nibos-card-helper.exe', 'Helper'), ('LICENSE.txt', 'License')]:
        component = add(installed, 'Component', Id=identifier, Guid='*', Win64='yes')
        add(component, 'File', Id=identifier + 'File', Source='$(var.Payload)/' + name, KeyPath='yes')
    shortcut = add(installed, 'Component', Id='MenuShortcut', Guid='*', Win64='yes')
    add(shortcut, 'Shortcut', Id='ApplicationShortcut', Directory='ApplicationProgramsFolder',
        Name='nibOS Card Installer', Target='[#GuiFile]', WorkingDirectory='INSTALLFOLDER')
    add(shortcut, 'RemoveFolder', Id='RemoveMenu', Directory='ApplicationProgramsFolder', On='uninstall')
    add(shortcut, 'RegistryValue', Root='HKLM', Key='Software\\nibOS Card Installer',
        Name='StartMenuShortcut', Type='integer', Value='1', KeyPath='yes')
    feature = add(product, 'Feature', Id='Complete', Title='nibOS Card Installer', Level='1', Absent='disallow')
    for identifier in ('Gui', 'Helper', 'License', 'MenuShortcut'):
        add(feature, 'ComponentRef', Id=identifier)
    # No custom action, service registration, GUI launch, raw-device access or
    # ACL weakening. The native Program Files ACL is checked again by the app.
    return ET.tostring(root, encoding='utf-8', xml_declaration=True)


def probe(binary, argument):
    run = subprocess.run([str(binary), argument], capture_output=True, check=True, timeout=20)
    if len(run.stdout) > 16384 or len(run.stderr) > 16384:
        raise RuntimeError('package identity response exceeds its limit')
    return json.loads(run.stdout)


def validate_gui_manifest(contents):
    document = ET.fromstring(contents)
    levels = document.findall('.//{urn:schemas-microsoft-com:asm.v3}requestedExecutionLevel')
    if len(levels) != 1 or levels[0].attrib != {'level': 'asInvoker', 'uiAccess': 'false'}:
        raise ValueError('GUI must embed an explicit asInvoker, non-UIAccess manifest')


def inspect_gui_manifest(binary, directory, mt):
    destination = directory / 'gui.manifest'
    subprocess.run([str(mt), '-nologo', '-inputresource:' + str(binary) + ';#1',
                    '-out:' + str(destination)], check=True, timeout=30)
    if destination.stat().st_size > 16384:
        raise ValueError('GUI manifest exceeds its limit')
    validate_gui_manifest(destination.read_bytes())


def build(gui, helper, output, wix_bin, mt):
    if sys.platform != 'win32':
        raise RuntimeError('MSI assembly requires native Windows tools')
    version = version_number(tomllib.loads((ROOT / 'Cargo.toml').read_text())['package']['version'])
    output = output.absolute()
    if os.path.lexists(output):
        raise ValueError('choose a new package output directory; existing paths are never replaced')
    for executable in (gui, helper):
        pe_x64(executable)
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='.nibos-msi-', dir=output.parent) as temporary:
        staging = Path(temporary)
        payload = staging / 'payload'
        payload.mkdir()
        for original, name in ((gui, 'nibos-card-installer.exe'), (helper, 'nibos-card-helper.exe')):
            shutil.copyfile(original, payload / name)
        shutil.copyfile(ROOT / 'LICENSE', payload / 'LICENSE.txt')
        inspect_gui_manifest(payload / 'nibos-card-installer.exe', staging, mt)
        validate_identity(probe(payload / 'nibos-card-installer.exe', '--build-info'),
                          probe(payload / 'nibos-card-helper.exe', '--native-bootstrap-version'), version)
        (staging / 'installer.wxs').write_bytes(source(version))
        subprocess.run([str(wix_bin / 'candle.exe'), '-nologo', '-arch', 'x64',
                        '-dPayload=' + str(payload), '-out', str(staging / 'installer.wixobj'),
                        str(staging / 'installer.wxs')], check=True, timeout=120)
        published = staging / 'complete'
        published.mkdir()
        msi = published / ('nibos-card-installer-' + version + '-windows-x64.msi')
        subprocess.run([str(wix_bin / 'light.exe'), '-nologo', '-out', str(msi),
                        str(staging / 'installer.wixobj')], check=True, timeout=120)
        if not msi.is_file() or msi.stat().st_size < 4096:
            raise RuntimeError('MSI linker did not produce a complete package')
        # WiX may also emit a debug database; only the MSI and bounded report ship.
        for path in published.glob('*.wixpdb'):
            path.unlink()
        report = {'package': msi.name, 'sha256': hashlib.sha256(msi.read_bytes()).hexdigest(),
                  'version': version, 'signing': 'unsigned-development-only',
                  'installed_or_elevated': False, 'hardware_qualified': False,
                  'payload_sha256': {p.name: hashlib.sha256(p.read_bytes()).hexdigest() for p in payload.iterdir()}}
        (published / 'package.json').write_text(json.dumps(report, indent=2) + '\n')
        # On Windows rename refuses an existing destination, including an empty
        # directory created concurrently. No partial package is published.
        published.rename(output)
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--gui', type=Path, required=True)
    parser.add_argument('--helper', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--wix-bin', type=Path, required=True)
    parser.add_argument('--mt', type=Path, required=True)
    args = parser.parse_args()
    print(json.dumps(build(args.gui, args.helper, args.output, args.wix_bin, args.mt)))


if __name__ == '__main__':
    main()
