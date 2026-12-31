"""CI-only events for the single newly created owned loader control.

No attachment API, arbitrary PID, privilege adjustment, registry setting, disk
operation or debugger executable. This is diagnostic evidence, never GUI or
cleanup authority. Native execution requires an independently checked SDK ABI.
"""
import ctypes as C
import json
import os
from pathlib import Path, PureWindowsPath
import re
import stat
import sys
import time

U32, U16, PTR, SIZE = C.c_uint32, C.c_uint16, C.c_void_p, C.c_size_t
CONTINUE, NOT_HANDLED = 0x10002, 0x80010001


class ExceptionRecord(C.Structure):
    _fields_ = [('code', U32), ('flags', U32), ('record', PTR), ('address', PTR),
                ('count', U32), ('parameters', SIZE * 15)]


class ExceptionInfo(C.Structure):
    _fields_ = [('record', ExceptionRecord), ('first_chance', U32)]


class CreateProcessInfo(C.Structure):
    _fields_ = [('file', PTR), ('process', PTR), ('thread', PTR), ('base', PTR),
                ('debug_offset', U32), ('debug_size', U32), ('tls', PTR),
                ('start', PTR), ('name', PTR), ('unicode', U16)]


class CreateThreadInfo(C.Structure):
    _fields_ = [('thread', PTR), ('tls', PTR), ('start', PTR)]


class LoadDllInfo(C.Structure):
    _fields_ = [('file', PTR), ('base', PTR), ('debug_offset', U32), ('debug_size', U32),
                ('name', PTR), ('unicode', U16)]


class StringInfo(C.Structure):
    _fields_ = [('address', PTR), ('unicode', U16), ('length', U16)]


class ExitInfo(C.Structure):
    _fields_ = [('code', U32)]


class RipInfo(C.Structure):
    _fields_ = [('error', U32), ('kind', U32)]


class Payload(C.Union):
    _fields_ = [('exception', ExceptionInfo), ('created', CreateProcessInfo),
                ('thread', CreateThreadInfo), ('dll', LoadDllInfo),
                ('string', StringInfo), ('exit', ExitInfo), ('unloaded', PTR), ('rip', RipInfo)]


class Event(C.Structure):
    _fields_ = [('kind', U32), ('pid', U32), ('tid', U32), ('data', Payload)]


def abi():
    return {'pointer': C.sizeof(PTR), 'event': C.sizeof(Event), 'payload_offset': Event.data.offset,
            'exception': C.sizeof(ExceptionInfo), 'created': C.sizeof(CreateProcessInfo),
            'thread': C.sizeof(CreateThreadInfo), 'dll': C.sizeof(LoadDllInfo),
            'string': C.sizeof(StringInfo), 'string_length_offset': StringInfo.length.offset}


def enabled(environ):
    flag = environ.get('NIBOS_CI_OWNED_LOADER_DEBUG_ENABLED')
    if flag not in (None, 'false', 'true'):
        raise RuntimeError('invalid owned debug-event option')
    if flag == 'true' and any(environ.get(key) != 'true' for key in
            ('GITHUB_ACTIONS', 'NIBOS_CI_STANDARD_USER_APPROVED',
             'NIBOS_CI_DESKTOP_ACCESS_APPROVED', 'NIBOS_CI_READ_SECURITY_APPROVED')):
        raise RuntimeError('owned debug events require existing bounded fixture scopes')
    if flag == 'true' and environ.get('RUNNER_ENVIRONMENT') != 'github-hosted':
        raise RuntimeError('owned debug events require a disposable hosted runner')
    return flag == 'true'


def verify_abi(path):
    value = path.lstat()
    if (not stat.S_ISREG(value.st_mode) or path.is_symlink() or value.st_nlink != 1
            or getattr(value, 'st_file_attributes', 0) & 0x400 or value.st_size > 4096):
        raise RuntimeError('owned debug-event SDK ABI report is absent or invalid')
    report = json.loads(path.read_bytes())
    if (type(report) is not dict or report != abi() or
            any(type(v) is not int for v in report.values()) or report['pointer'] != 8):
        raise RuntimeError('owned debug-event layout differs from the native SDK')


MODULES = {'ntdll.dll', 'kernel32.dll', 'kernelbase.dll', 'user32.dll', 'win32u.dll',
           'gdi32.dll', 'gdi32full.dll', 'loader-control.exe', 'ucrtbase.dll', 'msvcp_win.dll',
           'advapi32.dll', 'sechost.dll', 'rpcrt4.dll', 'bcrypt.dll', 'bcryptprimitives.dll',
           'imm32.dll', 'wintrust.dll', 'sxs.dll', 'combase.dll', 'ole32.dll', 'oleaut32.dll',
           'shell32.dll', 'shcore.dll', 'shlwapi.dll', 'uxtheme.dll', 'dwmapi.dll'}
