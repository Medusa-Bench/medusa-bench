/* SPDX-License-Identifier: MIT */
#include "plan.h"
#include "sha256.h"
#include "lb_str.h"
#include <string.h>

/* SECMO-2: the call set is a 64-bit mask over LB_DNATIVES. */
typedef char lb_dnative_count_fits[(LB_DNATIVE_COUNT <= 64u) ? 1 : -1];
/* SECST-12: no plan record can carry the 14-cell VI_CREATE_*_ASYNC shape. */
typedef char lb_plan_k_below_14[(LB_PLAN_K < 14u) ? 1 : -1];

static uint16_t u16le(const uint8_t *b) { return (uint16_t)(b[0] | (b[1] << 8)); }
static uint32_t u32le(const uint8_t *b) { return (uint32_t)b[0] | ((uint32_t)b[1] << 8) | ((uint32_t)b[2] << 16) | ((uint32_t)b[3] << 24); }
static uint64_t u64le(const uint8_t *b) { return (uint64_t)u32le(b) | ((uint64_t)u32le(b + 4) << 32); }

/* CRC-32/ISO-HDLC with bytes 20..24 taken as zero. */
static uint32_t plan_crc(const uint8_t *b, size_t len)
{
    uint32_t c = 0xFFFFFFFFu;
    size_t i;
    int k;
    for (i = 0; i < len; i++) {
        uint8_t x = (i >= 20 && i < 24) ? 0 : b[i];
        c ^= x;
        for (k = 0; k < 8; k++) {
            c = (c & 1u) ? (0xEDB88320u ^ (c >> 1)) : (c >> 1);
        }
    }
    return ~c;
}

static int f32_bits_ok(uint32_t bits, int32_t lo, int32_t hi)
{
    uint32_t exp = (bits >> 23) & 0xFFu;
    uint32_t man = bits & 0x7FFFFFu;
    float f;
    if (exp == 0xFFu) {
        return 0; /* inf or NaN */
    }
    if (exp == 0 && man != 0) {
        return 0; /* subnormal */
    }
    memcpy(&f, &bits, 4);
    return !(f < (float)lo || f > (float)hi);
}

/* V1-5b.1: f32 bits finite, not subnormal (0.0 and -0.0 allowed), in [lo, hi]
 * (bounds as f32 bits). The Rust plan::f32_bits_in is the same rule. */
static int f32_in(uint32_t bits, uint32_t lo, uint32_t hi)
{
    uint32_t exp = (bits >> 23) & 0xFFu;
    uint32_t man = bits & 0x7FFFFFu;
    float f, l, h;
    if (exp == 0xFFu) {
        return 0; /* inf or NaN */
    }
    if (exp == 0 && man != 0) {
        return 0; /* subnormal */
    }
    memcpy(&f, &bits, 4);
    memcpy(&l, &lo, 4);
    memcpy(&h, &hi, 4);
    return !(f < l || f > h);
}

int lb_check_cell(const lb_arg_t *a, uint64_t cell)
{
    uint32_t lo32 = (uint32_t)cell;
    int high_zero = (cell >> 32) == 0;
    const lb_v3dom_t *d;
    switch (a->type) {
    case LB_ARG_I32: {
        int32_t v = (int32_t)lo32;
        if (v < a->a || v > a->b) {
            return LB_PLAN_E_ARG_DOMAIN;
        }
        break;
    }
    case LB_ARG_F32:
        if (!f32_bits_ok(lo32, a->a, a->b)) {
            return LB_PLAN_E_ARG_DOMAIN;
        }
        break;
    case LB_ARG_BOOL:
        if ((cell & 0xFFu) > 1) {
            return LB_PLAN_E_ARG_DOMAIN;
        }
        return (cell >> 8) == 0 ? LB_PLAN_E_OK : LB_PLAN_E_PLAN_PAD;
    case LB_ARG_ENUM:
    case LB_ARG_MODEL:
        if (a->a < 0 || (uint32_t)a->a >= LB_LIST_COUNT || lo32 >= LB_LISTS[a->a].count) {
            return LB_PLAN_E_ARG_DOMAIN;
        }
        break;
    case LB_ARG_HANDLE:
    case LB_ARG_BUFFER:
    case LB_ARG_ENTITY_LO: /* V1-5b.1: both entity cells are Director-owned */
    case LB_ARG_ENTITY_HI:
        return cell == 0 ? LB_PLAN_E_OK : LB_PLAN_E_ARG_DOMAIN;
    case LB_ARG_V3_XY: /* V1-5b.1: x in the low half, y in the high half; either bad -> ARG_DOMAIN */
        if (a->a < 0 || (uint32_t)a->a >= LB_V3_DOMAIN_COUNT) {
            return LB_PLAN_E_ARG_DOMAIN;
        }
        d = &LB_V3_DOMAINS[a->a];
        if (!f32_in(lo32, d->lo[0], d->hi[0]) || !f32_in((uint32_t)(cell >> 32), d->lo[1], d->hi[1])) {
            return LB_PLAN_E_ARG_DOMAIN;
        }
        return LB_PLAN_E_OK;
    case LB_ARG_V3_Z: /* V1-5b.1: z, then the high bytes */
        if (a->a < 0 || (uint32_t)a->a >= LB_V3_DOMAIN_COUNT) {
            return LB_PLAN_E_ARG_DOMAIN;
        }
        d = &LB_V3_DOMAINS[a->a];
        if (!f32_in(lo32, d->lo[2], d->hi[2])) {
            return LB_PLAN_E_ARG_DOMAIN;
        }
        break;
    case LB_ARG_RAD: /* V1-5b.1: [-2 pi, 2 pi], then the high bytes */
        if (!f32_in(lo32, LB_RAD_BOUND_BITS | 0x80000000u, LB_RAD_BOUND_BITS)) {
            return LB_PLAN_E_ARG_DOMAIN;
        }
        break;
    default:
        return LB_PLAN_E_ARG_DOMAIN;
    }
    return high_zero ? LB_PLAN_E_OK : LB_PLAN_E_PLAN_PAD;
}

int lb_settle_fields(uint64_t cell, uint8_t *min_s, uint8_t *max_s)
{
    uint8_t lo = (uint8_t)cell, hi = (uint8_t)(cell >> 8);
    if (lo > hi || hi > LB_PLAN_SETTLE_MAX_S || (cell >> 16) != 0) {
        return 0;
    }
    *min_s = lo;
    *max_s = hi;
    return 1;
}

