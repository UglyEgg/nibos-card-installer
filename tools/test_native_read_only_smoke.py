import importlib.util
from pathlib import Path
import unittest

spec = importlib.util.spec_from_file_location('smoke', Path(__file__).parent / 'native/read_only_smoke.py')
smoke = importlib.util.module_from_spec(spec)
spec.loader.exec_module(smoke)


class SmokeContract(unittest.TestCase):
    def test_disabled_output_keeps_unknown_or_empty_inventory_distinct_from_authority(self):
        self.assertEqual(smoke.disabled_report(b'{"physical_operations_available":false,"entries":[]}', 'entries'), 0)
        self.assertEqual(smoke.disabled_report(b'{"physical_operations_available":false,"media":[{}]}', 'media'), 1)

    def test_missing_or_invented_authority_never_passes(self):
        for data in [b'{"entries":[]}', b'{"physical_operations_available":true,"entries":[]}',
                     b'{"physical_operations_available":0,"entries":[]}',
                     b'{"physical_operations_available":false,"entries":{}}', b'[]', b'broken']:
            with self.subTest(data=data), self.assertRaises((RuntimeError, ValueError)):
                smoke.disabled_report(data, 'entries')

    def test_excess_output_rejects_before_json_decoding(self):
        with self.assertRaises(RuntimeError):
            smoke.document(b' ' * (smoke.LIMIT + 1))
