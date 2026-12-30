// Include the actual implementation to test its private in-memory ACL policy;
// no replacement checker or production test bypass is compiled.
#include "../../src/platform/macos_namespace.m"
#include <assert.h>
#include <string.h>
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
int main(void) {
    assert(geteuid() != 0);
    assert(nibos_macos_namespace_open(NULL) == EINVAL);
    assert(nibos_macos_namespace_revalidate(NULL) == EINVAL);
    assert(nibos_macos_namespace_release(NULL) == EINVAL);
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
    void *owner = NULL;
    int code = nibos_macos_namespace_open(&owner);
    if (code == 0) {
        assert(owner && nibos_macos_namespace_revalidate(owner) == 0);
        assert(nibos_macos_namespace_release(owner) == 0);
    } else assert(owner == NULL);
    return 0;
}
