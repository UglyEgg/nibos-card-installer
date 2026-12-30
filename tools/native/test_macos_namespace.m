// Include the actual implementation to test its private in-memory ACL policy;
// no replacement checker or production test bypass is compiled.
#ifdef NDEBUG
#error Namespace tests require assertions
#endif
#include "../../src/platform/macos_namespace.m"
#include <assert.h>
#include <dirent.h>
#include <stdio.h>
#include <string.h>
static size_t descriptor_count(void) {
    DIR *directory = opendir("/dev/fd");
    assert(directory);
    size_t count = 0;
    struct dirent *entry;
    errno = 0;
    while ((entry = readdir(directory))) {
        if (strcmp(entry->d_name, ".") && strcmp(entry->d_name, "..")) ++count;
    }
    assert(errno == 0);
    assert(closedir(directory) == 0);
    return count;
}
static acl_t entry_acl(acl_tag_t tag, acl_permset_mask_t mask) {
    acl_t acl = acl_init(1);
    assert(acl);
    acl_entry_t entry;
    assert(acl_create_entry(&acl, &entry) == 0);
    assert(acl_set_tag_type(entry, tag) == 0);
    unsigned char qualifier[16] = {0};
    assert(acl_set_qualifier(entry, qualifier) == 0);
    assert(acl_set_permset_mask_np(entry, mask) == 0);
    return acl;
}
static void diagnose_namespace(int status) {
    fprintf(stderr, "NIBOS_NAMESPACE_META={\"namespace_status\":%d}\n", status);
    int parent = -1;
    for (size_t i = 0; i < NODE_COUNT; ++i) {
        int flags = O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC;
        int fd = i == 0 ? open("/", flags) : openat(parent, Components[i - 1], flags);
        if (fd < 0) {
            fprintf(stderr, "NIBOS_NAMESPACE_META={\"component\":%zu,\"open_status\":%d}\n", i, errno);
            break;
        }
        struct stat metadata = {0}, entry = {0};
        int code = protected_directory(fd, &metadata);
        int match = i == 0 || (fstatat(parent, Components[i - 1], &entry, AT_SYMLINK_NOFOLLOW) == 0
            && entry.st_dev == metadata.st_dev && entry.st_ino == metadata.st_ino);
        // Fixed system components, numeric modes and predicates only. Never
        // export directory names, node IDs, ACL subjects or signing information.
        fprintf(stderr, "NIBOS_NAMESPACE_META={\"component\":%zu,\"protection_status\":%d,\"root_owned\":%d,\"mode\":%u,\"entry_matches_open\":%d}\n",
            i, code, metadata.st_uid == 0, (unsigned)(metadata.st_mode & 0777), match);
        if (parent >= 0) assert(close(parent) == 0);
        parent = fd;
        if (code) break;
    }
    if (parent >= 0) assert(close(parent) == 0);
}
int main(int argc, const char **argv) {
    assert(geteuid() != 0);
    assert(argc == 1 || (argc == 2 && (!strcmp(argv[1], "--expect-available")
        || !strcmp(argv[1], "--expect-rejected") || !strcmp(argv[1], "--hold-replacement")
        || !strcmp(argv[1], "--inspect-fixed-prefix"))));
    if (argc == 2 && !strcmp(argv[1], "--inspect-fixed-prefix")) {
        void *owner = NULL;
        int code = nibos_macos_namespace_open(&owner);
        if (owner) assert(nibos_macos_namespace_release(owner) == 0);
        diagnose_namespace(code);
        return 0; // Diagnostic, not successful installed-namespace qualification.
    }
    if (argc == 2 && !strcmp(argv[1], "--hold-replacement")) {
        void *owner = NULL;
        assert(nibos_macos_namespace_open(&owner) == 0 && owner);
        puts("namespace-ready"); assert(fflush(stdout) == 0);
        unsigned char gate;
        assert(read(STDIN_FILENO, &gate, 1) == 1 && gate == 'C');
        assert(nibos_macos_namespace_revalidate(owner) == ESTALE);
        puts("namespace-replaced"); assert(fflush(stdout) == 0);
        assert(read(STDIN_FILENO, &gate, 1) == 1 && gate == 'D');
        // Even restoring the old pathname cannot revive observed stale trust.
        assert(nibos_macos_namespace_revalidate(owner) == ESTALE);
        assert(nibos_macos_namespace_release(owner) == 0);
        return 0;
    }
    assert(nibos_macos_namespace_open(NULL) == EINVAL);
    assert(nibos_macos_namespace_revalidate(NULL) == EINVAL);
    assert(nibos_macos_namespace_release(NULL) == EINVAL);
    struct NibosNamespace *broken = calloc(1, sizeof(*broken));
    assert(broken);
    for (size_t i = 0; i < NODE_COUNT; ++i) broken->descriptors[i] = -1;
    atomic_init(&broken->valid, true);
    assert(nibos_macos_namespace_revalidate(broken) == EBADF);
    assert(nibos_macos_namespace_revalidate(broken) == ESTALE);
    assert(nibos_macos_namespace_release(broken) == 0);
    // Exercise native property absence separately from a populated write ACL.
    filesec_t security = filesec_init();
    assert(security && readonly_security(security) == 0);
    acl_t granted = entry_acl(ACL_EXTENDED_ALLOW, ACL_WRITE_DATA);
    assert(filesec_set_property(security, FILESEC_ACL, &granted) == 0);
    assert(readonly_security(security) == EACCES);
    assert(acl_free(granted) == 0);
    filesec_free(security);
    acl_t empty = acl_init(0);
    assert(empty && readonly_acl(empty) == 0);
    assert(acl_free(empty) == 0);
    acl_t read = entry_acl(ACL_EXTENDED_ALLOW, ACL_READ_DATA | ACL_READ_SECURITY);
    assert(readonly_acl(read) == 0);
    assert(acl_free(read) == 0);
    for (size_t i = 0; i < 8; ++i) {
        const acl_permset_mask_t writes[] = {ACL_WRITE_DATA, ACL_APPEND_DATA, ACL_DELETE,
            ACL_DELETE_CHILD, ACL_WRITE_ATTRIBUTES, ACL_WRITE_EXTATTRIBUTES,
            ACL_WRITE_SECURITY, ACL_CHANGE_OWNER};
        acl_t write = entry_acl(ACL_EXTENDED_ALLOW, writes[i]);
        assert(readonly_acl(write) == EACCES);
        assert(acl_free(write) == 0);
    }
    acl_t deny = entry_acl(ACL_EXTENDED_DENY, ACL_DELETE | ACL_WRITE_DATA);
    assert(readonly_acl(deny) == 0);
    assert(acl_free(deny) == 0);
    char path[] = "/tmp/nibos-namespace-XXXXXX";
    assert(mkdtemp(path));
    int fd = open(path, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    assert(fd >= 0);
    struct stat metadata;
    assert(protected_directory(fd, &metadata) == EACCES);
    assert(close(fd) == 0 && rmdir(path) == 0);
    // Read-only inspection may find an installed namespace or stop at its absent
    // component. It cannot install, repair permissions, register or grant rights.
    size_t before = 0;
    for (size_t attempt = 0; attempt < 33; ++attempt) {
        // Warm native library state before the independent FD count baseline.
        if (attempt == 1) before = descriptor_count();
        void *owner = NULL;
        int code = nibos_macos_namespace_open(&owner);
        if (argc == 2 && !strcmp(argv[1], "--expect-available")) {
            if (code) diagnose_namespace(code);
            assert(code == 0);
        }
        if (argc == 2 && !strcmp(argv[1], "--expect-rejected")) assert(code == EACCES);
        if (code == 0) {
            assert(owner && nibos_macos_namespace_revalidate(owner) == 0);
            assert(nibos_macos_namespace_release(owner) == 0);
        } else assert(owner == NULL);
    }
    assert(descriptor_count() == before);
    return 0;
}
