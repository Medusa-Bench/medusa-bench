/* SPDX-License-Identifier: MIT */
#include "image.h"
#include <string.h>

#define PROLOGUE_MAX 0x50u
#define MAX_SECTIONS 96u
#define MAX_PDATA (8u * 1024u * 1024u)

static int add_ok(uint64_t a, uint64_t b, uint64_t *out)
{
    if (a > UINT64_MAX - b) {
        return 0;
    }
    *out = a + b;
    return 1;
}

/* Bounds-checked read at an offset of the source. */
static int rd(const lb_img *im, uint64_t off, void *buf, uint32_t len)
{
    uint64_t end;
    if (!add_ok(off, len, &end) || end > im->size) {
        return 0;
    }
    return im->read(im->ctx, off, (uint8_t *)buf, len) == 0;
}

static uint32_t u32(const uint8_t *b) { return (uint32_t)b[0] | ((uint32_t)b[1] << 8) | ((uint32_t)b[2] << 16) | ((uint32_t)b[3] << 24); }
static uint16_t u16(const uint8_t *b) { return (uint16_t)(b[0] | (b[1] << 8)); }

/* RVA -> source offset for `len` bytes (0 on failure). */
static int rva_off(const lb_img *im, uint32_t rva, uint32_t len, uint64_t *off)
{
    uint64_t end;
    uint32_t i;
    if (!add_ok(rva, len, &end) || end > im->size_of_image) {
        return 0;
    }
    if (im->mapped) {
        *off = rva;
        return end <= im->size;
    }
    if (end <= im->size_of_headers) {
        *off = rva;
        return end <= im->size;
    }
    for (i = 0; i < im->nsec; i++) {
        uint8_t s[40];
        uint32_t va, raw_size, raw_ptr;
        uint64_t send, foff, fend;
        if (!rd(im, (uint64_t)im->sec_off + 40u * i, s, 40)) {
            return 0;
        }
        va = u32(s + 12);
        raw_size = u32(s + 16);
        raw_ptr = u32(s + 20);
        if (!add_ok(va, raw_size, &send)) {
            return 0;
        }
        if (rva >= va && end <= send) {
            if (!add_ok(raw_ptr, (uint64_t)(rva - va), &foff) || !add_ok(foff, len, &fend) || fend > im->size) {
                return 0;
            }
            *off = foff;
            return 1;
        }
    }
    return 0;
}

