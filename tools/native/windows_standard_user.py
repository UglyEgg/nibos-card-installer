#!/usr/bin/env python3
"""Opt-in disposable-runner standard account preflight. No installer or media access."""
import argparse
import ctypes as C
from ctypes import wintypes as W
import json
import os
from pathlib import Path
import secrets
import stat
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[2]
U32, PTR = C.c_uint32, C.c_void_p
PROFILE_KEY = r'SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList'
PROFILE_PATH_CHARS = 260  # CreateProfile's RPC output bound, not the general NT path limit.
STARTUP_STAGES = ['entered','host-context-checked','own-token-verified',
                  'before-host-observation','host-observation-returned','receipt-synchronized']


def _stage_observation(path, stages):
    """Bounded owned-child diagnostics, never a receipt or cleanup authority."""
    try:
        value=path.lstat()
        if (not stat.S_ISREG(value.st_mode) or getattr(value,'st_file_attributes',0)&0x400
                or value.st_nlink!=1 or value.st_size>1024): return {'state':'invalid'}
        data=path.read_bytes()
        if len(data)>1024: return {'state':'invalid'}
        # A concurrent append may leave the final label incomplete. Only full
        # newline-terminated stages are observations; never echo arbitrary data.
        lines=data.split(b'\n')[:-1]
        labels=[s.encode('ascii') for s in stages]
        if not lines or lines!=labels[:len(lines)]: return {'state':'invalid'}
        return {'state':'observed','last_stage':stages[len(lines)-1]}
    except FileNotFoundError: return {'state':'absent'}
    except OSError: return {'state':'unavailable'}


def startup_observation(path):
    return _stage_observation(path, STARTUP_STAGES)


def native_loader_observation(path):
    return _stage_observation(path, ['entered', 'before-user32-load', 'user32-load-returned', 'user32-loaded', 'done'])


def native_loader_diagnostics(path):
    """A bounded diagnostic snapshot, never admission or cleanup authority."""
    try:
        item = path.lstat()
        if (not stat.S_ISREG(item.st_mode) or item.st_nlink != 1 or item.st_size > 4096
                or getattr(item, 'st_file_attributes', 0) & 0x400):
            return {'state': 'invalid'}
        with path.open('rb') as stream:
            raw = stream.read(4097)
        if len(raw) > 4096: return {'state': 'invalid'}
        value = json.loads(raw)
        booleans = {'observer_registered', 'observer_removed', 'self_test_before_caught',
                    'self_test_after_caught', 'module_loaded', 'unload_attempted'}
        integers = {'load_status', 'unload_status', 'total'}
        if (type(value) is not dict or set(value) != booleans | integers | {'samples'}
                or any(type(value[k]) is not bool for k in booleans)
                or any(type(value[k]) is not int or not 0 <= value[k] <= 0xffffffff for k in integers)
                or type(value['samples']) is not list or len(value['samples']) > 16
                or len(value['samples']) > value['total']):
            return {'state': 'invalid'}
        for sample in value['samples']:
            if (type(sample) is not dict or set(sample) != {'code', 'flags', 'phase'}
                    or any(type(sample[k]) is not int or not 0 <= sample[k] <= 0xffffffff for k in ('code', 'flags'))
                    or type(sample['phase']) is not int or sample['phase'] not in (0, 1, 2)):
                return {'state': 'invalid'}
        # ExceptionFlags may include reserved system flags. Preserve their raw
        # value; test only documented EXCEPTION_NONCONTINUABLE, not exact zero.
        def self_test_indices(code):
            return [i for i, sample in enumerate(value['samples'])
                    if sample['code'] == code and sample['phase'] == 0 and not sample['flags'] & 1]
        before, after = self_test_indices(0xe0424e49), self_test_indices(0xe0424e4a)
        window = (len(before) == len(after) == 1 and before[0] < after[0]
            and all(before[0] < i < after[0] for i, s in enumerate(value['samples']) if s['phase'] == 1)
            and all(i > after[0] for i, s in enumerate(value['samples']) if s['phase'] == 2))
        value['sensor_self_test_passed'] = (value['observer_registered'] and value['self_test_before_caught']
            and value['self_test_after_caught'] and window)
        value['records_snapshot_complete'] = value['total'] == len(value['samples']) and value['total'] <= 16
        value['records_truncated'] = value['total'] > 16
        return {'state': 'observed'} | value
    except FileNotFoundError: return {'state': 'absent'}
    except OSError: return {'state': 'unavailable'}
    except (ValueError, UnicodeError): return {'state': 'invalid'}




class User1(C.Structure):
    _fields_ = [('name', W.LPWSTR), ('password', W.LPWSTR), ('password_age', U32),
                ('privilege', U32), ('home', W.LPWSTR), ('comment', W.LPWSTR),
                ('flags', U32), ('script', W.LPWSTR)]


class User23(C.Structure):
    _fields_ = [('name', W.LPWSTR), ('full_name', W.LPWSTR), ('comment', W.LPWSTR),
                ('flags', U32), ('sid', PTR)]


class Startup(C.Structure):
    _fields_ = [('cb', U32), ('reserved', W.LPWSTR), ('desktop', W.LPWSTR),
                ('title', W.LPWSTR), ('x', U32), ('y', U32), ('width', U32),
                ('height', U32), ('chars_x', U32), ('chars_y', U32),
                ('fill', U32), ('flags', U32), ('show', C.c_uint16),
                ('reserved_size', C.c_uint16), ('reserved_bytes', PTR),
                ('stdin', PTR), ('stdout', PTR), ('stderr', PTR)]


class Process(C.Structure):
    _fields_ = [('process', PTR), ('thread', PTR), ('pid', U32), ('tid', U32)]


