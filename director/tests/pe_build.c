/* SPDX-License-Identifier: MIT */
#include "pe_build.h"
#include <string.h>

static void w16(uint8_t *b, uint32_t o, uint16_t v) { b[o] = (uint8_t)v; b[o + 1] = (uint8_t)(v >> 8); }
static void w32(uint8_t *b, uint32_t o, uint32_t v) { w16(b, o, (uint16_t)v); w16(b, o + 2, (uint16_t)(v >> 16)); }
static void w64(uint8_t *b, uint32_t o, uint64_t v) { w32(b, o, (uint32_t)v); w32(b, o + 4, (uint32_t)(v >> 32)); }
static uint32_t al(uint32_t v, uint32_t a) { return (v + a - 1) / a * a; }

uint32_t pe_text_off(const pe_pair *p, uint32_t rva) { return p->text_raw + (rva - p->text_rva); }

void pe_build(pe_pair *p, const uint64_t *ids, int n)
{
    const uint32_t lfanew = 0x80, opt = lfanew + 24, opt_size = 240, sec = opt + opt_size, hdr = 0x400;
    uint32_t text_size = (uint32_t)n * 0x40, text_raw_size = al(text_size, 0x200);
    uint32_t text_rva = 0x1000, pdata_rva = al(text_rva + text_size, 0x1000), pdata_size = (uint32_t)n * 12;
    uint32_t pdata_raw = hdr + text_raw_size, pdata_raw_size = al(pdata_size, 0x200);
    uint32_t reloc_rva = al(pdata_rva + pdata_size, 0x1000), reloc_raw = pdata_raw + pdata_raw_size;
    uint32_t reloc_size = 0, image_size, i, pages, pg;
    uint8_t *f = p->file;
    memset(p, 0, sizeof *p);
    p->n = n;
    p->text_rva = text_rva;
    p->text_raw = hdr;
    /* DOS + PE headers. */
    f[0] = 'M';
    f[1] = 'Z';
    w32(f, 0x3C, lfanew);
    memcpy(f + lfanew, "PE\0\0", 4);
    w16(f, lfanew + 4, 0x8664);
    w16(f, lfanew + 6, 3);
    w16(f, lfanew + 20, (uint16_t)opt_size);
    w16(f, opt, 0x20B);
    w32(f, opt + 60, hdr);
    w32(f, opt + 108, 16);
    /* .text: handlers. */
    for (i = 0; i < (uint32_t)n; i++) {
        uint32_t o = hdr + i * 0x40;
        uint8_t *h = f + o;
        h[0] = 0x83; h[1] = 0x79; h[2] = 0x10; h[3] = 0x00;
        h[4] = 0x78; h[5] = 0x1A; /* js +0x1A -> cold block at +0x20 */
        h[6] = 0x48; h[7] = 0xB8;
        w64(f, o + 8, 0x140000000ull + text_rva + i * 0x40); /* relocated absolute */
        memset(h + 16, 0xCC, 16);
        h[16] = 0xC3;
        h[0x20] = 0x48; h[0x21] = 0xB9;
        w64(f, o + 0x22, ids[i]);
        h[0x2A] = 0xC3;
        memset(h + 0x2B, 0xCC, 0x40 - 0x2B);
        p->handler_rva[i] = text_rva + i * 0x40;
        /* .pdata entry. */
        w32(f, pdata_raw + i * 12, text_rva + i * 0x40);
        w32(f, pdata_raw + i * 12 + 4, text_rva + i * 0x40 + 0x40);
        w32(f, pdata_raw + i * 12 + 8, 0);
    }
    /* .reloc: one block per .text page, DIR64 at each handler's imm64. */
    pages = (text_size + 0xFFF) / 0x1000;
    for (pg = 0; pg < pages; pg++) {
        uint32_t b0 = reloc_raw + reloc_size, cnt = 0;
        for (i = 0; i < (uint32_t)n; i++) {
            uint32_t at = i * 0x40 + 8;
            if (at / 0x1000 == pg) {
                w16(f, b0 + 8 + 2 * cnt, (uint16_t)((10u << 12) | (at & 0xFFFu)));
                cnt++;
            }
        }
        if (cnt % 2) {
            w16(f, b0 + 8 + 2 * cnt, 0);
            cnt++;
        }
        w32(f, b0, text_rva + pg * 0x1000);
        w32(f, b0 + 4, 8 + 2 * cnt);
        reloc_size += 8 + 2 * cnt;
    }
    image_size = al(reloc_rva + reloc_size, 0x1000);
    w32(f, opt + 56, image_size);
    w32(f, opt + 112 + 8 * 3, pdata_rva);
    w32(f, opt + 112 + 8 * 3 + 4, pdata_size);
    w32(f, opt + 112 + 8 * 5, reloc_rva);
    w32(f, opt + 112 + 8 * 5 + 4, reloc_size);
    /* Section table. */
    memcpy(f + sec, ".text\0\0\0", 8);
    w32(f, sec + 8, text_size);
    w32(f, sec + 12, text_rva);
    w32(f, sec + 16, text_raw_size);
    w32(f, sec + 20, hdr);
    memcpy(f + sec + 40, ".pdata\0\0", 8);
    w32(f, sec + 48, pdata_size);
    w32(f, sec + 52, pdata_rva);
    w32(f, sec + 56, pdata_raw_size);
    w32(f, sec + 60, pdata_raw);
    memcpy(f + sec + 80, ".reloc\0\0", 8);
    w32(f, sec + 88, reloc_size);
    w32(f, sec + 92, reloc_rva);
    w32(f, sec + 96, al(reloc_size, 0x200));
    w32(f, sec + 100, reloc_raw);
    p->file_len = reloc_raw + al(reloc_size, 0x200);
    /* Mapped layout, relocated by PE_DELTA. */
    p->map_len = image_size;
    memcpy(p->map, f, hdr);
    memcpy(p->map + text_rva, f + hdr, text_raw_size);
    memcpy(p->map + pdata_rva, f + pdata_raw, pdata_raw_size);
    memcpy(p->map + reloc_rva, f + reloc_raw, al(reloc_size, 0x200) < image_size - reloc_rva ? al(reloc_size, 0x200) : image_size - reloc_rva);
    for (i = 0; i < (uint32_t)n; i++) {
        uint32_t at = text_rva + i * 0x40 + 8;
        uint64_t v = 0;
        int k;
        for (k = 7; k >= 0; k--) {
            v = (v << 8) | p->map[at + (uint32_t)k];
        }
        w64(p->map, at, v + PE_DELTA);
    }
}
