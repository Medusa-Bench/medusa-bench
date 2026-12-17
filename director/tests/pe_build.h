/* SPDX-License-Identifier: MIT */
/* Synthetic PE32+ image pairs (file layout and mapped layout) for the
 * FOREIGN_DETOUR parsers (test code only). Each id gets one 0x40-byte
 * handler shaped like the game's: `cmp dword [rcx+10h], 0; js cold`, a
 * relocated `mov rax, imm64`, and a cold block `mov rcx, <id>`. */
#ifndef LB_PE_BUILD_H
#define LB_PE_BUILD_H

#include <stddef.h>
#include <stdint.h>

#define PE_FILE_CAP (64u * 1024u)
#define PE_MAP_CAP (64u * 1024u)
#define PE_DELTA 0x10000ull /* mapped base - preferred base (relocations) */

typedef struct {
    uint8_t file[PE_FILE_CAP];
    size_t file_len;
    uint8_t map[PE_MAP_CAP];
    size_t map_len;
    uint32_t text_rva, text_raw;
    uint32_t handler_rva[128]; /* R23: 64 -> 128 (more Director natives) */
    int n;
} pe_pair;

/* Build the pair for `ids` (deduplicated by the caller). */
void pe_build(pe_pair *p, const uint64_t *ids, int n);
/* File offset of an RVA inside .text. */
uint32_t pe_text_off(const pe_pair *p, uint32_t rva);

#endif