def host_guard():
    if (sys.platform != 'win32' or C.sizeof(PTR) != 8
            or os.environ.get('GITHUB_ACTIONS') != 'true'
            or os.environ.get('RUNNER_ENVIRONMENT') != 'github-hosted'):
        raise RuntimeError('requires an explicitly approved disposable hosted Windows x64 VM')


def host_station_preflight():
    # Metadata-only observer in the current runner context, BEFORE account APIs.
    # A missing split token is expected on some administrator runners; it cannot
    # conceal the independently required visible-station observation.
    worker = ROOT / 'tools/native-worker/target/debug/nibos-native-io-worker.exe'
    result = subprocess.run([str(worker), '--ci-gui-host-preflight'], capture_output=True, timeout=15)
    if len(result.stdout) > 16384 or len(result.stderr) > 16384:
        raise RuntimeError('host station preflight exceeded its bound')
    report = json.loads(result.stdout)
    if (not isinstance(report, dict) or report.get('visible_window_station_verified') is not True
            or report.get('physical_device_opened') is not False):
        detail = report.get('error') if isinstance(report, dict) else None
        raise RuntimeError('host has no qualified visible window station; no account created'
                           + (': ' + detail[:512] if isinstance(detail, str) else ''))
    return report


def host_build_preflight():
    worker=ROOT/'tools/native-worker/target/debug/nibos-native-io-worker.exe'
    result=subprocess.run([str(worker),'--build-info'],capture_output=True,timeout=15)
    if result.returncode or len(result.stdout)>4096 or len(result.stderr)>4096:
        raise RuntimeError('fixed observer build preflight failed before account creation')
    report=json.loads(result.stdout)
    if (not isinstance(report,dict) or report.get('kind')!='ci-only-opened-capability-worker'
            or report.get('platform')!='windows' or report.get('production_helper') is not False
            or report.get('crt_static') is not True):
        raise RuntimeError('observer must match the static-CRT package contract; no account created')


def registry_value(sid):
    import winreg
    try:
        with winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE, PROFILE_KEY + '\\' + sid) as key:
            value, kind = winreg.QueryValueEx(key, 'ProfileImagePath')
            if kind not in (winreg.REG_SZ, winreg.REG_EXPAND_SZ):
                raise RuntimeError('unexpected owned profile registry type')
            return Path(os.path.expandvars(value))
    except FileNotFoundError:
        return None


def profile_unloaded(sid):
    import winreg
    try:
        with winreg.OpenKey(winreg.HKEY_USERS, sid):
            return False
    except FileNotFoundError:
        return True


def profile_namespaces(profiles):
    import winreg
    names = []
    with winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE, PROFILE_KEY) as key:
        for index in range(1025):
            try: names.append(winreg.EnumKey(key, index))
            except OSError as error:
                if error.winerror != 259: raise
                break
        else: raise RuntimeError('profile registry inventory exceeded its bound')
    directories = sorted(p.name for p in profiles.iterdir())
    if len(directories) > 1024: raise RuntimeError('profile directory inventory exceeded its bound')
    return sorted(names), directories


