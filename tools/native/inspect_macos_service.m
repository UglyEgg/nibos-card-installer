#include <stdio.h>
extern int nibos_macos_service_status(void);
int main(void) {
    int status = nibos_macos_service_status();
    printf("{\"status_code\":%d,\"registration_requested\":false}\n", status);
    return status >= 0 && status <= 3 ? 0 : 1;
}