int lb_path_header(uint64_t cell, uint8_t *interp, uint8_t *focus, uint16_t *count)
{
    uint8_t i = (uint8_t)(cell & 0xFFu), f = (uint8_t)((cell >> 8) & 0xFFu);
    uint16_t n = (uint16_t)((cell >> 16) & 0xFFFFu);
    if (i > LB_PATH_INTERP_CENTRIPETAL || f > 1u || n < LB_PATH_MIN_KEYS || n > LB_PATH_MAX_KEYS || (cell >> 32) != 0) {
        return 0;
    }
    *interp = i;
    *focus = f;
    *count = n;
    return 1;
}

/* V1-8: the key slot of a plan index (0 cam_coord, 1 cam_rot, 2 cam_fov), else -1. */
static int key_slot(uint16_t index)
{
    if (index == LB_IDX_CAM_COORD) {
        return 0;
    }
    if (index == LB_IDX_CAM_ROT) {
        return 1;
    }
    return index == LB_IDX_CAM_FOV ? 2 : -1;
}

/* V1-8 (SECMO-3): the path-structure state (reference plan::PathCheck). */
typedef struct {
    uint16_t creates[LB_PLAN_MAX_SCENE];
    uint16_t oneshot[LB_PLAN_MAX_SCENE];
    uint8_t header[LB_PLAN_MAX_SCENE];
    uint8_t settle[LB_PLAN_MAX_SCENE]; /* v0.3: at most one settle record per scene */
    int active;
    uint16_t scene, n, i;
    uint8_t interp;
    int j;
    uint32_t key_ms, prev_ms, prev_knot;
} path_check;

static int path_step(path_check *ps, const lb_record *r, int slot)
{
    uint16_t s = r->scene;
    if (ps->active) {
        if (r->kind != LB_PLAN_KIND_PATH_KEY || r->scene != ps->scene || slot != ps->j) {
            return LB_PLAN_E_PATH_SHAPE;
        }
        if (ps->j == 0) {
            uint32_t knot = (uint32_t)r->cells[LB_PATH_KNOT_CELL];
            int time_ok = ps->i == 0 ? r->at_ms == 0 : r->at_ms > ps->prev_ms;
            int knot_ok;
            if (ps->interp == LB_PATH_INTERP_LINEAR || ps->i == 0) {
                knot_ok = knot == 0;
            } else {
                float k, pk, mn, d;
                uint32_t mb = LB_PATH_KNOT_MIN_DELTA_BITS;
                memcpy(&k, &knot, 4);
                memcpy(&pk, &ps->prev_knot, 4);
                memcpy(&mn, &mb, 4);
                d = k - pk;
                knot_ok = d >= mn;
            }
            if (!time_ok || !knot_ok) {
                return LB_PLAN_E_PATH_SHAPE;
            }
            ps->key_ms = r->at_ms;
            ps->prev_knot = knot;
        } else if (r->at_ms != ps->key_ms) {
            return LB_PLAN_E_PATH_SHAPE;
        }
        ps->j++;
        if (ps->j == 3) {
            ps->j = 0;
            ps->prev_ms = ps->key_ms;
            ps->i++;
            if (ps->i == ps->n) {
                ps->active = 0;
            }
        }
        return LB_PLAN_E_OK;
    }
    if (r->kind == LB_PLAN_KIND_PATH_KEY) {
        return LB_PLAN_E_PATH_SHAPE;
    }
    if (r->kind == LB_PLAN_KIND_SETTLE) {
        if (ps->settle[s]) {
            return LB_PLAN_E_PLAN_RECORD;
        }
        ps->settle[s] = 1;
        return LB_PLAN_E_OK;
    }
    if (r->kind == LB_PLAN_KIND_PATH_HEADER) {
        uint8_t interp, focus;
        uint16_t n;
        if (!lb_path_header(r->cells[0], &interp, &focus, &n) || ps->header[s] || ps->creates[s] != 1 || ps->oneshot[s] != 0) {
            return LB_PLAN_E_PATH_SHAPE;
        }
        ps->header[s] = 1;
        ps->active = 1;
        ps->scene = s;
        ps->n = n;
        ps->interp = interp;
        ps->i = 0;
        ps->j = 0;
        ps->key_ms = 0;
        ps->prev_ms = 0;
        ps->prev_knot = 0;
        return LB_PLAN_E_OK;
    }
    if ((r->index == LB_IDX_CAM_CREATE || slot >= 0) && ps->header[s]) {
        return LB_PLAN_E_PATH_SHAPE;
    }
    if (r->index == LB_IDX_CAM_CREATE) {
        ps->creates[s]++;
    } else if (slot >= 0) {
        ps->oneshot[s]++;
    }
    return LB_PLAN_E_OK;
}

int lb_stem_shape_ok(const char *s, size_t n)
{
    size_t i;
    if (s == NULL || n < 4 || n > LB_PLAN_STEM_FIELD || !(s[0] >= 'a' && s[0] <= 'z')) {
        return 0;
    }
    for (i = 1; i < n; i++) {
        if (!((s[i] >= 'a' && s[i] <= 'z') || (s[i] >= '0' && s[i] <= '9'))) {
            return 0;
        }
    }
    return 1;
}

