import copy
import ctypes as C
import importlib.util
import os
from pathlib import Path
import struct
import unittest
from unittest.mock import Mock, patch

spec = importlib.util.spec_from_file_location('desktop_access', Path(__file__).parent / 'native/windows_desktop_access.py')
access = importlib.util.module_from_spec(spec)
spec.loader.exec_module(access)


def sid(*parts, authority=5):
    return bytes([1, len(parts)]) + authority.to_bytes(6, 'big') + struct.pack('<' + 'I' * len(parts), *parts)


LOGON = sid(5, 17, 91)


def ace(subject, mask=1, kind=0, flags=0):
    return struct.pack('<BBHI', kind, flags, 8 + len(subject), mask) + subject


class DesktopAccessTests(unittest.TestCase):
    def test_child_token_booleans_are_fixed_read_only_bounded_queries(self):
        for kind in (21, 29):
            for value, length in ((0, 4), (1, 4), (2, 4), (0xffffffff, 4), (1, 1), (1, 0), (1, 8)):
                grant, _ = self.grant()
                def information(token, selector, output, size, returned):
                    self.assertEqual((token, selector, size), (222, kind, 4))
                    output._obj.value, returned._obj.value = value, length
                    return True
                grant.n.adv.GetTokenInformation.side_effect = information
                result = grant.token_boolean_observation(222, kind)
                self.assertEqual(result['query_status'], 0)
                self.assertEqual(result['returned_bytes'], length)
                self.assertIs(result['value'], bool(value) if length == 4 else None)
                self.assertEqual(result['raw_scalar'], value if length in (1, 4) else None)
                grant.n.adv.SetTokenInformation.assert_not_called()
                grant.n.adv.AdjustTokenPrivileges.assert_not_called()
                grant.n.kernel.CloseHandle.assert_not_called()
        for kind in (None, True, 20, 25, '21'):
            grant, _ = self.grant()
            with self.assertRaisesRegex(RuntimeError, 'unsupported read-only'):
                grant.token_boolean_observation(222, kind)
            grant.n.adv.GetTokenInformation.assert_not_called()

    def test_unavailable_child_token_context_remains_unknown_not_false(self):
        grant, _ = self.grant()
        grant.n.adv.GetTokenInformation.return_value = False
        with patch.object(access.C, 'get_last_error', return_value=5, create=True):
            self.assertEqual(grant.token_boolean_observation(222, 21),
                             {'query_status': 5, 'returned_bytes': 0, 'raw_scalar': None, 'value': None})
        grant.n.adv.SetTokenInformation.assert_not_called()
        grant.n.adv.AdjustTokenPrivileges.assert_not_called()

    def test_integrity_labels_are_numeric_observations_not_account_or_logon_sids(self):
        label_sid = sid(8192, authority=16)
        label = struct.pack('<BBHI', 17, 0, 20, 1) + label_sid
        self.assertEqual(access.integrity_rid(label_sid), 8192)
        self.assertEqual(access.mandatory_label(label), {'integrity_rid': 8192, 'policy_mask': 1})
        for value in [LOGON, sid(18), label_sid[:-1], label_sid + b'\0']:
            with self.assertRaises(RuntimeError): access.integrity_rid(value)
        for value in [label[:-1], struct.pack('<BBHI', 0, 0, 20, 1) + label_sid,
                      struct.pack('<BBHI', 17, 0, 20, 8) + label_sid]:
            with self.assertRaises(RuntimeError): access.mandatory_label(value)

    def test_child_policy_query_reads_only_the_owned_token_and_mitigation(self):
        grant, _ = self.grant()
        n = grant.n
        n.token_identity.return_value = ('owned', False)
        n.kernel.GetProcessId.return_value = 123
        n.adv.IsValidSid.return_value = True
        n.adv.GetLengthSid.return_value = 12
        def token(process, rights, result):
            self.assertEqual((process, rights), (111, 8)); result._obj.value = 222
            return True
        n.adv.OpenProcessToken.side_effect = token
        def information(token, kind, data, size, length):
            if kind == 11:
                self.assertEqual((token.value, size), (222, 65536))
                C.memmove(data, bytes(4), 4)
                length._obj.value = 4
                return True
            if kind in (21, 29):
                self.assertEqual((token.value, size), (222, 4))
                data._obj.value = 1 if kind == 21 else 0
                length._obj.value = 4
                return True
            self.assertEqual((token.value, kind, size), (222, 25, 4096))
            subject = sid(8192, authority=16)
            pointer = C.addressof(data) + C.sizeof(access.SidAttributes)
            value = access.SidAttributes(pointer, 0x20)
            C.memmove(data, C.byref(value), C.sizeof(value)); C.memmove(pointer, subject, len(subject))
            length._obj.value = C.sizeof(value) + len(subject)
            return True
        n.adv.GetTokenInformation.side_effect = information
        def policy(process, kind, flags, size):
            self.assertEqual((process, kind, size), (111, 4, 4)); flags._obj.value = 1
            return True
        n.kernel.GetProcessMitigationPolicy.side_effect = policy
        grant.object_label = Mock(return_value={'query_status': 0, 'label_present': False,
                                              'integrity_rid': None, 'policy_mask': None})
        result = grant.startup_metadata(111, 123, 'owned')
        self.assertEqual(result['child_integrity_rid'], 8192)
        self.assertIs(result['child_token_ever_filtered']['value'], True)
        self.assertIs(result['child_is_app_container']['value'], False)
        self.assertEqual(result['child_restricting_sids'], {'query_status': 0, 'returned_bytes': 4, 'count': 0})
        self.assertTrue(result['win32k_syscalls_disabled'])
        self.assertEqual(result['mitigation_query_status'], 0)
        self.assertEqual(grant.object_label.call_count, 2)
        n.kernel.CloseHandle.assert_called_once()
        n.kernel.SetProcessMitigationPolicy.assert_not_called()
        n.adv.SetTokenInformation.assert_not_called()
        n.user.SetUserObjectSecurity.assert_not_called()

    def test_restricting_sid_count_is_bounded_read_only_and_not_a_filter_history_flag(self):
        grant, _ = self.grant()
        for count in (0, 1, 256):
            def information(token, kind, data, size, length):
                self.assertEqual((token, kind, size), (222, 11, 65536))
                C.memmove(data, struct.pack('<I', count), 4)
                length._obj.value = access.TokenGroups.groups.offset + count * C.sizeof(access.SidAttributes)
                return True
            grant.n.adv.GetTokenInformation.side_effect = information
            self.assertEqual(grant.restricting_sid_observation(222)['count'], count)
        for count, returned in ((257, 65536), (1, 4), (0, 3), (0, 65537)):
            def information(token, kind, data, size, length):
                C.memmove(data, struct.pack('<I', count), 4)
                length._obj.value = returned
                return True
            grant.n.adv.GetTokenInformation.side_effect = information
            self.assertIsNone(grant.restricting_sid_observation(222)['count'])
        grant.n.adv.GetTokenInformation.side_effect = lambda *_: False
        with patch.object(access.C, 'get_last_error', return_value=5, create=True):
            self.assertEqual(grant.restricting_sid_observation(222),
                             {'query_status': 5, 'returned_bytes': 0, 'count': None})
        grant.n.adv.SetTokenInformation.assert_not_called()
        grant.n.adv.AdjustTokenPrivileges.assert_not_called()
        grant.n.kernel.CloseHandle.assert_not_called()

    def test_foreign_child_cannot_reach_policy_or_label_queries(self):
        for actual_pid, identity in [(124, ('owned', False)), (123, ('foreign', False)), (123, ('owned', True))]:
            grant, _ = self.grant(); grant.n.kernel.GetProcessId.return_value = actual_pid
            grant.n.token_identity.return_value = identity; grant.object_label = Mock()
            with self.assertRaisesRegex(RuntimeError, 'foreign or elevated'): grant.startup_metadata(111, 123, 'owned')
            grant.n.adv.OpenProcessToken.assert_not_called()
            grant.n.kernel.GetProcessMitigationPolicy.assert_not_called(); grant.object_label.assert_not_called()

    def test_label_query_denial_is_unknown_and_does_not_request_security_privileges(self):
        grant, _ = self.grant()
        grant.n.user.GetUserObjectSecurity.return_value = False
        with patch.object(access.C, 'get_last_error', return_value=5, create=True):
            result = grant.object_label(grant.states[0])
        self.assertEqual(result, {'query_status': 5, 'label_present': None, 'integrity_rid': None, 'policy_mask': None})
        args = grant.n.user.GetUserObjectSecurity.call_args.args
        self.assertEqual((args[0], args[1]._obj.value, args[2], args[3]), ('station', 0x10, None, 0))
        grant.n.adv.AdjustTokenPrivileges.assert_not_called()
        grant.n.user.SetUserObjectSecurity.assert_not_called()

    def test_label_only_descriptor_is_bounded_and_never_written(self):
        grant, _ = self.grant(); n = grant.n
        entry = struct.pack('<BBHI', 17, 0, 20, 1) + sid(12288, authority=16)
        acl = struct.pack('<BBHHH', 2, 0, 28, 1, 0) + entry
        descriptor = struct.pack('<BBHIIII', 1, 0, 0x8010, 0, 0, 20, 0) + acl
        address = []
        def security(handle, requested, data, size, length):
            self.assertEqual((handle, requested._obj.value), ('desktop', 0x10))
            length._obj.value = len(descriptor)
            if data is None: return False
            C.memmove(data, descriptor, len(descriptor)); address.append(C.addressof(data))
            return True
        n.user.GetUserObjectSecurity.side_effect = security
        n.adv.IsValidSecurityDescriptor.return_value = True
        n.adv.GetSecurityDescriptorLength.return_value = len(descriptor)
        n.adv.IsValidAcl.return_value = True
        def sacl(data, present, pointer, defaulted):
            present._obj.value = 1; pointer._obj.value = address[-1] + 20
            return True
        n.adv.GetSecurityDescriptorSacl.side_effect = sacl
        def facts(pointer, result, size, kind):
            result._obj.count, result._obj.used, result._obj.free = 1, 28, 0
            return True
        n.adv.GetAclInformation.side_effect = facts
        def getace(pointer, index, result):
            result._obj.value = address[-1] + 28
            return True
        n.adv.GetAce.side_effect = getace
        with patch.object(access.C, 'get_last_error', return_value=122, create=True):
            result = grant.object_label(grant.states[1])
        self.assertEqual(result, {'query_status': 0, 'label_present': True, 'integrity_rid': 12288, 'policy_mask': 1})
        n.adv.AdjustTokenPrivileges.assert_not_called(); n.user.SetUserObjectSecurity.assert_not_called()

    def entries(self):
        return (ace(sid(18), kind=1), ace(sid(32, 544), mask=0xf037f), ace(sid(4), flags=0x10))

    def test_only_fresh_logon_sid_shape_and_fixed_masks_are_accepted(self):
        for kind, mask in [('station', 0x327), ('desktop', 0xc7)]:
            original = self.entries()
            planned = access.plan_entries(original, LOGON, kind)
            self.assertEqual(planned, original[:2] + (ace(LOGON, mask),) + original[2:])
            self.assertEqual(planned[:2] + planned[3:], original)
            self.assertEqual(access.ace_fields(planned[2]), (0, 0, mask, LOGON))
        for subject in [sid(18), sid(32, 545), sid(21, 1, 2, 3, 1001), sid(5, 0, 0), sid(5, 17, 91, authority=1),
                        LOGON[:-1], LOGON + b'\0', bytearray(LOGON), 'S-1-5-5-17-91']:
            with self.subTest(subject=repr(subject)), self.assertRaisesRegex(RuntimeError, 'logon SID'):
                access.plan_entries(self.entries(), subject, 'desktop')
        with self.assertRaises(RuntimeError): access.plan_entries(self.entries(), LOGON, 'other-object')

    def test_unknown_ace_formats_or_ambiguous_order_never_produce_a_grant(self):
        original = self.entries()
        invalid = [(), list(original), original * 100,
                   (original[2], original[0]), (original[1], original[0]),
                   (ace(LOGON),), (ace(LOGON, kind=1),),
                   (ace(sid(18), kind=5),), (ace(sid(18), flags=0x40),),
                   (b'\0' * 8,), (original[0][:-1],),
                   (original[0][:2] + b'\xff\xff' + original[0][4:],),
                   (original[0][:8] + b'\x02' + original[0][9:],)]
        for entries in invalid:
            with self.subTest(entries=repr(entries)), self.assertRaises(RuntimeError):
                access.plan_entries(entries, LOGON, 'station')

    def test_original_empty_and_unsupported_data_fail_closed(self):
        for value in [b'', None, b'\0' * 100, ace(sid(18)) + b'\0' * 4]:
            with self.assertRaises(RuntimeError): access.ace_fields(value)

    def test_rollback_requires_known_completion_and_exact_post_grant_bytes(self):
        self.assertTrue(access.rollback_allowed(b'post', b'original', b'post', True, True))
        self.assertFalse(access.rollback_allowed(b'original', b'original', None, True, True))
        for settled, context in [(False, True), (True, False), (1, True), (True, 1)]:
            with self.assertRaisesRegex(RuntimeError, 'unknown child'):
                access.rollback_allowed(b'post', b'original', b'post', settled, context)
        for expected in [None, b'old-post']:
            with self.assertRaisesRegex(RuntimeError, 'stale rollback'):
                access.rollback_allowed(b'foreign', b'original', expected, True, True)

    def test_missing_separate_approval_or_wrong_host_does_not_touch_native_objects(self):
        native = Mock()
        with patch.dict(os.environ, {}, clear=True), self.assertRaisesRegex(RuntimeError, 'hosted Windows'):
            access.DesktopGrant(native, 1, 'owned')
        with patch.object(access.sys, 'platform', 'win32'), patch.dict(os.environ,
                {'GITHUB_ACTIONS': 'true', 'RUNNER_ENVIRONMENT': 'github-hosted'}, clear=True):
            with self.assertRaisesRegex(RuntimeError, 'separate interactive-object'):
                access.DesktopGrant(native, 1, 'owned')
        self.assertEqual(native.mock_calls, [])

    def grant(self, read_control=False, station_attributes=False):
        grant = access.DesktopGrant.__new__(access.DesktopGrant)
        grant.n = Mock()
        grant.n.check = lambda ok, label: None if ok else self.fail(label)
        grant.changed = grant.restored = False
        grant.masks = access.grant_masks(read_control, station_attributes=station_attributes)
        grant.read_control = read_control
        grant.states = []
        current = {}
        for kind in ['station', 'desktop']:
            original = {'raw': (kind + '-original').encode(), 'entries': self.entries(),
                        'revision': 2, 'owners': (b'owner', b'group'), 'control': 0x8004, 'defaulted': False}
            state = {'kind': kind, 'name': kind, 'handle': kind, 'original': original,
                     'plan': access.plan_entries(original['entries'], LOGON, kind, read_control=read_control, station_attributes=station_attributes), 'expected': None, 'attempted': False}
            grant.states.append(state)
            current[kind] = copy.deepcopy(original)
        grant._identity = Mock()
        grant._snapshot = Mock(side_effect=lambda handle: copy.deepcopy(current[handle]))
        def apply(state):
            grant.changed = state['attempted'] = True
            current[state['handle']] = state['original'] | {'raw': (state['kind'] + '-post').encode(), 'entries': state['plan']}
        grant._set_plan = Mock(side_effect=apply)
        def restore(handle, wanted, data):
            self.assertEqual(wanted._obj.value, 4)
            original = next(s['original'] for s in grant.states if s['handle'] == handle)
            self.assertEqual(C.string_at(data, len(original['raw'])), original['raw'])
            current[handle] = copy.deepcopy(original)
            return True
        grant.n.user.SetUserObjectSecurity.side_effect = restore
        return grant, current

    def test_transaction_checks_all_originals_then_restores_both_exact_descriptors(self):
        grant, current = self.grant()
        grant.apply()
        self.assertEqual(grant._set_plan.call_count, 2)
        grant.restore(True, True)
        self.assertTrue(grant.restored)
        self.assertEqual(grant.n.user.SetUserObjectSecurity.call_count, 2)
        self.assertTrue(all(current[s['kind']]['raw'] == s['original']['raw'] for s in grant.states))
        self.assertEqual(grant.report(), {'temporary_logon_sid_grant_used': True, 'original_descriptors_restored': True,
                                        'station_mask': 0x327, 'desktop_mask': 0xc7})

    def test_child_assignment_requires_both_verified_current_grants_and_is_not_a_switch(self):
        grant, current = self.grant()
        with self.assertRaisesRegex(RuntimeError, 'complete current-object grant'):
            grant.launch_desktop()
        grant.apply()
        self.assertEqual(grant.launch_desktop(), 'WinSta0\\Default')
        current['desktop']['raw'] = b'changed'
        with self.assertRaisesRegex(RuntimeError, 'before explicit child assignment'):
            grant.launch_desktop()
        self.assertEqual(grant.n.user.mock_calls, [])
        grant.restored = True
        with self.assertRaisesRegex(RuntimeError, 'complete current-object grant'):
            grant.launch_desktop()

    def test_second_object_drift_blocks_every_grant_or_stale_restore(self):
        grant, current = self.grant()
        current['desktop']['raw'] = b'foreign'
        with self.assertRaisesRegex(RuntimeError, 'changed before grant'): grant.apply()
        grant._set_plan.assert_not_called()
        grant, current = self.grant()
        grant.apply()
        current['desktop']['raw'] = b'foreign'
        with self.assertRaisesRegex(RuntimeError, 'stale rollback'): grant.restore(True, True)
        grant.n.user.SetUserObjectSecurity.assert_not_called()
        self.assertFalse(grant.restored)

    def test_changed_owner_or_extra_native_ace_is_not_an_accepted_grant(self):
        for field, value in [('owners', (b'foreign', b'group')), ('control', 0x9004), ('defaulted', True),
                             ('entries', self.entries() + (ace(sid(1), mask=0xffffffff),))]:
            grant, current = self.grant()
            normal = grant._set_plan.side_effect
            def altered(state):
                normal(state)
                current[state['kind']][field] = value
            grant._set_plan.side_effect = altered
            with self.assertRaisesRegex(RuntimeError, 'differs from the bounded plan'): grant.apply()
            self.assertIsNone(grant.states[0]['expected'])
            with self.assertRaisesRegex(RuntimeError, 'stale rollback'): grant.restore(True, True)
            grant.n.user.SetUserObjectSecurity.assert_not_called()

    def test_unknown_child_never_queries_or_restores_descriptors(self):
        for settled, safe in [(False, True), (True, False)]:
            grant, _ = self.grant()
            grant.apply()
            grant._snapshot.reset_mock(); grant._identity.reset_mock()
            with self.assertRaisesRegex(RuntimeError, 'unknown child'): grant.restore(settled, safe)
            grant._identity.assert_not_called(); grant._snapshot.assert_not_called()
            grant.n.user.SetUserObjectSecurity.assert_not_called()

    def test_partial_grant_restores_only_its_known_changed_object(self):
        grant, _ = self.grant()
        normal = grant._set_plan.side_effect
        def partial(state):
            if state['kind'] == 'desktop': raise RuntimeError('second grant refused before mutation')
            normal(state)
        grant._set_plan.side_effect = partial
        with self.assertRaisesRegex(RuntimeError, 'second grant refused'): grant.apply()
        grant.restore(True, True)
        self.assertTrue(grant.restored)
        self.assertEqual(grant.n.user.SetUserObjectSecurity.call_count, 1)

    def test_changed_state_between_compare_and_restore_is_not_overwritten(self):
        grant, _ = self.grant()
        grant.apply()
        normal = grant._snapshot.side_effect
        count = 0
        def raced(handle):
            nonlocal count
            count += 1
            value = normal(handle)
            return value | {'raw': b'foreign'} if count == 3 else value
        grant._snapshot.side_effect = raced
        with self.assertRaisesRegex(RuntimeError, 'stale rollback'): grant.restore(True, True)
        grant.n.user.SetUserObjectSecurity.assert_not_called()

    def test_sid_pointers_and_lengths_are_bounded_before_native_validation(self):
        grant, _ = self.grant()
        buffer = C.create_string_buffer(LOGON)
        grant.n.adv.IsValidSid.return_value = True
        grant.n.adv.GetLengthSid.return_value = len(LOGON)
        self.assertEqual(grant._sid(buffer, C.addressof(buffer), len(LOGON)), LOGON)
        for pointer, returned in [(C.addressof(buffer) - 1, 20), (C.addressof(buffer), 19), (0, 20)]:
            grant.n.adv.IsValidSid.reset_mock()
            with self.assertRaises(RuntimeError): grant._sid(buffer, pointer, returned)
            grant.n.adv.IsValidSid.assert_not_called()

    def test_logon_sid_must_match_the_actual_owned_child_and_query_handle_is_closed(self):
        grant, _ = self.grant()
        grant.sid = LOGON
        grant._logon_sid = Mock(return_value=sid(5, 99, 77))
        def opened(process, rights, result):
            self.assertEqual((process, rights), (111, 8))
            result._obj.value = 222
            return True
        grant.n.adv.OpenProcessToken.side_effect = opened
        with self.assertRaisesRegex(RuntimeError, 'logon SID differs'):
            grant.verify_child(111, 'owned-account-sid')
        grant.n.kernel.CloseHandle.assert_called_once()


if __name__ == '__main__': unittest.main()
