/* SPDX-License-Identifier: MIT */
#include "motion.h"
#include <string.h>

static float fbits(uint32_t b)
{
    float f;
    memcpy(&f, &b, 4);
    return f;
}

int lb_f32_finite(float x)
{
    uint32_t b;
    memcpy(&b, &x, 4);
    return ((b >> 23) & 0xFFu) != 0xFFu;
}

static float lerp(float a, float b, float s) { return a + (b - a) * s; }

/* A divisor: finite and > 0 (reference path::div). */
static int div_ok(float d) { return lb_f32_finite(d) && d > 0.0f; }

int lb_wrap_yaw(float z, float *out)
{
    const float pi = fbits(LB_PI_BITS), two = fbits(LB_TWO_PI_BITS);
    int i;
    if (!lb_f32_finite(z)) {
        return LB_EVAL_NONFINITE;
    }
    for (i = 0; i <= LB_WRAP_STEPS_MAX; i++) {
        if (z > pi) {
            z -= two;
        } else if (z <= -pi) {
            z += two;
        } else {
            *out = z;
            return LB_EVAL_OK;
        }
    }
    return LB_EVAL_WRAP;
}

/* Barry-Goldman on one component: points p, knots k, parameter u
 * (reference path::bg; every divisor checked before any division). */
static int bg(const float p[4], const float k[4], float u, float *out)
{
    float d10 = k[1] - k[0], d21 = k[2] - k[1], d32 = k[3] - k[2], d20 = k[2] - k[0], d31 = k[3] - k[1];
    float a1, a2, a3, b1, b2, c;
    if (!div_ok(d10) || !div_ok(d21) || !div_ok(d32) || !div_ok(d20) || !div_ok(d31)) {
        return LB_EVAL_DIVISOR;
    }
    a1 = (p[0] * (k[1] - u) + p[1] * (u - k[0])) / d10;
    a2 = (p[1] * (k[2] - u) + p[2] * (u - k[1])) / d21;
    a3 = (p[2] * (k[3] - u) + p[3] * (u - k[2])) / d32;
    b1 = (a1 * (k[2] - u) + a2 * (u - k[0])) / d20;
    b2 = (a2 * (k[3] - u) + a3 * (u - k[1])) / d31;
    c = (b1 * (k[2] - u) + b2 * (u - k[1])) / d21;
    if (!lb_f32_finite(c)) {
        return LB_EVAL_NONFINITE;
    }
    *out = c;
    return LB_EVAL_OK;
}

int lb_path_eval(const lb_path *p, uint64_t t_us, lb_pose *out)
{
    uint32_t n = p->n, i, j;
    const lb_key *k1, *k2, *last;
    uint64_t u1, u2;
    float den, s;
    int r, c;
    if (n < 2 || n > LB_PATH_MAX_KEYS || p->keys[0].t_ms != 0) {
        return LB_EVAL_SHAPE;
    }
    for (j = 1; j < n; j++) {
        if (p->keys[j].t_ms <= p->keys[j - 1].t_ms) {
            return LB_EVAL_SHAPE;
        }
    }
    last = &p->keys[n - 1];
    if (t_us >= (uint64_t)last->t_ms * 1000u) {
        r = lb_wrap_yaw(last->rot[2], &out->rot[2]);
        if (r != LB_EVAL_OK) {
            return r;
        }
        memcpy(out->pos, last->pos, sizeof out->pos);
        out->rot[0] = last->rot[0];
        out->rot[1] = last->rot[1];
        out->fov = last->fov;
        out->exhausted = 1;
        return LB_EVAL_OK;
    }
    /* Segment i: the last key (before the last) with T_i * 1000 <= t. */
    i = 0;
    for (j = 0; j + 1 < n; j++) {
        if ((uint64_t)p->keys[j].t_ms * 1000u <= t_us) {
            i = j;
        }
    }
    k1 = &p->keys[i];
    k2 = &p->keys[i + 1];
    u1 = (uint64_t)k1->t_ms * 1000u;
    u2 = (uint64_t)k2->t_ms * 1000u;
    /* t_us < u2 <= LB_PLAN_MAX_AT_MS * 1000 < 2^32: both conversions are exact
     * integer-to-f32 roundings of a u32. */
    den = (float)(uint32_t)(u2 - u1);
    if (!div_ok(den)) {
        return LB_EVAL_DIVISOR;
    }
    s = (float)(uint32_t)(t_us - u1) / den;
    if (p->interp == LB_PATH_INTERP_LINEAR) {
        for (c = 0; c < 3; c++) {
            out->pos[c] = lerp(k1->pos[c], k2->pos[c], s);
        }
    } else if (p->interp == LB_PATH_INTERP_CENTRIPETAL) {
        /* Phantom end points: the reflection of the neighbour, with the
         * mirrored knot spacing (no square root needed). */
        float p0[3], p3[3], q0, q3, u, kk[4], pts[4];
        if (i == 0) {
            for (c = 0; c < 3; c++) {
                p0[c] = k1->pos[c] + (k1->pos[c] - k2->pos[c]);
            }
            q0 = k1->knot - (k2->knot - k1->knot);
        } else {
            memcpy(p0, p->keys[i - 1].pos, sizeof p0);
            q0 = p->keys[i - 1].knot;
        }
        if (i + 2 == n) {
            for (c = 0; c < 3; c++) {
                p3[c] = k2->pos[c] + (k2->pos[c] - k1->pos[c]);
            }
            q3 = k2->knot + (k2->knot - k1->knot);
        } else {
            memcpy(p3, p->keys[i + 2].pos, sizeof p3);
            q3 = p->keys[i + 2].knot;
        }
        u = lerp(k1->knot, k2->knot, s);
        kk[0] = q0;
        kk[1] = k1->knot;
        kk[2] = k2->knot;
        kk[3] = q3;
        for (c = 0; c < 3; c++) {
            pts[0] = p0[c];
            pts[1] = k1->pos[c];
            pts[2] = k2->pos[c];
            pts[3] = p3[c];
            r = bg(pts, kk, u, &out->pos[c]);
            if (r != LB_EVAL_OK) {
                return r;
            }
        }
    } else {
        return LB_EVAL_SHAPE;
    }
    out->rot[0] = lerp(k1->rot[0], k2->rot[0], s);
    out->rot[1] = lerp(k1->rot[1], k2->rot[1], s);
    r = lb_wrap_yaw(lerp(k1->rot[2], k2->rot[2], s), &out->rot[2]);
    if (r != LB_EVAL_OK) {
        return r;
    }
    out->fov = lerp(k1->fov, k2->fov, s);
    for (c = 0; c < 3; c++) {
        if (!lb_f32_finite(out->pos[c]) || !lb_f32_finite(out->rot[c])) {
            return LB_EVAL_NONFINITE;
        }
    }
    if (!lb_f32_finite(out->fov)) {
        return LB_EVAL_NONFINITE;
    }
    out->exhausted = 0;
    return LB_EVAL_OK;
}

