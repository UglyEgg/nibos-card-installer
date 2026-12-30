// Finder entry point only. No helper, authorization, shell or caller arguments.
#include <unistd.h>

int main(void) {
    if (geteuid() == 0) return 1;
    execl("/usr/bin/open", "open",
        "/Library/Application Support/io.github.uglyegg.nibos-card-installer/nibos-card-installer.app",
        (char *)0);
    return 1;
}