FUNCTIONS = ('LdrpInitializeProcess', 'LdrpCallInitRoutine', 'UserClientDllInitialize',
             'ClientThreadSetup', 'NtUserProcessConnect', 'GdiDllInitialize',
             'NtUserInitializeClientPfnArrays', 'CsrClientConnectToServer')
STATUSES = {'0xc0000022', '0xc0000142', '0xc0000135', '0xc0000034', '0xc000003a',
            '0xc000009a', '0xc0000017', '0xc0000061', '0xc0000005', '0xc0000008',
            '0xc00000fd', '0xc0000001', '0x80000003'}


def module_name(path):
    name = PureWindowsPath(path).name.lower()
    return name if name in MODULES else 'other'


def string_observation(text):
    # No raw paths, SID, environment, credential, arbitrary debug text or addresses.
    codes = set(code.lower() for code in re.findall(r'\b0x[0-9a-fA-F]{8}\b', text))
    return {'status_codes': sorted(codes & STATUSES), 'unrecognized_code_observed': bool(codes - STATUSES),
            'modules': sorted(name for name in MODULES if name in text.lower()),
            'functions': [name for name in FUNCTIONS if name in text],
            'failure_word_observed': any(word in text.lower() for word in ('fail', 'denied', 'error'))}


class State:
    def __init__(self, pid, tid):
        if any(type(v) is not int or v <= 0 for v in (pid, tid)):
            raise RuntimeError('owned debugger requires exact new child identities')
        self.pid, self.main_tid = pid, tid
        self.threads, self.created, self.exited, self.bootstrap = {tid}, False, False, False
        self.count = 0

    def accept(self, event):
        # All validation precedes native read/continue/close of event resources.
        if self.exited or self.count >= 128 or event.pid != self.pid or not event.tid or event.kind not in range(1, 10):
            raise RuntimeError('foreign, excessive or unexpected owned debug event')
        if not self.created:
            if event.kind != 3 or event.tid != self.main_tid:
                raise RuntimeError('owned create-process event must arrive first')
            self.created = True
        elif event.kind == 3:
            raise RuntimeError('duplicate owned process creation event')
        elif event.kind == 2:
            if event.tid in self.threads: raise RuntimeError('duplicate owned thread creation event')
            self.threads.add(event.tid)
        elif event.tid not in self.threads:
            raise RuntimeError('unknown owned debug-event thread')
        self.count += 1
        record, status = {'kind': event.kind}, CONTINUE
        if event.kind == 1:
            item = event.data.exception
            if item.first_chance not in (0, 1) or item.record.count > 15:
                raise RuntimeError('malformed owned exception event')
            record.update(code=f'0x{item.record.code:08x}', first_chance=bool(item.first_chance))
            if item.first_chance == 1 and item.record.code == 0x80000003 and not self.bootstrap:
                self.bootstrap = True
            else:
                status = NOT_HANDLED
        elif event.kind == 4:
            self.threads.remove(event.tid)
        elif event.kind == 5:
            self.exited = True
            record['exit_code'] = event.data.exit.code
        elif event.kind == 9:
            record.update(error=event.data.rip.error, rip_type=event.data.rip.kind)
        return record, status


