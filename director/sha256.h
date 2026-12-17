/* SPDX-License-Identifier: MIT */
/* In-tree SHA-256 (FIPS 180-4), SECV14-12: no system crypto DLL import. */
#ifndef LB_SHA256_H
#define LB_SHA256_H

#include <stddef.h>
#include <stdint.h>

typedef struct {
    uint32_t h[8];
    uint64_t total;
    uint8_t buf[64];
    size_t used;
} lb_sha256_ctx;

void lb_sha256_init(lb_sha256_ctx *c);
void lb_sha256_update(lb_sha256_ctx *c, const uint8_t *p, size_t n);
void lb_sha256_final(lb_sha256_ctx *c, uint8_t out[32]);
void lb_sha256(const uint8_t *p, size_t n, uint8_t out[32]);

#endif
