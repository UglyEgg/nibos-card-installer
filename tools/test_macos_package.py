import unittest

import build_macos_package as package


class MacPackageTests(unittest.TestCase):
    def test_package_metadata_rejects_a_broader_destination_privilege_or_scripts(self):
        valid = f'<pkg-info identifier="{package.APP_ID}.application" auth="root" install-location="/{package.PROTECTED_APP.parent}"></pkg-info>'
        self.assertEqual(package.package_component(valid), package.PROTECTED_APP)
        for broken in (valid.replace('auth="root"', 'auth="none"'),
                       valid.replace(str(package.PROTECTED_APP.parent), 'Applications'),
                       valid.replace('.application"', '.other"'),
                       valid.replace('</pkg-info>', '<scripts/></pkg-info>')):
            with self.assertRaises(ValueError):
                package.package_component(broken)

    def test_development_package_rejects_enabled_backend_or_development_elevation(self):
        gui = dict(version='0.1.0', os='macos', arch='aarch64', dev_self_helper=False, physical_cards_available=False)
        helper = dict(kind='nibos-native-helper', version='0.1.0', native_install_protocol=2)
        package.validate_identity(gui, helper, '0.1.0', 'arm64')
        for changed in ({'dev_self_helper': True}, {'physical_cards_available': True}, {'arch': 'x86_64'}):
            with self.assertRaises(ValueError):
                package.validate_identity(gui | changed, helper, '0.1.0', 'arm64')
        with self.assertRaises(ValueError):
            package.validate_identity(gui, helper | {'native_install_protocol': None}, '0.1.0', 'arm64')

    def test_fixed_namespace_cannot_relocate_and_upgrades_replace_the_whole_bundle(self):
        policies = [*package.component_policy(package.PROTECTED_APP), *package.component_policy(package.LAUNCHER_APP)]
        self.assertEqual({p['RootRelativeBundlePath'] for p in policies}, {
            'nibos-card-installer.app', 'nibOS Card Installer.app'})
        for policy in policies:
            self.assertIs(policy['BundleIsRelocatable'], False)
            self.assertIs(policy['BundleHasStrictIdentifier'], True)
            self.assertIs(policy['BundleIsVersionChecked'], True)
            self.assertEqual(policy['BundleOverwriteAction'], 'upgrade')
            self.assertFalse(any('Script' in key for key in policy))
        launcher = (package.ROOT / 'tools/macos_launcher.c').read_text()
        self.assertIn('"/' + str(package.PROTECTED_APP) + '"', launcher)
        self.assertNotIn('system(', launcher)

    def test_operation_bundle_rejects_wrong_identity_version_or_bootstrap_configuration(self):
        info = dict(CFBundleIdentifier=package.APP_ID, CFBundleExecutable='nibos-card-installer',
                    CFBundleShortVersionString='0.1.0', LSMinimumSystemVersion='13.0')
        daemon = dict(Label=package.SERVICE_ID, BundleProgram='Contents/MacOS/nibos-card-helper',
                      ProgramArguments=['nibos-card-helper', '--native-operation-service'],
                      MachServices={package.SERVICE_ID: True}, ProcessType='Background')
        package.validate_bundle(info, daemon, '0.1.0')
        for change in ({'CFBundleIdentifier': 'other'}, {'CFBundleShortVersionString': '0.0.9'}):
            with self.assertRaises(ValueError):
                package.validate_bundle(info | change, daemon, '0.1.0')
        for change in ({'ProgramArguments': ['nibos-card-helper', '--native-service']},
                       {'BundleProgram': '../other'}, {'EnvironmentVariables': {'OTHER': 'value'}}):
            with self.assertRaises(ValueError):
                package.validate_bundle(info, daemon | change, '0.1.0')


if __name__ == '__main__':
    unittest.main()
