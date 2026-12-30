// Owned hosted test utility. Root executes only a protected, digest-checked copy.
// It can issue one fixed OS right through existing pipes; no command/path/media API.
#ifdef NDEBUG
#error Hosted authorization fixtures require assertions
#endif
#include "macos_fixture_right.h"
int main(int argc, const char **argv) {
    require_hosted();
    assert(argc == 2 && !strcmp(argv[1], "--issue-fixture-right"));
    struct rlimit no_core = {0, 0}; assert(setrlimit(RLIMIT_CORE, &no_core) == 0);
    assert(signal(SIGPIPE, SIG_IGN) != SIG_ERR);
    return issue_fixture_right();
}
