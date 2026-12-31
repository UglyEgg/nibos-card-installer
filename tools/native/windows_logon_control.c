/* CI-only startup control. Fixed own-user marker; no installer/device access. */
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#ifndef NIBOS_CONTROL_KIND
#define NIBOS_CONTROL_KIND 2
#endif
#if NIBOS_CONTROL_KIND < 0 || NIBOS_CONTROL_KIND > 6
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

#if NIBOS_CONTROL_KIND == 3
#define OBSERVATION_LIMIT 16
#define SELF_TEST_BEFORE ((DWORD)0xe0424e49)
#define SELF_TEST_AFTER ((DWORD)0xe0424e4a)
typedef struct {
    volatile LONG ready;
    DWORD code;
    DWORD flags;
    LONG phase;
} observation;
static observation observations[OBSERVATION_LIMIT];
static volatile LONG observed_count;
static volatile LONG observed_phase;

static LONG CALLBACK observe_exception(PEXCEPTION_POINTERS pointers) {
    if (pointers && pointers->ExceptionRecord) {
        LONG index = InterlockedIncrement(&observed_count) - 1;
        if (index >= 0 && index < OBSERVATION_LIMIT) {
            observations[index].code = pointers->ExceptionRecord->ExceptionCode;
            observations[index].flags = pointers->ExceptionRecord->ExceptionFlags;
            observations[index].phase = observed_phase;
            InterlockedExchange(&observations[index].ready, 1);
        }
    }
    /* No allocation, locks, I/O, context modification or exception consumption. */
    return EXCEPTION_CONTINUE_SEARCH;
}

static BOOL sensor_test(DWORD code) {
    BOOL caught = FALSE;
    __try { RaiseException(code, 0, 0, NULL); }
    __except ((DWORD)GetExceptionCode() == code ? EXCEPTION_EXECUTE_HANDLER : EXCEPTION_CONTINUE_SEARCH) {
        caught = TRUE;
    }
    return caught;
}

static void write_observations(const wchar_t *temp, const wchar_t *nonce, PVOID observer,
                               BOOL removed, BOOL before, BOOL after, BOOL loaded,
                               DWORD load_status, BOOL unload_attempted, DWORD unload_status) {
    wchar_t path[32768];
    char report[4096];
    int used, added, comma = 0;
    LONG index;
    DWORD total = (DWORD)InterlockedCompareExchange(&observed_count, 0, 0);
    HANDLE output;
    used = _snprintf_s(report, sizeof(report), _TRUNCATE,
        "{\"observer_registered\":%s,\"observer_removed\":%s,\"self_test_before_caught\":%s,"
        "\"self_test_after_caught\":%s,\"module_loaded\":%s,\"load_status\":%lu,"
        "\"unload_attempted\":%s,\"unload_status\":%lu,\"total\":%lu,\"samples\":[",
        observer ? "true" : "false", removed ? "true" : "false", before ? "true" : "false",
        after ? "true" : "false", loaded ? "true" : "false", (unsigned long)load_status,
        unload_attempted ? "true" : "false", (unsigned long)unload_status, (unsigned long)total);
    if (used < 0) return;
    for (index = 0; index < OBSERVATION_LIMIT; ++index) {
        if (InterlockedCompareExchange(&observations[index].ready, 0, 0)) {
            added = _snprintf_s(report + used, sizeof(report) - (size_t)used, _TRUNCATE,
                "%s{\"code\":%lu,\"flags\":%lu,\"phase\":%ld}", comma ? "," : "",
                (unsigned long)observations[index].code, (unsigned long)observations[index].flags,
                (long)observations[index].phase);
            if (added < 0) return;
            used += added;
            comma = 1;
        }
    }
    added = _snprintf_s(report + used, sizeof(report) - (size_t)used, _TRUNCATE, "]}\n");
    if (added < 0) return;
    used += added;
    if (swprintf_s(path, 32768, L"%ls\\nibos-c-loader-diagnostic-%ls.json", temp, nonce) < 0) return;
    output = CreateFileW(path, GENERIC_WRITE, FILE_SHARE_READ, NULL, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, NULL);
    if (output == INVALID_HANDLE_VALUE) return;
    (void)stage(output, report, (DWORD)used);
    (void)CloseHandle(output);
}
#endif