int lb_plan_decode(const uint8_t *b, size_t len, lb_plan *out)
{
    static const uint8_t magic[8] = {'L', 'B', 'P', 'L', 'A', 'N', 0, 0};
    const size_t r = LB_PLAN_R;
    uint32_t count, i;
    uint64_t want, issued, expiry, cap;
    size_t hdr;
    int c;
    path_check ps;
    memset(out, 0, sizeof *out);
    memset(&ps, 0, sizeof ps);
    if (len < LB_PLAN_HEADER_SIZE || len > LB_PLAN_MAX_FILE) {
        return LB_PLAN_E_PLAN_SIZE;
    }
    if (memcmp(b, magic, 8) != 0) {
        return LB_PLAN_E_PLAN_MAGIC;
    }
    /* S-GENERIC v2: version 2 (header 128) or version 3 (header 144: the engine family stem). */
    if (u16le(b + 8) == LB_PLAN_VERSION) {
        hdr = LB_PLAN_HEADER_SIZE;
    } else if (u16le(b + 8) == LB_PLAN_VERSION_FAMILY) {
        hdr = LB_PLAN_HEADER_SIZE_FAMILY;
    } else {
        return LB_PLAN_E_PLAN_VERSION;
    }
    if (u16le(b + 10) != hdr || u16le(b + 12) != r) {
        return LB_PLAN_E_PLAN_HEADER;
    }
    if (b[14] > 1 || b[15] > 1) {
        return LB_PLAN_E_PLAN_FLAG;
    }
    count = u32le(b + 16);
    if (count == 0 || count > LB_PLAN_MAX_RECORDS) {
        return LB_PLAN_E_PLAN_COUNT;
    }
    want = (uint64_t)count * r + hdr; /* count <= LB_PLAN_MAX_RECORDS: no overflow */
    if (want != (uint64_t)len) {
        return LB_PLAN_E_PLAN_LENGTH;
    }
    if (u32le(b + 20) != plan_crc(b, len)) {
        return LB_PLAN_E_PLAN_CRC;
    }
    if (u64le(b + 24) == 0) {
        return LB_PLAN_E_PLAN_HEADER;
    }
    issued = u64le(b + 32);
    if (issued == 0) {
        return LB_PLAN_E_PLAN_TIME;
    }
    expiry = u64le(b + 40);
    if (issued > UINT64_MAX - LB_PLAN_EXPIRY_CAP_MS) {
        return LB_PLAN_E_PLAN_TIME;
    }
    cap = issued + LB_PLAN_EXPIRY_CAP_MS;
    if (expiry <= issued || expiry > cap) {
        return LB_PLAN_E_PLAN_TIME;
    }
    {
        static const uint8_t zero[16] = {0};
        if (memcmp(b + 48, zero, 16) == 0) {
            return LB_PLAN_E_PLAN_NONCE_ZERO;
        }
    }
    /* S-GENERIC v2: the version-3 stem field (bytes 128..144): the stem, then only zero bytes;
     * the R1 shape; never "larp" (a larp plan is version 2). len >= hdr was checked above. */
    if (hdr == LB_PLAN_HEADER_SIZE_FAMILY) {
        const uint8_t *f = b + LB_PLAN_HEADER_SIZE;
        size_t n = 0, k;
        while (n < LB_PLAN_STEM_FIELD && f[n] != 0) {
            n++;
        }
        for (k = n; k < LB_PLAN_STEM_FIELD; k++) {
            if (f[k] != 0) {
                return LB_PLAN_E_PLAN_HEADER;
            }
        }
        if (!lb_stem_shape_ok((const char *)f, n) || (n == 4 && memcmp(f, "larp", 4) == 0)) {
            return LB_PLAN_E_PLAN_HEADER;
        }
    }
    for (i = 0; i < count; i++) {
        const uint8_t *rec = b + hdr + (size_t)i * r;
        uint16_t index = u16le(rec);
        const lb_native_t *e;
        uint32_t k;
        uint8_t kind;
        int slot;
        lb_record rr;
        if (index >= LB_NATIVE_COUNT) {
            return LB_PLAN_E_PLAN_INDEX;
        }
        e = &LB_NATIVES[index];
        if (rec[2] != e->budget) {
            return LB_PLAN_E_PLAN_RECORD;
        }
        /* V1-8 (SECMO-3): byte 3 is the record kind (v1: pad). */
        kind = rec[3];
        if (kind > LB_PLAN_KIND_SETTLE) {
            return LB_PLAN_E_PLAN_RECORD;
        }
        if (u16le(rec + 4) >= LB_PLAN_MAX_SCENE) {
            return LB_PLAN_E_PLAN_RECORD;
        }
        {
            uint16_t every = u16le(rec + 6);
            if (every > LB_PLAN_MAX_EVERY_FRAMES || (e->budget != LB_BUDGET_NONE && every != 0)) {
                return LB_PLAN_E_PLAN_RECORD;
            }
        }
        if (u64le(rec + 8) != e->native_id) {
            return LB_PLAN_E_PLAN_INDEX_ID;
        }
        if (u32le(rec + 16) > LB_PLAN_MAX_FRAME) {
            return LB_PLAN_E_PLAN_RECORD;
        }
        if (u32le(rec + 20) > LB_PLAN_MAX_AT_MS) {
            return LB_PLAN_E_PLAN_RECORD;
        }
        /* MO-3 (SECMO3-10): an every-frame record carries no trigger time. */
        if (u16le(rec + 6) == 1u && (u32le(rec + 16) != 0 || u32le(rec + 20) != 0)) {
            return LB_PLAN_E_PLAN_RECORD;
        }
        /* MO-4 (SECMO4-2): an explosion or fire record is timed by at_ms only,
         * 1 <= at_ms <= LB_FX_MAX_AT_MS (never at PIN, never stretching the window). */
        if ((e->budget == LB_BUDGET_EXPLOSION || e->budget == LB_BUDGET_FIRE) && (u32le(rec + 16) != 0 || u32le(rec + 20) == 0 || u32le(rec + 20) > LB_FX_MAX_AT_MS)) {
            return LB_PLAN_E_PLAN_RECORD;
        }
        /* V1-8: the kind's own field rules. */
        slot = key_slot(index);
        if (kind == LB_PLAN_KIND_PATH_KEY && (slot < 0 || u16le(rec + 6) != 0 || u32le(rec + 16) != 0)) {
            return LB_PLAN_E_PLAN_RECORD;
        }
        if (kind == LB_PLAN_KIND_PATH_HEADER && (index != LB_IDX_CAM_CREATE || u16le(rec + 6) != 0 || u32le(rec + 16) != 0 || u32le(rec + 20) != 0)) {
            return LB_PLAN_E_PLAN_RECORD;
        }
        /* v0.3: a settle record names teleport and carries no timing; it is never issued. */
        if (kind == LB_PLAN_KIND_SETTLE && (index != LB_IDX_TELEPORT || u16le(rec + 6) != 0 || u32le(rec + 16) != 0 || u32le(rec + 20) != 0)) {
            return LB_PLAN_E_PLAN_RECORD;
        }
        for (k = 0; k < LB_PLAN_K; k++) {
            uint64_t cell = u64le(rec + LB_PLAN_RECORD_PREFIX + (size_t)k * LB_PLAN_CELL_SIZE);
            if (kind == LB_PLAN_KIND_SETTLE) {
                uint8_t smin, smax;
                if (k == 0) {
                    if (!lb_settle_fields(cell & 0xFFFFu, &smin, &smax)) {
                        return LB_PLAN_E_ARG_DOMAIN;
                    }
                    if ((cell >> 16) != 0) {
                        return LB_PLAN_E_PLAN_PAD;
                    }
                } else if (cell != 0) {
                    return LB_PLAN_E_PLAN_PAD;
                }
            } else if (kind == LB_PLAN_KIND_PATH_HEADER) {
                uint8_t hi, hf;
                uint16_t hn;
                if (k == 0) {
                    if (!lb_path_header(cell & 0xFFFFFFFFu, &hi, &hf, &hn)) {
                        return LB_PLAN_E_ARG_DOMAIN;
                    }
                    if ((cell >> 32) != 0) {
                        return LB_PLAN_E_PLAN_PAD;
                    }
                } else if (cell != 0) {
                    return LB_PLAN_E_PLAN_PAD;
                }
            } else if (k < e->nargs) {
                lb_arg_t a = e->args[k];
                /* V1-8 (SECMO-9): a path key's cam_rot v3 is in the key-only rotkey domain. */
                if (kind == LB_PLAN_KIND_PATH_KEY && slot == 1 && (a.type == LB_ARG_V3_XY || a.type == LB_ARG_V3_Z) && a.a == (int32_t)LB_V3_ROT) {
                    a.a = (int32_t)LB_V3_ROTKEY;
                }
                c = lb_check_cell(&a, cell);
                if (c != LB_PLAN_E_OK) {
                    return c;
                }
            } else if (kind == LB_PLAN_KIND_PATH_KEY && slot == 0 && k == e->nargs) {
                /* V1-8 (SECMO-8): the knot, an f32 in [0, LB_PATH_KNOT_MAX], then the high bytes. */
                if (!f32_in((uint32_t)cell, 0u, LB_PATH_KNOT_MAX_BITS)) {
                    return LB_PLAN_E_ARG_DOMAIN;
                }
                if ((cell >> 32) != 0) {
                    return LB_PLAN_E_PLAN_PAD;
                }
            } else if (cell != 0) {
                return LB_PLAN_E_PLAN_PAD;
            }
        }
        rr.index = index;
        rr.budget = rec[2];
        rr.kind = kind;
        rr.scene = u16le(rec + 4);
        rr.every_frames = u16le(rec + 6);
        rr.native_id = u64le(rec + 8);
        rr.at_frame = u32le(rec + 16);
        rr.at_ms = u32le(rec + 20);
        for (k = 0; k < LB_PLAN_K; k++) {
            rr.cells[k] = u64le(rec + LB_PLAN_RECORD_PREFIX + (size_t)k * LB_PLAN_CELL_SIZE);
        }
        c = path_step(&ps, &rr, slot);
        if (c != LB_PLAN_E_OK) {
            return c;
        }
    }
    if (ps.active) {
        return LB_PLAN_E_PATH_SHAPE;
    }
    out->bytes = b;
    out->len = len;
    out->offline_asserted = b[14];
    out->probe_enabled = b[15];
    out->game_build_ts = u64le(b + 24);
    out->issued_at_ms = issued;
    out->expiry_ms = expiry;
    memcpy(out->nonce, b + 48, 16);
    memcpy(out->manifest_hash, b + 64, 32);
    out->count = count;
    out->header_size = (uint32_t)hdr;
    if (hdr == LB_PLAN_HEADER_SIZE_FAMILY) {
        size_t n = 0;
        while (n < LB_PLAN_STEM_FIELD && b[LB_PLAN_HEADER_SIZE + n] != 0) {
            out->engine_stem[n] = (char)b[LB_PLAN_HEADER_SIZE + n];
            n++;
        }
        out->engine_stem[n] = 0;
    } else {
        memcpy(out->engine_stem, "larp", 5);
    }
    return LB_PLAN_E_OK;
}

