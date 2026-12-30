// Metadata-only handle to the fixed administrator-installed app namespace.
// This does not validate code signatures, authenticate peers or authorize I/O.
#include <sys/types.h>
#include <sys/stat.h>
#include <sys/acl.h>
#include <errno.h>
#include <fcntl.h>
#include <stdlib.h>
#include <stdbool.h>
#include <stdatomic.h>
#include <unistd.h>

static const char * const Components[] = {
    "Library", "Application Support", "io.github.uglyegg.nibos-card-installer",
    "nibos-card-installer.app"
};
#define NODE_COUNT (1 + sizeof(Components) / sizeof(Components[0]))
struct NibosNamespace { int descriptors[NODE_COUNT]; struct stat identities[NODE_COUNT]; atomic_bool valid; };

static int readonly_acl(acl_t acl) {
    if (!acl || acl_valid(acl) != 0) return EACCES;
    const acl_permset_mask_t allowed = ACL_READ_DATA | ACL_EXECUTE | ACL_READ_ATTRIBUTES
        | ACL_READ_EXTATTRIBUTES | ACL_READ_SECURITY | ACL_SYNCHRONIZE;
    for (int index = 0; index <= 128; ++index) {
        acl_entry_t entry = NULL;
        // Darwin returns 0 for an entry and -1/EINVAL after the last entry.
        if (acl_get_entry(acl, index, &entry) != 0) return errno == EINVAL ? 0 : EIO;
        if (index == 128) return E2BIG;
        acl_tag_t tag;
        if (!entry || acl_get_tag_type(entry, &tag) != 0) return EIO;
        if (tag == ACL_EXTENDED_DENY) continue;
        acl_permset_mask_t mask = 0;
        if (tag != ACL_EXTENDED_ALLOW || acl_get_permset_mask_np(entry, &mask) != 0) return EACCES;
        if (mask & ~allowed) return EACCES;
    }
    return E2BIG;
}
static int readonly_security(filesec_t security) {
    int present = 0;
    if (filesec_query_property(security, FILESEC_ACL, &present) != 0) return errno ? errno : EIO;
    // A successful fstatx snapshot can explicitly contain no extended ACL.
    // Do not confuse this with an ACL retrieval failure (including ENOENT).
    if (!present) return 0;
    acl_t acl = NULL;
    if (filesec_get_property(security, FILESEC_ACL, &acl) != 0) return errno ? errno : EIO;
    int code = readonly_acl(acl);
    if (acl && acl_free(acl) != 0) return EIO;
    return code;
}
static int protected_directory(int fd, struct stat *metadata) {
    filesec_t security = filesec_init();
    if (!security) return errno ? errno : ENOMEM;
    int code = 0;
    if (fstatx_np(fd, metadata, security) != 0) code = errno ? errno : EIO;
    else if (!S_ISDIR(metadata->st_mode) || metadata->st_uid != 0 || (metadata->st_mode & 022)) code = EACCES;
    else code = readonly_security(security);
    filesec_free(security);
    return code;
}
int nibos_macos_namespace_release(void *raw) {
    if (!raw) return EINVAL;
    struct NibosNamespace *owner = raw;
    int code = 0;
    for (size_t i = NODE_COUNT; i-- > 0;) {
        if (owner->descriptors[i] >= 0 && close(owner->descriptors[i]) != 0) code = EIO;
        owner->descriptors[i] = -1;
    }
    free(owner);
    return code;
}
static int check_namespace(struct NibosNamespace *owner) {
    for (size_t i = 0; i < NODE_COUNT; ++i) {
        struct stat current;
        int code = protected_directory(owner->descriptors[i], &current);
        if (code) return code;
        if (current.st_dev != owner->identities[i].st_dev || current.st_ino != owner->identities[i].st_ino) return ESTALE;
        if (i != 0) {
            if (fstatat(owner->descriptors[i - 1], Components[i - 1], &current, AT_SYMLINK_NOFOLLOW) != 0) return errno;
            if (!S_ISDIR(current.st_mode) || current.st_dev != owner->identities[i].st_dev
                || current.st_ino != owner->identities[i].st_ino) return ESTALE;
        }
    }
    return 0;
}
int nibos_macos_namespace_revalidate(void *raw) {
    if (!raw) return EINVAL;
    struct NibosNamespace *owner = raw;
    if (!atomic_load(&owner->valid)) return ESTALE;
    int code = check_namespace(owner);
    if (code) atomic_store(&owner->valid, false);
    return code ? code : (atomic_load(&owner->valid) ? 0 : ESTALE);
}
int nibos_macos_namespace_open(void **result) {
    if (!result) return EINVAL;
    *result = NULL;
    struct NibosNamespace *owner = calloc(1, sizeof(*owner));
    if (!owner) return ENOMEM;
    atomic_init(&owner->valid, true);
    for (size_t i = 0; i < NODE_COUNT; ++i) owner->descriptors[i] = -1;
    for (size_t i = 0; i < NODE_COUNT; ++i) {
        int flags = O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC;
        int fd = i == 0 ? open("/", flags) : openat(owner->descriptors[i - 1], Components[i - 1], flags);
        int code = fd < 0 ? errno : 0;
        owner->descriptors[i] = fd;
        if (!code) code = protected_directory(fd, &owner->identities[i]);
        if (code) {
            if (nibos_macos_namespace_release(owner) != 0) return EIO;
            return code;
        }
    }
    int code = nibos_macos_namespace_revalidate(owner);
    if (code) { if (nibos_macos_namespace_release(owner) != 0) return EIO; return code; }
    *result = owner;
    return 0;
}
