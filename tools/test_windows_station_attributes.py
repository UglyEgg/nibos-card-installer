import os
import unittest
from unittest.mock import Mock, patch

import test_windows_desktop_access as desktop
import test_windows_standard_user as standard

access, fixture = desktop.access, standard.fixture
APPROVED = {
    'NIBOS_CI_STANDARD_USER_APPROVED': 'true',
    'NIBOS_CI_DESKTOP_ACCESS_APPROVED': 'true',
    'NIBOS_CI_READ_SECURITY_APPROVED': 'true',
    'NIBOS_CI_STATION_ATTRIBUTES_APPROVED': 'true',
}


class StationAttributeScopeTests(unittest.TestCase):
    def test_default_permissions_stay_unchanged_and_only_one_station_bit_is_added(self):
        self.assertEqual(access.grant_masks(), {'station': 0x327, 'desktop': 0xc7})
        base = access.grant_masks(True)
        extra = access.grant_masks(True, station_attributes=True)
        self.assertEqual(extra, {'station': 0x20337, 'desktop': 0x200c7})
        self.assertEqual(extra['station'] ^ base['station'], 0x10)
        self.assertEqual(extra['desktop'], base['desktop'])
        extra['station'] = 0xffffffff
        self.assertEqual(access.grant_masks(True), {'station': 0x20327, 'desktop': 0x200c7})

    def test_scope_is_boolean_and_cannot_omit_the_approved_read_control_baseline(self):
        for value in (None, 0, 1, 'true', 'false', [], {}, b'true'):
            with self.assertRaises(RuntimeError):
                access.grant_masks(True, station_attributes=value)
        with self.assertRaisesRegex(RuntimeError, 'requires read-security'):
            access.grant_masks(False, station_attributes=True)

    def test_environment_scope_is_default_false_and_requires_all_existing_approvals(self):
        self.assertFalse(fixture.station_attributes_approved({}))
        self.assertFalse(fixture.station_attributes_approved({'NIBOS_CI_STATION_ATTRIBUTES_APPROVED': 'false'}))
        self.assertTrue(fixture.station_attributes_approved(APPROVED))
        for key in APPROVED.keys() - {'NIBOS_CI_STATION_ATTRIBUTES_APPROVED'}:
            for value in (None, 'false', True, 'TRUE'):
                with self.assertRaises(RuntimeError):
                    fixture.station_attributes_approved(APPROVED | {key: value})
        for value in (True, False, 0, 1, '', 'TRUE', 'yes'):
            with self.assertRaises(RuntimeError):
                fixture.station_attributes_approved(APPROVED | {'NIBOS_CI_STATION_ATTRIBUTES_APPROVED': value})

    def test_native_missing_new_approval_fails_before_any_object_api(self):
        for value in (None, 'false', True, 'TRUE'):
            native = Mock()
            environment = APPROVED | {'GITHUB_ACTIONS': 'true', 'RUNNER_ENVIRONMENT': 'github-hosted'}
            environment.pop('NIBOS_CI_STATION_ATTRIBUTES_APPROVED')
            if value is not None: environment['NIBOS_CI_STATION_ATTRIBUTES_APPROVED'] = value
            with patch.object(access.sys, 'platform', 'win32'), patch.object(access.os, 'environ', environment):
                with self.assertRaisesRegex(RuntimeError, 'station-attribute permission approval'):
                    access.DesktopGrant(native, 1, 'owned', read_control=True, station_attributes=True)
            self.assertEqual(native.mock_calls, [])

    def test_invalid_scope_stops_before_account_build_or_host_apis(self):
        for environment in (APPROVED | {'NIBOS_CI_READ_SECURITY_APPROVED': 'false'},
                            APPROVED | {'NIBOS_CI_STATION_ATTRIBUTES_APPROVED': 'yes'}):
            with patch.object(fixture, 'host_guard'), patch.dict(os.environ, environment, clear=True), \
                    patch.object(fixture, 'Native') as native, patch.object(fixture, 'host_build_preflight') as build:
                with self.assertRaisesRegex(RuntimeError, 'station-attribute'):
                    fixture.probe()
                native.assert_not_called()
                build.assert_not_called()

    def test_exact_ace_preservation_and_descriptor_restoration_with_new_scope(self):
        grant, current = desktop.DesktopAccessTests().grant(True, True)
        for state in grant.states:
            original, plan = state['original']['entries'], state['plan']
            self.assertEqual(plan[:2] + plan[3:], original)
            expected = 0x20337 if state['kind'] == 'station' else 0x200c7
            self.assertEqual(access.ace_fields(plan[2]), (0, 0, expected, desktop.LOGON))
        grant.apply()
        grant.restore(True, True)
        self.assertTrue(grant.restored)
        self.assertEqual(grant.report()['station_mask'], 0x20337)
        self.assertEqual(grant.report()['desktop_mask'], 0x200c7)
        self.assertTrue(all(current[s['kind']]['raw'] == s['original']['raw'] for s in grant.states))

    def test_unknown_children_or_foreign_security_never_allow_stale_restoration(self):
        for settled, context, foreign in ((False, True, False), (True, False, False), (True, True, True)):
            grant, current = desktop.DesktopAccessTests().grant(True, True)
            grant.apply()
            if foreign: current['station']['raw'] = b'foreign-security'
            with self.assertRaises(RuntimeError): grant.restore(settled, context)
            grant.n.user.SetUserObjectSecurity.assert_not_called()
            self.assertFalse(grant.restored)


if __name__ == '__main__':
    unittest.main()
