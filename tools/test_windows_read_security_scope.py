import os
import unittest
from unittest.mock import Mock, patch

import test_windows_desktop_access as desktop
import test_windows_standard_user as standard


access, fixture = desktop.access, standard.fixture


class ReadSecurityScopeTests(unittest.TestCase):
    def test_base_masks_remain_default_and_experiment_adds_only_read_control(self):
        self.assertEqual(access.grant_masks(), {'station': 0x327, 'desktop': 0xc7})
        self.assertEqual(access.grant_masks(False), access.MASKS)
        self.assertEqual(access.grant_masks(True), {'station': 0x20327, 'desktop': 0x200c7})
        for kind in access.MASKS:
            self.assertEqual(access.grant_masks(True)[kind] ^ access.grant_masks(False)[kind], 0x20000)
        masks = access.grant_masks(True)
        masks['station'] = 0xffffffff
        self.assertEqual(access.grant_masks(), {'station': 0x327, 'desktop': 0xc7})

    def test_only_boolean_scope_values_can_plan_permissions(self):
        for value in (None, 0, 1, 'true', 'false', [], {}, b'true'):
            with self.subTest(value=repr(value)):
                with self.assertRaisesRegex(RuntimeError, 'explicit boolean'):
                    access.grant_masks(value)
                with self.assertRaises(RuntimeError):
                    access.plan_entries((desktop.ace(desktop.sid(18)),), desktop.LOGON,
                                        'station', read_control=value)

    def test_extra_scope_is_default_false_and_requires_both_existing_approvals(self):
        self.assertFalse(fixture.read_security_approved({}))
        self.assertFalse(fixture.read_security_approved({'NIBOS_CI_READ_SECURITY_APPROVED': 'false'}))
        expected = {'NIBOS_CI_STANDARD_USER_APPROVED': 'true',
                    'NIBOS_CI_DESKTOP_ACCESS_APPROVED': 'true',
                    'NIBOS_CI_READ_SECURITY_APPROVED': 'true'}
        self.assertTrue(fixture.read_security_approved(expected))
        for key in ('NIBOS_CI_STANDARD_USER_APPROVED', 'NIBOS_CI_DESKTOP_ACCESS_APPROVED'):
            for value in (None, 'false', True, 'TRUE'):
                with self.assertRaisesRegex(RuntimeError, 'requires account and desktop'):
                    fixture.read_security_approved(expected | {key: value})
        for value in (False, True, 0, 1, '', 'TRUE', 'yes'):
            with self.assertRaisesRegex(RuntimeError, 'invalid separate'):
                fixture.read_security_approved(expected | {'NIBOS_CI_READ_SECURITY_APPROVED': value})

    def test_native_extra_permission_requires_new_scope_before_any_api(self):
        for enabled in (None, 'false', True, 'TRUE'):
            native = Mock()
            with patch.object(access.sys, 'platform', 'win32'), patch.dict(os.environ, {
                    'GITHUB_ACTIONS': 'true', 'RUNNER_ENVIRONMENT': 'github-hosted',
                    'NIBOS_CI_STANDARD_USER_APPROVED': 'true',
                    'NIBOS_CI_DESKTOP_ACCESS_APPROVED': 'true'}, clear=True):
                if enabled is not None:
                    os.environ['NIBOS_CI_READ_SECURITY_APPROVED'] = str(enabled)
                with self.assertRaisesRegex(RuntimeError, 'separate read-security'):
                    access.DesktopGrant(native, 1, 'owned', read_control=True)
            self.assertEqual(native.mock_calls, [])

    def test_entry_rejects_invalid_scope_before_build_checks_or_account_api(self):
        for extra, desktop_value in (('TRUE', 'true'), ('true', 'false'), ('true', None)):
            env = {'NIBOS_CI_STANDARD_USER_APPROVED': 'true',
                   'NIBOS_CI_READ_SECURITY_APPROVED': extra}
            if desktop_value is not None:
                env['NIBOS_CI_DESKTOP_ACCESS_APPROVED'] = desktop_value
            with patch.object(fixture, 'host_guard'), patch.dict(os.environ, env, clear=True), \
                    patch.object(fixture, 'Native') as native, \
                    patch.object(fixture, 'host_build_preflight') as build:
                with self.assertRaisesRegex(RuntimeError, 'read-security'):
                    fixture.probe()
                native.assert_not_called()
                build.assert_not_called()

    def test_both_scopes_preserve_every_old_ace_and_restore_exact_descriptors(self):
        case = desktop.DesktopAccessTests()
        for enabled in (False, True):
            grant, current = case.grant(enabled)
            for state in grant.states:
                old = state['original']['entries']
                plan = state['plan']
                self.assertEqual(plan[:2] + plan[3:], old)
                self.assertEqual(access.ace_fields(plan[2]),
                                 (0, 0, access.grant_masks(enabled)[state['kind']], desktop.LOGON))
            grant.apply()
            grant.restore(True, True)
            self.assertTrue(grant.restored)
            self.assertEqual(grant.n.user.SetUserObjectSecurity.call_count, 2)
            self.assertEqual(grant.report()['station_mask'], access.grant_masks(enabled)['station'])
            self.assertEqual(grant.report()['desktop_mask'], access.grant_masks(enabled)['desktop'])
            self.assertTrue(all(current[s['kind']]['raw'] == s['original']['raw'] for s in grant.states))

    def test_extra_scope_cannot_restore_with_unknown_child_or_foreign_state(self):
        case = desktop.DesktopAccessTests()
        for settled, context, foreign in ((False, True, False), (True, False, False), (True, True, True)):
            grant, current = case.grant(True)
            grant.apply()
            if foreign:
                current['desktop']['raw'] = b'foreign-security'
            with self.assertRaises(RuntimeError):
                grant.restore(settled, context)
            grant.n.user.SetUserObjectSecurity.assert_not_called()
            self.assertFalse(grant.restored)

    def test_verified_read_security_requires_both_native_successes(self):
        verified = {'station_read_control_verified': True, 'station_status': 0,
                    'desktop_read_control_verified': True, 'desktop_status': 0}
        fixture.require_read_security(verified)
        bad = [None, {}, verified | {'extra': True}]
        for key in verified:
            bad.append({k: v for k, v in verified.items() if k != key})
            bad.extend(verified | {key: value} for value in
                       ((False, None, 1, 'true') if key.endswith('verified') else (False, None, 5, '0')))
        for observed in bad:
            with self.assertRaisesRegex(RuntimeError, 'do not launch child'):
                fixture.require_read_security(observed)


if __name__ == '__main__':
    unittest.main()