static int run_control(void) {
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
    PVOID observer;
    BOOL before, after, removed, unloaded = FALSE;
    DWORD load_status, unload_status = 0;
#endif
#if NIBOS_CONTROL_KIND == 4 || NIBOS_CONTROL_KIND == 5 || NIBOS_CONTROL_KIND == 6
    HMODULE dependency;
    DWORD dependency_status;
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
#elif NIBOS_CONTROL_KIND == 4
    if (swprintf_s(path, 32768, L"%ls\\nibos-c-win32u-startup-%ls.txt", temp, nonce) < 0) return 14;
#elif NIBOS_CONTROL_KIND == 5
    if (swprintf_s(path, 32768, L"%ls\\nibos-c-gdi32-startup-%ls.txt", temp, nonce) < 0) return 14;
#elif NIBOS_CONTROL_KIND == 6
    if (swprintf_s(path, 32768, L"%ls\\nibos-c-gdi32-gui-startup-%ls.txt", temp, nonce) < 0) return 14;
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
#elif NIBOS_CONTROL_KIND == 4 || NIBOS_CONTROL_KIND == 5 || NIBOS_CONTROL_KIND == 6
    /* Fixed system-only dependency controls; no arbitrary DLL or search path. */
    dependency = LoadLibraryExW(
#if NIBOS_CONTROL_KIND == 4
        L"win32u.dll",
#else
        L"gdi32.dll",
#endif
        NULL, LOAD_LIBRARY_SEARCH_SYSTEM32);
    dependency_status = dependency ? 0 : GetLastError();
    if (!dependency) { CloseHandle(file); ExitProcess(dependency_status); }
    if (!stage(file, "module-loaded\n", 14)) { CloseHandle(file); return 30; }
    if (!FreeLibrary(dependency)) { dependency_status = GetLastError(); CloseHandle(file); ExitProcess(dependency_status); }
    if (!stage(file, "done\n", 5)) { CloseHandle(file); return 31; }
#elif NIBOS_CONTROL_KIND == 3
    observer = AddVectoredExceptionHandler(1, observe_exception);
    before = sensor_test(SELF_TEST_BEFORE);
    if (!stage(file, "before-user32-load\n", 19)) { CloseHandle(file); return 24; }
    InterlockedExchange(&observed_phase, 1);
    module = LoadLibraryExW(L"user32.dll", NULL, LOAD_LIBRARY_SEARCH_SYSTEM32);
    load_status = module ? 0 : GetLastError();
    InterlockedExchange(&observed_phase, 0);
    if (!stage(file, "user32-load-returned\n", 21)) { CloseHandle(file); return 29; }
    if (module && !stage(file, "user32-loaded\n", 14)) { CloseHandle(file); return 26; }
    after = sensor_test(SELF_TEST_AFTER);
    if (module) {
        InterlockedExchange(&observed_phase, 2);
        unloaded = FreeLibrary(module);
        unload_status = unloaded ? 0 : GetLastError();
        InterlockedExchange(&observed_phase, 0);
    }
    removed = observer ? RemoveVectoredExceptionHandler(observer) != 0 : FALSE;
    write_observations(temp, nonce, observer, removed, before, after, module != NULL,
                       load_status, module != NULL, unload_status);
    if (!module || !unloaded) { CloseHandle(file); ExitProcess(module ? unload_status : load_status); }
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

#if NIBOS_CONTROL_KIND == 6
int WINAPI wWinMain(HINSTANCE instance, HINSTANCE previous, LPWSTR command, int show) {
    (void)instance; (void)previous; (void)command; (void)show;
    return run_control();
}
#else
int wmain(void) { return run_control(); }
#endif
