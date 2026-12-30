"""Observe only an owned idle app's native window. No screenshot or input permissions."""
import ctypes as C
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time


class NoWindow(RuntimeError):
    def __init__(self, status, diagnostic=''):
        self.status = status
        super().__init__(f'application exited before a stable native window was observed ({status}): {diagnostic}')


class GuiCleanupUnknown(RuntimeError):
    pass


class NativeNormalClose:
    def __init__(self):
        guard()
        path = Path(__file__).resolve().parents[2] / 'out/native-owned-gui/libowned-gui-close.dylib'
        if path.is_symlink() or not path.is_file():
            raise RuntimeError('build the fixed owned GUI close observer first')
        self.library = C.CDLL(str(path))
        self.request = self.library.nibos_request_owned_gui_quit
        self.request.argtypes, self.request.restype = [C.c_int32], C.c_int
        # Must refuse its own observer process, which is not its direct GUI child.
        if self.request(os.getpid()) != 0:
            raise RuntimeError('native quit observer accepted a non-child process')

    def __call__(self, pid):
        return self.request(pid) == 1


def guard():
    if (sys.platform != 'darwin' or os.geteuid() == 0
            or os.environ.get('GITHUB_ACTIONS') != 'true'
            or os.environ.get('RUNNER_ENVIRONMENT') != 'github-hosted'):
        raise RuntimeError('requires an unprivileged disposable Mac runner')
    if any(os.environ.get(name) for name in ('SLINT_BACKEND', 'SLINT_RENDERER')):
        raise RuntimeError('default GUI startup cannot inherit a renderer override')


class Point(C.Structure):
    _fields_ = [('x', C.c_double), ('y', C.c_double)]


class Rect(C.Structure):
    _fields_ = [('origin', Point), ('size', Point)]


class NativeWindowList:
    def __init__(self):
        self.cf = C.CDLL('/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation')
        self.cg = C.CDLL('/System/Library/Frameworks/CoreGraphics.framework/CoreGraphics')
        sc = C.CDLL('/System/Library/Frameworks/SystemConfiguration.framework/SystemConfiguration')
        signatures = [
            (self.cf, 'CFRelease', [C.c_void_p], None),
            (self.cf, 'CFArrayGetCount', [C.c_void_p], C.c_long),
            (self.cf, 'CFArrayGetValueAtIndex', [C.c_void_p, C.c_long], C.c_void_p),
            (self.cf, 'CFDictionaryGetValue', [C.c_void_p, C.c_void_p], C.c_void_p),
            (self.cf, 'CFNumberGetValue', [C.c_void_p, C.c_long, C.c_void_p], C.c_ubyte),
            (self.cg, 'CGWindowListCopyWindowInfo', [C.c_uint32, C.c_uint32], C.c_void_p),
            (self.cg, 'CGRectMakeWithDictionaryRepresentation', [C.c_void_p, C.POINTER(Rect)], C.c_bool),
            (sc, 'SCDynamicStoreCopyConsoleUser', [C.c_void_p, C.POINTER(C.c_uint32), C.POINTER(C.c_uint32)], C.c_void_p),
        ]
        for library, name, arguments, result in signatures:
            function = getattr(library, name)
            function.argtypes, function.restype = arguments, result
        uid, gid = C.c_uint32(), C.c_uint32()
        user = sc.SCDynamicStoreCopyConsoleUser(None, C.byref(uid), C.byref(gid))
        try:
            if not user or uid.value != os.geteuid():
                raise RuntimeError('runner does not own an interactive console; GUI startup unqualified')
        finally:
            if user:
                self.cf.CFRelease(user)
        self.keys = {name: C.c_void_p.in_dll(self.cg, name).value for name in
                     ('kCGWindowOwnerPID', 'kCGWindowLayer', 'kCGWindowAlpha', 'kCGWindowBounds')}

    def __call__(self, pid):
        # On-screen windows excluding desktop elements. Only the matching child
        # bounds are retained; titles and owner names are never inspected/exported.
        array = self.cg.CGWindowListCopyWindowInfo(1 | 16, 0)
        if not array:
            raise RuntimeError('Window Server metadata unavailable')
        try:
            count = self.cf.CFArrayGetCount(array)
            if not 0 <= count <= 4096:
                raise RuntimeError('Window Server metadata exceeds its bound')
            for index in range(count):
                row = self.cf.CFArrayGetValueAtIndex(array, index)
                if not row:
                    raise RuntimeError('Window Server returned an invalid row')
                def number(key, kind, value):
                    pointer = self.cf.CFDictionaryGetValue(row, self.keys[key])
                    return pointer and self.cf.CFNumberGetValue(pointer, kind, C.byref(value))
                owner, layer, alpha = C.c_int32(), C.c_int32(), C.c_double()
                if not number('kCGWindowOwnerPID', 3, owner) or owner.value != pid:
                    continue
                if not number('kCGWindowLayer', 3, layer) or layer.value != 0:
                    continue
                if not number('kCGWindowAlpha', 6, alpha) or not alpha.value > 0:
                    continue
                bounds = self.cf.CFDictionaryGetValue(row, self.keys['kCGWindowBounds'])
                rect = Rect()
                if not bounds or not self.cg.CGRectMakeWithDictionaryRepresentation(bounds, C.byref(rect)):
                    raise RuntimeError('owned window has invalid bounds')
                if 700 <= rect.size.x <= 8192 and 620 <= rect.size.y <= 8192:
                    return {'width': rect.size.x, 'height': rect.size.y}
            return None
        finally:
            self.cf.CFRelease(array)


