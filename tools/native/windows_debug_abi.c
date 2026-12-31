/* CI-only SDK layout observation, before creating any account or debuggee. */
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <stddef.h>
#include <stdio.h>

int main(void) {
    return printf("{\"pointer\":%llu,\"event\":%llu,\"payload_offset\":%llu,"
                  "\"exception\":%llu,\"created\":%llu,\"thread\":%llu,"
                  "\"dll\":%llu,\"string\":%llu,\"string_length_offset\":%llu}\n",
        (unsigned long long)sizeof(void *), (unsigned long long)sizeof(DEBUG_EVENT),
        (unsigned long long)offsetof(DEBUG_EVENT, u),
        (unsigned long long)sizeof(EXCEPTION_DEBUG_INFO),
        (unsigned long long)sizeof(CREATE_PROCESS_DEBUG_INFO),
        (unsigned long long)sizeof(CREATE_THREAD_DEBUG_INFO),
        (unsigned long long)sizeof(LOAD_DLL_DEBUG_INFO),
        (unsigned long long)sizeof(OUTPUT_DEBUG_STRING_INFO),
        (unsigned long long)offsetof(OUTPUT_DEBUG_STRING_INFO, nDebugStringLength)) < 0 ? 1 : 0;
}