void lb_plan_record(const lb_plan *p, uint32_t i, lb_record *r)
{
    const uint8_t *rec = p->bytes + p->header_size + (size_t)i * LB_PLAN_R;
    uint32_t k;
    r->index = u16le(rec);
    r->budget = rec[2];
    r->kind = rec[3];
    r->scene = u16le(rec + 4);
    r->every_frames = u16le(rec + 6);
    r->native_id = u64le(rec + 8);
    r->at_frame = u32le(rec + 16);
    r->at_ms = u32le(rec + 20);
    for (k = 0; k < LB_PLAN_K; k++) {
        r->cells[k] = u64le(rec + LB_PLAN_RECORD_PREFIX + (size_t)k * LB_PLAN_CELL_SIZE);
    }
}

int lb_parse_env_hex(const wchar_t *s, long len, uint8_t *out, size_t n)
{
    size_t i;
    if (s == NULL || len < 0 || len > (long)LB_ENV_VALUE_MAX || (size_t)len != 2 * n) {
        return 0;
    }
    for (i = 0; i < 2 * n; i++) {
        wchar_t ch = s[i];
        if (!((ch >= L'0' && ch <= L'9') || (ch >= L'a' && ch <= L'f'))) {
            return 0;
        }
    }
    for (i = 0; i < n; i++) {
        wchar_t h = s[2 * i], l = s[2 * i + 1];
        int hv = (h <= L'9') ? (int)(h - L'0') : (int)(h - L'a' + 10);
        int lv = (l <= L'9') ? (int)(l - L'0') : (int)(l - L'a' + 10);
        out[i] = (uint8_t)((hv << 4) | lv);
    }
    return 1;
}

static uint8_t proof_min(uint8_t a, uint8_t b) { return a < b ? a : b; }

/* A record's effective proof: native, its buffer kinds, its list keys. */
static uint8_t record_proof(const lb_record *r)
{
    const lb_native_t *e = &LB_NATIVES[r->index];
    uint8_t p = e->proof;
    uint32_t k;
    for (k = 0; k < e->nargs && r->kind == LB_PLAN_KIND_ACTION; k++) {
        const lb_arg_t *a = &e->args[k];
        if (a->type == LB_ARG_BUFFER && a->a >= 0 && (uint32_t)a->a < LB_BUFFER_COUNT) {
            p = proof_min(p, LB_BUFFERS[a->a].proof);
        }
        if ((a->type == LB_ARG_ENUM || a->type == LB_ARG_MODEL) && a->a >= 0 && (uint32_t)a->a < LB_LIST_COUNT) {
            uint32_t v = (uint32_t)r->cells[k];
            if (v < LB_LISTS[a->a].count) {
                p = proof_min(p, LB_LISTS[a->a].key_proofs[v]);
            }
        }
    }
    return p;
}

static int has_online_native(void)
{
    uint32_t i;
    for (i = 0; i < LB_NATIVE_COUNT; i++) {
        if (lb_streq(LB_NATIVES[i].action, "online_state") && LB_NATIVES[i].proof == LB_PROOF_IN_GAME) {
            return 1;
        }
    }
    return 0;
}

