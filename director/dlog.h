/* SPDX-License-Identifier: MIT */
/* The Director event log (SECV14-11): <root>\mods\lbench-director.log,
 * created CREATE_NEW, append only, fixed-format lines (see README.md and
 * crates/lbench-vicehook/src/director_log.rs), capped at LB_LOG_CAP bytes:
 * at the cap one final LOG_CAP line, then nothing. Inside a measure window
 * lines are held in a fixed ring and flushed after measure_close (Z rules). */
#ifndef LB_DLOG_H
#define LB_DLOG_H

#include <stddef.h>
#include <stdint.h>
#include "lb_os.h"

#define LB_LOG_CAP (128u * 1024u)
#define LB_LOG_LINE_MAX 200u
#define LB_LOG_HOLD 8192u

typedef struct {
    char s[LB_LOG_LINE_MAX + 1];
    size_t n;
} lb_line;

void lb_line_start(lb_line *l, uint64_t t_ms, const char *event);
void lb_line_str(lb_line *l, const char *s);
void lb_line_u64(lb_line *l, uint64_t v);
void lb_line_kv(lb_line *l, const char *key, uint64_t v);
void lb_line_hex6(lb_line *l, const char *key, uint32_t v);

typedef struct {
    const lb_os *os;
    int open;
    int capped;
    uint64_t written;
    int hold;
    char held[LB_LOG_HOLD];
    size_t held_n;
    int held_overflow;
} lb_dlog;

void lb_dlog_init(lb_dlog *g, const lb_os *os);
/* Write the header line; the log must have been created. */
void lb_dlog_header(lb_dlog *g);
/* Append one line (LF added). Held while `hold` is set. */
void lb_dlog_line(lb_dlog *g, const lb_line *l);
void lb_dlog_hold(lb_dlog *g, int on);

#endif
