import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
import package_linux as packaging


@unittest.skipUnless(os.name == 'posix', 'owned fake builder uses a POSIX shebang')
class FlatpakBundleTests(unittest.TestCase):
    def invoke(self, root, output, fails=False):
        builder = root / 'flatpak'
        builder.write_text('#!' + sys.executable + '\n'
            'import pathlib,sys\n'
            'args=sys.argv[1:]\n'
            'assert args[0]=="build-bundle"\n'
            'assert args[3:]==["io.github.UglyEgg.NibosCardInstaller","master",'
            '"--runtime-repo=https://dl.flathub.org/repo/flathub.flatpakrepo"]\n'
            'with pathlib.Path(' + repr(str(root / 'calls')) + ').open("a") as stream: stream.write("called\\n")\n'
            'print("native builder progress, not JSON")\n'
            'pathlib.Path(args[2]).write_bytes(b"owned placeholder, not a Flatpak")\n'
            + ('raise SystemExit(3)\n' if fails else ''))
        builder.chmod(0o700)
        repo = root / 'repo'; repo.mkdir(exist_ok=True)
        env = os.environ | {'PATH': str(root) + os.pathsep + os.environ.get('PATH', '')}
        return subprocess.run([sys.executable, str(packaging.ROOT / 'tools/package_linux.py'),
            'flatpak-bundle', '--repo', str(repo), '--output', str(output)],
            env=env, capture_output=True, text=True, timeout=10)

    def test_real_cli_keeps_runtime_hint_report_and_exclusive_publication_contract(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory); output = root / 'owned.flatpak'
            result = self.invoke(root, output)
            self.assertEqual(result.returncode, 0, result.stderr)
            report = json.loads(result.stdout)
            self.assertEqual(report['sha256'], packaging.sha(output))
            self.assertEqual(report['runtime_repo'], packaging.FLATPAK_RUNTIME_REPO)
            self.assertFalse(report['installed'])
            self.assertFalse(report['hardware_qualified'])
            before = output.read_bytes()
            duplicate = self.invoke(root, output)
            self.assertNotEqual(duplicate.returncode, 0)
            self.assertEqual(output.read_bytes(), before)
            self.assertEqual((root / 'calls').read_text(), 'called\n')

    def test_failed_native_export_does_not_publish_its_partial_output(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory); output = root / 'owned.flatpak'
            result = self.invoke(root, output, fails=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(result.stdout, '')
            self.assertFalse(output.exists())
            self.assertEqual(list(root.glob('.flatpak-bundle-*')), [])

    def test_existing_dangling_link_is_rejected_before_builder_runs(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory); output = root / 'owned.flatpak'
            output.symlink_to(root / 'missing')
            result = self.invoke(root, output)
            self.assertNotEqual(result.returncode, 0)
            self.assertTrue(output.is_symlink())
            self.assertFalse((root / 'calls').exists())


if __name__ == '__main__':
    unittest.main()
