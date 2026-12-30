// Internal native trust boundary. Fixed installed payload only; no caller paths.
#ifndef NIBOS_MACOS_TRUST_INTERNAL_H
#define NIBOS_MACOS_TRUST_INTERNAL_H
int nibos_macos_payload_open(void **result);
int nibos_macos_payload_revalidate(void *owner);
int nibos_macos_payload_release(void *owner);
#endif
