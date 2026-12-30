#include <stdio.h>
#include <string.h>
extern int nibos_macos_service_status(void);
extern int nibos_macos_service_registration_preflight(void);
int main(int argc, char **argv) {
    if (argc == 2 && strcmp(argv[1], "--registration-preflight") == 0) {
        int code = nibos_macos_service_registration_preflight();
        printf("{\"registration_preflight_code\":%d,\"registration_requested\":false}\n", code);
        return code ? 0 : 1; // This fixture is deliberately outside the protected namespace.
    }
    if (argc != 1) return 1;
    int status = nibos_macos_service_status();
    printf("{\"status_code\":%d,\"registration_requested\":false}\n", status);
    return status >= 0 && status <= 3 ? 0 : 1;
}
