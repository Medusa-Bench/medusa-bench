/* SPDX-License-Identifier: MIT */
/* lbench-plan/2 in C (V1-4 s3, V4-3; V1-8 SECMO-3 adds the record kind and
 * the camera-path records): the decoder (exact refusal codes of
 * the Rust reference crates/lbench-pack/src/plan.rs), the environment
 * checks E1-E8, the static budget simulation, the Director plan policy,
 * the Director call set and the run-time budget guard. No allocation: the
 * plan lives in the caller's fixed buffer. */
#ifndef LB_PLAN_H
#define LB_PLAN_H

#include <stddef.h>
#include <stdint.h>
#include <wchar.h>
#include "gen/manifest_1_0_2_1.h"

/* R21 S4b (SECDR-8): route points per seat scene (OL2: was per plan, which
 * held one seat scene) and route candidates per scene
 * (crates/lbench-pack/src/pack.rs DRIVE_POINTS_MAX, DRIVE_CANDIDATES_MAX; the
 * candidate index cell is i32 0 7 in the manifest). */
#define LB_DRIVE_POINTS_MAX 96u
#define LB_DRIVE_CAND_MAX 8u

/* Director policy codes (logged by name; not plan-format codes). */
enum {
    LB_D_OK = 0,
    LB_D_NO_PLAN = 100,
    LB_D_PLAN_READ,
    LB_D_ALREADY_ARMED,
    LB_D_BUFFER_DISABLED,
    LB_D_SPAWN_DISABLED,
    LB_D_NATIVE_MISSING,
    LB_D_ZERO_HANDLE,
    LB_D_HANDLE_ORDER,
    LB_D_CAM_COUNT,
    LB_D_WRONG_HOOK,
    LB_D_EFFECT_BUDGET_RT,
    LB_D_IMAGE_PARSE,
    LB_D_IMAGE_PATH,
    LB_D_FOREIGN_DETOUR,
    LB_D_THREAD_LOST,
    LB_D_ENV_READ,
    LB_D_INTERNAL,
    LB_D_PROOF_DISPUTED,
    LB_D_TIMEOUT,
    LB_D_LOG_EXISTS,
    LB_D_FX_SCENE, /* MO-4 (SECMO4-4): an explosion/fire record outside the highest scene */
    LB_D_SPAWN_SCENE, /* R20 S3a (SECST-10): a vehicle spawn outside the highest scene, or more than one */
    LB_D_FX_NEAR /* R21 S7: an explosion due while the player is closer than LB_FX_PLAYER_MIN_M (or unread) */
};

/* The code's log name (plan codes and Director codes). */
const char *lb_code_name(int code);

typedef struct {
    uint16_t index;
    uint8_t budget;
    uint8_t kind; /* V1-8: LB_PLAN_KIND_ACTION, _PATH_KEY or _PATH_HEADER; v0.3: _SETTLE */
    uint16_t scene;
    uint16_t every_frames;
    uint64_t native_id;
    uint32_t at_frame;
    uint32_t at_ms;
    uint64_t cells[LB_PLAN_K];
} lb_record;

typedef struct {
    const uint8_t *bytes;
    size_t len;
    uint8_t offline_asserted;
    uint8_t probe_enabled;
    uint64_t game_build_ts;
    uint64_t issued_at_ms;
    uint64_t expiry_ms;
    uint8_t nonce[16];
    uint8_t manifest_hash[32];
    uint32_t count;
    /* S-GENERIC v2: LB_PLAN_HEADER_SIZE (version 2) or LB_PLAN_HEADER_SIZE_FAMILY (version 3). */
    uint32_t header_size;
    /* S-GENERIC v2: the engine family stem, NUL-terminated: "larp" for a version-2 plan, the
     * version-3 stem field otherwise (^[a-z][a-z0-9]{3,15}$, never "larp"). */
    char engine_stem[LB_PLAN_STEM_FIELD + 1];
} lb_plan;

/* S-GENERIC v2 (R1 shape): 1 when s[0..n) is ^[a-z][a-z0-9]{3,15}$, else 0. */
int lb_stem_shape_ok(const char *s, size_t n);