class Native:
    def __init__(self):
        self.net = C.WinDLL('netapi32', use_last_error=True)
        self.adv = C.WinDLL('advapi32', use_last_error=True)
        self.kernel = C.WinDLL('kernel32', use_last_error=True)
        self.userenv = C.WinDLL('userenv', use_last_error=True)
        self.user = C.WinDLL('user32', use_last_error=True)
        self.context_safe = True
        signatures = [
            (self.net, 'NetUserGetInfo', [W.LPCWSTR, W.LPCWSTR, U32, C.POINTER(PTR)], U32),
            (self.net, 'NetUserAdd', [W.LPCWSTR, U32, PTR, C.POINTER(U32)], U32),
            (self.net, 'NetUserDel', [W.LPCWSTR, W.LPCWSTR], U32),
            (self.net, 'NetUserEnum', [W.LPCWSTR, U32, U32, C.POINTER(PTR), U32, C.POINTER(U32), C.POINTER(U32), C.POINTER(U32)], U32),
            (self.net, 'NetApiBufferFree', [PTR], U32),
            (self.net, 'NetUserGetLocalGroups', [W.LPCWSTR, W.LPCWSTR, U32, U32, C.POINTER(PTR), U32, C.POINTER(U32), C.POINTER(U32)], U32),
            (self.net, 'NetLocalGroupAddMembers', [W.LPCWSTR, W.LPCWSTR, U32, PTR, U32], U32),
            (self.adv, 'ConvertSidToStringSidW', [PTR, C.POINTER(PTR)], W.BOOL),
            (self.adv, 'ConvertStringSidToSidW', [W.LPCWSTR, C.POINTER(PTR)], W.BOOL),
            (self.adv, 'LookupAccountSidW', [W.LPCWSTR, PTR, W.LPWSTR, C.POINTER(U32), W.LPWSTR, C.POINTER(U32), C.POINTER(U32)], W.BOOL),
            (self.adv, 'LogonUserW', [W.LPCWSTR, W.LPCWSTR, W.LPCWSTR, U32, U32, C.POINTER(PTR)], W.BOOL),
            (self.adv, 'OpenProcessToken', [PTR, U32, C.POINTER(PTR)], W.BOOL),
            (self.adv, 'GetTokenInformation', [PTR, U32, PTR, U32, C.POINTER(U32)], W.BOOL),
            (self.adv, 'CreateProcessWithTokenW', [PTR, U32, W.LPCWSTR, W.LPWSTR, U32, PTR, W.LPCWSTR, C.POINTER(Startup), C.POINTER(Process)], W.BOOL),
            (self.adv, 'ImpersonateLoggedOnUser', [PTR], W.BOOL),
            (self.adv, 'RevertToSelf', [], W.BOOL),
            (self.kernel, 'CreateFileW', [W.LPCWSTR,U32,U32,PTR,U32,U32,PTR], PTR),
            (self.kernel, 'GetCurrentThreadId', [], U32),
            (self.user, 'GetProcessWindowStation', [], PTR),
            (self.user, 'GetThreadDesktop', [U32], PTR),
            (self.user, 'GetUserObjectInformationW', [PTR,C.c_int,PTR,U32,C.POINTER(U32)], W.BOOL),
            (self.user, 'OpenWindowStationW', [W.LPCWSTR,W.BOOL,U32], PTR),
            (self.user, 'OpenDesktopW', [W.LPCWSTR,U32,W.BOOL,U32], PTR),
            (self.user, 'CloseWindowStation', [PTR], W.BOOL),
            (self.user, 'CloseDesktop', [PTR], W.BOOL),
            (self.kernel, 'GetCurrentProcess', [], PTR),
            (self.kernel, 'CloseHandle', [PTR], W.BOOL),
            (self.kernel, 'LocalFree', [PTR], PTR),
            (self.kernel, 'ResumeThread', [PTR], U32),
            (self.kernel, 'WaitForSingleObject', [PTR, U32], U32),
            (self.kernel, 'GetExitCodeProcess', [PTR, C.POINTER(U32)], W.BOOL),
            (self.kernel, 'TerminateProcess', [PTR, U32], W.BOOL),
            (self.userenv, 'CreateProfile', [W.LPCWSTR, W.LPCWSTR, W.LPWSTR, U32], C.c_int32),
            (self.userenv, 'GetProfilesDirectoryW', [W.LPWSTR, C.POINTER(U32)], W.BOOL),
            (self.userenv, 'DeleteProfileW', [W.LPCWSTR, W.LPCWSTR, W.LPCWSTR], W.BOOL),
        ]
        for dll, name, args, result in signatures:
            function = getattr(dll, name)
            function.argtypes, function.restype = args, result

    @staticmethod
    def check(ok, label):
        if not ok:
            raise RuntimeError(label + ' failed; OS status ' + str(C.get_last_error()))

    def sid_string(self, sid):
        value = PTR()
        self.check(self.adv.ConvertSidToStringSidW(sid, C.byref(value)), 'SID conversion')
        try:
            return C.wstring_at(value)
        finally:
            self.kernel.LocalFree(value)

    def account_sid(self, name):
        data = PTR()
        status = self.net.NetUserGetInfo(None, name, 23, C.byref(data))
        try:
            if status == 2221:  # NERR_UserNotFound only; preserve ambiguous accounts.
                return None
            if status:
                raise RuntimeError('owned account query failed; status ' + str(status))
            return self.sid_string(C.cast(data, C.POINTER(User23)).contents.sid)
        finally:
            if data: self.net.NetApiBufferFree(data)

    def token_identity(self, process):
        token = PTR()
        self.check(self.adv.OpenProcessToken(process, 0x8, C.byref(token)), 'process token open')
        try:
            data, length, elevation = C.create_string_buffer(4096), U32(), U32()
            self.check(self.adv.GetTokenInformation(token, 1, data, len(data), C.byref(length)), 'token user query')
            if not C.sizeof(PTR) <= length.value <= len(data):
                raise RuntimeError('token user response size is invalid')
            sid = self.sid_string(C.cast(data, C.POINTER(PTR)).contents)
            self.check(self.adv.GetTokenInformation(token, 20, C.byref(elevation), C.sizeof(elevation), C.byref(length)), 'token elevation query')
            if length.value != C.sizeof(elevation):
                raise RuntimeError('token elevation response size is invalid')
            return sid, bool(elevation.value)
        finally:
            self.kernel.CloseHandle(token)

    def system_startup_control(self, token, environment, system, sid):
        """Fixed OS command, same native logon/flags, no input script or GUI claim."""
        executable=Path(system)/'System32/cmd.exe'
        if executable.is_symlink() or not executable.is_file():
            raise RuntimeError('fixed Windows startup control is unavailable')
        command=C.create_unicode_buffer(subprocess.list2cmdline([str(executable),'/d','/c','exit','0']))
        startup=Startup(cb=C.sizeof(Startup)); process=Process(); resumed=False
        try:
            self.check(self.adv.CreateProcessWithTokenW(token,1,str(executable),command,0x08000404,
                environment,system,C.byref(startup),C.byref(process)),'owned system-control suspended creation')
            if self.token_identity(process.process)!=(sid,False):
                raise RuntimeError('owned system-control child SID/elevation differs')
            if self.kernel.ResumeThread(process.thread)!=1:
                raise RuntimeError('owned system-control resume failed')
            resumed=True
            wait=self.kernel.WaitForSingleObject(process.process,30000)
            if wait!=0:
                raise RuntimeError('owned Windows system control did not complete; wait status '+str(wait)
                    + '; observer not launched; no concurrent account cleanup')
            code=U32()
            self.check(self.kernel.GetExitCodeProcess(process.process,C.byref(code)),'owned system-control exit')
            if code.value!=0: raise RuntimeError('owned Windows system control exited with status '+str(code.value))
            return {'owned_windows_system_command_completed':True,'actual_standard_child_identity_checked':True,
                    'installed_gui_tested':False}
        finally:
            if process.process and not resumed:
                self.kernel.TerminateProcess(process.process,1)
                self.kernel.WaitForSingleObject(process.process,5000)
            for handle in (process.thread,process.process):
                if handle: self.kernel.CloseHandle(handle)

    def native_startup_control(self, token, environment, system, sid, grant, temporary, nonce, state, mode='full'):
        """Fixed MSVC /MT control separates native startup from the Rust observer."""
        variants = {'kernel': ('kernel-control.exe', 'nibos-c-kernel-startup-', b'entered\nkernel-only\ndone\n'),
                    'win32u': ('win32u-control.exe', 'nibos-c-win32u-startup-', b'entered\nmodule-loaded\ndone\n'),
                    'gdi32': ('gdi32-control.exe', 'nibos-c-gdi32-startup-', b'entered\nmodule-loaded\ndone\n'),
                    'gdi32_gui': ('gdi32-gui-control.exe', 'nibos-c-gdi32-gui-startup-', b'entered\nmodule-loaded\ndone\n'),
                    'loader': ('loader-control.exe', 'nibos-c-loader-startup-', b'entered\nbefore-user32-load\nuser32-load-returned\nuser32-loaded\ndone\n'),
                    'desktop': ('desktop-control.exe', 'nibos-c-desktop-startup-', b'entered\ndesktop\ndone\n'),
                    'full': ('control.exe', 'nibos-c-startup-', b'entered\ndesktop\nknown-folder\ndone\n')}
        if type(mode) is not str or mode not in variants:
            raise RuntimeError('unsupported fixed native startup control')
        filename, prefix, expected = variants[mode]
        executable = ROOT / 'out/windows-logon-control' / filename
        marker = temporary / (prefix + nonce + '.txt')
        diagnostic = temporary / ('nibos-c-loader-diagnostic-' + nonce + '.json')
        if (len(nonce) != 32 or any(c not in '0123456789abcdef' for c in nonce)
                or executable.is_symlink() or not executable.is_file() or executable.stat().st_file_attributes & 0x400
                or os.path.lexists(marker) or (mode == 'loader' and os.path.lexists(diagnostic))):
            raise RuntimeError('fixed native control or new marker identity is invalid')
        effective = self.observer_access(token, executable)
        print('OWNED_NATIVE_CONTROL_ACCESS=' + json.dumps({'kind': mode} | effective, sort_keys=True), file=sys.stderr)
        if any(effective.get(key) is not True for key in ('new_user_read_execute_access_verified',
                'new_user_station_metadata_access_verified', 'new_user_desktop_window_access_verified')):
            raise RuntimeError('fresh user lacks effective native-control or interactive-object access')
        command = C.create_unicode_buffer(subprocess.list2cmdline([str(executable)]))
        startup = Startup(cb=C.sizeof(Startup), desktop=grant.launch_desktop())
        process, resumed, identity_verified = Process(), False, False
        try:
            state['settled'] = False
            self.check(self.adv.CreateProcessWithTokenW(token, 1, str(executable), command, 0x08000404,
                environment, system, C.byref(startup), C.byref(process)), 'owned native-control suspended creation')
            if self.token_identity(process.process) != (sid, False):
                raise RuntimeError('native-control child SID or elevation differs')
            grant.verify_child(process.process, sid)
            metadata = grant.startup_metadata(process.process, process.pid, sid)
            metadata['fresh_logon_read_security'] = self.read_security_access(token)
            metadata['owned_profile_loaded_before_resume'] = not profile_unloaded(sid)
            identity_verified = True
            print('OWNED_NATIVE_STARTUP_POLICY=' + json.dumps({'kind': mode} | metadata, sort_keys=True), file=sys.stderr)
            if self.kernel.ResumeThread(process.thread) != 1: raise RuntimeError('native-control resume failed')
            resumed = True
            wait = self.kernel.WaitForSingleObject(process.process, 30000)
            if mode == 'loader':
                print('OWNED_NATIVE_LOADER_PROGRESS='+json.dumps(native_loader_observation(marker),sort_keys=True),file=sys.stderr)
                print('OWNED_NATIVE_LOADER_DIAGNOSTICS='+json.dumps(native_loader_diagnostics(diagnostic),sort_keys=True),file=sys.stderr)
            if wait != 0:
                raise RuntimeError('native-control completion unknown; wait status ' + str(wait)
                                   + '; marker present=' + str(os.path.lexists(marker)))
            code = U32()
            self.check(self.kernel.GetExitCodeProcess(process.process, C.byref(code)), 'native-control exit')
            state['settled'] = True
            if code.value != 0: raise RuntimeError('native-control exit status ' + str(code.value))
            value = marker.lstat()
            if (not stat.S_ISREG(value.st_mode) or value.st_nlink != 1 or value.st_file_attributes & 0x400
                    or value.st_size != len(expected) or marker.read_bytes() != expected):
                raise RuntimeError('native-control marker is not the exact complete observation')
            return {'native_c_control_completed': True, 'actual_standard_child_identity_checked': True,
                    'current_visible_desktop_verified': mode in ('desktop', 'full'), 'known_folder_query_completed': mode == 'full',
                    'user32_dynamic_load_completed': mode == 'loader',
                    'native_control_kind': mode,
                    'installed_gui_tested': False}
        finally:
            if process.process and not identity_verified:
                self.context_safe = False
            if process.process and not resumed:
                self.kernel.TerminateProcess(process.process, 1)
                state['settled'] = self.kernel.WaitForSingleObject(process.process, 5000) == 0
            for handle in (process.thread, process.process):
                if handle: self.kernel.CloseHandle(handle)


    def read_security_access(self, token):
        """Observe READ_CONTROL on the same current objects; never grant it."""
        station_name, desktop_name = self.desktop_names()
        self.check(self.adv.ImpersonateLoggedOnUser(token), 'owned read-security impersonation')
        self.context_safe = False
        try:
            result = {}
            for kind, opened, close in [
                    ('station', lambda: self.user.OpenWindowStationW(station_name, False, 0x20000), self.user.CloseWindowStation),
                    ('desktop', lambda: self.user.OpenDesktopW(desktop_name, 0, False, 0x20000), self.user.CloseDesktop)]:
                handle = opened()
                result[kind + '_read_control_verified'] = bool(handle)
                result[kind + '_status'] = 0 if handle else C.get_last_error()
                if handle: self.check(close(handle), 'owned read-security handle close')
            return result
        finally:
            self.context_safe = bool(self.adv.RevertToSelf())
            if not self.context_safe: raise RuntimeError('read-security thread context restoration unknown')


    def observer_access(self,token,worker):
        """Observe exact new-user read/execute access, without changing any ACL."""
        station_name,desktop_name=self.desktop_names()
        self.check(self.adv.ImpersonateLoggedOnUser(token),'owned observer access impersonation')
        self.context_safe=False
        try:
            # FILE_GENERIC_READ | FILE_GENERIC_EXECUTE, OPEN_EXISTING. This
            # observation neither writes nor launches the artifact as root.
            handle=self.kernel.CreateFileW(str(worker),0x1200a9,7,None,3,0x80,None)
            if handle==PTR(-1).value:
                return {'new_user_read_execute_access_verified':False,'os_status':C.get_last_error()}
            self.check(self.kernel.CloseHandle(handle),'owned observer access handle close')
            result={'new_user_read_execute_access_verified':True,'os_status':0}
            station=self.user.OpenWindowStationW(station_name,False,3)  # ENUMDESKTOPS | READATTRIBUTES
            result['new_user_station_metadata_access_verified']=bool(station)
            result['station_status']=0 if station else C.get_last_error()
            if station: self.check(self.user.CloseWindowStation(station),'owned station metadata handle close')
            # Request only the capabilities needed by a normal window owner.
            # Opening checks access; no window is created and no station/desktop
            # is switched or modified, nor is any DACL changed.
            desktop=self.user.OpenDesktopW(desktop_name,0,False,0x87)  # READOBJECTS | CREATEWINDOW | CREATEMENU | WRITEOBJECTS
            result['new_user_desktop_window_access_verified']=bool(desktop)
            result['desktop_status']=0 if desktop else C.get_last_error()
            if desktop: self.check(self.user.CloseDesktop(desktop),'owned desktop metadata handle close')
            return result
        finally:
            self.context_safe=bool(self.adv.RevertToSelf())
            if not self.context_safe:
                raise RuntimeError('original thread context restoration unknown; no account cleanup or child launch')

    def token_session_id(self,token):
        value,length=U32(),U32()
        self.check(self.adv.GetTokenInformation(token,12,C.byref(value),C.sizeof(value),C.byref(length)),
                   'token session query')
        if length.value!=C.sizeof(value):
            raise RuntimeError('token session response size is invalid')
        return value.value

    def process_session_id(self,process):
        token=PTR()
        self.check(self.adv.OpenProcessToken(process,0x8,C.byref(token)), 'process session token open')
        try:
            return self.token_session_id(token)
        finally:
            self.check(self.kernel.CloseHandle(token),'process session token close')

    def child_token_context(self,process,logon_token,sid):
        """Query session metadata only; no impersonation or access-grant claim.

        TOKEN_DUPLICATE is not available in every runner context. This requires
        only the TOKEN_QUERY access already used for the child's SID/elevation.
        The original desktop access checks still decide whether to resume.
        """
        if self.token_identity(process)!=(sid,False):
            raise RuntimeError('refuse session observation for a foreign or elevated child')
        caller=self.process_session_id(self.kernel.GetCurrentProcess())
        child=self.process_session_id(process)
        original=self.token_session_id(logon_token)
        return {'caller_token_session_id':caller,'child_token_session_id':child,
                'original_token_session_id':original,'child_in_caller_session':child==caller,
                'original_and_child_session_match':original==child}

    def desktop_names(self):
        # Borrowed current objects: do not close, switch or change permissions.
        station=self.user.GetProcessWindowStation()
        desktop=self.user.GetThreadDesktop(self.kernel.GetCurrentThreadId())
        names=[]
        for handle in (station,desktop):
            if not handle: raise RuntimeError('current interactive object identity unavailable')
            buffer=C.create_unicode_buffer(256); length=U32()
            self.check(self.user.GetUserObjectInformationW(handle,2,buffer,C.sizeof(buffer),C.byref(length)),
                       'current interactive object name')
            if not 2<=length.value<=C.sizeof(buffer) or not buffer.value or '\\' in buffer.value:
                raise RuntimeError('current interactive object name is outside its bound')
            names.append(buffer.value)
        return tuple(names)

    def users_group(self):
        sid = PTR()
        self.check(self.adv.ConvertStringSidToSidW('S-1-5-32-545', C.byref(sid)), 'built-in Users SID')
        try:
            name, domain, length, domain_length, kind = C.create_unicode_buffer(256), C.create_unicode_buffer(256), U32(256), U32(256), U32()
            self.check(self.adv.LookupAccountSidW(None, sid, name, C.byref(length), domain, C.byref(domain_length), C.byref(kind)), 'built-in Users name')
            return name.value
        finally:
            self.kernel.LocalFree(sid)

    def groups(self, name):
        data, count, total = PTR(), U32(), U32()
        status = self.net.NetUserGetLocalGroups(None, name, 0, 1, C.byref(data), 65536, C.byref(count), C.byref(total))
        try:
            if status or count.value != total.value or count.value > 32:
                raise RuntimeError('cannot establish complete owned group membership')
            values = C.cast(data, C.POINTER(W.LPWSTR))
            return [values[i] for i in range(count.value)]
        finally:
            if data: self.net.NetApiBufferFree(data)

    def accounts(self):
        data, count, total, resume = PTR(), U32(), U32(), U32()
        status = self.net.NetUserEnum(None, 0, 0, C.byref(data), 65536, C.byref(count), C.byref(total), C.byref(resume))
        try:
            if status or resume.value or count.value != total.value or count.value > 1024:
                raise RuntimeError('complete account inventory unavailable')
            values = C.cast(data, C.POINTER(W.LPWSTR))
            return sorted(values[i] for i in range(count.value))
        finally:
            if data: self.net.NetApiBufferFree(data)

    def ensure_users_only(self, name, sid):
        group = self.users_group()
        groups = self.groups(name)
        if groups == []:
            pointer = PTR()
            self.check(self.adv.ConvertStringSidToSidW(sid, C.byref(pointer)), 'owned SID')
            try:
                member = PTR(pointer.value)
                status = self.net.NetLocalGroupAddMembers(None, group, 0, C.byref(member), 1)
                if status: raise RuntimeError('owned Users membership creation failed; status ' + str(status))
            finally:
                self.kernel.LocalFree(pointer)
        if self.groups(name) != [group]:
            raise RuntimeError('owned account is not exclusively in the built-in Users group')

    @staticmethod
    def owned_window_classes(pid):
        user = C.WinDLL('user32', use_last_error=True)
        callback_type = C.WINFUNCTYPE(W.BOOL, PTR, C.c_ssize_t)
        user.EnumWindows.argtypes, user.EnumWindows.restype = [callback_type, C.c_ssize_t], W.BOOL
        user.GetWindowThreadProcessId.argtypes = [PTR, C.POINTER(U32)]
        user.GetClassNameW.argtypes, user.GetClassNameW.restype = [PTR, W.LPWSTR, C.c_int], C.c_int
        classes = []
        @callback_type
        def visit(window, _):
            owner = U32()
            user.GetWindowThreadProcessId(window, C.byref(owner))
            if owner.value == pid and len(classes) < 8:
                name = C.create_unicode_buffer(128)
                if user.GetClassNameW(window,name,len(name)):
                    classes.append(name.value if name.value in ('#32770','ConsoleWindowClass') else '<other>')
            return True
        if not user.EnumWindows(visit, 0): return ['<query-failed>']
        return classes