class OwnedTrace:
    def __init__(self, native, process, sid):
        if not enabled(os.environ) or sys.platform != 'win32' or C.sizeof(PTR) != 8:
            raise RuntimeError('owned native debug-event scope is unavailable')
        verify_abi(Path(__file__).resolve().parents[2] / 'out/windows-logon-control/debug-abi.json')
        self.n, self.info, self.process = native, process, None
        self.state = State(process.pid, process.tid)
        self.owner_thread = native.kernel.GetCurrentThreadId()
        definitions = [
            ('DebugSetProcessKillOnExit', [C.c_int32], C.c_int32),
            ('WaitForDebugEventEx', [C.POINTER(Event), U32], C.c_int32),
            ('ContinueDebugEvent', [U32, U32, U32], C.c_int32),
            ('ReadProcessMemory', [PTR, PTR, PTR, SIZE, C.POINTER(SIZE)], C.c_int32),
            ('GetFinalPathNameByHandleW', [PTR, PTR, U32, U32], U32),
            ('GetFileType', [PTR], U32),
            ('GetProcessId', [PTR], U32), ('GetThreadId', [PTR], U32),
            ('GetProcessIdOfThread', [PTR], U32),
            ('DuplicateHandle', [PTR, PTR, PTR, C.POINTER(PTR), U32, C.c_int32, U32], C.c_int32),
        ]
        for name, args, result in definitions:
            function = getattr(native.kernel, name)
            function.argtypes, function.restype = args, result
        if (native.kernel.GetProcessId(process.process) != process.pid or
                native.token_identity(process.process) != (sid, False)):
            raise RuntimeError('refuse debug events for a foreign or elevated child')
        # This fresh fixture thread has created only this one debuggee. No attach
        # API exists here. Unknown resumed children must survive debugger exit.
        native.check(native.kernel.DebugSetProcessKillOnExit(False), 'owned debugger non-killing exit mode')
        handle = PTR()
        current = native.kernel.GetCurrentProcess()
        native.check(native.kernel.DuplicateHandle(current, process.process, current, C.byref(handle),
                                                 0, False, 2), 'retain exact owned debug child')
        if not handle or native.kernel.GetProcessId(handle) != process.pid:
            if handle: native.kernel.CloseHandle(handle)
            raise RuntimeError('owned debug child duplicate identity differs')
        self.process = handle

    def _file(self, handle):
        if not handle: return 'unknown'
        if handle in (self.process.value, self.info.process, self.info.thread):
            raise RuntimeError('debug image file aliases a retained process/thread')
        if self.n.kernel.GetFileType(handle) != 1:
            raise RuntimeError('debug image handle is not a disk file; refuse close')
        try:
            path = C.create_unicode_buffer(32768)
            size = self.n.kernel.GetFinalPathNameByHandleW(handle, path, len(path), 0)
            return module_name(path.value) if 0 < size < len(path) else 'unknown'
        finally:
            self.n.check(self.n.kernel.CloseHandle(handle), 'owned debug image file close')

    def _string(self, item):
        if item.unicode not in (0, 1) or not item.address or not 0 < item.length <= 2048:
            raise RuntimeError('owned debug string exceeds its bound')
        size = item.length * (2 if item.unicode else 1)
        self.string_bytes += size
        if self.string_bytes > 65536: raise RuntimeError('owned debug strings exceed campaign bound')
        data, read = C.create_string_buffer(size), SIZE()
        self.n.check(self.n.kernel.ReadProcessMemory(self.process, item.address, data, size, C.byref(read)),
                     'read bounded owned debug string')
        if read.value != size: raise RuntimeError('short owned debug string observation')
        text = data.raw.decode('utf-16-le' if item.unicode else 'cp1252', errors='replace')
        return string_observation(text)

    def wait(self):
        self.string_bytes = 0
        self.modules = {}
        deadline = time.monotonic() + 30
        while time.monotonic() < deadline:
            if self.n.kernel.GetCurrentThreadId() != self.owner_thread:
                raise RuntimeError('owned debugger thread changed; preserve VM')
            event = Event()
            if not self.n.kernel.WaitForDebugEventEx(C.byref(event), 100):
                error = C.get_last_error()
                if error == 121: continue
                raise RuntimeError('owned debug-event wait failed; OS status ' + str(error) + '; preserve VM')
            record, status = self.state.accept(event)
            if event.kind == 3:
                value = event.data.created
                if (self.n.kernel.GetProcessId(value.process) != self.state.pid or
                        self.n.kernel.GetThreadId(value.thread) != self.state.main_tid or not value.base):
                    raise RuntimeError('owned debug create-event handle identity differs')
                # Windows owns these event handles until EXIT continuation. If
                # an API ever aliases a CreateProcess result, transfer that
                # alias instead of allowing a later stale CloseHandle.
                if value.process == self.info.process: self.info.process = None
                if value.thread == self.info.thread: self.info.thread = None
                record['module'] = self._file(value.file)
                if record['module'] not in ('loader-control.exe', 'unknown'):
                    raise RuntimeError('owned debug image is not the fixed loader control')
                self.modules[value.base] = record['module']
            elif event.kind == 2:
                thread = event.data.thread.thread
                if (self.n.kernel.GetThreadId(thread) != event.tid or
                        self.n.kernel.GetProcessIdOfThread(thread) != self.state.pid):
                    raise RuntimeError('owned debug thread handle identity differs')
            elif event.kind == 6:
                if not event.data.dll.base: raise RuntimeError('owned DLL event has no mapped image base')
                record['module'] = self._file(event.data.dll.file)
                self.modules[event.data.dll.base] = record['module']
            elif event.kind == 7:
                if not event.data.unloaded: raise RuntimeError('owned DLL unload event has no mapped image base')
                record['module'] = self.modules.pop(event.data.unloaded, 'unknown')
            elif event.kind == 8:
                record['string'] = self._string(event.data.string)
            print('OWNED_NATIVE_DEBUG_EVENT='+json.dumps(record, sort_keys=True), file=sys.stderr, flush=True)
            self.n.check(self.n.kernel.ContinueDebugEvent(event.pid, event.tid, status),
                         'continue exact owned debug event')
            if event.kind == 5:
                if self.n.kernel.WaitForSingleObject(self.process, 5000) != 0:
                    raise RuntimeError('owned debug child exit is not confirmed')
                code = U32()
                self.n.check(self.n.kernel.GetExitCodeProcess(self.process, C.byref(code)), 'owned debug child exit code')
                if code.value != event.data.exit.code:
                    raise RuntimeError('owned debug exit event and kernel code disagree')
                return code.value
        raise RuntimeError('owned debug-event deadline exceeded; preserve VM')

    def close(self):
        if self.process:
            handle, self.process = self.process, None
            self.n.check(self.n.kernel.CloseHandle(handle), 'owned debug child retained-handle close')
