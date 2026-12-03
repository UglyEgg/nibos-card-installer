import hashlib
import json
import lzma
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from imager_catalog import build


class CatalogTests(unittest.TestCase):
    def fixture(self, directory, edition="dslot"):
        raw = bytes(range(256)) * 2
        path = directory / f"{edition}-1.0.0-beta3-rg-ds-plus.img.xz"
        path.write_bytes(lzma.compress(raw))
        sums = hashlib.sha256(path.read_bytes()).hexdigest() + "  " + path.name + "\n"
        release = dict(tag_name="v1.0.0-beta3", draft=False, published_at="2026-12-02T07:00:00Z",
                       assets=[dict(name=path.name, size=path.stat().st_size,
                       browser_download_url="https://github.com/abradburne/nibos/releases/download/v1.0.0-beta3/"+path.name)])
        return raw, path, sums, release

    def test_entry_binds_both_digests_and_disables_pi_customization(self):
        with tempfile.TemporaryDirectory() as directory:
            raw, path, sums, release = self.fixture(Path(directory))
            entry = build(release, sums, [path])["os_list"][0]
            self.assertEqual(entry["extract_sha256"], hashlib.sha256(raw).hexdigest())
            self.assertEqual(entry["extract_size"], len(raw))
            self.assertEqual(entry["image_download_sha256"], sums.split()[0])
            self.assertEqual(entry["init_format"], "none")
            self.assertEqual(entry["devices"], ["rg-ds-plus"])

    def test_rejects_mismatched_source_release_duplicate_and_checksum(self):
        with tempfile.TemporaryDirectory() as directory:
            _, path, sums, release = self.fixture(Path(directory))
            for altered, checksums, paths in [
                (release, sums + sums, [path]),
                (release, "0"*64+"  "+path.name, [path]),
                (release, sums, [path, path]),
                (release | {"tag_name":"v2"}, sums, [path]),
                (release | {"draft":True}, sums, [path]),
                (release | {"assets":[release["assets"][0] | {"browser_download_url":"https://foreign.invalid/image"}]}, sums, [path]),
            ]:
                with self.assertRaises(ValueError): build(altered, checksums, paths)

    def test_failed_second_image_does_not_replace_existing_catalog(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            _, first, sums, release = self.fixture(root)
            _, second, _, second_release = self.fixture(root, "nibos")
            release["assets"] += second_release["assets"]
            (root/"release.json").write_text(json.dumps(release))
            (root/"SHA256SUMS").write_text(sums)  # Second entry deliberately absent.
            output = root/"catalog.json"
            output.write_text("PREVIOUS-CATALOG")
            result = subprocess.run([sys.executable, str(Path(__file__).with_name("imager_catalog.py")),
                "--release",str(root/"release.json"),"--checksums",str(root/"SHA256SUMS"),
                "--image",str(first),"--image",str(second),"--output",str(output)], capture_output=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(output.read_text(), "PREVIOUS-CATALOG")
            self.assertEqual(sorted(p.name for p in root.iterdir()), sorted([first.name,second.name,"release.json","SHA256SUMS","catalog.json"]))


if __name__ == "__main__":
    unittest.main()
