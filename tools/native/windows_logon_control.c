/* CI-only startup control. Fixed own-user marker; no installer/device access. */
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <shlobj.h>
#include <stdio.h>
#include <wchar.h>

static int stage(HANDLE file, const char *text, DWORD length) {
    DWORD written = 0;
    return WriteFile(file, text, length, &written, NULL) && written == length && FlushFileBuffers(file);
}

int wmain(void) {
    wchar_t value[64], nonce[64], temp[32768], path[32768], name[256];
    DWORD needed = 0, count;
    HANDLE file;
    HWINSTA station;
    HDESK desktop;
    USEROBJECTFLAGS flags;
    PWSTR folder = NULL;
    HRESULT status;
    const GUID program_files = {0x905e63b6, 0xc1bf, 0x494e, {0xb2,0x9c,0x65,0xb7,0x32,0xd3,0xd2,0x1a}};
    if (GetEnvironmentVariableW(L"GITHUB_ACTIONS", value, 64) != 4 || wcscmp(value, L"true")) return 10;
    if (GetEnvironmentVariableW(L"RUNNER_ENVIRONMENT", value, 64) != 13 || wcscmp(value, L"github-hosted")) return 11;
    if (GetEnvironmentVariableW(L"NIBOS_STANDARD_USER_NONCE", nonce, 64) != 32) return 12;
    for (count = 0; count < 32; ++count) {
        if (!((nonce[count] >= L'0' && nonce[count] <= L'9') || (nonce[count] >= L'a' && nonce[count] <= L'f'))) return 13;
    }
    count = GetEnvironmentVariableW(L"TEMP", temp, 32768);
    if (!count || count >= 32768 || swprintf_s(path, 32768, L"%ls\\nibos-c-startup-%ls.txt", temp, nonce) < 0) return 14;
    file = CreateFileW(path, GENERIC_WRITE, 0, NULL, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, NULL);
    if (file == INVALID_HANDLE_VALUE) return 15;
    if (!stage(file, "entered\n", 8)) { CloseHandle(file); return 16; }
    station = GetProcessWindowStation();
    desktop = GetThreadDesktop(GetCurrentThreadId());
    if (!station || !desktop || !GetUserObjectInformationW(station, UOI_FLAGS, &flags, sizeof(flags), &needed)
            || needed != sizeof(flags) || !(flags.dwFlags & WSF_VISIBLE)) { CloseHandle(file); return 17; }
    if (!GetUserObjectInformationW(station, UOI_NAME, name, sizeof(name), &needed)
            || wcscmp(name, L"WinSta0")) { CloseHandle(file); return 18; }
    if (!GetUserObjectInformationW(desktop, UOI_NAME, name, sizeof(name), &needed)
            || wcscmp(name, L"Default")) { CloseHandle(file); return 19; }
    if (!stage(file, "desktop\n", 8)) { CloseHandle(file); return 20; }
    status = SHGetKnownFolderPath(&program_files, 0, NULL, &folder);
    if (FAILED(status) || !folder) { CloseHandle(file); return 21; }
    CoTaskMemFree(folder);
    if (!stage(file, "known-folder\ndone\n", 18)) { CloseHandle(file); return 22; }
    if (!CloseHandle(file)) return 23;
    return 0;
}
