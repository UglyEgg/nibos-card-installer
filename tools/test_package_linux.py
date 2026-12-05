import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch
import xml.etree.ElementTree as ET
import package_linux as packaging


class PackagingTests(unittest.TestCase):
    def stage(self, directory, **changes):
        binary = directory / 'gui'
        helper = directory / 'helper'
        broker = directory / 'broker'
        broker.write_bytes(b'fixture broker, not executable')
        binary.write_bytes(b'fixture GUI, not executable')
        helper.write_bytes(b'fixture helper, not executable')
        info = {'os': 'linux', 'dev_self_helper': False, 'debug': False, 'protocol': '1'} | changes
        def run(args, **kwargs):
            output = '' if str(args[0]) == 'readelf' else (json.dumps(info) if args[-1] == '--build-info' else '1\n')
            return subprocess.CompletedProcess(args, 0, output, '')
        return binary, helper, broker, run

    def test_appdir_is_unprivileged_exclusive_and_records_exact_inputs(self):
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp)
            binary, helper, broker, run = self.stage(directory)
            output = directory / 'AppDir'
            with patch.object(packaging, 'run', side_effect=run):
                metadata = packaging.appdir(binary, helper, broker, output)
                self.assertEqual((output / 'usr/bin/nibos-card-installer').read_bytes(), binary.read_bytes())
                for name, digest in metadata['inputs'].items():
                    self.assertEqual(packaging.sha(output / name), digest)
                    self.assertEqual((output / name).stat().st_mode & 0o6000, 0)
                with self.assertRaises(FileExistsError): packaging.appdir(binary, helper, broker, output)
            self.assertNotIn('pkexec', (output / 'AppRun').read_text().split('exec ')[-1])
            self.assertTrue((output / 'AppRun').stat().st_mode & 0o111)

    def test_development_elevation_and_debug_release_are_rejected(self):
        for changes in [{'dev_self_helper': True}, {'debug': True}]:
            with tempfile.TemporaryDirectory() as tmp:
                directory = Path(tmp)
                binary, helper, broker, run = self.stage(directory, **changes)
                with patch.object(packaging, 'run', side_effect=run):
                    with self.assertRaises(ValueError): packaging.appdir(binary, helper, broker, directory / 'AppDir')
                self.assertFalse((directory / 'AppDir').exists())

    def test_builder_failure_publishes_no_appimage_and_preserves_stage(self):
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp)
            binary, helper, broker, run = self.stage(directory)
            stage = directory / 'AppDir'
            with patch.object(packaging, 'run', side_effect=run): packaging.appdir(binary, helper, broker, stage)
            before = (stage / 'packaging-inputs.json').read_bytes()
            with patch.object(packaging, 'run', side_effect=subprocess.CalledProcessError(1, 'fixture builder')):
                with self.assertRaises(subprocess.CalledProcessError):
                    packaging.image(stage, directory / 'linuxdeploy', directory / 'appimagetool', directory / 'output.AppImage', directory / 'runtime')
            self.assertFalse((directory / 'output.AppImage').exists())
            self.assertEqual((stage / 'packaging-inputs.json').read_bytes(), before)

    def test_flatpak_has_no_host_escape_or_raw_device_permission(self):
        manifest = json.loads((packaging.ROOT / f'packaging/flatpak/{packaging.APP_ID}.json').read_text())
        self.assertEqual(set(manifest['finish-args']), {'--socket=wayland', '--socket=fallback-x11', '--share=ipc', '--device=dri', '--share=network', '--talk-name=io.github.UglyEgg.NibosCardHost1'})
        self.assertTrue(any('--no-default-features' in line for line in manifest['modules'][-1]['build-commands']))

    def test_polkit_is_fixed_helper_admin_only_and_not_retained(self):
        root = ET.parse(packaging.ROOT / f'packaging/host/{packaging.APP_ID}.policy').getroot()
        self.assertEqual(len(root.findall('action')), 1)
        action = root.find('action')
        self.assertEqual(action.findtext('defaults/allow_active'), 'auth_admin')
        self.assertEqual(action.findtext('defaults/allow_any'), 'no')
        self.assertEqual(action.findtext('defaults/allow_inactive'), 'no')
        self.assertEqual({node.attrib['key']: node.text for node in action.findall('annotate')},
                         {'org.freedesktop.policykit.exec.path': '/usr/local/libexec/nibos-card-helper'})


if __name__ == '__main__': unittest.main()