int lb_check_env(const lb_plan *p, const lb_env *e)
{
    uint8_t want[32], digest[32], nonce[16];
    uint32_t i;
    if (!lb_parse_env_hex(e->sha256_text, e->sha256_len, want, 32)) {
        return LB_PLAN_E_PLAN_DIGEST;
    }
    lb_sha256(p->bytes, p->len, digest);
    if (memcmp(digest, want, 32) != 0) {
        return LB_PLAN_E_PLAN_DIGEST;
    }
    if (!lb_parse_env_hex(e->nonce_text, e->nonce_len, nonce, 16) || memcmp(nonce, p->nonce, 16) != 0) {
        return LB_PLAN_E_NONCE_MISMATCH;
    }
    if (!e->event_exists) {
        return LB_PLAN_E_HOST_LOST;
    }
    if (e->now_ms < (p->issued_at_ms > LB_PLAN_CLOCK_SKEW_MS ? p->issued_at_ms - LB_PLAN_CLOCK_SKEW_MS : 0)) {
        return LB_PLAN_E_PLAN_NOT_YET;
    }
    if (e->now_ms >= p->expiry_ms) {
        return LB_PLAN_E_PLAN_EXPIRED;
    }
    if (p->game_build_ts != e->build_ts) {
        return LB_PLAN_E_WRONG_BUILD;
    }
    if (memcmp(p->manifest_hash, e->manifest_hash, 32) != 0) {
        return LB_PLAN_E_WRONG_MANIFEST;
    }
    if (p->probe_enabled == 0) {
        for (i = 0; i < p->count; i++) {
            lb_record r;
            lb_plan_record(p, i, &r);
            if (record_proof(&r) != LB_PROOF_IN_GAME) {
                return LB_PLAN_E_PROOF_TOO_LOW;
            }
        }
    }
    if (!has_online_native() && p->offline_asserted != 1) {
        return LB_PLAN_E_OFFLINE_UNASSERTED;
    }
    if (!lb_budget_ok(p)) {
        return LB_PLAN_E_EFFECT_BUDGET;
    }
    return LB_PLAN_E_OK;
}

/* Sort ascending (insertion; n <= LB_PLAN_MAX_RECORDS). */
static void sort_u64(uint64_t *v, uint32_t n)
{
    uint32_t i, j;
    for (i = 1; i < n; i++) {
        uint64_t x = v[i];
        for (j = i; j > 0 && v[j - 1] > x; j--) {
            v[j] = v[j - 1];
        }
        v[j] = x;
    }
}

/* Sort ascending (insertion; n <= LB_PLAN_MAX_RECORDS). */
static void sort_u32(uint32_t *v, uint32_t n)
{
    uint32_t i, j;
    for (i = 1; i < n; i++) {
        uint32_t x = v[i];
        for (j = i; j > 0 && v[j - 1] > x; j--) {
            v[j] = v[j - 1];
        }
        v[j] = x;
    }
}

/* MO-4 (SECMO4-2): a record's E8 time in frames at LB_BUDGET_FPS (the Rust
 * plan::budget_frame): at_frame, plus at_ms * 240 / 1000 for explosion/fire. */
static uint64_t budget_frame(const lb_record *r)
{
    uint64_t f = r->at_frame;
    if (r->budget == LB_BUDGET_EXPLOSION || r->budget == LB_BUDGET_FIRE) {
        f += (uint64_t)r->at_ms * LB_BUDGET_FPS / 1000u;
    }
    return f;
}

int lb_budget_ok(const lb_plan *p)
{
    static uint64_t ex[LB_PLAN_MAX_RECORDS];
    static uint32_t sp[LB_PLAN_MAX_RECORDS];
    static uint64_t tl[LB_PLAN_MAX_RECORDS];
    uint32_t ntl = 0, s, i, j;
    uint64_t offset = 0;
    uint32_t spawns_total = 0, fires_total = 0;
    for (s = 0; s < LB_PLAN_MAX_SCENE; s++) {
        uint32_t nex = 0, nsp = 0, fires = 0, present = 0;
        uint64_t maxf = 0;
        for (i = 0; i < p->count; i++) {
            lb_record r;
            lb_plan_record(p, i, &r);
            if (r.scene != s) {
                continue;
            }
            present = 1;
            if (budget_frame(&r) > maxf) {
                maxf = budget_frame(&r);
            }
            if (r.budget == LB_BUDGET_EXPLOSION) {
                ex[nex++] = budget_frame(&r);
            } else if (r.budget == LB_BUDGET_SPAWN) {
                sp[nsp++] = r.at_frame;
            } else if (r.budget == LB_BUDGET_FIRE) {
                fires++;
            }
        }
        if (!present) {
            continue;
        }
        sort_u64(ex, nex);
        sort_u32(sp, nsp);
        for (i = 0; i < nex; i++) {
            uint32_t same = 0;
            for (j = 0; j < nex; j++) {
                same += ex[j] == ex[i];
            }
            if (same > LB_BUDGET_MAX_EXPLOSIONS_PER_FRAME) {
                return 0;
            }
        }
        if (fires > LB_BUDGET_MAX_FIRES_PER_SCENE || nsp > LB_BUDGET_MAX_LIVE_SPAWNS) {
            return 0;
        }
        for (i = 1; i < nsp; i++) {
            if (sp[i] - sp[i - 1] < LB_BUDGET_SPAWN_GAP_FRAMES) {
                return 0;
            }
        }
        for (i = 0; i < nex; i++) {
            tl[ntl++] = offset + ex[i];
        }
        offset += maxf;
        spawns_total += nsp;
        fires_total += fires;
    }
    for (i = 0; i < ntl; i++) {
        uint32_t live = 0;
        for (j = 0; j <= i; j++) {
            live += (tl[i] - tl[j]) < LB_BUDGET_EXPLOSION_LIFETIME_FRAMES;
        }
        if (live > LB_BUDGET_MAX_LIVE_EXPLOSIONS) {
            return 0;
        }
    }
    return spawns_total <= LB_BUDGET_MAX_SPAWNS && fires_total <= LB_BUDGET_MAX_FIRES_PER_PLAN && ntl <= LB_BUDGET_MAX_EXPLOSIONS_PER_PLAN;
}

static int is_action(uint16_t index, const char *a) { return lb_streq(LB_NATIVES[index].action, a); }

