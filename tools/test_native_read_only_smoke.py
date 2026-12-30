import importlib.util
from pathlib import Path
import unittest
import json

spec = importlib.util.spec_from_file_location('smoke', Path(__file__).parent / 'native/read_only_smoke.py')
smoke = importlib.util.module_from_spec(spec)
spec.loader.exec_module(smoke)


class SmokeContract(unittest.TestCase):
    def test_system_protection_requires_all_roles_and_never_enables_operations(self):
        value = {'report_schema': 1, 'critical_paths_observed': 3, 'protected_whole_disks': 2,
                 'physical_operations_available': False, 'raw_device_opened': False,
                 'host_identifiers_published': False}
        self.assertEqual(smoke.protected_system_report(json.dumps(value).encode()), 2)
        for key, invalid in [('report_schema', True), ('critical_paths_observed', 2),
                             ('critical_paths_observed', 3.0), ('protected_whole_disks', 0),
                             ('protected_whole_disks', True), ('protected_whole_disks', 257),
                             ('physical_operations_available', True), ('raw_device_opened', True),
                             ('host_identifiers_published', True)]:
            with self.subTest(key=key), self.assertRaises(RuntimeError):
                smoke.protected_system_report(json.dumps(value | {key: invalid}).encode())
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

    def test_desktop_entry_points_never_expose_a_write_target(self):
        self.assertEqual(smoke.disabled_desktop_inventory(b'', b''), 0)
        self.assertEqual(smoke.disabled_desktop_inventory(
            b'external card [Unavailable: native actions disabled]\n', b''), 1)
        for devices, cards in [(b'card without a refusal\n', b''),
                               (b'', b'write target\n'),
                               (b'x' * (smoke.LIMIT + 1), b'')]:
            with self.subTest(devices=devices[:40], cards=cards), self.assertRaises(RuntimeError):
                smoke.disabled_desktop_inventory(devices, cards)
