"""Separately approved, test-only desktop grant on a disposable Windows VM.

Not imported by the product. No account creation, process launch, impersonation,
privilege adjustment, storage access or desktop switching. Native ACL assembly
uses Windows APIs; pure planning/rollback checks also run on non-Windows hosts.
"""
import ctypes as C
import os
import struct
import sys

U32, PTR, BOOL = C.c_uint32, C.c_void_p, C.c_int32
MASKS = {'station': 0x327, 'desktop': 0xc7}
READ_CONTROL = 0x20000
WINSTA_WRITEATTRIBUTES = 0x10


def grant_masks(read_control=False, *, station_attributes=False):
    if type(read_control) is not bool:
        raise RuntimeError('read-security scope must be an explicit boolean')
    if type(station_attributes) is not bool:
        raise RuntimeError('station-attribute scope must be an explicit boolean')
    if station_attributes and not read_control:
        raise RuntimeError('station-attribute scope requires read-security scope')
    masks = {kind: mask | (READ_CONTROL if read_control else 0) for kind, mask in MASKS.items()}
    if station_attributes:
        masks['station'] |= WINSTA_WRITEATTRIBUTES
    return masks


def logon_sid_bytes(sid):
    if (type(sid) is not bytes or len(sid) != 20 or sid[:8] != b'\x01\x03\x00\x00\x00\x00\x00\x05'
            or struct.unpack_from('<I', sid, 8)[0] != 5 or sid[12:] == bytes(8)):
        raise RuntimeError('requires the single fresh token logon SID')
    return sid


def integrity_rid(sid):
    if type(sid) is not bytes or len(sid) != 12 or sid[:8] != b'\x01\x01\x00\x00\x00\x00\x00\x10':
        raise RuntimeError('unsupported mandatory integrity SID')
    return struct.unpack_from('<I', sid, 8)[0]


def mandatory_label(ace):
    if type(ace) is not bytes or len(ace) != 20:
        raise RuntimeError('unsupported mandatory-label ACE size')
    kind, flags, length, policy = struct.unpack_from('<BBHI', ace)
    if kind != 17 or flags & ~0x1f or length != 20 or policy & ~7:
        raise RuntimeError('unsupported mandatory-label ACE')
    return {'integrity_rid': integrity_rid(ace[8:]), 'policy_mask': policy}


def ace_fields(ace):
    if type(ace) is not bytes or not 16 <= len(ace) <= 76 or len(ace) % 4:
        raise RuntimeError('unsupported ACE size')
    kind, flags, length, mask = struct.unpack_from('<BBHI', ace)
    sid = ace[8:]
    if (kind not in (0, 1) or flags & ~0x1f or length != len(ace)
            or sid[0] != 1 or not 1 <= sid[1] <= 15 or len(sid) != 8 + sid[1] * 4):
        raise RuntimeError('unsupported or malformed ACE')
    return kind, flags, mask, sid


def plan_entries(entries, sid, kind, *, read_control=False, station_attributes=False):
    """Keep every original ACE byte/order; one explicit non-inheriting allow."""
    logon_sid_bytes(sid)
    masks = grant_masks(read_control, station_attributes=station_attributes)
    if type(kind) is not str or kind not in masks or type(entries) is not tuple or not entries or len(entries) > 256:
        raise RuntimeError('unsupported object or empty/oversized DACL')
    inherited, allow_seen, insertion = False, False, len(entries)
    for index, entry in enumerate(entries):
        ace_kind, flags, _, subject = ace_fields(entry)
        if subject == sid:
            raise RuntimeError('fresh logon SID already occurs in original DACL')
        if flags & 0x10:
            if not inherited: insertion = index
            inherited = True
        else:
            if inherited or (ace_kind == 1 and allow_seen):
                raise RuntimeError('original explicit ACE order is not supported')
            allow_seen |= ace_kind == 0
    grant = struct.pack('<BBHI', 0, 0, 8 + len(sid), masks[kind]) + sid
    return entries[:insertion] + (grant,) + entries[insertion:]