uint64_t lb_call_set(const lb_plan *p)
{
    uint64_t set = 0;
    uint32_t i;
    int clock = 0, cam = 0, fire = 0, tp = 0, path = 0, focus = 0, weather = 0, cap = 0, tick = 0, ex = 0, veh = 0, seat = 0, wanted = 0, drive = 0, crowd = 0;
    for (i = 0; i < p->count; i++) {
        lb_record r;
        lb_plan_record(p, i, &r);
        if (r.kind == LB_PLAN_KIND_PATH_HEADER) {
            uint8_t hi, hf;
            uint16_t hn;
            path = 1;
            focus |= lb_path_header(r.cells[0], &hi, &hf, &hn) && hf == 1u;
            continue;
        }
        if (r.kind != LB_PLAN_KIND_ACTION) {
            continue;
        }
        clock |= is_action(r.index, "clock");
        weather |= is_action(r.index, "weather");
        cap |= is_action(r.index, "density_cap");
        tick |= r.every_frames == 1u;
        cam |= is_action(r.index, "cam_create");
        fire |= is_action(r.index, "fire");
        ex |= is_action(r.index, "explosion");
        tp |= is_action(r.index, "teleport");
        veh |= is_action(r.index, "spawn_vehicle");
        seat |= is_action(r.index, "seat_vehicle");
        wanted |= is_action(r.index, "wanted_max");
        drive |= is_action(r.index, "drive_point");
        crowd |= is_action(r.index, "crowd");
    }
    set |= 1ull << LB_DNI_PLAYER_PED_ID;
    set |= 1ull << LB_DNI_GAME_TIMER;
    set |= 1ull << LB_DNI_ENTITY_COORDS;
    /* MO-3 (SECMO3-1, -12): a clock record implies the hours and minutes readback. */
    if (clock) {
        set |= (1ull << LB_DNI_CLOCK_HOURS) | (1ull << LB_DNI_CLOCK_MINUTES);
    }
    /* MO-3 (SECMO3-7, -11): a weather record implies its readback and its release. */
    if (weather) {
        set |= (1ull << LB_DNI_WEATHER_NEXT) | (1ull << LB_DNI_WEATHER_CLEAR_PERSIST);
        /* R23 find 3: the world restore after the scene. */
        set |= (1ull << LB_DNI_WEATHER_OVERRIDE_CLEAR) | (1ull << LB_DNI_WEATHER_UNFREEZE) | (1ull << LB_DNI_WIND_RESET) | (1ull << LB_DNI_TIME_SCALE_RESET) | (1ull << LB_DNI_CLOCK_UNPAUSE);
    }
    /* MO-3 (SECMO3-7): the persistent cap implies its teardown restore. */
    if (cap) {
        set |= 1ull << LB_DNI_DENSITY_CAP_RESTORE;
    }
    /* MO-3 (SECMO3-8, -13): an every-frame record implies the DENSITY tick coverage. */
    if (tick) {
        set |= 1ull << LB_DNI_FRAME_COUNT;
    }
    if (cam) {
        set |= (1ull << LB_DNI_CAM_RENDER_OFF) | (1ull << LB_DNI_CAM_DESTROY);
    }
    /* MO-4 (SECMO4-1): an explosion or fire implies the teardown fire stop and count. */
    if (fire || ex) {
        set |= (1ull << LB_DNI_FIRE_STOP) | (1ull << LB_DNI_FIRE_COUNT);
        /* R23 combat: the player invincible during the fx scene, restored at its teardown. */
        set |= 1ull << LB_DNI_PLAYER_INVINCIBLE;
    }
    /* R20 S3a (SECST-3): a vehicle spawn implies its teardown delete sequence. */
    if (veh) {
        set |= (1ull << LB_DNI_VEH_MISSION) | (1ull << LB_DNI_VEH_EXISTS) | (1ull << LB_DNI_VEH_DELETE) | (1ull << LB_DNI_VEH_DELETE_ENTITY);
        /* R23 find 1/2: the teardown seat scan and the driver-seat confirm. */
        set |= 1ull << LB_DNI_SEAT_PED;
    }
    /* R21 S4a (SECDR-4): a seat record implies the seat, its positive
     * readbacks and the unseat; with a wanted cap (SECDR-9, SECST-6) also the
     * cap read, its teardown restore and the level readback. */
    if (seat) {
        set |= (1ull << LB_DNI_VEH_SEAT) | (1ull << LB_DNI_VEH_IN) | (1ull << LB_DNI_ON_FOOT) | (1ull << LB_DNI_UNSEAT) | (1ull << LB_DNI_LEAVE);
        /* F7: the one ground placement of the seated vehicle before the settle hold. */
        set |= 1ull << LB_DNI_VEH_GROUND;
        /* R23 find 1: the unseat confirm and the bounded forced-out fallback. */
        set |= (1ull << LB_DNI_PED_IN_ANY) | (1ull << LB_DNI_PED_COLLISION) | (1ull << LB_DNI_PED_PLACE) | (1ull << LB_DNI_PED_HEADING) | (1ull << LB_DNI_FREEZE);
        /* H2: the player invincible while seated, restored at the teardown. */
        set |= 1ull << LB_DNI_PLAYER_INVINCIBLE;
        if (wanted) {
            set |= (1ull << LB_DNI_WANTED_GET_MAX) | (1ull << LB_DNI_WANTED_RESTORE) | (1ull << LB_DNI_WANTED_LEVEL);
        }
        /* R21 S4b (SECDR-7, -8): route points add the drive writes, the
         * vehicle readback and the teardown stop. */
        if (drive) {
            set |= (1ull << LB_DNI_VEH_COORDS) | (1ull << LB_DNI_VEH_VELOCITY) | (1ull << LB_DNI_VEH_HEADING) | (1ull << LB_DNI_VEH_STOP) | (1ull << LB_DNI_VEH_FREEZE);
        }
    }
    /* V1-5b.VS (SECVS-1): a teleport implies the load sequence's natives. */
    if (tp) {
        set |= (1ull << LB_DNI_FREEZE) | (1ull << LB_DNI_REQUEST_COLLISION) | (1ull << LB_DNI_HAS_COLLISION);
        /* R21: the player guard's readbacks. */
        set |= (1ull << LB_DNI_PLAYER_DEAD) | (1ull << LB_DNI_PLAYER_HEALTH) | (1ull << LB_DNI_PLAYER_WATER);
    }
    /* R26 S8: a crowd carrier implies the item-set count natives. */
    if (crowd) {
        set |= (1ull << LB_DNI_CROWD_SET_NEW) | (1ull << LB_DNI_CROWD_NEAR) | (1ull << LB_DNI_CROWD_SIZE) | (1ull << LB_DNI_CROWD_SET_FREE);
    }
    /* V1-8 (SECMO-2): a camera path implies readiness, readback and tick
     * coverage; focus = camera implies the focus pair. */
    if (path) {
        set |= (1ull << LB_DNI_CAM_RENDERING) | (1ull << LB_DNI_FINAL_CAM_COORD) | (1ull << LB_DNI_FRAME_COUNT);
    }
    if (focus) {
        set |= (1ull << LB_DNI_FOCUS_SET) | (1ull << LB_DNI_FOCUS_CLEAR);
    }
    return set;
}