def validate_receipt(receipt, sid, nonce, pid):
    if (not isinstance(receipt, dict) or receipt.get('sid') != sid or receipt.get('nonce') != nonce
            or type(receipt.get('pid')) is not int or receipt['pid'] != pid):
        raise RuntimeError('owned child receipt identity mismatch')
    report = receipt.get('report')
    positive = {'success', 'children_settled', 'normal_user_token_verified', 'visible_window_station_verified'}
    negative = {'cli_no_window_rejected', 'stable_visible_window', 'event_loop_responded',
                'normal_close_exit_zero', 'physical_device_opened', 'standard_user_consent_qualified',
                'pixels_or_interaction_qualified'}
    if (type(receipt.get('worker_returncode')) is not int or receipt['worker_returncode'] != 0
            or not isinstance(report, dict) or set(report) != positive | negative | {'width','height','error'}
            or any(report.get(key) is not True for key in positive)
            or any(report.get(key) is not False for key in negative)
            or any(type(report.get(key)) is not int or report[key] != 0 for key in ('width','height'))
            or report.get('error') is not None):
        detail = report.get('error') if isinstance(report, dict) else None
        raise RuntimeError('standard-user host preflight was not qualified'
                           + (': ' + detail[:512] if isinstance(detail, str) else ''))
    return report


