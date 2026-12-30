from pathlib import Path
import struct
import tempfile
import unittest
import xml.etree.ElementTree as ET

import build_windows_package as package


class WindowsPackageTests(unittest.TestCase):
    def test_layout_preserves_trust_boundary_and_has_no_executing_actions(self):
        document = ET.fromstring(package.source('0.1.0'))
        ns = {'w': package.NS}
        product = document.find('w:Product', ns)
        self.assertEqual(product.attrib['UpgradeCode'], package.UPGRADE)
        self.assertEqual(product.find('w:Package', ns).attrib['InstallScope'], 'perMachine')
        folder = product.find(".//w:Directory[@Id='ProgramFiles64Folder']/w:Directory", ns)
        self.assertEqual(folder.attrib['Name'], 'nibOS Card Installer')
        self.assertEqual({p.attrib['Source'] for p in folder.findall('w:Component/w:File', ns)},
                         {'$(var.Payload)/nibos-card-installer.exe', '$(var.Payload)/nibos-card-helper.exe',
                          '$(var.Payload)/LICENSE.txt'})
        self.assertEqual(product.find('w:MajorUpgrade', ns).attrib['Schedule'], 'afterInstallInitialize')
        self.assertTrue(product.find("w:Upgrade/w:UpgradeVersion[@Property='SAMEVERSIONFOUND']", ns) is not None)
        for tag in ('CustomAction', 'ServiceInstall', 'ServiceControl', 'Permission', 'PermissionEx'):
            self.assertEqual(document.findall('.//w:' + tag, ns), [])
        shortcut = product.find(".//w:File[@Id='GuiFile']/w:Shortcut", ns)
        self.assertEqual(shortcut.attrib['Advertise'], 'yes')
        self.assertNotIn('Target', shortcut.attrib)
        self.assertEqual(document.findall('.//w:RegistryValue', ns), [])

    def test_numeric_versions_fail_closed_instead_of_silently_truncating(self):
        self.assertEqual(package.version_number('255.255.65535'), '255.255.65535')
        for value in ('0.1.0-beta1', '0.1.0.1', '01.1.0', '256.0.0', '0.256.0', '0.0.65536', 'a&b'):
            with self.subTest(value=value), self.assertRaises(ValueError):
                package.source(value)

    def test_native_pe_architecture_rejects_other_architectures_and_truncation(self):
        with tempfile.TemporaryDirectory() as directory:
            binary = Path(directory) / 'fixture.exe'
            valid = bytearray(158)
            valid[:2] = b'MZ'
            struct.pack_into('<I', valid, 60, 64)
            valid[64:68] = b'PE\0\0'
            struct.pack_into('<H', valid, 68, 0x8664)
            valid[88:90] = b'\x0b\x02'
            valid[156:158] = b'\x02\x00'
            binary.write_bytes(valid)
            package.pe_x64(binary)
            for bad in (valid[:157], b'not a PE', valid[:68] + b'\x64\xaa' + valid[70:],
                        valid[:156] + b'\x03\x00'):
                binary.write_bytes(bad)
                with self.assertRaises(ValueError):
                    package.pe_x64(binary)

    def test_manifest_rejects_missing_duplicate_or_elevated_gui(self):
        def manifest(level):
            return '<assembly xmlns="urn:schemas-microsoft-com:asm.v1"><trustInfo xmlns="urn:schemas-microsoft-com:asm.v3"><security><requestedPrivileges>' + level + '</requestedPrivileges></security></trustInfo></assembly>'
        valid = '<requestedExecutionLevel level="asInvoker" uiAccess="false"/>'
        package.validate_gui_manifest(manifest(valid))
        for level in ('', valid + valid, valid.replace('asInvoker', 'requireAdministrator'), valid.replace('false', 'true')):
            with self.assertRaises(ValueError):
                package.validate_gui_manifest(manifest(level))

    def test_identity_rejects_dynamic_crt_development_helper_and_version_mismatch(self):
        gui = dict(version='0.1.0', os='windows', arch='x86_64', dev_self_helper=False, crt_static=True)
        helper = dict(version='0.1.0', kind='nibos-native-helper', crt_static=True, native_install_protocol=2)
        package.validate_identity(gui, helper, '0.1.0')
        for changes in ({'crt_static': False}, {'dev_self_helper': True}, {'arch': 'aarch64'}, {'version': '0.2.0'}):
            with self.assertRaises(ValueError):
                package.validate_identity(gui | changes, helper, '0.1.0')
        for changes in ({'crt_static': False}, {'version': '0.2.0'}, {'native_install_protocol': None}):
            with self.assertRaises(ValueError):
                package.validate_identity(gui, helper | changes, '0.1.0')


if __name__ == '__main__':
    unittest.main()