int lb_plan_policy(const lb_plan *p)
{
    uint32_t i, k, s;
    uint64_t set;
    int camera = -1;
    for (i = 0; i < LB_HANDLE_COUNT; i++) {
        if (lb_streq(LB_HANDLES[i], "camera")) {
            camera = (int)i;
        }
    }
    for (i = 0; i < p->count; i++) {
        lb_record r;
        const lb_native_t *e;
        lb_plan_record(p, i, &r);
        e = &LB_NATIVES[r.index];
        for (k = 0; k < e->nargs; k++) {
            if (e->args[k].type == LB_ARG_BUFFER) {
                return LB_D_BUFFER_DISABLED;
            }
        }
        /* R20 S3a (SECST-1, -10): only the vehicle spawn (through the hook's
         * pinned export); every other spawn stays disabled. */
        if (e->budget == LB_BUDGET_SPAWN && !is_action(r.index, "spawn_vehicle")) {
            return LB_D_SPAWN_DISABLED;
        }
    }
    for (s = 0; s < LB_PLAN_MAX_SCENE; s++) {
        int made = 0, creates = 0;
        for (i = 0; i < p->count; i++) {
            lb_record r;
            const lb_native_t *e;
            int consumes = 0;
            lb_plan_record(p, i, &r);
            if (r.scene != s) {
                continue;
            }
            if (r.kind == LB_PLAN_KIND_PATH_HEADER) {
                continue; /* V1-8: names cam_create, creates nothing */
            }
            if (is_action(r.index, "cam_create")) {
                creates++;
                made = 1;
                continue;
            }
            e = &LB_NATIVES[r.index];
            for (k = 0; k < e->nargs; k++) {
                consumes |= e->args[k].type == LB_ARG_HANDLE && e->args[k].a == camera;
            }
            if (consumes && !made) {
                return LB_D_HANDLE_ORDER;
            }
        }
        if (creates > 1) {
            return LB_D_CAM_COUNT;
        }
    }
    /* MO-4 (SECMO4-4): explosion and fire records only in the highest scene. */
    {
        uint16_t top = 0;
        for (i = 0; i < p->count; i++) {
            lb_record r;
            lb_plan_record(p, i, &r);
            top = r.scene > top ? r.scene : top;
        }
        for (i = 0; i < p->count; i++) {
            lb_record r;
            lb_plan_record(p, i, &r);
            if ((r.budget == LB_BUDGET_EXPLOSION || r.budget == LB_BUDGET_FIRE) && r.scene != top) {
                return LB_D_FX_SCENE;
            }
        }
        /* R20 S3a (SECST-10): the vehicle spawns in the highest scene, up to
         * LB_SPAWNS_MAX (G2). R21 S4a (SECDR-4): a seat record has exactly one
         * spawn in its scene. OL1 (ONE LAUNCH): a seat scene may lie below the
         * highest scene (a drive before the combat scene); its one spawn is then
         * a spawn outside the highest scene. OL2: at most LB_PLAN_MAX_SEATS seat
         * records per plan, each in its own scene (several drives in one
         * launch). Every other spawn anywhere else is SPAWN_SCENE. */
        {
            uint8_t seat_in[LB_PLAN_MAX_SCENE];
            uint32_t spawn_in[LB_PLAN_MAX_SCENE], points_in[LB_PLAN_MAX_SCENE];
            uint32_t seats = 0, spawns_top = 0;
            memset(seat_in, 0, sizeof seat_in);
            memset(spawn_in, 0, sizeof spawn_in);
            memset(points_in, 0, sizeof points_in);
            for (i = 0; i < p->count; i++) {
                lb_record r;
                lb_plan_record(p, i, &r);
                if (r.kind == LB_PLAN_KIND_ACTION && is_action(r.index, "seat_vehicle")) {
                    /* The decoder bounds the scene; checked again before the index. */
                    if (r.scene >= LB_PLAN_MAX_SCENE || seat_in[r.scene] || ++seats > LB_PLAN_MAX_SEATS) {
                        return LB_D_SPAWN_SCENE;
                    }
                    seat_in[r.scene] = 1;
                }
            }
            for (i = 0; i < p->count; i++) {
                lb_record r;
                lb_plan_record(p, i, &r);
                if (r.kind == LB_PLAN_KIND_ACTION && is_action(r.index, "spawn_vehicle")) {
                    if (r.scene >= LB_PLAN_MAX_SCENE) {
                        return LB_D_SPAWN_SCENE;
                    }
                    if (seat_in[r.scene]) {
                        if (++spawn_in[r.scene] > 1u) {
                            return LB_D_SPAWN_SCENE;
                        }
                    } else if (r.scene == top) {
                        if (++spawns_top > LB_SPAWNS_MAX) {
                            return LB_D_SPAWN_SCENE;
                        }
                    } else {
                        return LB_D_SPAWN_SCENE;
                    }
                }
            }
            for (s = 0; s < LB_PLAN_MAX_SCENE; s++) {
                if (seat_in[s] && spawn_in[s] != 1u) {
                    return LB_D_SPAWN_SCENE;
                }
            }
            /* R21 S4b (SECDR-8): route points only in a seat scene; at most
             * LB_DRIVE_POINTS_MAX per seat scene (the Director's per-scene route
             * table), candidates 0..LB_DRIVE_CAND_MAX-1 (the decoder checks the
             * cell domain). */
            for (i = 0; i < p->count; i++) {
                lb_record r;
                lb_plan_record(p, i, &r);
                if (r.kind == LB_PLAN_KIND_ACTION && is_action(r.index, "drive_point")) {
                    if (r.scene >= LB_PLAN_MAX_SCENE || !seat_in[r.scene] || ++points_in[r.scene] > LB_DRIVE_POINTS_MAX) {
                        return LB_D_SPAWN_SCENE;
                    }
                }
            }
        }
    }
    set = lb_call_set(p);
    for (i = 0; i < LB_DNATIVE_COUNT; i++) {
        if (!(set & (1ull << i))) {
            continue;
        }
        if (LB_DNATIVES[i].proof == LB_PROOF_DISPUTED) {
            return LB_PLAN_E_PROOF_TOO_LOW;
        }
        if (p->probe_enabled == 0 && LB_DNATIVES[i].proof != LB_PROOF_IN_GAME) {
            return LB_PLAN_E_PROOF_TOO_LOW;
        }
    }
    return LB_D_OK;
}

void lb_rt_init(lb_rt_guard *g) { memset(g, 0, sizeof *g); }