def profile_identity(profile):
    data = profile.lstat()
    if (not stat.S_ISDIR(data.st_mode) or data.st_ino == 0
            or data.st_file_attributes & 0x400):
        raise RuntimeError('owned profile directory is aliased or unidentified')
    return data.st_dev, data.st_ino


def cleanup(native, name, sid, profile, identity, settled):
    if not settled:
        raise RuntimeError('owned child completion unknown; preserve account/profile for VM disposal')
    if (native.account_sid(name) != sid or registry_value(sid) != profile
            or profile_identity(profile) != identity):
        raise RuntimeError('owned account/profile identity changed; refuse cleanup')
    deadline = time.monotonic() + 5
    while not profile_unloaded(sid) and time.monotonic() < deadline:
        time.sleep(0.1)
    if not profile_unloaded(sid):
        raise RuntimeError('owned profile remains loaded; refuse cleanup')
    native.check(native.userenv.DeleteProfileW(sid, None, None), 'owned profile deletion')
    if registry_value(sid) is not None or os.path.lexists(profile):
        raise RuntimeError('owned profile removal was not confirmed')
    if native.account_sid(name) != sid:
        raise RuntimeError('owned account identity changed before deletion')
    status = native.net.NetUserDel(None, name)
    if status or native.account_sid(name) is not None:
        raise RuntimeError('owned account removal was not confirmed')