int lb_img_parse(lb_img *im)
{
    uint8_t dos[64], nt[24], opt[240];
    uint32_t lfanew, opt_size, nsec, ndirs, i;
    uint64_t opt_off, sec_off, sec_end;
    if (!rd(im, 0, dos, 64) || dos[0] != 'M' || dos[1] != 'Z') {
        return LB_IMG_PARSE;
    }
    lfanew = u32(dos + 0x3C);
    if (lfanew < 64 || lfanew > 4096 - 24 || !rd(im, lfanew, nt, 24)) {
        return LB_IMG_PARSE;
    }
    if (memcmp(nt, "PE\0\0", 4) != 0 || u16(nt + 4) != 0x8664) {
        return LB_IMG_PARSE;
    }
    nsec = u16(nt + 6);
    opt_size = u16(nt + 20);
    if (nsec == 0 || nsec > MAX_SECTIONS || opt_size < 112 || opt_size > sizeof opt) {
        return LB_IMG_PARSE;
    }
    opt_off = (uint64_t)lfanew + 24;
    if (im->mapped && im->grow_to_image && opt_off + opt_size > 4096) {
        return LB_IMG_PARSE;
    }
    if (!rd(im, opt_off, opt, opt_size) || u16(opt) != 0x20B) {
        return LB_IMG_PARSE;
    }
    im->size_of_image = u32(opt + 56);
    im->size_of_headers = u32(opt + 60);
    ndirs = u32(opt + 108);
    if (im->size_of_image == 0 || im->size_of_headers == 0 || im->size_of_headers > im->size_of_image) {
        return LB_IMG_PARSE;
    }
    if (im->mapped) {
        /* The mapped image is exactly SizeOfImage bytes: every later read is
         * bounded by it. */
        if (!im->grow_to_image && (uint64_t)im->size_of_image > im->size) {
            return LB_IMG_PARSE;
        }
        im->size = im->size_of_image;
    }
    if (ndirs < 6 || 112u + 8u * 6u > opt_size) {
        return LB_IMG_PARSE;
    }
    im->pdata_rva = u32(opt + 112 + 8 * 3);
    im->pdata_size = u32(opt + 112 + 8 * 3 + 4);
    im->reloc_rva = u32(opt + 112 + 8 * 5);
    im->reloc_size = u32(opt + 112 + 8 * 5 + 4);
    sec_off = opt_off + opt_size;
    if (!add_ok(sec_off, 40ull * nsec, &sec_end) || sec_end > im->size_of_headers || sec_end > im->size) {
        return LB_IMG_PARSE;
    }
    im->sec_off = (uint32_t)sec_off;
    im->nsec = nsec;
    im->text_rva = 0;
    im->text_size = 0;
    for (i = 0; i < nsec; i++) {
        uint8_t s[40];
        uint64_t vend;
        if (!rd(im, sec_off + 40ull * i, s, 40)) {
            return LB_IMG_PARSE;
        }
        if (!add_ok(u32(s + 12), u32(s + 8), &vend) || vend > im->size_of_image) {
            return LB_IMG_PARSE;
        }
        if (memcmp(s, ".text\0\0\0", 8) == 0) {
            if (u32(s + 8) == 0 || im->text_size != 0) {
                return LB_IMG_PARSE;
            }
            im->text_rva = u32(s + 12);
            im->text_size = u32(s + 8);
        }
    }
    if (im->text_size == 0 || im->pdata_size == 0 || im->pdata_size % 12 != 0 || im->pdata_size > MAX_PDATA) {
        return LB_IMG_PARSE;
    }
    {
        uint64_t off, pend;
        if (!add_ok(im->pdata_rva, im->pdata_size, &pend) || pend > im->size_of_image || !rva_off(im, im->pdata_rva, im->pdata_size, &off)) {
            return LB_IMG_PARSE;
        }
    }
    if (im->reloc_size != 0) {
        uint64_t off;
        if (!rva_off(im, im->reloc_rva, im->reloc_size, &off)) {
            return LB_IMG_PARSE;
        }
    }
    return LB_IMG_OK;
}

/* ViceHook's handler rule (src/core.cpp scanNatives at the pin): the first
 * `83 79 10 00` in the first 0x50 bytes, then a `js` (rel8 or rel32) to a
 * cold block holding `mov r64, imm64` of the id within 14 bytes. */
static int handler_id(const lb_img *im, uint32_t begin, uint32_t end, uint64_t *id)
{
    uint8_t f[PROLOGUE_MAX], tgt[24];
    uint32_t len = end - begin, o, k;
    uint64_t off, t0 = im->text_rva, t1 = (uint64_t)im->text_rva + im->text_size;
    if (len > PROLOGUE_MAX) {
        len = PROLOGUE_MAX;
    }
    if (!rva_off(im, begin, len, &off) || !rd(im, off, f, len)) {
        return -1;
    }
    for (o = 0; o + 4 <= len; o++) {
        int64_t target = -1;
        if (f[o] != 0x83 || f[o + 1] != 0x79 || f[o + 2] != 0x10 || f[o + 3] != 0x00) {
            continue;
        }
        for (k = o + 4; k < o + 16 && (uint64_t)k + 6 <= (uint64_t)(end - begin) && k + 6 <= len; k++) {
            if (f[k] == 0x78) {
                target = (int64_t)begin + k + 2 + (int8_t)f[k + 1];
                break;
            }
            if (f[k] == 0x0F && f[k + 1] == 0x88) {
                int32_t rel = (int32_t)u32(f + k + 2);
                target = (int64_t)begin + k + 6 + rel;
                break;
            }
        }
        if (target < (int64_t)t0 || (uint64_t)target + 24 > t1) {
            return 0;
        }
        if (!rva_off(im, (uint32_t)target, 24, &off) || !rd(im, off, tgt, 24)) {
            return -1;
        }
        for (k = 0; k < 14; k++) {
            if ((tgt[k] == 0x48 || tgt[k] == 0x49) && tgt[k + 1] >= 0xB8 && tgt[k + 1] <= 0xBF) {
                *id = (uint64_t)u32(tgt + k + 2) | ((uint64_t)u32(tgt + k + 6) << 32);
                return 1;
            }
        }
        return 0;
    }
    return 0;
}