/* Structural checks 1-15 in the normative order; LB_PLAN_E_OK or the code. */
int lb_plan_decode(const uint8_t *b, size_t len, lb_plan *out);
/* Record i of a decoded plan (i < count). */
void lb_plan_record(const lb_plan *p, uint32_t i, lb_record *r);
/* One arg cell against its shape (ARG_DOMAIN first, then PLAN_PAD). */
int lb_check_cell(const lb_arg_t *a, uint64_t cell);
/* V1-8 (SECMO-3): a path header's cell 0 (byte 0 interp, byte 1 focus,
 * bytes 2..4 key count); 1 when in domain (and bytes 4..8 zero), else 0. */
int lb_path_header(uint64_t cell, uint8_t *interp, uint8_t *focus, uint16_t *count);
/* v0.3: the settle bounds of a settle record's cell 0 (byte 0 min, byte 1 max,
 * min <= max <= LB_PLAN_SETTLE_MAX_S, bytes 2..8 zero); 1 iff in domain. */
int lb_settle_fields(uint64_t cell, uint8_t *min_s, uint8_t *max_s);

/* The environment as the Director reads it. Text values carry an explicit
 * length (len < 0: absent). */
typedef struct {
    const wchar_t *sha256_text;
    long sha256_len;
    const wchar_t *nonce_text;
    long nonce_len;
    int event_exists;
    uint64_t now_ms;
    uint64_t build_ts;
    const uint8_t *manifest_hash; /* 32 bytes */
} lb_env;

/* LBENCH_* hex: exactly 2*n of 0-9a-f; 1 ok, 0 not. */
int lb_parse_env_hex(const wchar_t *s, long len, uint8_t *out, size_t n);
/* E1-E8 (reference plan::check_env_raw); LB_PLAN_E_OK or the code. */
int lb_check_env(const lb_plan *p, const lb_env *e);
/* E8 static budget (reference plan::budget_ok): 1 within budget, 0 over. */
int lb_budget_ok(const lb_plan *p);

/* Director policy before any native (SECV14-6, -7; V1-4 spawn scope):
 * BUFFER_DISABLED, SPAWN_DISABLED (every spawn but R20 S3a's vehicle),
 * HANDLE_ORDER, CAM_COUNT, FX_SCENE, SPAWN_SCENE (R20 S3a: vehicle spawns
 * in the highest scene; OL2: up to LB_PLAN_MAX_SEATS seat scenes, each with
 * exactly one spawn), then the call set's proofs
 * (PROOF_TOO_LOW). LB_D_OK or the code. The hook's spawn capability is
 * checked by the Director at arm (SPAWN_DISABLED). */
int lb_plan_policy(const lb_plan *p);
/* The Director-internal call set (FORMAT.md): bit i = LB_DNATIVES[i]. */
uint64_t lb_call_set(const lb_plan *p);

/* G2: at most this many vehicle spawns per plan when no seat record names
 * one (the combat scene); a seated plan keeps exactly one (SPAWN_SCENE). */
#define LB_SPAWNS_MAX 3u

/* The run-time budget guard (SECV14-9, EFFECT_BUDGET_RT). */
typedef struct {
    uint32_t ex_t[LB_BUDGET_MAX_LIVE_EXPLOSIONS];
    uint32_t ex_n;     /* entries used in the ring */
    uint32_t ex_head;  /* next slot */
    uint32_t step_id;
    uint32_t step_ex;
    int have_spawn;
    uint32_t last_spawn;
    uint32_t fires_td, spawns_td; /* since the last completed teardown */
    uint32_t fires_arm, spawns_arm; /* since arming */
    int have_ex;        /* MO-4 (SECMO4-2): an explosion was issued since arming */
    uint32_t last_ex;   /* its game-timer ms */
    uint32_t ex_arm;    /* explosions since arming */
} lb_rt_guard;

void lb_rt_init(lb_rt_guard *g);
/* Before one budgeted native: 0 admitted (and counted), LB_D_EFFECT_BUDGET_RT refused. */
int lb_rt_admit(lb_rt_guard *g, uint8_t budget, uint32_t now_ms, uint32_t step_id);
/* A completed teardown resets the since-teardown counters. */
void lb_rt_teardown_complete(lb_rt_guard *g);

#endif
