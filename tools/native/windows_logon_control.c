/* CI-only startup control. Fixed own-user marker; no installer/device access. */
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#ifndef NIBOS_CONTROL_KIND
#define NIBOS_CONTROL_KIND 2
#endif
#if NIBOS_CONTROL_KIND < 0 || NIBOS_CONTROL_KIND > 3
#error Unsupported fixed native control kind
#endif
#if NIBOS_CONTROL_KIND == 2
#include <shlobj.h>
#endif
#include <stdio.h>
#include <wchar.h>

static int stage(HANDLE file, const char *text, DWORD length) {
    DWORD written = 0;
    return WriteFile(file, text, length, &written, NULL) && written == length && FlushFileBuffers(file);
}

int wmain(void) {
    wchar_t value[64], nonce[64], temp[32768], path[32768];
    DWORD count;
    HANDLE file;
#if NIBOS_CONTROL_KIND == 1 || NIBOS_CONTROL_KIND == 2
    wchar_t name[256];
    DWORD needed = 0;
    HWINSTA station;
    HDESK desktop;
    USEROBJECTFLAGS flags;
#endif
#if NIBOS_CONTROL_KIND == 3
    HMODULE module;
#endif
#if NIBOS_CONTROL_KIND == 2
    PWSTR folder = NULL;
    HRESULT status;
    const GUID program_files = {0x905e63b6, 0xc1bf, 0x494e, {0xb2,0x9c,0x65,0xb7,0x32,0xd3,0xd2,0x1a}};
#endif
    if (GetEnvironmentVariableW(L"GITHUB_ACTIONS", value, 64) != 4 || wcscmp(value, L"true")) return 10;
    if (GetEnvironmentVariableW(L"RUNNER_ENVIRONMENT", value, 64) != 13 || wcscmp(value, L"github-hosted")) return 11;
    if (GetEnvironmentVariableW(L"NIBOS_STANDARD_USER_NONCE", nonce, 64) != 32) return 12;
    for (count = 0; count < 32; ++count) {
        if (!((nonce[count] >= L'0' && nonce[count] <= L'9') || (nonce[count] >= L'a' && nonce[count] <= L'f'))) return 13;
    }
    count = GetEnvironmentVariableW(L"TEMP", temp, 32768);
    if (!count || count >= 32768) return 14;
#if NIBOS_CONTROL_KIND == 0
    if (swprintf_s(path, 32768, L"%ls\\nibos-c-kernel-startup-%ls.txt", temp, nonce) < 0) return 14;
#elif NIBOS_CONTROL_KIND == 1
    if (swprintf_s(path, 32768, L"%ls\\nibos-c-desktop-startup-%ls.txt", temp, nonce) < 0) return 14;
#elif NIBOS_CONTROL_KIND == 3
    if (swprintf_s(path, 32768, L"%ls\\nibos-c-loader-startup-%ls.txt", temp, nonce) < 0) return 14;
#else
    if (swprintf_s(path, 32768, L"%ls\\nibos-c-startup-%ls.txt", temp, nonce) < 0) return 14;
#endif
    file = CreateFileW(path, GENERIC_WRITE,
#if NIBOS_CONTROL_KIND == 3
        FILE_SHARE_READ,
#else
        0,
#endif
        NULL, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, NULL);
    if (file == INVALID_HANDLE_VALUE) return 15;
    if (!stage(file, "entered\n", 8)) { CloseHandle(file); return 16; }
#if NIBOS_CONTROL_KIND == 0
    if (!stage(file, "kernel-only\ndone\n", 17)) { CloseHandle(file); return 20; }
#elif NIBOS_CONTROL_KIND == 3
    if (!stage(file, "before-user32-load\n", 19)) { CloseHandle(file); return 24; }
    module = LoadLibraryExW(L"user32.dll", NULL, LOAD_LIBRARY_SEARCH_SYSTEM32);
    if (!module) {
        DWORD error = GetLastError();
        CloseHandle(file);
        ExitProcess(error);
    }
    if (!stage(file, "user32-loaded\n", 14)) { CloseHandle(file); return 26; }
    if (!FreeLibrary(module)) { CloseHandle(file); return 27; }
    if (!stage(file, "done\n", 5)) { CloseHandle(file); return 28; }
#else
    station = GetProcessWindowStation();
    desktop = GetThreadDesktop(GetCurrentThreadId());
    if (!station || !desktop || !GetUserObjectInformationW(station, UOI_FLAGS, &flags, sizeof(flags), &needed)
            || needed != sizeof(flags) || !(flags.dwFlags & WSF_VISIBLE)) { CloseHandle(file); return 17; }
    if (!GetUserObjectInformationW(station, UOI_NAME, name, sizeof(name), &needed)
            || wcscmp(name, L"WinSta0")) { CloseHandle(file); return 18; }
    if (!GetUserObjectInformationW(desktop, UOI_NAME, name, sizeof(name), &needed)
            || wcscmp(name, L"Default")) { CloseHandle(file); return 19; }
    if (!stage(file, "desktop\n", 8)) { CloseHandle(file); return 20; }
#if NIBOS_CONTROL_KIND == 2
    status = SHGetKnownFolderPath(&program_files, 0, NULL, &folder);
    if (FAILED(status) || !folder) { CloseHandle(file); return 21; }
    CoTaskMemFree(folder);
    if (!stage(file, "known-folder\ndone\n", 18)) { CloseHandle(file); return 22; }
#else
    if (!stage(file, "done\n", 5)) { CloseHandle(file); return 22; }
#endif
#endif
    if (!CloseHandle(file)) return 23;
    return 0;
}
