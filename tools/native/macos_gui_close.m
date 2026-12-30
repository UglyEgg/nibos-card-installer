// CI-only normal quit of the exact protected GUI child owned by this observer.
// No enumeration, activation, Accessibility, AppleScript, policy changes or kill.
#import <AppKit/AppKit.h>
#include <libproc.h>
#include <sys/proc_info.h>
#include <unistd.h>
#include <string.h>

_Static_assert(sizeof(pid_t) == sizeof(int32_t), "observer pid ABI");

static bool owned(pid_t pid, struct proc_bsdinfo *info) {
    return pid > 0 && geteuid() != 0 &&
        proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, info, sizeof(*info)) == sizeof(*info) &&
        info->pbi_pid == (uint32_t)pid && info->pbi_ppid == (uint32_t)getpid() &&
        info->pbi_uid == geteuid() && info->pbi_ruid == getuid();
}

int nibos_request_owned_gui_quit(int32_t pid) {
    @autoreleasepool {
        @try {
            struct proc_bsdinfo before = {0}, after = {0};
            if (!owned(pid, &before)) return 0;
            const char *expected = "/Library/Application Support/io.github.uglyegg.nibos-card-installer/nibos-card-installer.app/Contents/MacOS/nibos-card-installer";
            char path[PROC_PIDPATHINFO_MAXSIZE] = {0};
            if (proc_pidpath(pid, path, sizeof(path)) <= 0 || strcmp(path, expected)) return 0;
            NSRunningApplication *app = [NSRunningApplication runningApplicationWithProcessIdentifier:pid];
            if (!app || ![app.executableURL.path isEqualToString:[NSString stringWithUTF8String:expected]] || app.terminated) return 0;
            // Recheck the same direct child and kernel start identity immediately
            // before addressing the retained application instance. A stale PID
            // or unrelated installed application cannot become the quit target.
            if (!owned(pid, &after) || before.pbi_start_tvsec != after.pbi_start_tvsec ||
                before.pbi_start_tvusec != after.pbi_start_tvusec) return 0;
            return [app terminate] ? 1 : 0;
        } @catch (__unused NSException *exception) {
            return 0;
        }
    }
}