int lb_img_scan(const lb_img *mem, lb_img_native *n, uint32_t count)
{
    uint32_t i, j, nf = mem->pdata_size / 12;
    uint64_t base, t0 = mem->text_rva, t1 = (uint64_t)mem->text_rva + mem->text_size;
    for (j = 0; j < count; j++) {
        n[j].found = 0;
    }
    if (!mem->mapped || !rva_off(mem, mem->pdata_rva, mem->pdata_size, &base)) {
        return LB_IMG_PARSE;
    }
    for (i = 0; i < nf; i++) {
        uint8_t e[12];
        uint32_t begin, end;
        uint64_t id = 0;
        int r;
        if (!rd(mem, base + 12ull * i, e, 12)) {
            return LB_IMG_PARSE;
        }
        begin = u32(e);
        end = u32(e + 4);
        if (begin < t0 || end > t1 || end <= begin || end - begin < 0x10) {
            continue;
        }
        r = handler_id(mem, begin, end, &id);
        if (r < 0) {
            return LB_IMG_PARSE;
        }
        if (r == 0) {
            continue;
        }
        for (j = 0; j < count; j++) {
            if (n[j].id == id) {
                n[j].found++;
                n[j].begin = begin;
                n[j].end = end;
            }
        }
    }
    return LB_IMG_OK;
}

/* Mask (set mask[i] = 1) every byte of [rva, rva+len) covered by a base
 * relocation of the file image. */
static int reloc_mask(const lb_img *file, uint32_t rva, uint32_t len, uint8_t *mask)
{
    uint64_t base, pos = 0;
    if (file->reloc_size == 0) {
        return 1;
    }
    if (!rva_off(file, file->reloc_rva, file->reloc_size, &base)) {
        return 0;
    }
    while (pos + 8 <= file->reloc_size) {
        uint8_t h[8];
        uint32_t page, bsize, k;
        if (!rd(file, base + pos, h, 8)) {
            return 0;
        }
        page = u32(h);
        bsize = u32(h + 4);
        if (bsize < 8 || bsize % 2 != 0 || pos + bsize > file->reloc_size) {
            return 0;
        }
        /* A DIR64 entry at page+0xFFF reaches 7 bytes into the next page. */
        if ((uint64_t)page + 4096 + 8 > rva && (uint64_t)page < (uint64_t)rva + len) {
            for (k = 8; k + 2 <= bsize; k += 2) {
                uint8_t e2[2];
                uint32_t type, at, width, b;
                if (!rd(file, base + pos + k, e2, 2)) {
                    return 0;
                }
                type = (uint32_t)u16(e2) >> 12;
                at = page + ((uint32_t)u16(e2) & 0xFFFu);
                width = type == 10 ? 8u : (type == 3 ? 4u : 0u);
                for (b = 0; b < width; b++) {
                    uint64_t x = (uint64_t)at + b;
                    if (x >= rva && x < (uint64_t)rva + len) {
                        mask[x - rva] = 1;
                    }
                }
            }
        }
        pos += bsize;
    }
    return 1;
}

int lb_img_compare(const lb_img *mem, const lb_img *file, const lb_img_native *n, uint32_t count)
{
    uint32_t j, i;
    for (j = 0; j < count; j++) {
        uint8_t a[PROLOGUE_MAX], b[PROLOGUE_MAX], mask[PROLOGUE_MAX];
        uint32_t len;
        uint64_t moff, foff;
        if (n[j].known_detoured) {
            continue;
        }
        if (n[j].found != 1) {
            return LB_IMG_DETOUR;
        }
        len = n[j].end - n[j].begin;
        if (len > PROLOGUE_MAX) {
            len = PROLOGUE_MAX;
        }
        if (!rva_off(mem, n[j].begin, len, &moff) || !rd(mem, moff, a, len) || !rva_off(file, n[j].begin, len, &foff) || !rd(file, foff, b, len)) {
            return LB_IMG_PARSE;
        }
        memset(mask, 0, sizeof mask);
        if (!reloc_mask(file, n[j].begin, len, mask)) {
            return LB_IMG_PARSE;
        }
        for (i = 0; i < len; i++) {
            if (!mask[i] && a[i] != b[i]) {
                return LB_IMG_DETOUR;
            }
        }
    }
    return LB_IMG_OK;
}

/* ------------------------------------------------------------ FIX-6 */