def rollback_allowed(current, original, expected, settled, context_safe):
    """No stale rollback or permission mutation while an owned child is unknown."""
    if settled is not True or context_safe is not True:
        raise RuntimeError('unknown child or thread context; preserve disposable VM')
    if current == original: return False
    if expected is None or current != expected:
        raise RuntimeError('interactive security changed unexpectedly; no stale rollback')
    return True


class AclSize(C.Structure):
    _fields_ = [('count', U32), ('used', U32), ('free', U32)]


class SidAttributes(C.Structure):
    _fields_ = [('sid', PTR), ('attributes', U32)]


class TokenGroups(C.Structure):
    _fields_ = [('count', U32), ('groups', SidAttributes * 1)]


class DesktopGrant:
    def __init__(self, native, token, account_sid, *, read_control=False, station_attributes=False):
        self.masks = grant_masks(read_control, station_attributes=station_attributes)
        self.read_control = read_control
        if (sys.platform != 'win32' or C.sizeof(PTR) != 8 or os.environ.get('GITHUB_ACTIONS') != 'true'
                or os.environ.get('RUNNER_ENVIRONMENT') != 'github-hosted'):
            raise RuntimeError('desktop grant requires a disposable hosted Windows x64 VM')
        if os.environ.get('NIBOS_CI_DESKTOP_ACCESS_APPROVED') != 'true':
            raise RuntimeError('separate interactive-object permission approval is required')
        if read_control and any(os.environ.get(key) != 'true' for key in
                ('NIBOS_CI_STANDARD_USER_APPROVED', 'NIBOS_CI_READ_SECURITY_APPROVED')):
            raise RuntimeError('separate read-security permission approval is required')
        if station_attributes and os.environ.get('NIBOS_CI_STATION_ATTRIBUTES_APPROVED') != 'true':
            raise RuntimeError('separate station-attribute permission approval is required')
        # The existing fixture's hosted/admin/new-account guard runs first.
        self.n = native
        self.states = []
        self.changed = False
        self.restored = False
        self.thread = native.kernel.GetCurrentThreadId()
        self.borrowed = (native.user.GetProcessWindowStation(), native.user.GetThreadDesktop(self.thread))
        self._signatures()
        if native.desktop_names() != ('WinSta0', 'Default'):
            raise RuntimeError('only current WinSta0/Default objects are approved')
        self._visible(self.borrowed[0])
        self.sid = self._logon_sid(token, account_sid)
        if native.token_session_id(token) != native.process_session_id(native.kernel.GetCurrentProcess()):
            raise RuntimeError('fresh user token is outside the current session')
        try:
            for kind, name, opener, rights in [
                    ('station', 'WinSta0', lambda name, rights: native.user.OpenWindowStationW(name, False, rights), 0x60003),
                    ('desktop', 'Default', lambda name, rights: native.user.OpenDesktopW(name, 0, False, rights), 0x60001)]:
                handle = opener(name, rights)  # READ_CONTROL | WRITE_DAC plus object metadata only.
                native.check(handle, 'retain current ' + kind + ' permission handle')
                state = {'kind': kind, 'name': name, 'handle': handle, 'original': None,
                         'expected': None, 'attempted': False}
                self.states.append(state)
                self._identity(state)
                state['original'] = self._snapshot(handle)
                state['plan'] = plan_entries(state['original']['entries'], self.sid, kind,
                                             read_control=read_control, station_attributes=station_attributes)
        except Exception:
            self.close()
            raise

    def _signatures(self):
        n = self.n
        definitions = [
            (n.user, 'GetUserObjectSecurity', [PTR, C.POINTER(U32), PTR, U32, C.POINTER(U32)], BOOL),
            (n.user, 'SetUserObjectSecurity', [PTR, C.POINTER(U32), PTR], BOOL),
            (n.adv, 'IsValidSecurityDescriptor', [PTR], BOOL),
            (n.adv, 'GetSecurityDescriptorLength', [PTR], U32),
            (n.adv, 'GetSecurityDescriptorControl', [PTR, C.POINTER(C.c_uint16), C.POINTER(U32)], BOOL),
            (n.adv, 'GetSecurityDescriptorDacl', [PTR, C.POINTER(BOOL), C.POINTER(PTR), C.POINTER(BOOL)], BOOL),
            (n.adv, 'GetSecurityDescriptorSacl', [PTR, C.POINTER(BOOL), C.POINTER(PTR), C.POINTER(BOOL)], BOOL),
            (n.adv, 'GetSecurityDescriptorOwner', [PTR, C.POINTER(PTR), C.POINTER(BOOL)], BOOL),
            (n.adv, 'GetSecurityDescriptorGroup', [PTR, C.POINTER(PTR), C.POINTER(BOOL)], BOOL),
            (n.adv, 'IsValidSid', [PTR], BOOL),
            (n.adv, 'GetLengthSid', [PTR], U32),
            (n.adv, 'IsValidAcl', [PTR], BOOL),
            (n.adv, 'GetAclInformation', [PTR, PTR, U32, U32], BOOL),
            (n.adv, 'GetAce', [PTR, U32, C.POINTER(PTR)], BOOL),
            (n.adv, 'InitializeAcl', [PTR, U32, U32], BOOL),
            (n.adv, 'AddAce', [PTR, U32, U32, PTR, U32], BOOL),
            (n.adv, 'InitializeSecurityDescriptor', [PTR, U32], BOOL),
            (n.adv, 'SetSecurityDescriptorDacl', [PTR, BOOL, PTR, BOOL], BOOL),
            (n.adv, 'SetSecurityDescriptorControl', [PTR, C.c_uint16, C.c_uint16], BOOL),
            (n.adv, 'MakeSelfRelativeSD', [PTR, PTR, C.POINTER(U32)], BOOL),
            (n.kernel, 'GetProcessId', [PTR], U32),
            (n.kernel, 'GetProcessMitigationPolicy', [PTR, C.c_int, PTR, C.c_size_t], BOOL),
        ]
        for dll, name, args, result in definitions:
            function = getattr(dll, name)
            function.argtypes, function.restype = args, result

    def _visible(self, station):
        flags, length = (U32 * 3)(), U32()
        self.n.check(self.n.user.GetUserObjectInformationW(station, 1, flags, C.sizeof(flags), C.byref(length)),
                     'current station visibility')
        if length.value != 12 or not flags[2] & 1:
            raise RuntimeError('current station is not visible')

    def _identity(self, state):
        n = self.n
        if (n.kernel.GetCurrentThreadId() != self.thread or
                (n.user.GetProcessWindowStation(), n.user.GetThreadDesktop(self.thread)) != self.borrowed):
            raise RuntimeError('current interactive objects changed; preserve VM')
        for field, expected in [(2, state['name']), (3, 'WindowStation' if state['kind'] == 'station' else 'Desktop')]:
            text, length = C.create_unicode_buffer(256), U32()
            n.check(n.user.GetUserObjectInformationW(state['handle'], field, text, C.sizeof(text), C.byref(length)),
                    'retained interactive object identity')
            if not 2 <= length.value <= C.sizeof(text) or text.value != expected:
                raise RuntimeError('retained interactive object identity differs')
        self._visible(self.borrowed[0])

    @staticmethod
    def _inside(buffer, pointer, size):
        start = C.addressof(buffer)
        address = pointer.value if hasattr(pointer, 'value') else pointer
        if type(address) is not int or size < 0 or not start <= address <= start + C.sizeof(buffer) - size:
            raise RuntimeError('native security response points outside its buffer')
        return address

    def _sid(self, buffer, pointer, returned=None):
        address = self._inside(buffer, pointer, 8)
        n = self.n
        # Bound the entire variable SID before asking the native validator to read it.
        size = 8 + C.string_at(address + 1, 1)[0] * 4
        if not 12 <= size <= 68: raise RuntimeError('native SID length is invalid')
        self._inside(buffer, address, size)
        if returned is not None and address + size > C.addressof(buffer) + returned:
            raise RuntimeError('native SID lies beyond the returned response')
        n.check(n.adv.IsValidSid(address), 'native SID validation')
        if n.adv.GetLengthSid(address) != size: raise RuntimeError('native SID size differs')
        return C.string_at(address, size)

    def _logon_sid(self, token, account_sid):
        # Keep the original response allocation alive: its SID pointers are native addresses.
        user, length = C.create_string_buffer(4096), U32()
        self.n.check(self.n.adv.GetTokenInformation(token, 1, user, len(user), C.byref(length)), 'fresh token account')
        if not C.sizeof(PTR) <= length.value <= len(user): raise RuntimeError('fresh token user length is invalid')
        pointer = C.cast(user, C.POINTER(PTR)).contents
        self._sid(user, pointer, length.value)
        if self.n.sid_string(pointer) != account_sid: raise RuntimeError('fresh token account SID changed')
        elevation = U32()
        self.n.check(self.n.adv.GetTokenInformation(token, 20, C.byref(elevation), 4, C.byref(length)), 'fresh token elevation')
        if length.value != 4 or elevation.value: raise RuntimeError('fresh token is elevated')
        groups = C.create_string_buffer(4096)
        self.n.check(self.n.adv.GetTokenInformation(token, 28, groups, len(groups), C.byref(length)), 'fresh token logon SID')
        if not C.sizeof(TokenGroups) <= length.value <= len(groups): raise RuntimeError('logon SID response size is invalid')
        value = C.cast(groups, C.POINTER(TokenGroups)).contents
        if value.count != 1 or value.groups[0].attributes & 0xc0000014 != 0xc0000004:
            raise RuntimeError('token must have one enabled non-deny-only logon SID')
        return logon_sid_bytes(self._sid(groups, value.groups[0].sid, length.value))

    def verify_child(self, process, account_sid):
        token = PTR()
        self.n.check(self.n.adv.OpenProcessToken(process, 0x8, C.byref(token)), 'owned child logon token query')
        try:
            if self._logon_sid(token, account_sid) != self.sid:
                raise RuntimeError('owned child logon SID differs from the bounded grant')
        finally:
            self.n.check(self.n.kernel.CloseHandle(token), 'owned child logon token close')

    def object_label(self, state):
        """Read LABEL_SECURITY_INFORMATION with existing READ_CONTROL only.

        This does not request the audit SACL or enable a security privilege.
        Returned labels are observations, never authority to change a policy.
        """
        self._identity(state)
        n, wanted, length = self.n, U32(0x10), U32()
        ok = n.user.GetUserObjectSecurity(state['handle'], C.byref(wanted), None, 0, C.byref(length))
        if ok: raise RuntimeError('mandatory-label sizing unexpectedly returned an empty response')
        status = 0 if ok else C.get_last_error()
        if status != 122:
            return {'query_status': status, 'label_present': None, 'integrity_rid': None, 'policy_mask': None}
        if not 20 <= length.value <= 131072: raise RuntimeError('mandatory-label response exceeds bound')
        data = C.create_string_buffer(length.value)
        if not n.user.GetUserObjectSecurity(state['handle'], C.byref(wanted), data, len(data), C.byref(length)):
            return {'query_status': C.get_last_error(), 'label_present': None, 'integrity_rid': None, 'policy_mask': None}
        if not 20 <= length.value <= len(data): raise RuntimeError('mandatory-label response length changed')
        n.check(n.adv.IsValidSecurityDescriptor(data), 'mandatory-label descriptor validation')
        if n.adv.GetSecurityDescriptorLength(data) != length.value: raise RuntimeError('mandatory-label descriptor size differs')
        present, acl, defaulted = BOOL(), PTR(), BOOL()
        n.check(n.adv.GetSecurityDescriptorSacl(data, C.byref(present), C.byref(acl), C.byref(defaulted)), 'mandatory-label observation')
        if not present.value or not acl:
            return {'query_status': 0, 'label_present': False, 'integrity_rid': None, 'policy_mask': None}
        self._inside(data, acl, 8)
        size = int.from_bytes(C.string_at(acl.value + 2, 2), 'little')
        self._inside(data, acl, size)
        n.check(n.adv.IsValidAcl(acl), 'mandatory-label ACL validation')
        facts = AclSize()
        n.check(n.adv.GetAclInformation(acl, C.byref(facts), C.sizeof(facts), 2), 'mandatory-label ACL sizes')
        if not 8 <= facts.used <= size <= 65535 or facts.used + facts.free != size or facts.count > 1:
            raise RuntimeError('mandatory-label ACL is outside its bound')
        if facts.count == 0:
            return {'query_status': 0, 'label_present': False, 'integrity_rid': None, 'policy_mask': None}
        ace = PTR()
        n.check(n.adv.GetAce(acl, 0, C.byref(ace)), 'mandatory-label ACE observation')
        self._inside(data, ace, 20)
        if not acl.value + 8 <= ace.value or ace.value + 20 > acl.value + facts.used:
            raise RuntimeError('mandatory-label ACE lies outside its ACL')
        return {'query_status': 0, 'label_present': True} | mandatory_label(C.string_at(ace, 20))

    def token_boolean_observation(self, token, kind):
        if type(kind) is not int or kind not in (21, 29):
            raise RuntimeError('unsupported read-only child token selector')
        scalar, returned = U32(), U32()
        ok = self.n.adv.GetTokenInformation(token, kind, C.byref(scalar), 4, C.byref(returned))
        # Observations never authorize a grant/launch/cleanup. Preserve a native
        # response that differs from the documented DWORD instead of assuming
        # it is false or making an optional diagnostic stop the control.
        return {'query_status': 0 if ok else C.get_last_error(), 'returned_bytes': returned.value,
                'raw_scalar': scalar.value if ok and returned.value in (1, 4) else None,
                'value': bool(scalar.value) if ok and returned.value == 4 else None}

    def restricting_sid_observation(self, token):
        """Only a bounded count from TokenRestrictedSids; never a policy input."""
        data, returned = C.create_string_buffer(65536), U32()
        ok = self.n.adv.GetTokenInformation(token, 11, data, len(data), C.byref(returned))
        count = None
        if ok and 4 <= returned.value <= len(data):
            actual = U32.from_buffer(data).value
            required = TokenGroups.groups.offset + actual * C.sizeof(SidAttributes) if actual else 4
            if actual <= 256 and required <= returned.value:
                count = actual
        return {'query_status': 0 if ok else C.get_last_error(),
                'returned_bytes': returned.value, 'count': count}

    def startup_metadata(self, process, pid, account_sid):
        """Read-only queries against the exact retained fresh-user child."""
        n = self.n
        if (type(pid) is not int or pid <= 0 or n.kernel.GetProcessId(process) != pid
                or n.token_identity(process) != (account_sid, False)):
            raise RuntimeError('refuse startup metadata for a foreign or elevated child')
        token = PTR()
        n.check(n.adv.OpenProcessToken(process, 0x8, C.byref(token)), 'owned child integrity token query')
        try:
            data, length = C.create_string_buffer(4096), U32()
            n.check(n.adv.GetTokenInformation(token, 25, data, len(data), C.byref(length)), 'owned child integrity query')
            if not C.sizeof(SidAttributes) <= length.value <= len(data):
                raise RuntimeError('child integrity response exceeds bound')
            label = C.cast(data, C.POINTER(SidAttributes)).contents
            if not label.attributes & 0x20: raise RuntimeError('child token lacks an integrity label')
            rid = integrity_rid(self._sid(data, label.sid, length.value))
            properties = {}
            for kind, name in ((21, 'child_token_ever_filtered'), (29, 'child_is_app_container')):
                properties[name] = self.token_boolean_observation(token, kind)
            properties['child_restricting_sids'] = self.restricting_sid_observation(token)
        finally:
            n.check(n.kernel.CloseHandle(token), 'owned child integrity token close')
        flags = U32()
        ok = n.kernel.GetProcessMitigationPolicy(process, 4, C.byref(flags), C.sizeof(flags))
        status = 0 if ok else C.get_last_error()
        return properties | {'child_integrity_rid': rid, 'mitigation_query_status': status,
                'win32k_syscalls_disabled': bool(flags.value & 1) if ok else None,
                'system_call_policy_flags': flags.value if ok else None,
                'interactive_object_labels': {s['kind']: self.object_label(s) for s in self.states}}

    def _snapshot(self, handle):
        n = self.n
        wanted, length = U32(7), U32()  # OWNER | GROUP | DACL; never request/adjust SACL privilege.
        ok = n.user.GetUserObjectSecurity(handle, C.byref(wanted), None, 0, C.byref(length))
        if ok or C.get_last_error() != 122 or not 20 <= length.value <= 131072:
            raise RuntimeError('interactive security size query is invalid')
        data = C.create_string_buffer(length.value)
        n.check(n.user.GetUserObjectSecurity(handle, C.byref(wanted), data, len(data), C.byref(length)), 'interactive security snapshot')
        if not 20 <= length.value <= len(data): raise RuntimeError('interactive security response exceeds bound')
        n.check(n.adv.IsValidSecurityDescriptor(data), 'interactive descriptor validation')
        if n.adv.GetSecurityDescriptorLength(data) != length.value: raise RuntimeError('descriptor length differs')
        control, revision = C.c_uint16(), U32()
        n.check(n.adv.GetSecurityDescriptorControl(data, C.byref(control), C.byref(revision)), 'descriptor control')
        if revision.value != 1 or not control.value & 0x8000: raise RuntimeError('descriptor is not self-relative revision 1')
        present, acl, defaulted = BOOL(), PTR(), BOOL()
        n.check(n.adv.GetSecurityDescriptorDacl(data, C.byref(present), C.byref(acl), C.byref(defaulted)), 'descriptor DACL')
        if not present.value or not acl: raise RuntimeError('absent/null DACL is outside approval')
        self._inside(data, acl, 8)
        size = int.from_bytes(C.string_at(acl.value + 2, 2), 'little')
        self._inside(data, acl, size)
        n.check(n.adv.IsValidAcl(acl), 'native ACL validation')
        facts, acl_revision = AclSize(), U32()
        n.check(n.adv.GetAclInformation(acl, C.byref(facts), C.sizeof(facts), 2), 'native ACL sizes')
        n.check(n.adv.GetAclInformation(acl, C.byref(acl_revision), 4, 1), 'native ACL revision')
        if not 1 <= facts.count <= 256 or not 8 <= facts.used <= size <= 65535 or facts.used + facts.free != size or acl_revision.value not in (2, 4):
            raise RuntimeError('unsupported native ACL shape')
        entries = []
        for index in range(facts.count):
            ace = PTR()
            n.check(n.adv.GetAce(acl, index, C.byref(ace)), 'native ACE observation')
            self._inside(data, ace, 4)
            length_ace = int.from_bytes(C.string_at(ace.value + 2, 2), 'little')
            if not acl.value + 8 <= ace.value or ace.value + length_ace > acl.value + facts.used:
                raise RuntimeError('native ACE lies outside the used DACL')
            entry = C.string_at(ace, length_ace)
            ace_fields(entry)
            entries.append(entry)
        owners = []
        for function in (n.adv.GetSecurityDescriptorOwner, n.adv.GetSecurityDescriptorGroup):
            sid, ignored = PTR(), BOOL()
            n.check(function(data, C.byref(sid), C.byref(ignored)), 'descriptor owner/group')
            owners.append(self._sid(data, sid))
        return {'raw': data.raw[:length.value], 'entries': tuple(entries), 'revision': acl_revision.value,
                'control': control.value, 'defaulted': bool(defaulted.value), 'owners': tuple(owners)}

    def _set_plan(self, state):
        n, before = self.n, state['original']
        size = 8 + sum(map(len, state['plan']))
        if size > 65535: raise RuntimeError('planned ACL exceeds native bound')
        acl = C.create_string_buffer(size)
        n.check(n.adv.InitializeAcl(acl, size, before['revision']), 'native ACL initialization')
        for entry in state['plan']:
            data = C.create_string_buffer(entry)
            n.check(n.adv.AddAce(acl, before['revision'], 0xffffffff, data, len(entry)), 'native ACE preservation')
        n.check(n.adv.IsValidAcl(acl), 'planned native ACL validation')
        absolute = C.create_string_buffer(64)  # At least sizeof(SECURITY_DESCRIPTOR) on x64.
        n.check(n.adv.InitializeSecurityDescriptor(absolute, 1), 'native descriptor initialization')
        n.check(n.adv.SetSecurityDescriptorDacl(absolute, True, acl, before['defaulted']), 'native descriptor DACL plan')
        n.check(n.adv.SetSecurityDescriptorControl(absolute, 0x1500, before['control'] & 0x1500), 'preserve DACL control')
        length = U32()
        ok = n.adv.MakeSelfRelativeSD(absolute, None, C.byref(length))
        if ok or C.get_last_error() != 122 or not 20 <= length.value <= 131072:
            raise RuntimeError('planned relative descriptor size is invalid')
        relative = C.create_string_buffer(length.value)
        n.check(n.adv.MakeSelfRelativeSD(absolute, relative, C.byref(length)), 'native relative descriptor plan')
        state['attempted'] = True
        self.changed = True
        wanted = U32(4)  # DACL only. Owner, group and SACL are not written.
        n.check(n.user.SetUserObjectSecurity(state['handle'], C.byref(wanted), relative), 'bounded interactive-object grant')

    def apply(self):
        for state in self.states:
            self._identity(state)
            if self._snapshot(state['handle'])['raw'] != state['original']['raw']:
                raise RuntimeError('original interactive security changed before grant')
        for state in self.states:
            self._identity(state)
            if self._snapshot(state['handle'])['raw'] != state['original']['raw']:
                raise RuntimeError('interactive security changed during grant preparation')
            self._set_plan(state)
            after, before = self._snapshot(state['handle']), state['original']
            if (after['entries'] != state['plan'] or any(after[k] != before[k] for k in ('revision', 'owners', 'control', 'defaulted'))):
                raise RuntimeError('native grant differs from the bounded plan; preserve VM')
            state['expected'] = after['raw']

    def launch_desktop(self):
        """Name only the retained current objects, after the exact grant is verified.

        This assigns the child to the caller's checked objects. It neither
        switches the caller's desktop nor discovers/opens another session.
        """
        if self.restored or len(self.states) != 2 or any(s['expected'] is None for s in self.states):
            raise RuntimeError('complete current-object grant is required before child launch')
        for state in self.states:
            self._identity(state)
            if self._snapshot(state['handle'])['raw'] != state['expected']:
                raise RuntimeError('interactive security changed before explicit child assignment')
        return 'WinSta0\\Default'

    def restore(self, settled, context_safe):
        # Validate ALL objects before changing either; never partially roll back a foreign state.
        checks = []
        for state in self.states:
            if settled is not True or context_safe is not True:
                raise RuntimeError('unknown child or thread context; preserve disposable VM')
            self._identity(state)
            current = self._snapshot(state['handle'])['raw']
            checks.append(rollback_allowed(current, state['original']['raw'], state['expected'], settled, context_safe))
        for state, restore in zip(self.states, checks):
            self._identity(state)
            current = self._snapshot(state['handle'])['raw']
            if rollback_allowed(current, state['original']['raw'], state['expected'], settled, context_safe) != restore:
                raise RuntimeError('interactive security changed during restoration')
            if restore:
                data, wanted = C.create_string_buffer(state['original']['raw']), U32(4)
                self.n.check(self.n.user.SetUserObjectSecurity(state['handle'], C.byref(wanted), data), 'original DACL restoration')
            if self._snapshot(state['handle'])['raw'] != state['original']['raw']:
                raise RuntimeError('original interactive security restoration not confirmed')
        self.restored = True

    def report(self):
        return {'temporary_logon_sid_grant_used': self.changed, 'original_descriptors_restored': self.restored,
                'station_mask': self.masks['station'], 'desktop_mask': self.masks['desktop']}

    def close(self):
        failures = []
        for state in reversed(self.states):
            if state.get('handle'):
                close = self.n.user.CloseWindowStation if state['kind'] == 'station' else self.n.user.CloseDesktop
                try: self.n.check(close(state['handle']), 'interactive permission handle close')
                except Exception as error: failures.append(error)
                state['handle'] = None
        if failures: raise ExceptionGroup('interactive permission handle cleanup failed', failures)
