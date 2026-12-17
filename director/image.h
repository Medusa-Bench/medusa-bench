/* SPDX-License-Identifier: MIT */
/* FOREIGN_DETOUR (C1 #10, SECV14-10): the native handlers of the loaded
 * game image, found by ViceHook's own .pdata scan of the mapped image, are
 * compared with the same bytes of the on-disk image file. Both parsers are
 * bounds-checked with checked arithmetic on every offset, size and RVA and
 * never rely on SEH; bytes covered by base relocations are masked. */
#ifndef LB_IMAGE_H
#define LB_IMAGE_H

#include <stddef.h>
#include <stdint.h>
#include "lb_os.h"

/* A byte source: a mapped image (offset = RVA) or a file (offset = file offset). */
typedef struct lb_img {
    int mapped;
    /* Mapped image of the running process: `size` starts as the header page
     * (4096) and becomes the validated SizeOfImage. Otherwise (a file, or a
     * test buffer) `size` is the known length and SizeOfImage must fit it. */
    int grow_to_image;
    uint64_t size;
    int (*read)(void *ctx, uint64_t off, uint8_t *buf, uint32_t len);
    void *ctx;
    /* Filled by lb_img_parse. */
    uint32_t size_of_image, size_of_headers;
    uint32_t nsec;
    uint32_t sec_off; /* offset of the section table */
    uint32_t pdata_rva, pdata_size, reloc_rva, reloc_size;
    uint32_t text_rva, text_size;
} lb_img;

#define LB_IMG_OK 0
#define LB_IMG_PARSE 1
#define LB_IMG_DETOUR 2

/* Validate the headers (PE32+, AMD64) and find .text, .pdata and .reloc. */
int lb_img_parse(lb_img *im);

/* One native to check: its id, whether it is on the backend's known
 * detoured list (memory check skipped), and the scan result. */
typedef struct {
    uint64_t id;
    int known_detoured;
    uint32_t found;  /* handlers found in memory */
    uint32_t begin, end; /* the handler's .pdata range (memory) */
} lb_img_native;

/* Scan the mapped image's .pdata for the handlers of `n` natives. */
int lb_img_scan(const lb_img *mem, lb_img_native *n, uint32_t count);
/* Compare each found handler's prologue (<= 0x50 bytes) with the file,
 * masking relocated bytes: LB_IMG_OK, LB_IMG_PARSE or LB_IMG_DETOUR. */
int lb_img_compare(const lb_img *mem, const lb_img *file, const lb_img_native *n, uint32_t count);

/* FIX-6 (SECFIX6-1): Machine and FileHeader.TimeDateStamp of a header page
 * (`MZ`, e_lfanew, `PE\0\0`; every byte through the bounds-checked reader,
 * e_lfanew + 24 within `size`). 0 with both values, or -1. */
int lb_img_stamp(const lb_img *im, uint16_t *machine, uint32_t *ts);

/* FIX-6: 1 only if `root` is a plain drive path (rule r: `X:\...`, length
 * 4..259, no '/', no ':' after index 1, no empty, `.` or `..` component, no
 * trailing '\') and `path` is exactly root + `\cache\images\larp-image-` +
 * 16 hex + `.dll` (rule p; ASCII case folding only, nothing after it).
 * *leaf_off is the offset of `larp-image-`. */
int lb_image_path_match(const wchar_t *root, const wchar_t *path, size_t *leaf_off);

/* S-GENERIC v2: lb_image_path_match with `<stem>-image-` in place of `larp-image-`; `stem` must be
 * ^[a-z][a-z0-9]{3,15}$ (NUL-terminated), else 0. lb_image_path_match is this with "larp". */
int lb_image_path_match_stem(const wchar_t *root, const char *stem, const wchar_t *path, size_t *leaf_off);

/* S-RUN rule 2: rule (r) alone, for the package root before any file I/O: the root's length
 * (4..259), or 0 if it is not a plain drive path. */
size_t lb_root_form(const wchar_t *root);

/* FIX-6: the loaded game image. Snapshots this process's modules; any
 * snapshot or name failure (or a name whose measured length differs from
 * the reported one) -> -1. Each path match's header page is read through
 * `mread` (ctx = the module base) with lb_img_stamp; an unreadable header ->
 * -1. A module counts only if Machine is AMD64 and the stamp == want_ts. The
 * first counted module's leaf (31 characters) goes to `leaf` and its base to
 * *base. Returns the count. */
int lb_image_select(const lb_os *os, const wchar_t *root, uint32_t want_ts, int (*mread)(void *ctx, uint64_t off, uint8_t *buf, uint32_t len), wchar_t *leaf, size_t cap,
                    const uint8_t **base);

/* S-GENERIC v2: lb_image_select for the family `stem` (the plan's; ^[a-z][a-z0-9]{3,15}$, else -1); the
 * leaf is stem + 27 characters (at most 43). lb_image_select is this with "larp". */
int lb_image_select_stem(const lb_os *os, const wchar_t *root, const char *stem, uint32_t want_ts, int (*mread)(void *ctx, uint64_t off, uint8_t *buf, uint32_t len), wchar_t *leaf,
                         size_t cap, const uint8_t **base);

#endif
