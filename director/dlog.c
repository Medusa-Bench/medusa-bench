/* SPDX-License-Identifier: MIT */
#include "dlog.h"
#include "lb_str.h"
#include <string.h>

/* Ten decimal digits at most per number (the log grammar's <u>). */
#define LB_U_MOD ((uint64_t)100000u * 100000u)

static void put(lb_line *l, const char *s, size_t n)
{
    if (l->n + n > LB_LOG_LINE_MAX) {
        n = LB_LOG_LINE_MAX - l->n;
    }
    memcpy(l->s + l->n, s, n);
    l->n += n;
    l->s[l->n] = 0;
}

void lb_line_str(lb_line *l, const char *s) { put(l, s, lb_strlen(s)); }

void lb_line_u64(lb_line *l, uint64_t v)
{
    char d[24];
    int i = 0;
    do {
        d[i++] = (char)('0' + (int)(v % 10));
        v /= 10;
    } while (v != 0 && i < 20);
    while (i > 0) {
        put(l, &d[--i], 1);
    }
}

void lb_line_start(lb_line *l, uint64_t t_ms, const char *event)
{
    l->n = 0;
    l->s[0] = 0;
    lb_line_u64(l, t_ms % LB_U_MOD);
    lb_line_str(l, " ");
    lb_line_str(l, event);
}

void lb_line_kv(lb_line *l, const char *key, uint64_t v)
{
    lb_line_str(l, " ");
    lb_line_str(l, key);
    lb_line_str(l, "=");
    lb_line_u64(l, v % LB_U_MOD);
}

void lb_line_hex6(lb_line *l, const char *key, uint32_t v)
{
    static const char hx[] = "0123456789abcdef";
    char h[6];
    int i;
    for (i = 0; i < 6; i++) {
        h[5 - i] = hx[(v >> (4 * i)) & 0xFu];
    }
    lb_line_str(l, " ");
    lb_line_str(l, key);
    lb_line_str(l, "=");
    put(l, h, 6);
}

void lb_dlog_init(lb_dlog *g, const lb_os *os)
{
    memset(g, 0, sizeof *g);
    g->os = os;
}

static void raw(lb_dlog *g, const char *s, size_t n)
{
    static const char cap_line[] = "LOG_CAP\n";
    if (!g->open || g->capped) {
        return;
    }
    if (g->written + n + (sizeof cap_line - 1) > LB_LOG_CAP) {
        g->os->log_write(cap_line, sizeof cap_line - 1);
        g->written += sizeof cap_line - 1;
        g->capped = 1;
        return;
    }
    if (g->os->log_write(s, n) != 0) {
        g->capped = 1;
        return;
    }
    g->written += n;
}

void lb_dlog_header(lb_dlog *g)
{
    g->open = 1;
    raw(g, "LBDIRECTOR 1\n", 13);
}

void lb_dlog_line(lb_dlog *g, const lb_line *l)
{
    char buf[LB_LOG_LINE_MAX + 2];
    memcpy(buf, l->s, l->n);
    buf[l->n] = '\n';
    if (g->hold) {
        if (g->held_n + l->n + 1 <= LB_LOG_HOLD) {
            memcpy(g->held + g->held_n, buf, l->n + 1);
            g->held_n += l->n + 1;
        } else {
            g->held_overflow = 1;
        }
        return;
    }
    raw(g, buf, l->n + 1);
}

void lb_dlog_hold(lb_dlog *g, int on)
{
    if (!on && g->hold) {
        g->hold = 0;
        if (g->held_n) {
            raw(g, g->held, g->held_n);
        }
        g->held_n = 0;
        if (g->held_overflow && g->open && !g->capped) {
            /* A dropped line is never silent: the log ends with LOG_CAP (run invalid). */
            g->os->log_write("LOG_CAP\n", 8);
            g->capped = 1;
        }
        return;
    }
    g->hold = on;
}
