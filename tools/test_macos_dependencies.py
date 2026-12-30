from pathlib import Path
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import build_macos_bootstrap as bundle


class MacDependencyTests(unittest.TestCase):
    def inspect(self, dependencies):
        binary = Path('/fixture/controller')
        lines = [str(binary) + ':', *['\t' + value + ' (compatibility version 1.0.0, current version 1.0.0)' for value in dependencies]]
        with patch.object(bundle.subprocess, 'run', return_value=SimpleNamespace(stdout='\n'.join(lines), stderr='')):
            bundle.inspect_dependencies(binary)

    def test_system_dependencies_are_allowed(self):
        self.inspect(['/usr/lib/libSystem.B.dylib', '/System/Library/Frameworks/Foundation.framework/Versions/C/Foundation'])

    def test_development_loader_relative_and_traversing_paths_are_rejected(self):
        for value in ['/opt/homebrew/opt/xz/lib/liblzma.5.dylib', '/usr/local/lib/liblzma.dylib', '@rpath/liblzma.dylib', 'relative.dylib', '/usr/lib/../../home/other.dylib']:
            with self.subTest(value=value), self.assertRaises(RuntimeError):
                self.inspect([value])

    def test_unknown_or_oversized_reports_are_rejected(self):
        for output in ['', '/fixture/controller:\n', 'unexpected:\n\t/usr/lib/libSystem.B.dylib', 'x' * (1024 * 1024 + 1)]:
            with patch.object(bundle.subprocess, 'run', return_value=SimpleNamespace(stdout=output, stderr='')):
                with self.assertRaises(RuntimeError):
                    bundle.inspect_dependencies(Path('/fixture/controller'))


if __name__ == '__main__':
    unittest.main()
