#ifndef NIBOS_MACOS_AUTHORIZATION_INTERNAL_H
#define NIBOS_MACOS_AUTHORIZATION_INTERNAL_H
#include <stddef.h>
#include <stdint.h>
int nibos_macos_authorization_request(void **ticket, uint8_t *form, size_t length);
int nibos_macos_authorization_claim(void **ticket, const uint8_t *form, size_t length);
int nibos_macos_authorization_release(void *ticket);
#endif