static float lo_f(uint64_t cell) { return fbits((uint32_t)cell); }
static float hi_f(uint64_t cell) { return fbits((uint32_t)(cell >> 32)); }

int lb_path_load(const lb_plan *p, uint16_t scene, lb_path *out)
{
    uint32_t i, j, h = 0;
    int found = 0;
    lb_record r;
    uint8_t interp, focus;
    uint16_t n;
    memset(out, 0, sizeof *out);
    for (i = 0; i < p->count && !found; i++) {
        lb_plan_record(p, i, &r);
        if (r.scene == scene && r.kind == LB_PLAN_KIND_PATH_HEADER) {
            h = i;
            found = 1;
        }
    }
    if (!found) {
        return 0;
    }
    lb_plan_record(p, h, &r);
    if (!lb_path_header(r.cells[0], &interp, &focus, &n) || (uint32_t)h + 1u + 3u * n > p->count) {
        return -1;
    }
    out->interp = interp;
    out->focus = focus;
    out->n = n;
    for (j = 0; j < n; j++) {
        lb_record c, ro, f;
        lb_key *k = &out->keys[j];
        lb_plan_record(p, h + 1u + 3u * j, &c);
        lb_plan_record(p, h + 2u + 3u * j, &ro);
        lb_plan_record(p, h + 3u + 3u * j, &f);
        if (c.kind != LB_PLAN_KIND_PATH_KEY || ro.kind != LB_PLAN_KIND_PATH_KEY || f.kind != LB_PLAN_KIND_PATH_KEY || c.index != LB_IDX_CAM_COORD || ro.index != LB_IDX_CAM_ROT ||
            f.index != LB_IDX_CAM_FOV || c.scene != scene || ro.scene != scene || f.scene != scene || ro.at_ms != c.at_ms || f.at_ms != c.at_ms) {
            return -1;
        }
        k->t_ms = c.at_ms;
        k->pos[0] = lo_f(c.cells[1]);
        k->pos[1] = hi_f(c.cells[1]);
        k->pos[2] = lo_f(c.cells[2]);
        k->knot = lo_f(c.cells[LB_PATH_KNOT_CELL]);
        k->rot[0] = lo_f(ro.cells[1]);
        k->rot[1] = hi_f(ro.cells[1]);
        k->rot[2] = lo_f(ro.cells[2]);
        k->fov = lo_f(f.cells[1]);
        if (j == 0) {
            out->coord_flag = c.cells[3];
            out->rot_order = ro.cells[3];
            out->rot_flag = ro.cells[4];
        }
    }
    return 1;
}
