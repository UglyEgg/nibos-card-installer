import importlib.util
from pathlib import Path
import unittest
from unittest.mock import Mock, patch

spec = importlib.util.spec_from_file_location('read_security', Path(__file__).parent / 'native/windows_standard_user.py')
fixture = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fixture)


class ReadSecurityTests(unittest.TestCase):
    def native(self):
        native = fixture.Native.__new__(fixture.Native)
        native.adv, native.user = Mock(), Mock()
        native.desktop_names = Mock(return_value=('WinSta0', 'Default'))
        native.adv.ImpersonateLoggedOnUser.return_value = True
        native.adv.RevertToSelf.return_value = True
        return native

    def test_denied_or_present_read_control_is_observed_without_any_grant(self):
        for station, desktop in [(0, 0), (101, 102), (0, 102)]:
            native = self.native()
            native.user.OpenWindowStationW.return_value = station; native.user.OpenDesktopW.return_value = desktop
            with patch.object(fixture.C, 'get_last_error', return_value=5, create=True):
                result = native.read_security_access(1)
            self.assertEqual(result, {'station_read_control_verified': bool(station), 'station_status': 0 if station else 5,
                                      'desktop_read_control_verified': bool(desktop), 'desktop_status': 0 if desktop else 5})
            native.user.OpenWindowStationW.assert_called_once_with('WinSta0', False, 0x20000)
            native.user.OpenDesktopW.assert_called_once_with('Default', 0, False, 0x20000)
            native.adv.RevertToSelf.assert_called_once(); self.assertTrue(native.context_safe)
            native.user.SetUserObjectSecurity.assert_not_called(); native.adv.AdjustTokenPrivileges.assert_not_called()
            if station: native.user.CloseWindowStation.assert_called_once_with(station)
            else: native.user.CloseWindowStation.assert_not_called()
            if desktop: native.user.CloseDesktop.assert_called_once_with(desktop)
            else: native.user.CloseDesktop.assert_not_called()

    def test_failed_context_restoration_is_not_a_successful_observation(self):
        native = self.native(); native.user.OpenWindowStationW.return_value = 0; native.user.OpenDesktopW.return_value = 0
        native.adv.RevertToSelf.return_value = False
        with patch.object(fixture.C, 'get_last_error', return_value=5, create=True), \
                self.assertRaisesRegex(RuntimeError, 'context restoration unknown'):
            native.read_security_access(1)
        self.assertFalse(native.context_safe)
        native.user.SetUserObjectSecurity.assert_not_called()


if __name__ == '__main__': unittest.main()