int lb_img_stamp(const lb_img *im, uint16_t *machine, uint32_t *ts)
{
    uint8_t dos[64], nt[24];
    uint32_t lfanew;
    uint64_t end;
    if (!rd(im, 0, dos, 64) || dos[0] != 'M' || dos[1] != 'Z') {
        return -1;
    }
    lfanew = u32(dos + 0x3C);
    if (!add_ok(lfanew, 24, &end) || end > im->size || !rd(im, lfanew, nt, 24)) {
        return -1;
    }
    if (memcmp(nt, "PE\0\0", 4) != 0) {
        return -1;
    }
    *machine = u16(nt + 4);
    *ts = u32(nt + 8);
    return 0;
}

/* ASCII-only case folding and hex by arithmetic (SECFIX6-4). */
static wchar_t a_lower(wchar_t c) { return (c >= L'A' && c <= L'Z') ? (wchar_t)(c - L'A' + L'a') : c; }
static int a_hex(wchar_t c) { return (c >= L'0' && c <= L'9') || (c >= L'a' && c <= L'f') || (c >= L'A' && c <= L'F'); }

#define LB_ROOT_MAX 259u
#define LB_PATH_CAP 520u
/* S-GENERIC v2: "\cache\images\" + <stem> + "-image-" (lower case), then 16 hex, then ".dll". For the
 * default stem "larp" that is the FIX-6 form (25 characters, 16 hex, ".dll"; the leaf is 31). The stem is
 * ^[a-z][a-z0-9]{3,15}$ (checked here again), so the leaf is at most 16 + 7 + 16 + 4 = 43 characters. */
static const wchar_t IMG_CACHE[] = L"\\cache\\images\\";
#define IMG_CACHE_LEN 14u
static const wchar_t IMG_TAIL[] = L"-image-";
#define IMG_TAIL_LEN 7u
#define IMG_STEM_MAX 16u
#define IMG_LEAF_MAX (IMG_STEM_MAX + IMG_TAIL_LEN + 16u + 4u)
#define IMG_HEX_LEN 16u

/* S-GENERIC v2 (R1): the stem's length when it is ^[a-z][a-z0-9]{3,15}$ (NUL-terminated within 17
 * characters), else 0. */
static size_t img_stem_len(const char *stem)
{
    size_t n = 0;
    if (stem == NULL) {
        return 0;
    }
    while (n <= IMG_STEM_MAX && stem[n] != 0) {
        if (!((stem[n] >= 'a' && stem[n] <= 'z') || (n > 0 && stem[n] >= '0' && stem[n] <= '9'))) {
            return 0;
        }
        n++;
    }
    return (n >= 4 && n <= IMG_STEM_MAX) ? n : 0;
}

/* Rule (r): the root's length (4..259), or 0 if it is not a plain drive path. */
static size_t root_form(const wchar_t *root)
{
    size_t n = 0, i, cs = 3;
    while (n <= LB_ROOT_MAX && root[n] != 0) {
        n++;
    }
    if (n < 4 || n > LB_ROOT_MAX) {
        return 0;
    }
    if (!((root[0] >= L'A' && root[0] <= L'Z') || (root[0] >= L'a' && root[0] <= L'z')) || root[1] != L':' || root[2] != L'\\' || root[n - 1] == L'\\') {
        return 0;
    }
    for (i = 3; i <= n; i++) {
        wchar_t c = i < n ? root[i] : 0;
        if (c == L'/' || c == L':') {
            return 0;
        }
        if (i == n || c == L'\\') {
            size_t cl = i - cs;
            if (cl == 0 || (cl == 1 && root[cs] == L'.') || (cl == 2 && root[cs] == L'.' && root[cs + 1] == L'.')) {
                return 0;
            }
            cs = i + 1;
        }
    }
    return n;
}

size_t lb_root_form(const wchar_t *root) { return root == NULL ? 0 : root_form(root); }

int lb_image_path_match(const wchar_t *root, const wchar_t *path, size_t *leaf_off)
{
    return lb_image_path_match_stem(root, "larp", path, leaf_off);
}