int lb_rt_admit(lb_rt_guard *g, uint8_t budget, uint32_t now_ms, uint32_t step_id)
{
    uint32_t i, live = 0;
    switch (budget) {
    case LB_BUDGET_EXPLOSION:
        if (g->step_id != step_id) {
            g->step_id = step_id;
            g->step_ex = 0;
        }
        /* MO-4 (SECMO4-2, R15 4.2): at most one per step, at least
         * LB_RT_EXPLOSION_GAP_MS apart, at most 24 since arming. */
        if (g->step_ex >= LB_RT_MAX_EXPLOSIONS_PER_STEP || g->ex_arm >= LB_BUDGET_MAX_EXPLOSIONS_PER_PLAN) {
            return LB_D_EFFECT_BUDGET_RT;
        }
        if (g->have_ex && (uint32_t)(now_ms - g->last_ex) < LB_RT_EXPLOSION_GAP_MS) {
            return LB_D_EFFECT_BUDGET_RT;
        }
        for (i = 0; i < g->ex_n; i++) {
            live += (uint32_t)(now_ms - g->ex_t[i]) < LB_BUDGET_EXPLOSION_LIFETIME_MS;
        }
        if (live >= LB_BUDGET_MAX_LIVE_EXPLOSIONS) {
            return LB_D_EFFECT_BUDGET_RT;
        }
        g->ex_t[g->ex_head] = now_ms;
        g->ex_head = (g->ex_head + 1) % LB_BUDGET_MAX_LIVE_EXPLOSIONS;
        if (g->ex_n < LB_BUDGET_MAX_LIVE_EXPLOSIONS) {
            g->ex_n++;
        }
        g->step_ex++;
        g->have_ex = 1;
        g->last_ex = now_ms;
        g->ex_arm++;
        return 0;
    case LB_BUDGET_SPAWN:
        if (g->have_spawn && (uint32_t)(now_ms - g->last_spawn) < LB_BUDGET_SPAWN_GAP_MS) {
            return LB_D_EFFECT_BUDGET_RT;
        }
        if (g->spawns_td >= LB_BUDGET_MAX_LIVE_SPAWNS || g->spawns_arm >= LB_BUDGET_MAX_SPAWNS) {
            return LB_D_EFFECT_BUDGET_RT;
        }
        g->have_spawn = 1;
        g->last_spawn = now_ms;
        g->spawns_td++;
        g->spawns_arm++;
        return 0;
    case LB_BUDGET_FIRE:
        if (g->fires_td >= LB_BUDGET_MAX_FIRES_PER_SCENE || g->fires_arm >= LB_BUDGET_MAX_FIRES_PER_PLAN) {
            return LB_D_EFFECT_BUDGET_RT;
        }
        g->fires_td++;
        g->fires_arm++;
        return 0;
    default:
        return 0;
    }
}

void lb_rt_teardown_complete(lb_rt_guard *g)
{
    g->fires_td = 0;
    g->spawns_td = 0;
}

const char *lb_code_name(int code)
{
    switch (code) {
    case LB_PLAN_E_OK: return "OK";
    case LB_PLAN_E_PLAN_SIZE: return "PLAN_SIZE";
    case LB_PLAN_E_PLAN_MAGIC: return "PLAN_MAGIC";
    case LB_PLAN_E_PLAN_VERSION: return "PLAN_VERSION";
    case LB_PLAN_E_PLAN_HEADER: return "PLAN_HEADER";
    case LB_PLAN_E_PLAN_FLAG: return "PLAN_FLAG";
    case LB_PLAN_E_PLAN_COUNT: return "PLAN_COUNT";
    case LB_PLAN_E_PLAN_LENGTH: return "PLAN_LENGTH";
    case LB_PLAN_E_PLAN_CRC: return "PLAN_CRC";
    case LB_PLAN_E_PLAN_TIME: return "PLAN_TIME";
    case LB_PLAN_E_PLAN_NONCE_ZERO: return "PLAN_NONCE_ZERO";
    case LB_PLAN_E_PLAN_INDEX: return "PLAN_INDEX";
    case LB_PLAN_E_PLAN_RECORD: return "PLAN_RECORD";
    case LB_PLAN_E_PLAN_PAD: return "PLAN_PAD";
    case LB_PLAN_E_PLAN_INDEX_ID: return "PLAN_INDEX_ID";
    case LB_PLAN_E_ARG_DOMAIN: return "ARG_DOMAIN";
    case LB_PLAN_E_PATH_SHAPE: return "PATH_SHAPE";
    case LB_PLAN_E_PLAN_DIGEST: return "PLAN_DIGEST";
    case LB_PLAN_E_NONCE_MISMATCH: return "NONCE_MISMATCH";
    case LB_PLAN_E_HOST_LOST: return "HOST_LOST";
    case LB_PLAN_E_PLAN_EXPIRED: return "PLAN_EXPIRED";
    case LB_PLAN_E_PLAN_NOT_YET: return "PLAN_NOT_YET";
    case LB_PLAN_E_WRONG_BUILD: return "WRONG_BUILD";
    case LB_PLAN_E_WRONG_MANIFEST: return "WRONG_MANIFEST";
    case LB_PLAN_E_PROOF_TOO_LOW: return "PROOF_TOO_LOW";
    case LB_PLAN_E_OFFLINE_UNASSERTED: return "OFFLINE_UNASSERTED";
    case LB_PLAN_E_EFFECT_BUDGET: return "EFFECT_BUDGET";
    case LB_D_NO_PLAN: return "NO_PLAN";
    case LB_D_PLAN_READ: return "PLAN_READ";
    case LB_D_ALREADY_ARMED: return "ALREADY_ARMED";
    case LB_D_BUFFER_DISABLED: return "BUFFER_DISABLED";
    case LB_D_SPAWN_DISABLED: return "SPAWN_DISABLED";
    case LB_D_NATIVE_MISSING: return "NATIVE_MISSING";
    case LB_D_ZERO_HANDLE: return "ZERO_HANDLE";
    case LB_D_HANDLE_ORDER: return "HANDLE_ORDER";
    case LB_D_CAM_COUNT: return "CAM_COUNT";
    case LB_D_WRONG_HOOK: return "WRONG_HOOK";
    case LB_D_EFFECT_BUDGET_RT: return "EFFECT_BUDGET_RT";
    case LB_D_IMAGE_PARSE: return "IMAGE_PARSE";
    case LB_D_IMAGE_PATH: return "IMAGE_PATH";
    case LB_D_FOREIGN_DETOUR: return "FOREIGN_DETOUR";
    case LB_D_THREAD_LOST: return "THREAD_LOST";
    case LB_D_ENV_READ: return "ENV_READ";
    case LB_D_PROOF_DISPUTED: return "PROOF_DISPUTED";
    case LB_D_TIMEOUT: return "TIMEOUT";
    case LB_D_FX_SCENE: return "FX_SCENE";
    case LB_D_SPAWN_SCENE: return "SPAWN_SCENE";
    case LB_D_FX_NEAR: return "FX_NEAR";
    default: return "INTERNAL";
    }
}
