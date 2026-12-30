// Internal operation ABI. No caller paths, commands or serialized capabilities.
#ifndef NIBOS_MACOS_OPERATION_INTERNAL_H
#define NIBOS_MACOS_OPERATION_INTERNAL_H
#include <stddef.h>
#include <stdint.h>
typedef struct {
    // create always consumes fd, including when returning NULL.
    void *(*create)(int fd);
    int (*run)(void *operation);
    void (*cancel)(void *operation);
    void (*release)(void *operation);
} NibosOperationCallbacks;
typedef struct {
    void *context;
    void (*lost)(void *context);
    void (*release)(void *context);
} NibosPeerMonitor;
int nibos_macos_service_main_with_operations(const NibosOperationCallbacks *callbacks);
// begin consumes monitor.context on every return path when release is supplied.
int nibos_macos_operation_preflight(void);
int nibos_macos_operation_begin(const uint8_t *form, size_t length,
    NibosPeerMonitor monitor, void **owner, int *descriptor);
int nibos_macos_operation_activate(void *owner);
// finish consumes owner and waits for the same operation's cleanup result.
int nibos_macos_operation_finish(void *owner);
void nibos_macos_operation_abandon(void *owner);
#endif
