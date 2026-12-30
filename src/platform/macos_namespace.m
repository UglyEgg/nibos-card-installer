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
static int protected_object(int fd, struct stat *metadata, bool directory, bool executable) {
    filesec_t security = filesec_init();
    if (!security) return errno ? errno : ENOMEM;
    int code = 0;
    if (fstatx_np(fd, metadata, security) != 0) code = errno ? errno : EIO;
    else if (metadata->st_uid != 0 || (metadata->st_mode & 022)) code = EACCES;
    else if (directory ? !S_ISDIR(metadata->st_mode)
        : (!S_ISREG(metadata->st_mode) || metadata->st_nlink != 1 || metadata->st_size <= 0
            || (executable && !(metadata->st_mode & 0111)) || (metadata->st_mode & 06000))) code = EACCES;
    else code = readonly_security(security);
    filesec_free(security);
    return code;
}
static int protected_directory(int fd, struct stat *metadata) {
    return protected_object(fd, metadata, true, false);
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

// Keep executable ancestors and both files open for the entire trust lifetime.
#include "macos_trust_internal.h"
static const char * const PayloadNames[] = {
    "Contents", "MacOS", "nibos-card-installer", "nibos-card-helper", "Info.plist",
    "Library", "LaunchDaemons", "io.github.uglyegg.nibos-card-installer.helper.plist",
    "_CodeSignature", "CodeResources"
};
// -1 selects the retained .app directory. Every other parent precedes its child.
static const int PayloadParents[] = {-1, 0, 1, 1, 0, 0, 5, 6, 0, 8};
static const bool PayloadDirectories[] = {true, true, false, false, false, true, true, false, true, false};
#define PAYLOAD_COUNT (sizeof(PayloadNames) / sizeof(PayloadNames[0]))
_Static_assert(sizeof(PayloadParents) / sizeof(PayloadParents[0]) == PAYLOAD_COUNT, "payload parents");
_Static_assert(sizeof(PayloadDirectories) / sizeof(PayloadDirectories[0]) == PAYLOAD_COUNT, "payload kinds");
struct NibosPayload {
    struct NibosNamespace *namespace;
    int descriptors[PAYLOAD_COUNT];
    struct stat identities[PAYLOAD_COUNT];
    bool valid;
};
static int payload_parent(struct NibosPayload *owner, size_t index) {
    int parent = PayloadParents[index];
    return parent < 0 ? owner->namespace->descriptors[NODE_COUNT - 1] : owner->descriptors[parent];
}
static bool same_payload(const struct stat *a, const struct stat *b) {
    return a->st_dev == b->st_dev && a->st_ino == b->st_ino
        && a->st_size == b->st_size && a->st_nlink == b->st_nlink
        && a->st_mtimespec.tv_sec == b->st_mtimespec.tv_sec
        && a->st_mtimespec.tv_nsec == b->st_mtimespec.tv_nsec
        && a->st_ctimespec.tv_sec == b->st_ctimespec.tv_sec
        && a->st_ctimespec.tv_nsec == b->st_ctimespec.tv_nsec;
}
int nibos_macos_payload_release(void *raw) {
    if (!raw) return EINVAL;
    struct NibosPayload *owner = raw;
    int code = 0;
    for (size_t i = PAYLOAD_COUNT; i-- > 0;) {
        if (owner->descriptors[i] >= 0 && close(owner->descriptors[i]) != 0) code = EIO;
    }
    if (owner->namespace && nibos_macos_namespace_release(owner->namespace) != 0) code = EIO;
    free(owner);
    return code;
}
int nibos_macos_payload_revalidate(void *raw) {
    if (!raw) return EINVAL;
    struct NibosPayload *owner = raw;
    if (!owner->valid) return ESTALE;
    int code = nibos_macos_namespace_revalidate(owner->namespace);
    for (size_t i = 0; !code && i < PAYLOAD_COUNT; ++i) {
        struct stat current;
        code = protected_object(owner->descriptors[i], &current, PayloadDirectories[i], i == 2 || i == 3);
        if (!code && !same_payload(&current, &owner->identities[i])) code = ESTALE;
        if (!code && fstatat(payload_parent(owner, i), PayloadNames[i], &current, AT_SYMLINK_NOFOLLOW) != 0) code = errno;
        if (!code && !same_payload(&current, &owner->identities[i])) code = ESTALE;
    }
    if (code) owner->valid = false;
    return code;
}
int nibos_macos_payload_open(void **result) {
    if (!result) return EINVAL;
    *result = NULL;
    struct NibosPayload *owner = calloc(1, sizeof(*owner));
    if (!owner) return ENOMEM;
    for (size_t i = 0; i < PAYLOAD_COUNT; ++i) owner->descriptors[i] = -1;
    void *namespace = NULL;
    int code = nibos_macos_namespace_open(&namespace);
    owner->namespace = namespace;
    owner->valid = true;
    for (size_t i = 0; !code && i < PAYLOAD_COUNT; ++i) {
        int flags = O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC;
        if (PayloadDirectories[i]) flags |= O_DIRECTORY;
        int fd = openat(payload_parent(owner, i), PayloadNames[i], flags);
        owner->descriptors[i] = fd;
        code = fd < 0 ? errno : protected_object(fd, &owner->identities[i], PayloadDirectories[i], i == 2 || i == 3);
    }
    if (!code) code = nibos_macos_payload_revalidate(owner);
    if (code) {
        if (nibos_macos_payload_release(owner) != 0) return EIO;
        return code;
    }
    *result = owner;
    return 0;
}