int lb_image_path_match_stem(const wchar_t *root, const char *stem, const wchar_t *path, size_t *leaf_off)
{
    size_t rl, i, sl, d;
    if (root == NULL || path == NULL || leaf_off == NULL) {
        return 0;
    }
    sl = img_stem_len(stem);
    if (sl == 0) {
        return 0;
    }
    rl = root_form(root);
    if (rl == 0) {
        return 0;
    }
    /* Rule (p): every compared character is non-NUL, so the walk stops at the terminator. */
    for (i = 0; i < rl; i++) {
        if (path[i] == 0 || a_lower(path[i]) != a_lower(root[i])) {
            return 0;
        }
    }
    /* Every expected character below is non-NUL too, so each walk stops at a mismatch or the terminator. */
    for (i = 0; i < IMG_CACHE_LEN; i++) {
        if (a_lower(path[rl + i]) != IMG_CACHE[i]) {
            return 0;
        }
    }
    for (i = 0; i < sl; i++) {
        if (a_lower(path[rl + IMG_CACHE_LEN + i]) != (wchar_t)(unsigned char)stem[i]) {
            return 0;
        }
    }
    for (i = 0; i < IMG_TAIL_LEN; i++) {
        if (a_lower(path[rl + IMG_CACHE_LEN + sl + i]) != IMG_TAIL[i]) {
            return 0;
        }
    }
    d = rl + IMG_CACHE_LEN + sl + IMG_TAIL_LEN;
    for (i = 0; i < IMG_HEX_LEN; i++) {
        if (!a_hex(path[d + i])) {
            return 0;
        }
    }
    i = d + IMG_HEX_LEN;
    if (path[i] != L'.' || a_lower(path[i + 1]) != L'd' || a_lower(path[i + 2]) != L'l' || a_lower(path[i + 3]) != L'l' || path[i + 4] != 0) {
        return 0;
    }
    *leaf_off = rl + IMG_CACHE_LEN;
    return 1;
}

int lb_image_select(const lb_os *os, const wchar_t *root, uint32_t want_ts, int (*mread)(void *ctx, uint64_t off, uint8_t *buf, uint32_t len), wchar_t *leaf, size_t cap,
                    const uint8_t **base)
{
    return lb_image_select_stem(os, root, "larp", want_ts, mread, leaf, cap, base);
}

int lb_image_select_stem(const lb_os *os, const wchar_t *root, const char *stem, uint32_t want_ts, int (*mread)(void *ctx, uint64_t off, uint8_t *buf, uint32_t len), wchar_t *leaf,
                         size_t cap, const uint8_t **base)
{
    wchar_t buf[LB_PATH_CAP];
    int n, count = 0;
    uint32_t i, k;
    size_t sl = img_stem_len(stem), leaf_len = sl + IMG_TAIL_LEN + IMG_HEX_LEN + 4u;
    if (os == NULL || root == NULL || mread == NULL || leaf == NULL || base == NULL || sl == 0 || leaf_len > IMG_LEAF_MAX || cap < leaf_len + 1) {
        return -1;
    }
    n = os->module_snapshot();
    if (n <= 0) {
        return -1;
    }
    for (i = 0; i < (uint32_t)n; i++) {
        size_t len = 0, m = 0, off = 0;
        const uint8_t *b = NULL;
        lb_img im;
        uint16_t machine = 0;
        uint32_t ts = 0;
        /* FIX6-D4: any unreadable name could hide a second match. */
        if (os->module_path(i, buf, LB_PATH_CAP, &len, &b) != 0 || len >= LB_PATH_CAP) {
            return -1;
        }
        /* SECFIX6-4: the measured length must equal the reported one (no embedded NUL). */
        while (m < LB_PATH_CAP && buf[m] != 0) {
            m++;
        }
        if (m != len) {
            return -1;
        }
        if (!lb_image_path_match_stem(root, stem, buf, &off)) {
            continue;
        }
        if (b == NULL) {
            return -1;
        }
        /* SECFIX6-1: the mapped header page; an unreadable header could hide the game. */
        memset(&im, 0, sizeof im);
        im.mapped = 1;
        im.grow_to_image = 0;
        im.size = 4096;
        im.read = mread;
        im.ctx = (void *)b;
        if (lb_img_stamp(&im, &machine, &ts) != 0) {
            return -1;
        }
        if (machine != 0x8664 || ts != want_ts) {
            continue;
        }
        count++;
        if (count == 1) {
            for (k = 0; k < (uint32_t)leaf_len; k++) {
                leaf[k] = buf[off + k];
            }
            leaf[leaf_len] = 0;
            *base = b;
        }
    }
    return count;
}