def read_security_approved(environ):
    value = environ.get('NIBOS_CI_READ_SECURITY_APPROVED')
    if value not in (None, 'false', 'true'):
        raise RuntimeError('invalid separate read-security approval value')
    enabled = value == 'true'
    if enabled and any(environ.get(key) != 'true' for key in
            ('NIBOS_CI_STANDARD_USER_APPROVED', 'NIBOS_CI_DESKTOP_ACCESS_APPROVED')):
        raise RuntimeError('read-security scope requires account and desktop approval')
    return enabled

def station_attributes_approved(environ):
    value = environ.get('NIBOS_CI_STATION_ATTRIBUTES_APPROVED')
    if value not in (None, 'false', 'true'):
        raise RuntimeError('invalid separate station-attribute approval value')
    enabled = value == 'true'
    if enabled and any(environ.get(key) != 'true' for key in
            ('NIBOS_CI_STANDARD_USER_APPROVED', 'NIBOS_CI_DESKTOP_ACCESS_APPROVED',
             'NIBOS_CI_READ_SECURITY_APPROVED')):
        raise RuntimeError('station-attribute scope requires account, desktop and read-security approval')
    return enabled



def require_read_security(observed):
    if (type(observed) is not dict or set(observed) !=
            {'station_read_control_verified', 'station_status', 'desktop_read_control_verified', 'desktop_status'}
            or any(observed[key] is not True for key in
                   ('station_read_control_verified', 'desktop_read_control_verified'))
            or any(type(observed[key]) is not int or observed[key] != 0 for key in
                   ('station_status', 'desktop_status'))):
        raise RuntimeError('approved read-security access was not verified; do not launch child')