class WindowObserver:
    def __init__(self, windows=None, deadline=20, stable_seconds=1.5, closer=None):
        self.windows = windows
        self.deadline = deadline
        self.stable_seconds = stable_seconds
        self.settled = True
        self.closer = closer
        self.normal_close_tested = False

    def observe(self, arguments):
        if not self.settled:
            raise GuiCleanupUnknown('previous owned GUI process has not exited')
        if self.windows is None:
            windows, closer = NativeWindowList(), NativeNormalClose()
            self.windows, self.closer = windows, closer
        self.normal_close_tested = False
        with tempfile.TemporaryFile() as output, tempfile.TemporaryFile() as errors:
            process = subprocess.Popen(list(map(str, arguments)), stdout=output, stderr=errors)
            self.settled = False
            try:
                until = time.monotonic() + self.deadline
                seen = None
                while True:
                    status = process.poll()
                    if status is not None:
                        errors.seek(0)
                        diagnostic = errors.read(2048).decode('utf-8', errors='replace')
                        diagnostic = re.sub(r'/Users/[^/\s]+', '/Users/<runner>', diagnostic)
                        diagnostic = re.sub(r'\[[0-9]+:[0-9]+\]', '[process:thread]', diagnostic)
                        raise NoWindow(status, diagnostic)
                    if any(os.fstat(stream.fileno()).st_size > 65536 for stream in (output, errors)):
                        raise RuntimeError('idle GUI diagnostic output exceeds its bound')
                    window = self.windows(process.pid)
                    now = time.monotonic()
                    if window is not None:
                        if seen is None:
                            seen = now
                        if now - seen >= self.stable_seconds:
                            if self.closer is not None:
                                if process.poll() is not None or not self.closer(process.pid):
                                    raise RuntimeError('normal quit request to the owned GUI was refused')
                                try:
                                    status = process.wait(timeout=5)
                                except subprocess.TimeoutExpired as error:
                                    raise RuntimeError('owned GUI did not exit after normal quit request') from error
                                if status != 0:
                                    raise RuntimeError('owned GUI normal quit did not exit successfully')
                                self.normal_close_tested = True
                            return window
                    else:
                        seen = None
                    if now >= until:
                        raise RuntimeError('no stable owned window observed; GUI or host display unqualified')
                    time.sleep(0.1)
            finally:
                # Only the retained Popen child is signalled, never an enumerated
                # PID. Unknown exit prevents the package caller removing its files.
                if process.poll() is None:
                    process.terminate()
                    try:
                        process.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        process.kill()
                        try:
                            process.wait(timeout=5)
                        except subprocess.TimeoutExpired as error:
                            raise GuiCleanupUnknown('owned GUI process exit remains unknown') from error
                else:
                    process.wait(timeout=5)
                self.settled = True


def probe(gui, observer):
    guard()
    try:
        observer.observe([gui, '--build-info'])
    except NoWindow as control:
        if control.status != 0:
            raise RuntimeError('no-window control failed before its intended successful CLI exit') from control
    else:
        raise RuntimeError('window oracle accepted a successful CLI invocation as a GUI')
    window = observer.observe([gui])
    if not observer.normal_close_tested:
        raise RuntimeError('normal owned GUI quit has not been observed')
    return {'default_renderer_environment': True, 'stable_native_window_observed': True,
            'window_size': window, 'successful_cli_without_window_rejected': True,
            'owned_process_exited': observer.settled, 'rendered_pixels_tested': False,
            'interactive_controls_tested': False, 'normal_window_close_tested': False,
            'normal_application_quit_tested': True,
            'finder_launch_tested': False, 'setup_action_invoked': False,
            'card_operation_requested': False}