def probe():
    host_guard()
    if os.environ.get('NIBOS_CI_STANDARD_USER_APPROVED') != 'true':
        raise RuntimeError('separate standard-account fixture approval is required')
    if os.environ.get('NIBOS_CI_DESKTOP_ACCESS_APPROVED') not in (None, 'false', 'true'):
        raise RuntimeError('invalid separate desktop approval value')
    read_control = read_security_approved(os.environ)
    station_attributes = station_attributes_approved(os.environ)
    host_build_preflight()
    host_station_preflight()
    native = Native()
    if not native.token_identity(native.kernel.GetCurrentProcess())[1]:
        raise RuntimeError('requires the disposable VM administrator, never requests elevation')
    name, nonce = 'nibosgui_' + secrets.token_hex(4), secrets.token_hex(16)
    if native.account_sid(name) is not None: raise RuntimeError('preserve an existing account')
    profiles, length = C.create_unicode_buffer(32768), U32(32768)
    native.check(native.userenv.GetProfilesDirectoryW(profiles, C.byref(length)), 'native profiles directory')
    expected_profile = Path(profiles.value) / name
    if len(str(expected_profile)) >= PROFILE_PATH_CHARS:
        raise RuntimeError('owned profile path exceeds the native CreateProfile bound')
    if os.path.lexists(expected_profile): raise RuntimeError('preserve an existing profile path')
    existing_accounts = native.accounts()
    existing_profiles = profile_namespaces(Path(profiles.value))
    # No complete password string, argv, environment, file, or report copy.
    password = C.create_unicode_buffer(49)
    alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789!@#_'
    for i in range(48): password[i] = 'Aa0!'[i] if i < 4 else secrets.choice(alphabet)
    token, info, sid, profile = PTR(), Process(), None, None
    created, settled, resumed, failures, receipt, identity = False, True, False, [], None, None
    grant, desktop_safe = None, True
    try:
        user = User1(name=name, password=C.cast(password, W.LPWSTR), privilege=1, flags=0x201)
        parameter = U32()
        status = native.net.NetUserAdd(None, 1, C.byref(user), C.byref(parameter))
        if status: raise RuntimeError('fresh standard account creation failed; status ' + str(status))
        created = True
        sid = native.account_sid(name)
        if sid is None or registry_value(sid) is not None: raise RuntimeError('fresh SID/profile ownership not established')
        native.ensure_users_only(name, sid)
        native.check(native.adv.LogonUserW(name, '.', password, 2, 0, C.byref(token)), 'owned interactive logon')
        C.memset(C.addressof(password), 0, C.sizeof(password))
        buffer = C.create_unicode_buffer(PROFILE_PATH_CHARS)
        profile_status = native.userenv.CreateProfile(sid, name, buffer, len(buffer))
        if profile_status < 0:
            raise RuntimeError('new owned profile creation failed; HRESULT '
                + f'0x{profile_status & 0xffffffff:08x}'
                + '; same-SID profile registry present=' + str(registry_value(sid) is not None)
                + '; expected profile directory present=' + str(os.path.lexists(expected_profile))
                + '; returned profile path present=' + str(bool(buffer.value)))
        profile = Path(buffer.value)
        if profile != expected_profile or registry_value(sid) != profile:
            raise RuntimeError('new owned profile identity is unexpected')
        identity = profile_identity(profile)
        temporary = profile / 'AppData/Local/Temp'; temporary.mkdir(parents=True, exist_ok=True)
        system = os.environ['SystemRoot']
        environment = {'SystemRoot': system, 'WINDIR': system, 'SystemDrive': Path(system).anchor.rstrip('\\'),
            'PATH': str(Path(system) / 'System32') + ';' + system,
            'USERPROFILE': str(profile), 'USERNAME': name, 'APPDATA': str(profile / 'AppData/Roaming'),
            'LOCALAPPDATA': str(profile / 'AppData/Local'), 'TEMP': str(temporary), 'TMP': str(temporary),
            'GITHUB_ACTIONS': 'true', 'RUNNER_ENVIRONMENT': 'github-hosted',
            'NIBOS_STANDARD_USER_NONCE': nonce}
        block = C.create_unicode_buffer('\0'.join(k + '=' + v for k,v in sorted(environment.items())) + '\0\0')
        # The marker-free timeout occurs before the observer reaches its first
        # file operation. A fixed OS command distinguishes general new-logon
        # startup from this executable's loader/runtime, without policy changes.
        settled=False
        control=native.system_startup_control(token,block,system,sid)
        settled=True
        print('OWNED_SYSTEM_STARTUP_CONTROL='+json.dumps(control,sort_keys=True),file=sys.stderr)
        if os.environ.get('NIBOS_CI_DESKTOP_ACCESS_APPROVED') == 'true':
            from windows_desktop_access import DesktopGrant
            native.ensure_users_only(name, sid)
            grant = DesktopGrant(native, token, sid, read_control=read_control,
                                 station_attributes=station_attributes)
            grant.apply()
            print('OWNED_INTERACTIVE_GRANT=' + json.dumps(grant.report(), sort_keys=True), file=sys.stderr)
            if read_control:
                access = native.read_security_access(token)
                print('OWNED_READ_SECURITY_ACCESS='+json.dumps(access,sort_keys=True),file=sys.stderr)
                require_read_security(access)
            for control_mode in ('kernel', 'win32u', 'gdi32_gui', 'gdi32', 'loader', 'desktop', 'full'):
                control_state = {'settled': True}
                settled = False
                try:
                    control = native.native_startup_control(token, block, system, sid, grant, temporary, nonce, control_state, control_mode)
                finally:
                    settled = control_state['settled']
                print('OWNED_NATIVE_STARTUP_CONTROL=' + json.dumps(control, sort_keys=True), file=sys.stderr)
        worker = ROOT / 'tools/native-worker/target/debug/nibos-native-io-worker.exe'
        if worker.is_symlink() or not worker.is_file() or worker.stat().st_file_attributes & 0x400:
            raise RuntimeError('fixed native observer is missing or aliased')
        access=native.observer_access(token,worker)
        print('OWNED_OBSERVER_ACCESS='+json.dumps(access,sort_keys=True),file=sys.stderr)
        if access['new_user_read_execute_access_verified'] is not True:
            raise RuntimeError('new user cannot read/execute the fixed built observer; no observer launched')
        arguments = subprocess.list2cmdline([str(worker), '--ci-gui-host-preflight-file'])
        if len(arguments) >= 1024: raise RuntimeError('owned child command exceeds native limit')
        command = C.create_unicode_buffer(arguments)
        # Explicitly bind to the exact objects retained and checked by the grant;
        # do not rely on the secondary-logon service's default desktop assignment.
        startup = Startup(cb=C.sizeof(Startup), desktop=grant.launch_desktop() if grant is not None else None)
        # File-reporting console worker needs no console host in the new logon.
        # This does not suppress the product GUI or relax visible-station checks.
        creation_flags = 0x08000000 | 0x400 | 0x4  # NO_WINDOW | UNICODE_ENVIRONMENT | SUSPENDED
        native.check(native.adv.CreateProcessWithTokenW(token, 1, str(worker), command, creation_flags,
            block, system, C.byref(startup), C.byref(info)), 'owned suspended child creation')
        settled = False
        if native.token_identity(info.process) != (sid, False):
            raise RuntimeError('actual suspended child has the wrong SID or elevation')
        if grant is not None:
            grant.verify_child(info.process, sid)
        # Native creation may grant inherited interactive-object access. Observe
        # AFTER that documented transition, still BEFORE any child instruction.
        interactive=native.observer_access(token,worker)
        print('OWNED_OBSERVER_SUSPENDED_ACCESS='+json.dumps(interactive,sort_keys=True),file=sys.stderr)
        context=native.child_token_context(info.process,token,sid)
        print('OWNED_TOKEN_SESSION_CONTEXT='+json.dumps(context,sort_keys=True),file=sys.stderr)
        if any(interactive.get(k) is not True for k in ('new_user_read_execute_access_verified',
                'new_user_station_metadata_access_verified','new_user_desktop_window_access_verified')):
            raise RuntimeError('new user lacks inherited interactive-object access; suspended observer not resumed')
        if native.kernel.ResumeThread(info.thread) != 1: raise RuntimeError('owned child resume failed')
        resumed = True
        wait = native.kernel.WaitForSingleObject(info.process, 60000)
        if wait != 0:
            raise RuntimeError('owned preflight child did not complete; wait status '
                               + str(wait) + '; own window classes='
                               + json.dumps(native.owned_window_classes(info.pid))
                               + '; startup=' + json.dumps(startup_observation(temporary / ('nibos-standard-user-' + nonce + '.startup')))
                               + '; receipt present=' + str(os.path.lexists(temporary / ('nibos-standard-user-' + nonce + '.json')))
                               + '; no concurrent cleanup')
        settled = True
        code = U32()
        native.check(native.kernel.GetExitCodeProcess(info.process, C.byref(code)), 'owned child exit')
        path = temporary / ('nibos-standard-user-' + nonce + '.json')
        if path.is_symlink() or path.stat().st_file_attributes & 0x400 or not path.is_file() or path.stat().st_size > 16384:
            raise RuntimeError('owned child receipt is aliased, missing or oversized')
        data = json.loads(path.read_bytes())
        if not isinstance(data, dict) or set(data) != {'nonce','pid','report'}:
            raise RuntimeError('unexpected native observer receipt schema')
        # SID and exit code come from the retained kernel child, never its file.
        receipt = data | {'sid':sid, 'worker_returncode':code.value}
        validate_receipt(receipt, sid, nonce, info.pid)
    except Exception as error:
        failures.append(error)
    finally:
        C.memset(C.addressof(password), 0, C.sizeof(password))
        if info.process and not settled and not resumed:
            native.kernel.TerminateProcess(info.process, 1)
            settled = native.kernel.WaitForSingleObject(info.process, 5000) == 0
        if grant is not None:
            try:
                grant.restore(settled, native.context_safe)
            except Exception as error:
                desktop_safe = False
                failures.append(error)
            try:
                grant.close()
            except Exception as error:
                desktop_safe = False
                failures.append(error)
        for handle in (info.thread, info.process, token):
            if handle: native.kernel.CloseHandle(handle)
        if created:
            try:
                if not native.context_safe: raise RuntimeError('thread context is unknown; preserve VM without account cleanup')
                if not desktop_safe: raise RuntimeError('interactive security cleanup unknown; preserve VM without account cleanup')
                if sid is None or profile is None or identity is None: raise RuntimeError('owned account/profile setup incomplete; preserve VM for disposal')
                cleanup(native, name, sid, profile, identity, settled)
                if native.accounts() != existing_accounts or profile_namespaces(Path(profiles.value)) != existing_profiles:
                    raise RuntimeError('shared account/profile namespaces changed during the fixture')
            except Exception as error: failures.append(error)
    if failures: raise ExceptionGroup('standard-user preflight or cleanup failed', failures)
    return {'commit': os.environ.get('GITHUB_SHA'), 'actual_standard_user_sid_and_token_verified': True,
        'owned_account_removed': True, 'owned_profile_removed': True, 'child_process_settled': True,
        'shared_account_and_profile_namespaces_unchanged': True,
        'host_preflight': receipt['report'], 'installed_gui_tested': False,
        'interactive_object_permission_test': grant.report() if grant is not None else None,
        'physical_device_opened': False, 'hardware_qualified': False}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--run-approved-standard-user-preflight', action='store_true')
    args = parser.parse_args()
    if args.run_approved_standard_user_preflight:
        print(json.dumps(probe(), sort_keys=True))
    else: parser.error('explicit separate standard-user preflight approval is required')


if __name__ == '__main__': main()
