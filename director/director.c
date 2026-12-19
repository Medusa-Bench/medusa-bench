/* SPDX-License-Identifier: MIT */
/* The Director core. Order in the first fiber step (SECV14-15):
 * mutex (ERROR_ALREADY_EXISTS -> idle) -> log create -> plan read and digest
 * -> decode and domain -> policy (buffer, spawn, handle order, camera count,
 * call-set proof) -> environment E1-E8 (digest, nonce, event, time, build,
 * manifest, proof, offline, budget) -> running build and hook version ->
 * image parse and FOREIGN_DETOUR -> nativeExists over the call set ->
 * consumed-arm marker -> first native. Any refusal: one DORMANT line, zero
 * native calls, and every later step is one state check. */
#include "director.h"
#include "dlog.h"
#include "image.h"
#include "motion.h"
#include "plan.h"
#include "sha256.h"
#include "lb_str.h"
#include <string.h>

/* B1 known detoured ids (profile known_detoured_ids: PLAYER_PED_ID). */
static const uint64_t KNOWN_DETOURED[] = {LB_DN_PLAYER_PED_ID};

#define MAX_CALLS (LB_NATIVE_COUNT + LB_DNATIVE_COUNT)

/* V1-5b.VS: PH_GO waits for the host's go event before the first GATE;
 * PH_PRESTREAM (logged as STREAM) and PH_ARRIVE (no SCENE line of its own)
 * wrap the teleport of a scene that has one. */
/* V1-8 MO-1b: PH_READY (no SCENE line of its own) is the camera readiness gate
 * of a scene with a camera path, between CAMERA and SETTLE (SECMO-7). */
/* R21 S4a (SECDR-6): PH_SEAT (logged as SEAT) seats the player in the spawned
 * vehicle between STAGE's spawn and CAMERA. */
enum { PH_GATE = 0, PH_PIN, PH_TELEPORT, PH_STREAM, PH_STAGE, PH_CAMERA, PH_SETTLE, PH_MEASURE, PH_TEARDOWN, PH_NEXT, PH_PRESTREAM, PH_ARRIVE, PH_GO, PH_READY, PH_SEAT };
/* R21 S4b: drive_step's "the scene was skipped (ROUTE_BLOCKED), teardown entered". */
#define LB_DRIVE_SKIPPED (-2)
/* R21 S4a: the multi-step teardown's stage (td_open). */
enum { TD_DELETE = 0, TD_UNSEAT = 1, TD_STOP = 2 };

typedef struct {
    const lb_hook_v1 *hook;
    const lb_os *os;
    int state;
    int last_code;
    uint64_t natives;
    lb_dlog log;
    uint64_t t0_us;
    uint64_t prev_step_us;
    uint64_t last_heartbeat_us;
    uint32_t step_id;
    lb_plan plan;
    lb_rt_guard rt;
    wchar_t event_name[64];
    wchar_t go_name[64]; /* V1-5b.VS: Local\\lbench-go-<nonce> */
    uint64_t armed_us;   /* QPC at ARMED (the go-wait cap) */
    uint64_t poll_us;    /* the last 1 Hz poll (PH_GO, PH_PRESTREAM, PH_ARRIVE) */
    int frozen;          /* SECVS-4: FREEZE(player, true) issued, not yet undone */
    uint64_t tcell[2];   /* SECVS-13: the scene's teleport target cells, verbatim */
    uint32_t hold;       /* ARRIVE: consecutive good polls */
    /* Run state. */
    int scene;
    int phase;
    uint64_t phase_t0_us;
    uint64_t player[2]; /* V1-5b.1: the player entity, both cells (lo, hi) */
    uint64_t camera;
    int have_camera;
    float target[3];
    int have_target;
    uint32_t frames;
    uint32_t window_ms;
    uint32_t game_ms0;
    uint64_t qpc_ms0;
    uint64_t win_open_us; /* 0.1.1: QPC us of MEASURE_OPEN (the qpc_ms0 read) */
    uint64_t clamp_us;    /* 0.1.1: the open window's step-gap excess over LB_FRAME_CAP_US */
    uint64_t last_readback_us;
    uint8_t issued[LB_PLAN_MAX_RECORDS];
    /* Self-timing (E6) of the open window. */
    uint64_t self_steps, self_total_us, self_max_us, hist[8];
    /* V1-8 MO-1b: the scene's camera path and its motion state. */
    lb_path path;
    int have_path;
    int focused;           /* SECMO-4: SET_FOCUS_POS_AND_VEL issued, CLEAR_FOCUS not yet */
    uint64_t motion_t0_us; /* SECMO-10: SETTLE start; restarts with the settle */
    /* v0.3: the scene's settle bounds (its settle record; none: LB_SETTLE_MS
     * both) and the SETTLE readiness poll (HAS_COLLISION at 1 Hz, D.hold). */
    uint32_t settle_min_ms, settle_max_ms;
    uint64_t settle_poll_us;
    float last_pos[3];     /* the last pushed camera position */
    float last_speed2;     /* its path speed squared (m^2/s^2) */
    int have_last;
    uint32_t frame0;       /* GET_FRAME_COUNT at MEASURE_OPEN */
    uint32_t m_readbacks, m_dev_max_dm;
    uint64_t m_off_ms, m_off_t0_us;
    int m_off, m_exhausted;
    /* SECMO-17: the armed call set (every plan record id and the Director
     * natives of lb_call_set); call() refuses any other id. */
    uint64_t allowed[MAX_CALLS];
    uint32_t nallowed;
    int miss;        /* a call outside the set was refused this run */
    int in_teardown; /* teardown's own natives still run after a miss */
    /* MO-3 (SECMO3-4..-8, -12, -14): the scene's world pin and population. */
    int have_tick;          /* the scene has every-frame records */
    int have_clock;         /* the scene has a one-shot clock record */
    int have_weather;       /* the scene has a one-shot weather record */
    uint32_t clock_min;     /* its pinned time, minutes of the day */
    uint64_t weather_key;   /* its pinned weather key (low 32 bits compared) */
    uint64_t clock_set_us;  /* QPC of the last SET_CLOCK_TIME */
    int rb_due;             /* the PIN readback waits for the next 1 Hz poll */
    uint64_t rb_us;         /* QPC of PIN */
    int cleared;            /* CLEAR_AREA issued in this scene */
    int weather_pinned;     /* SECMO3-7: SET_WEATHER_TYPE issued, CLEAR_WEATHER_TYPE_PERSIST not yet */
    int world_restore;      /* R23 find 3: SET_WEATHER_TYPE issued, the world restore list not yet */
    int cap_set;            /* SECMO3-7: the density cap set, not yet restored */
    int fx_issued;          /* SECMO4-1: an explosion/fire issued, fires not yet stopped */
    int invincible;         /* R23 combat: SET_ENTITY_INVINCIBLE(player, 1) issued, not yet undone */
    int fx_logged;          /* a FIRES line is due before the TEARDOWN line */
    uint32_t fx_stops, fx_left; /* SECMO4-1: stops issued; fires counted after the stops */
    /* R20 S3a (SECST-1..-4, -10): the one spawned vehicle. */
    int veh_live;     /* SECST-3: a vehicle came back from spawn_vehicle, its delete sequence not yet run */
    uint64_t veh[2];  /* its 2 cells, verbatim (never the player's: checked at spawn and at delete) */
    int veh_leftover; /* SECST-3: still there after DELETE_VEHICLE and DELETE_ENTITY */
    int end_run;      /* SECST-2/-3: SPAWN_UNRESOLVED or VEHICLE_LEFTOVER: END after this teardown */
    /* R20 S3a fix (SECST-3): DELETE_VEHICLE only queues the vehicle; the
     * engine drains its deferred-delete queue later in the frame, so the
     * same-step DOES_ENTITY_EXIST still reads 1 (the false VEHICLE_LEFTOVER of
     * the 2026-12-13 run). The confirmation spans steps: td_open = teardown
     * begun, its vehicle delete awaiting confirmation (lb_director_step polls
     * only that, then finishes the teardown); td_complete = the begun
     * teardown's result so far; td_stop / td_code = it came from stop(), whose
     * code and DORMANT follow the finish; veh_wait = 1 after DELETE_VEHICLE, 2
     * after the DELETE_ENTITY fallback; veh_wait_n = steps polled in it. */
    int td_open;
    int td_complete;
    int td_stop;
    int td_code;
    int veh_wait;
    uint32_t veh_wait_n;
    /* R23 find 2: SET_ENTITY_AS_MISSION_ENTITY was issued at the teardown's
     * start (before the stop, the unseat and the delete). */
    int veh_mission_done;
    /* G2: every vehicle spawned in the scene (the first one is veh at spawn);
     * the teardown runs the delete sequence on each in turn (veh_next: the
     * next one to load into veh). */
    uint64_t vehs[LB_SPAWNS_MAX][2];
    uint32_t nveh, veh_next;
    /* G1/G3: the scene has a gunfire or walk record (the combat scene): a
     * blast or shot that would land near the live player is skipped (counted),
     * not a stop; the counts go to the window's COMBAT line. */
    int combat;
    uint32_t shots, shot_skips, blasts, blast_skips;
    /* R21 S4a (SECDR-3..-6, -9, -10): the seat. seated: the release flag, set
     * immediately before SET_PED_INTO_VEHICLE and cleared at the unseat;
     * seat_ok: the seat was confirmed (IS_PED_IN_VEHICLE == 1); seat_n: steps
     * polled in the confirm or the unseat wait; foot_hold: consecutive
     * positive on-foot polls; unseat_retry: the one retry was issued;
     * unseat_failed: SKIP UNSEAT_FAILED is due; td_stage: TD_UNSEAT while the
     * teardown waits for the on-foot check, TD_DELETE while it waits for the
     * delete; drive_bits: the window's DRIVE bits; wanted_saved: the release
     * flag of the wanted cap (GET_MAX_WANTED_LEVEL read into wanted_prev,
     * set immediately before SET_MAX_WANTED_LEVEL). */
    int seated;
    int seat_ok;
    uint32_t seat_n;
    uint32_t foot_hold;
    int unseat_retry;
    int leave_on;         /* D6: the normal exit (TASK_LEAVE_ANY_VEHICLE) is pending */
    /* F7: the settle hold after the confirmed seat (seat_ok in PH_SEAT): its
     * start, the last z sample (vs_have: one is held) and its QPC, and how
     * long the z speed has stayed under LB_VSETTLE_VZ. */
    uint64_t vs_t0_us, vs_last_us, vs_still_us;
    float vs_z;
    int vs_have;
    uint32_t leave_n;     /* D6: steps of the normal-exit wait */
    uint64_t leave_t0_us; /* D6: QPC of the leave call */
    int unseat_failed;
    int td_stage;
    uint32_t drive_bits;
    int wanted_saved;
    uint64_t wanted_prev;
    /* R21 S4b/S5/S6 (SECDR-7, -8): the closed-loop drive. veh_mode: the seat
     * record's mode (0 seat, 1 drive, 2 probe); dp: the scene's route point
     * records in plan order, grouped by candidate (cand_lo, cand_n, ncand);
     * drive: the controller runs (seat confirmed, mode 1 or 2, points);
     * drive_halt: writes ended for the scene; drive_wrote: the release flag of
     * the writes (set before the first one; the teardown stops the vehicle);
     * veh_frozen: FREEZE(vehicle, 1) issued; cand, idx, dir, retrace, loop:
     * the active candidate, its target point, the direction, the way back to
     * its first point before the next candidate, a loop route; route_done /
     * route_code: each candidate's one ROUTE line; hd: the last written
     * heading (from the spawn's); pose: the last trusted vehicle pose; stuck_*,
     * dev_*: the progress and deviation checks; stop_*: the teardown stop. */
    int veh_mode;
    uint16_t dp[LB_DRIVE_POINTS_MAX];
    uint32_t ndp;
    uint32_t cand_lo[LB_DRIVE_CAND_MAX], cand_n[LB_DRIVE_CAND_MAX], ncand;
    int drive, drive_halt, drive_wrote, veh_frozen;
    uint32_t cand, idx;
    int dir, retrace, loop, probe_done;
    uint8_t route_done[LB_DRIVE_CAND_MAX], route_code[LB_DRIVE_CAND_MAX];
    float hd;
    float pose[3];
    int have_pose;
    uint64_t pose_us; /* QPC of the pose read */
    float hd_aim;     /* H1: the low-passed wanted bearing */
    float spd;        /* H1: the commanded forward speed (slewed) */
    uint32_t hd_age;  /* H1: batches since the last heading write */
    uint32_t slope_hold; /* D6: batches left of the on-a-grade mode */
    float stuck_ref[3];
    uint64_t stuck_t0_us;
    uint32_t stuck_n;
    int dev_on;
    uint64_t dev_t0_us;
    uint64_t drive_us;
    uint32_t drive_batches;
    uint32_t stop_n;
    float stop_prev[3];
    int stop_have;
    /* R21 player guard: the window's PLAYER bits, the reference z (window
     * open, on foot) and the last sample (seated). */
    uint32_t guard_bits;
    float guard_z0, guard_zprev, guard_zmin, guard_drop;
    int guard_have;
    /* R26 S8: the crowd readback. crowd: the scene has a crowd carrier;
     * crowd_due: 1 = the peds count is due this step, 2 = the vehicles count
     * (crowd_pos / crowd_peds from the peds step); crowd_n samples kept,
     * crowd_bad samples dropped. */
    int crowd;
    int crowd_due;
    float crowd_pos[3];
    int32_t crowd_peds;
    uint32_t crowd_n, crowd_bad;
    uint16_t crowd_p[LB_CROWD_SAMPLES], crowd_v[LB_CROWD_SAMPLES];
    /* OL1: seat_scene: this scene has the seat record (seat_mark); reset_due:
     * a seated scene's teardown finished, the next scene starts with RESET;
     * reset_on: this scene waits for the player z settle before its window
     * (rs_*: the hold's last sample, its QPC, the still time, a sample held).
     * OL2: seats_n: seat records issued since arming (at most
     * LB_PLAN_MAX_SEATS; every seated scene gets the same teardown and reset). */
    uint32_t seats_n;
    int seat_scene;
    int reset_due;
    int reset_on;
    float rs_z;
    uint64_t rs_last_us, rs_still_us;
    int rs_have;
} lb_d;

/* Decimetres of a z (biased by +10000 when `bias`), clamped to 0..99999. */
static uint64_t guard_dm(float z, int bias)
{
    double v = (double)z * 10.0 + (bias ? 10000.0 : 0.0);
    return v < 0.0 ? 0u : (v > 99999.0 ? 99999u : (uint64_t)(v + 0.5));
}

/* SECST-3: steps a delete is given to take effect (DOES_ENTITY_EXIST = 0)
 * before the DELETE_ENTITY fallback, and again before VEHICLE_LEFTOVER.
 * Kerosene's self test gives DELETE_VEHICLE 10 frames; 30 steps (about 0.6 s
 * at the 47 script ticks per second seen in game) bound the whole wait to 60
 * steps. */
#define LB_VEH_DEL_STEPS 30u

static lb_d D;
static uint8_t PLAN_BUF[LB_PLAN_MAX_FILE];

/* R20 S3a (SECST-3): the Director-only 16-byte aligned 2-cell buffer the
 * delete natives get a pointer to (DELETE_VEHICLE / DELETE_ENTITY take the
 * entity reference by pointer). Filled from D.veh right before each delete,
 * zeroed after the sequence; nothing else ever points at it. */
#if defined(_MSC_VER)
#define LB_ALIGN16 __declspec(align(16))
#else
#define LB_ALIGN16 __attribute__((aligned(16)))
#endif
static LB_ALIGN16 uint64_t VEH_BUF[2];

static const uint32_t HIST_BOUNDS[7] = {10, 20, 50, 100, 200, 500, 1000};

static uint64_t f32cell(float f);
static int player_unchanged(void);
static float cellf(uint32_t b);
static void line_scene(const char *event, int scene, const char *rest);
static int drive_step(uint64_t now);
static float wrap_pi(float a);
static void route_close(void);
static int veh_pose(float p[3]);
static float dist2(const float a[3], const float b[3]);
static int fin3(const float p[3]);
static float seg3_dist2(const float p[3], const float a[3], const float b[3]);
static int teardown_next(void);
static void player_coords(float p[3]);
static void player_guard(void);
static int check_cells(const lb_arg_t *args, uint32_t nargs, const uint64_t *cells);
static uint64_t elapsed_ms(uint64_t since_us);

void lb_director_reset(void)
{
    memset(&D, 0, sizeof D);
}

void lb_director_bind(const lb_hook_v1 *hook, const lb_os *os)
{
    D.hook = hook;
    D.os = os;
}

int lb_director_state(void) { return D.state; }
uint64_t lb_director_native_calls(void) { return D.natives; }
int lb_director_last_code(void) { return D.last_code; }

static uint64_t now_ms(void) { return (D.os->qpc_us() - D.t0_us) / 1000u; }

static void line0(const char *event)
{
    lb_line l;
    lb_line_start(&l, now_ms(), event);
    lb_dlog_line(&D.log, &l);
}

static void line_code(const char *event, int code)
{
    lb_line l;
    lb_line_start(&l, now_ms(), event);
    lb_line_str(&l, " ");
    lb_line_str(&l, lb_code_name(code));
    lb_dlog_line(&D.log, &l);
}

static void line_scene(const char *event, int scene, const char *word)
{
    lb_line l;
    lb_line_start(&l, now_ms(), event);
    lb_line_str(&l, " ");
    lb_line_u64(&l, (uint64_t)scene);
    lb_line_str(&l, " ");
    lb_line_str(&l, word);
    lb_dlog_line(&D.log, &l);
}

static void dormant(int code)
{
    D.last_code = code;
    D.state = LB_ST_DORMANT;
    line_code("DORMANT", code);
}

/* wcs helpers (no CRT locale). */
static size_t wlen(const wchar_t *s)
{
    size_t n = 0;
    while (s[n]) {
        n++;
    }
    return n;
}

static int wcat(wchar_t *dst, size_t cap, const wchar_t *a, const wchar_t *b)
{
    size_t na = wlen(a), nb = wlen(b);
    if (na + nb + 1 > cap) {
        return 0;
    }
    memcpy(dst, a, na * sizeof(wchar_t));
    memcpy(dst + na, b, nb * sizeof(wchar_t));
    dst[na + nb] = 0;
    return 1;
}

static void hexw(wchar_t *out, const uint8_t *b, size_t n)
{
    static const wchar_t hx[] = L"0123456789abcdef";
    size_t i;
    for (i = 0; i < n; i++) {
        out[2 * i] = hx[b[i] >> 4];
        out[2 * i + 1] = hx[b[i] & 15];
    }
    out[2 * n] = 0;
}

/* V1-8 (SECMO-17): id is in the armed call set. */
static int allowed(uint64_t id)
{
    uint32_t i;
    for (i = 0; i < D.nallowed; i++) {
        if (D.allowed[i] == id) {
            return 1;
        }
    }
    return 0;
}

/* Every native call of the Director goes through here. SECMO-17: an id
 * outside the armed call set is never called; it marks the run (D.miss) and
 * the step ends with REFUSE INTERNAL; after a miss only teardown's own
 * natives (all in the set) still run. */
static int call(uint64_t id, const uint64_t *args, uint32_t nargs, uint64_t *ret, uint32_t nret)
{
    if (!allowed(id)) {
        D.miss = 1;
        return LB_E_UNKNOWN;
    }
    if (D.miss && !D.in_teardown) {
        return LB_E_UNKNOWN;
    }
    D.natives++;
    return D.hook->native_call(id, args, nargs, ret, nret);
}

/* SECMO-17: record id in the armed set once (bounded by MAX_CALLS). */
static int allow(uint64_t id)
{
    if (allowed(id)) {
        return 1;
    }
    if (D.nallowed >= MAX_CALLS) {
        return 0;
    }
    D.allowed[D.nallowed++] = id;
    return 1;
}

/* --------------------------------------------------------------- init */

/* R20 S3a (SECST-1): the hook table carries the minor-1 spawn entry (size,
 * ABI, minor, non-NULL) and its caps say spawn = 1. */
static int hook_can_spawn(void)
{
    lb_caps caps;
    if (D.hook->size < offsetof(lb_hook_v1, spawn_vehicle) + sizeof D.hook->spawn_vehicle || D.hook->abi != LB_HOOK_ABI || D.hook->minor < 1u || D.hook->spawn_vehicle == NULL || D.hook->get_caps == NULL) {
        return 0;
    }
    memset(&caps, 0, sizeof caps);
    D.hook->get_caps(&caps);
    return caps.size >= sizeof caps && caps.spawn == 1u;
}

/* R20 S3a: the plan has the vehicle spawn record (the policy allows one). */
static int plan_has_spawn(void)
{
    uint32_t i;
    for (i = 0; i < D.plan.count; i++) {
        lb_record r;
        lb_plan_record(&D.plan, i, &r);
        if (r.kind == LB_PLAN_KIND_ACTION && r.index == LB_IDX_SPAWN_VEHICLE) {
            return 1;
        }
    }
    return 0;
}

static int image_read_os(void *ctx, uint64_t off, uint8_t *buf, uint32_t len)
{
    (void)ctx;
    return D.os->image_read(off, buf, len);
}

static int mem_read(void *ctx, uint64_t off, uint8_t *buf, uint32_t len)
{
    /* Bounds were checked by the caller against the validated SizeOfImage. */
    memcpy(buf, (const uint8_t *)ctx + off, len);
    return 0;
}

/* SECV14-10: the image file and the mapped image. */
static int image_check(const wchar_t *root)
{
    wchar_t name[260];
    uint64_t fsize = 0;
    const uint8_t *base, *ebase = NULL;
    lb_img file, mem;
    lb_img_native n[MAX_CALLS];
    uint32_t cnt = 0, i, k;
    uint64_t set;
    int r;
    /* FIX-6: the one loaded module <root>\cache\images\<stem>-image-<16 hex>.dll
     * whose header carries the game build stamp (SECFIX6-1). S-GENERIC v2: <stem> is the
     * plan's engine family ("larp" for a version-2 plan; checked again inside). */
    if (lb_image_select_stem(D.os, root, D.plan.engine_stem, (uint32_t)LB_GAME_BUILD_TS, mem_read, name, 260, &ebase) != 1) {
        return LB_D_IMAGE_PATH;
    }
    if (D.os->image_open(root, name, &fsize) != 0) {
        return LB_D_IMAGE_PATH;
    }
    base = D.os->module_base(name);
    /* FIX6-D2: GetModuleHandleW must agree with the enumerated base. */
    if (base == NULL || base != ebase) {
        D.os->image_close();
        return LB_D_IMAGE_PATH;
    }
    memset(&file, 0, sizeof file);
    file.mapped = 0;
    file.size = fsize;
    file.read = image_read_os;
    memset(&mem, 0, sizeof mem);
    mem.mapped = 1;
    mem.grow_to_image = 1;
    mem.size = 4096; /* the header page until SizeOfImage is validated */
    mem.read = mem_read;
    mem.ctx = (void *)base;
    if (lb_img_parse(&file) != LB_IMG_OK) {
        D.os->image_close();
        return LB_D_IMAGE_PARSE;
    }
    if (lb_img_parse(&mem) != LB_IMG_OK) {
        D.os->image_close();
        return LB_D_IMAGE_PARSE;
    }
    /* The natives to check: every plan record's id and the call set. */
    for (i = 0; i < D.plan.count; i++) {
        lb_record rec;
        int seen = 0;
        lb_plan_record(&D.plan, i, &rec);
        for (k = 0; k < cnt; k++) {
            seen |= n[k].id == rec.native_id;
        }
        if (!seen && cnt < MAX_CALLS) {
            n[cnt].id = rec.native_id;
            cnt++;
        }
    }
    set = lb_call_set(&D.plan);
    for (i = 0; i < LB_DNATIVE_COUNT; i++) {
        int seen = 0;
        if (!(set & (1ull << i))) {
            continue;
        }
        for (k = 0; k < cnt; k++) {
            seen |= n[k].id == LB_DNATIVES[i].native_id;
        }
        if (!seen && cnt < MAX_CALLS) {
            n[cnt].id = LB_DNATIVES[i].native_id;
            cnt++;
        }
    }
    for (k = 0; k < cnt; k++) {
        n[k].known_detoured = 0;
        for (i = 0; i < sizeof KNOWN_DETOURED / sizeof KNOWN_DETOURED[0]; i++) {
            n[k].known_detoured |= n[k].id == KNOWN_DETOURED[i];
        }
    }
    r = lb_img_scan(&mem, n, cnt);
    if (r == LB_IMG_OK) {
        r = lb_img_compare(&mem, &file, n, cnt);
    }
    D.os->image_close();
    if (r == LB_IMG_PARSE) {
        return LB_D_IMAGE_PARSE;
    }
    if (r == LB_IMG_DETOUR) {
        return LB_D_FOREIGN_DETOUR;
    }
    return LB_D_OK;
}

static int scene_present(int s)
{
    uint32_t i;
    for (i = 0; i < D.plan.count; i++) {
        lb_record r;
        lb_plan_record(&D.plan, i, &r);
        if (r.scene == s) {
            return 1;
        }
    }
    return 0;
}

static int next_scene(int from)
{
    int s;
    for (s = from; s < (int)LB_PLAN_MAX_SCENE; s++) {
        if (scene_present(s)) {
            return s;
        }
    }
    return -1;
}

/* The number of teleport records of scene s; the last one's target cells go
 * to D.tcell (D.target as floats). */
static uint32_t teleports_in(int s)
{
    uint32_t i, n = 0;
    for (i = 0; i < D.plan.count; i++) {
        lb_record r;
        lb_plan_record(&D.plan, i, &r);
        /* v0.3: a settle record names teleport but is never one. */
        if (r.kind == LB_PLAN_KIND_ACTION && r.scene == s && lb_streq(LB_NATIVES[r.index].action, "teleport")) {
            /* V1-5b.1: the v3 target, cell 2 = x | y << 32, cell 3 = z. */
            uint32_t xb = (uint32_t)r.cells[2], yb = (uint32_t)(r.cells[2] >> 32), zb = (uint32_t)r.cells[3];
            D.tcell[0] = r.cells[2];
            D.tcell[1] = r.cells[3];
            memcpy(&D.target[0], &xb, 4);
            memcpy(&D.target[1], &yb, 4);
            memcpy(&D.target[2], &zb, 4);
            n++;
        }
    }
    return n;
}

/* R26 S8: every crowd carrier is a kind-0 record at 0/0 with no repeat, at
 * most one per scene (the host's director_policy mirrors this). */
static int crowd_records_ok(void)
{
    uint32_t i, j;
    for (i = 0; i < D.plan.count; i++) {
        lb_record r;
        lb_plan_record(&D.plan, i, &r);
        if (r.index != LB_IDX_CROWD) {
            continue;
        }
        if (r.kind != LB_PLAN_KIND_ACTION || r.every_frames != 0 || r.at_frame != 0 || r.at_ms != 0) {
            return 0;
        }
        for (j = 0; j < i; j++) {
            lb_record q;
            lb_plan_record(&D.plan, j, &q);
            if (q.index == LB_IDX_CROWD && q.scene == r.scene) {
                return 0;
            }
        }
    }
    return 1;
}

static void init_step(void)
{
    wchar_t root[400], path[460], sha_w[LB_ENV_VALUE_MAX + 1], nonce_w[LB_ENV_VALUE_MAX + 1], hex[33];
    size_t len = 0;
    long sha_len, nonce_len;
    int rc, code;
    uint32_t i, scenes = 0, build, hookv;
    uint64_t set;
    lb_env env;
    lb_line l;

    D.t0_us = D.os->qpc_us();
    /* 1. Single instance (SECV14-1): a second instance idles, logs nothing. */
    if (D.os->mutex_create(L"Local\\lbench-director") != LB_OBJ_CREATED) {
        D.state = LB_ST_IDLE;
        return;
    }
    /* 2. The log, CREATE_NEW (SECV14-11). */
    lb_dlog_init(&D.log, D.os);
    /* S-RUN: <root>\bin\<exe> first, else a runner: <root>\<exe> with <root>\mods\ViceHook.dll. */
    rc = D.os->package_root(root, sizeof root / sizeof root[0]);
    if (rc == LB_ROOT_NONE || !wcat(path, 460, root, L"\\mods\\lbench-director.log")) {
        D.hook->log("lbench-director: package root not found (no bin folder, no single mods\\ViceHook.dll beside the exe); dormant");
        D.last_code = LB_D_INTERNAL;
        D.state = LB_ST_DORMANT;
        return;
    }
    if (rc == LB_ROOT_RUNNER) {
        D.hook->log("lbench-director: runner layout (root = the exe folder)");
    }
    rc = D.os->log_create(path);
    if (rc != 0) {
        D.hook->log(rc == LB_OBJ_EXISTS ? "lbench-director: LOG_EXISTS; dormant" : "lbench-director: log not created; dormant");
        D.last_code = LB_D_LOG_EXISTS;
        D.state = LB_ST_DORMANT;
        return;
    }
    lb_dlog_header(&D.log);
    build = D.hook->game_build();
    hookv = D.hook->hook_version();
    lb_line_start(&l, now_ms(), "START");
    lb_line_hex6(&l, "hook", hookv);
    lb_line_kv(&l, "build", build);
    lb_dlog_line(&D.log, &l);
    /* 3. The plan: read once into the fixed static buffer (<= 128 KiB, LB_PLAN_MAX_FILE). */
    if (!wcat(path, 460, root, L"\\mods\\lbench-director.lbplan")) {
        dormant(LB_D_INTERNAL);
        return;
    }
    rc = D.os->read_file(path, PLAN_BUF, sizeof PLAN_BUF, &len);
    if (rc == LB_READ_MISSING) {
        dormant(LB_D_NO_PLAN);
        return;
    }
    if (rc == LB_READ_TOO_LARGE) {
        dormant(LB_PLAN_E_PLAN_SIZE);
        return;
    }
    if (rc != LB_READ_OK) {
        dormant(LB_D_PLAN_READ);
        return;
    }
    /* 4. Structure, cells, then the Director policy. */
    code = lb_plan_decode(PLAN_BUF, len, &D.plan);
    if (code != LB_PLAN_E_OK) {
        dormant(code);
        return;
    }
    code = lb_plan_policy(&D.plan);
    if (code != LB_D_OK) {
        dormant(code);
        return;
    }
    /* R20 S3a (SECST-1): a vehicle spawn arms only when the hook table has the
     * minor-1 spawn entry and reports caps.spawn = 1. */
    if (plan_has_spawn() && !hook_can_spawn()) {
        dormant(LB_D_SPAWN_DISABLED);
        return;
    }
    /* V1-5b.VS (SECVS-13, BUILD-DECISION-1): at most one teleport per scene
     * (its cells are the scene's one collision target); more is INTERNAL. */
    for (i = 0; i < LB_PLAN_MAX_SCENE; i++) {
        if (teleports_in((int)i) > 1) {
            dormant(LB_D_INTERNAL);
            return;
        }
    }
    /* R26 S8: a crowd carrier is at most one per scene, one-shot at 0/0
     * (never issued; the scene's GATE marks it); anything else is INTERNAL. */
    if (!crowd_records_ok()) {
        dormant(LB_D_INTERNAL);
        return;
    }
    /* 5. Environment E1-E8 (the wall clock read here for E4; FIX-8 reads it
     * again only for the plan expiry: at each scene gate and after a stall). */
    sha_len = D.os->env_get(L"LBENCH_PLAN_SHA256", sha_w, LB_ENV_VALUE_MAX + 1);
    nonce_len = D.os->env_get(L"LBENCH_PLAN_NONCE", nonce_w, LB_ENV_VALUE_MAX + 1);
    if (sha_len > (long)LB_ENV_VALUE_MAX) {
        sha_len = (long)LB_ENV_VALUE_MAX + 1; /* oversize: unparseable */
    }
    if (nonce_len > (long)LB_ENV_VALUE_MAX) {
        nonce_len = (long)LB_ENV_VALUE_MAX + 1;
    }
    hexw(hex, D.plan.nonce, 16);
    if (!wcat(D.event_name, 64, L"Local\\lbench-arm-", hex) || !wcat(D.go_name, 64, L"Local\\lbench-go-", hex)) {
        dormant(LB_D_INTERNAL);
        return;
    }
    env.sha256_text = sha_w;
    env.sha256_len = sha_len;
    env.nonce_text = nonce_w;
    env.nonce_len = nonce_len;
    env.event_exists = D.os->event_exists(D.event_name);
    env.now_ms = D.os->wall_ms();
    env.build_ts = build;
    env.manifest_hash = LB_MANIFEST_SHA256;
    code = lb_check_env(&D.plan, &env);
    if (code != LB_PLAN_E_OK) {
        dormant(code);
        return;
    }
    /* SECV14-8: the running game and hook. */
    if ((uint64_t)build != LB_GAME_BUILD_TS) {
        dormant(LB_PLAN_E_WRONG_BUILD);
        return;
    }
    if (hookv != LB_HOOK_VERSION_PIN) {
        dormant(LB_D_WRONG_HOOK);
        return;
    }
    /* 6. FOREIGN_DETOUR (SECV14-10), outside any window. */
    code = image_check(root);
    if (code != LB_D_OK) {
        dormant(code);
        return;
    }
    /* 7. nativeExists over the whole call set (SECV14-7). */
    for (i = 0; i < D.plan.count; i++) {
        lb_record r;
        lb_plan_record(&D.plan, i, &r);
        if (!D.hook->native_exists(r.native_id)) {
            dormant(LB_D_NATIVE_MISSING);
            return;
        }
    }
    set = lb_call_set(&D.plan);
    for (i = 0; i < LB_DNATIVE_COUNT; i++) {
        if ((set & (1ull << i)) && !D.hook->native_exists(LB_DNATIVES[i].native_id)) {
            dormant(LB_D_NATIVE_MISSING);
            return;
        }
    }
    /* V1-8 MO-1b (SECMO-17): the armed call set, every id checked above. */
    D.nallowed = 0;
    for (i = 0; i < D.plan.count; i++) {
        lb_record r;
        lb_plan_record(&D.plan, i, &r);
        if (!allow(r.native_id)) {
            dormant(LB_D_INTERNAL);
            return;
        }
    }
    for (i = 0; i < LB_DNATIVE_COUNT; i++) {
        if ((set & (1ull << i)) && !allow(LB_DNATIVES[i].native_id)) {
            dormant(LB_D_INTERNAL);
            return;
        }
    }
    /* 8. The consumed-arm marker (SECV14-1): never closed. */
    {
        wchar_t marker[64];
        if (!wcat(marker, 64, L"Local\\lbench-armed-", hex)) {
            dormant(LB_D_INTERNAL);
            return;
        }
        rc = D.os->marker_create(marker);
        if (rc == LB_OBJ_EXISTS) {
            dormant(LB_D_ALREADY_ARMED);
            return;
        }
        if (rc != LB_OBJ_CREATED) {
            dormant(LB_D_INTERNAL);
            return;
        }
    }
    for (i = 0; i < LB_PLAN_MAX_SCENE; i++) {
        scenes += (uint32_t)scene_present((int)i);
    }
    lb_line_start(&l, now_ms(), "ARMED");
    lb_line_kv(&l, "records", D.plan.count);
    lb_line_kv(&l, "scenes", scenes);
    lb_line_kv(&l, "probe", D.plan.probe_enabled);
    lb_dlog_line(&D.log, &l);
    lb_rt_init(&D.rt);
    D.scene = next_scene(0);
    D.phase = PH_GO; /* SECVS-3: no native before the host's go event */
    D.state = LB_ST_RUN;
    D.prev_step_us = D.os->qpc_us();
    D.last_heartbeat_us = D.prev_step_us;
    D.armed_us = D.prev_step_us;
    D.poll_us = D.armed_us - (uint64_t)LB_POLL_MS * 1000u; /* the first step polls */
}

/* --------------------------------------------------------------- run */

static int is_action(uint16_t index, const char *a) { return lb_streq(LB_NATIVES[index].action, a); }

static int handle_index(const char *name)
{
    uint32_t i;
    for (i = 0; i < LB_HANDLE_COUNT; i++) {
        if (lb_streq(LB_HANDLES[i], name)) {
            return (int)i;
        }
    }
    return -1;
}

static uint32_t game_timer(void)
{
    uint64_t r[1] = {0};
    call(LB_DN_GAME_TIMER, NULL, 0, r, 1);
    return (uint32_t)r[0];
}

/* V1-5b.1 (SECV15B1-6): the one camera validity test, in issue() and
 * teardown(): CREATE_CAMERA returns an i32 handle; <= 0 is no camera. */
static int camera_ok(void) { return D.have_camera && (int32_t)(uint32_t)D.camera > 0; }

/* V1-5b.VS: FREEZE_ENTITY_POSITION(player, on) ("eb": lo, hi, bool). */
static int freeze(uint64_t on)
{
    uint64_t a[3];
    /* R21 S4a (SECDR-5): never a freeze native on a seated player. */
    if (D.seated) {
        return 0;
    }
    a[0] = D.player[0];
    a[1] = D.player[1];
    a[2] = on;
    return call(LB_DN_FREEZE, a, LB_DNATIVES[LB_DNI_FREEZE].nargs, NULL, 0) == LB_OK;
}

/* V1-5b.VS (SECVS-13): REQUEST_COLLISION_AT_COORD with the teleport's 2 cells. */
static void request_collision(void)
{
    uint64_t a[2];
    a[0] = D.tcell[0];
    a[1] = D.tcell[1];
    call(LB_DN_REQUEST_COLLISION, a, LB_DNATIVES[LB_DNI_REQUEST_COLLISION].nargs, NULL, 0);
}

/* V1-5b.VS (SECVS-13): true only if the low 32 bits of the result are 1. */
static int has_collision(void)
{
    uint64_t a[2], r[1] = {0};
    a[0] = D.player[0];
    a[1] = D.player[1];
    call(LB_DN_HAS_COLLISION, a, LB_DNATIVES[LB_DNI_HAS_COLLISION].nargs, r, 1);
    return (uint32_t)r[0] == 1u;
}

/* MO-4 (SECMO4-1): STOP_FIRE_IN_RANGE once per distinct explosion/fire record
 * position of the current scene, every cell checked against the Director
 * native's arg shape; then GET_NUMBER_OF_FIRES_IN_RANGE at each (the FIRES
 * line: counts only). Returns 1 iff every stop was issued. */
static int fire_stop_all(void)
{
    uint32_t i, j;
    int ok = 1;
    D.fx_stops = 0;
    D.fx_left = 0;
    for (i = 0; i < D.plan.count; i++) {
        lb_record r, q;
        uint64_t a[LB_PLAN_K], ret[1] = {0};
        int seen = 0;
        lb_plan_record(&D.plan, i, &r);
        if (r.kind != LB_PLAN_KIND_ACTION || (int32_t)r.scene != D.scene || (r.budget != LB_BUDGET_EXPLOSION && r.budget != LB_BUDGET_FIRE)) {
            continue;
        }
        for (j = 0; j < i && !seen; j++) {
            lb_plan_record(&D.plan, j, &q);
            seen = q.kind == LB_PLAN_KIND_ACTION && q.scene == r.scene && (q.budget == LB_BUDGET_EXPLOSION || q.budget == LB_BUDGET_FIRE) && q.cells[0] == r.cells[0] && q.cells[1] == r.cells[1];
        }
        if (seen) {
            continue;
        }
        memset(a, 0, sizeof a);
        a[0] = r.cells[0]; /* V3_XY, V3_Z of the record (cells 0-1 of explosion and fire) */
        a[1] = r.cells[1];
        a[2] = f32cell((float)LB_FX_STOP_RADIUS_M);
        if (check_cells(LB_DNATIVES[LB_DNI_FIRE_STOP].args, LB_DNATIVES[LB_DNI_FIRE_STOP].nargs, a) != 0 ||
            check_cells(LB_DNATIVES[LB_DNI_FIRE_COUNT].args, LB_DNATIVES[LB_DNI_FIRE_COUNT].nargs, a) != 0) {
            ok = 0;
            continue;
        }
        ok &= call(LB_DN_FIRE_STOP, a, LB_DNATIVES[LB_DNI_FIRE_STOP].nargs, NULL, 0) == LB_OK;
        D.fx_stops++;
        if (call(LB_DN_FIRE_COUNT, a, LB_DNATIVES[LB_DNI_FIRE_COUNT].nargs, ret, 1) == LB_OK && (int32_t)ret[0] > 0) {
            D.fx_left += (uint32_t)(int32_t)ret[0];
        }
    }
    D.fx_logged = 1;
    return ok;
}

/* R20 S3a (SECST-3): DOES_ENTITY_EXIST(vehicle). Fail closed: anything but a
 * clean call returning 0 reads as "still there". */
static int veh_exists(void)
{
    uint64_t a[2], r[1] = {1};
    a[0] = D.veh[0];
    a[1] = D.veh[1];
    if (call(LB_DN_VEH_EXISTS, a, LB_DNATIVES[LB_DNI_VEH_EXISTS].nargs, r, 1) != LB_OK) {
        return 1;
    }
    return (uint32_t)r[0] != 0u;
}

/* R21 S4a (SECDR-2): the positive readbacks. Each is 1 only for a clean call
 * whose low 32 bits are exactly the safe value; a fault (ViceHook zeroes the
 * return) or a refused call never reads as safe. */
static int veh_exists_strict(void)
{
    uint64_t a[2], r[1] = {0};
    a[0] = D.veh[0];
    a[1] = D.veh[1];
    if (D.veh[0] == 0 && D.veh[1] == 0) {
        return 0;
    }
    return call(LB_DN_VEH_EXISTS, a, LB_DNATIVES[LB_DNI_VEH_EXISTS].nargs, r, 1) == LB_OK && (uint32_t)r[0] == 1u;
}

/* IS_PED_IN_VEHICLE(player, vehicle, 0, 0, 0): want is the value that reads
 * as the answer (1 seated, 0 out); returns 1 only for a clean call with
 * exactly that value. */
static int veh_in_is(uint32_t want)
{
    uint64_t a[7], r[1] = {0xFFFFFFFFull};
    a[0] = D.player[0];
    a[1] = D.player[1];
    a[2] = D.veh[0];
    a[3] = D.veh[1];
    a[4] = 0;
    a[5] = 0;
    a[6] = 0;
    return call(LB_DN_VEH_IN, a, LB_DNATIVES[LB_DNI_VEH_IN].nargs, r, 1) == LB_OK && (uint32_t)r[0] == want;
}

static int on_foot(void)
{
    uint64_t a[2], r[1] = {0};
    a[0] = D.player[0];
    a[1] = D.player[1];
    return call(LB_DN_ON_FOOT, a, LB_DNATIVES[LB_DNI_ON_FOOT].nargs, r, 1) == LB_OK && (uint32_t)r[0] == 1u;
}

/* SECDR-3: CLEAR_PED_TASKS_IMMEDIATELY(player, 0, 0). */
static void unseat_call(void)
{
    uint64_t a[4];
    a[0] = D.player[0];
    a[1] = D.player[1];
    a[2] = 0;
    a[3] = 0;
    call(LB_DN_UNSEAT, a, LB_DNATIVES[LB_DNI_UNSEAT].nargs, NULL, 0);
}

/* D6 (run-6 review: the player teleported out): TASK_LEAVE_ANY_VEHICLE(player,
 * 0, 0), the normal exit, on the stopped (and frozen) car. 1 when issued. */
static int leave_call(void)
{
    uint64_t a[4];
    if (!allowed(LB_DN_LEAVE)) {
        return 0;
    }
    /* SECDR-8: the template cells (entity cells 0) through the arg shapes. */
    memset(a, 0, sizeof a);
    if (check_cells(LB_DNATIVES[LB_DNI_LEAVE].args, LB_DNATIVES[LB_DNI_LEAVE].nargs, a) != 0) {
        return 0;
    }
    a[0] = D.player[0];
    a[1] = D.player[1];
    return call(LB_DN_LEAVE, a, LB_DNATIVES[LB_DNI_LEAVE].nargs, NULL, 0) == LB_OK;
}

/* R23 find 1: IS_PED_IN_ANY_VEHICLE(player, 0, 0, 0): 1 only for a clean call
 * whose low 32 bits are exactly want. */
static int ped_in_any_is(uint32_t want)
{
    uint64_t a[5], r[1] = {0xFFFFFFFFull};
    a[0] = D.player[0];
    a[1] = D.player[1];
    a[2] = 0;
    a[3] = 0;
    a[4] = 0;
    return call(LB_DN_PED_IN_ANY, a, LB_DNATIVES[LB_DNI_PED_IN_ANY].nargs, r, 1) == LB_OK && (uint32_t)r[0] == want;
}

/* R23 find 1/2: GET_PED_IN_VEHICLE_SEAT(vehicle, seat) into occ (both cells);
 * 0 when the call is refused or the seat is outside the row's domain. */
static int seat_occupant(int32_t seat, uint64_t occ[2])
{
    uint64_t a[3];
    occ[0] = 0;
    occ[1] = 0;
    a[0] = D.veh[0];
    a[1] = D.veh[1];
    a[2] = (uint64_t)(uint32_t)seat;
    if (check_cells(LB_DNATIVES[LB_DNI_SEAT_PED].args + 2, 1, a + 2) != 0) {
        return 0;
    }
    return call(LB_DN_SEAT_PED, a, LB_DNATIVES[LB_DNI_SEAT_PED].nargs, occ, 2) == LB_OK;
}

/* R23 find 1: the unseat confirm. The vehicle reads as existing (a clean
 * DOES_ENTITY_EXIST == 1: ViceHook zeroes the return of a faulted native, so
 * an all-zero world never reads as "out"), the player is in no vehicle
 * (IS_PED_IN_ANY_VEHICLE == 0) and the driver seat does not hold the player. */
static int unseat_out(void)
{
    uint64_t occ[2];
    if (!veh_exists_strict() || !ped_in_any_is(0u) || !seat_occupant(-1, occ)) {
        return 0;
    }
    return !(occ[0] == D.player[0] && occ[1] == D.player[1]);
}

/* sin on [-pi, pi] (wrap first): folded to [-pi/2, pi/2], then a 7th-order
 * Taylor polynomial (error under 2e-4 there). The Director links no libm. */
static float sin_approx(float x)
{
    const float pi = 3.14159265f;
    float x2;
    x = wrap_pi(x);
    if (x > pi / 2.0f) {
        x = pi - x;
    } else if (x < -pi / 2.0f) {
        x = -pi - x;
    }
    x2 = x * x;
    return x * (1.0f - x2 / 6.0f * (1.0f - x2 / 20.0f * (1.0f - x2 / 42.0f)));
}

/* R23 find 1: one forced-out fallback (VISE trainer.cpp:6195-6205, MIT,
 * Copyright (c) 2026 letilav0): FREEZE_ENTITY_POSITION(player, 0) (a game
 * script may hold the freeze), SET_ENTITY_COLLISION(player, 1, 1, 0),
 * CLEAR_PED_TASKS_IMMEDIATELY(player, 0, 0), then, with a usable position,
 * SET_ENTITY_COORDS_NO_OFFSET(player, LB_UNSEAT_SIDE_M to the left of the
 * vehicle's last heading, +LB_UNSEAT_DZ_M z, 0, 0, 0, 0) and
 * SET_ENTITY_HEADING(player, that heading). Heading h faces (-sin h, cos h)
 * (drive_step's atan2(-dx, dy)); its left is (-cos h, -sin h). Every cell is
 * checked against the row before the call. */
static void unseat_fallback(void)
{
    uint64_t a[LB_PLAN_K];
    float p[3];
    D.frozen = 0;
    (void)freeze(0);
    memset(a, 0, sizeof a);
    a[0] = D.player[0];
    a[1] = D.player[1];
    a[2] = 1;
    a[3] = 1;
    a[4] = 0;
    call(LB_DN_PED_COLLISION, a, LB_DNATIVES[LB_DNI_PED_COLLISION].nargs, NULL, 0);
    unseat_call();
    player_coords(p);
    if (fin3(p) && !(p[0] == 0.0f && p[1] == 0.0f && p[2] == 0.0f)) {
        float h = wrap_pi(D.hd), s = sin_approx(h), c = sin_approx(h + 1.57079633f);
        float q[3];
        q[0] = p[0] - LB_UNSEAT_SIDE_M * c;
        q[1] = p[1] - LB_UNSEAT_SIDE_M * s;
        q[2] = p[2] + LB_UNSEAT_DZ_M;
        memset(a, 0, sizeof a);
        a[0] = D.player[0];
        a[1] = D.player[1];
        a[2] = (f32cell(q[0]) & 0xFFFFFFFFull) | (f32cell(q[1]) << 32);
        a[3] = f32cell(q[2]);
        if (fin3(q) && check_cells(LB_DNATIVES[LB_DNI_PED_PLACE].args + 2, LB_DNATIVES[LB_DNI_PED_PLACE].nargs - 2, a + 2) == 0) {
            call(LB_DN_PED_PLACE, a, LB_DNATIVES[LB_DNI_PED_PLACE].nargs, NULL, 0);
        }
        memset(a, 0, sizeof a);
        a[0] = D.player[0];
        a[1] = D.player[1];
        a[2] = f32cell(h);
        if (check_cells(LB_DNATIVES[LB_DNI_PED_HEADING].args + 2, 1, a + 2) == 0) {
            call(LB_DN_PED_HEADING, a, LB_DNATIVES[LB_DNI_PED_HEADING].nargs, NULL, 0);
        }
    }
}

/* The player handle is neither zero nor the vehicle's (SECDR-4). */
static int player_cells_ok(void)
{
    return !(D.player[0] == 0 && D.player[1] == 0) && !(D.player[0] == D.veh[0] && D.player[1] == D.veh[1]);
}

/* SECDR-10: PLAYER_PED_ID now differs from D.player: adopt the new handle
 * (no native on the old one); 0 when the new one is zero or the vehicle's. */
static int adopt_player(void)
{
    uint64_t r[2] = {0, 0};
    call(LB_DN_PLAYER_PED_ID, NULL, 0, r, 2);
    D.player[0] = r[0];
    D.player[1] = r[1];
    D.frozen = 0;
    return player_cells_ok();
}

/* SECDR-3, -10: the unseat at teardown, started (the seated flag is cleared
 * here). The player unchanged: CLEAR_PED_TASKS_IMMEDIATELY on it; changed
 * (death or respawn): no native on the old handle, the new one must pass the
 * positive on-foot check. 2: the on-foot wait begins; 0: no usable player
 * (no delete). */
static int unseat_start(void)
{
    D.seated = 0;
    D.seat_n = 0;
    D.foot_hold = 0;
    D.unseat_retry = 0;
    D.leave_on = 0;
    D.leave_n = 0;
    if (!player_unchanged()) {
        /* SECDR-10: no native on the old handle; no unseat retry on the new one. */
        D.drive_bits |= LB_DRIVE_DEATH;
        D.unseat_retry = 1;
        return adopt_player() ? 2 : 0;
    }
    if (!player_cells_ok()) {
        return 0;
    }
    /* D6: the normal exit first; the unseat (and its fallback) only when the
     * player is not out within LB_LEAVE_WAIT_MS (or LB_LEAVE_STEPS steps). */
    if (leave_call()) {
        D.leave_on = 1;
        D.leave_t0_us = D.os->qpc_us();
        return 2;
    }
    unseat_call();
    return 2;
}

/* SECDR-2, -3, -13, R23 find 1: one step of the out wait: unseat_out() on
 * LB_FOOT_HOLD consecutive polls: 1; not out: the forced-out fallback every
 * LB_UNSEAT_FALLBACK_EVERY steps up to step LB_UNSEAT_FALLBACK_LAST (only on
 * the original player handle, never on the step the player changed); not
 * confirmed within LB_UNSEAT_STEPS: 0. */
static int unseat_poll(void)
{
    uint64_t r[2] = {0, 0};
    call(LB_DN_PLAYER_PED_ID, NULL, 0, r, 2);
    if (r[0] != D.player[0] || r[1] != D.player[1]) {
        /* SECDR-10: the player changed during the wait. */
        D.drive_bits |= LB_DRIVE_DEATH;
        D.foot_hold = 0;
        D.unseat_retry = 1;
        D.leave_on = 0;
        if (!adopt_player()) {
            return 0;
        }
        /* VISE trainer.cpp:6107-6110: nothing more on a swap step. */
        return ++D.seat_n >= LB_UNSEAT_STEPS ? 0 : 2;
    }
    if (D.leave_on) {
        /* D6: the normal-exit wait, bounded in time and in steps, with no
         * readback (the SECDR-13 poll bound is unchanged); then one out check:
         * out continues to the usual confirm, else the unseat as before. */
        if (++D.leave_n < LB_LEAVE_STEPS && elapsed_ms(D.leave_t0_us) < LB_LEAVE_WAIT_MS) {
            return 2;
        }
        D.leave_on = 0;
        D.foot_hold = 0;
        if (!unseat_out()) {
            unseat_call();
        } else {
            D.foot_hold = 1;
        }
        return 2;
    }
    if (unseat_out()) {
        if (++D.foot_hold >= LB_FOOT_HOLD) {
            return 1;
        }
    } else {
        D.foot_hold = 0;
    }
    if (++D.seat_n >= LB_UNSEAT_STEPS) {
        return 0;
    }
    if (!D.unseat_retry && D.foot_hold == 0 && D.seat_n % LB_UNSEAT_FALLBACK_EVERY == 0u && D.seat_n <= LB_UNSEAT_FALLBACK_LAST) {
        unseat_fallback();
    }
    return 2;
}

/* R20 S3a (SECST-3): one delete native (DELETE_VEHICLE or DELETE_ENTITY) on
 * the vehicle by reference (entity: DELETE_ENTITY): the buffer is filled from D.veh right before the
 * call (the game zeroes it) and zeroed right after. */
static void vehicle_delete_ref(int entity)
{
    uint64_t p[1];
    p[0] = (uint64_t)(uintptr_t)VEH_BUF;
    VEH_BUF[0] = D.veh[0];
    VEH_BUF[1] = D.veh[1];
    if (entity) {
        call(LB_DN_VEH_DELETE_ENTITY, p, LB_DNATIVES[LB_DNI_VEH_DELETE_ENTITY].nargs, NULL, 0);
    } else {
        call(LB_DN_VEH_DELETE, p, LB_DNATIVES[LB_DNI_VEH_DELETE].nargs, NULL, 0);
    }
    VEH_BUF[0] = 0;
    VEH_BUF[1] = 0;
}

/* R20 S3a (SECST-3): the delete sequence, started. Never the player, never an
 * all-zero entity (0: a leftover, no native). Exists? (no: 1, gone) ->
 * SET_ENTITY_AS_MISSION_ENTITY(vehicle, true, true) -> DELETE_VEHICLE(&buf)
 * -> exists? (no: 1). Still there: 2, the wait begins (vehicle_delete_poll on
 * the next steps). The DELETE_VEHICLE native queues the delete; a same-step
 * "still there" is not a leftover, and DELETE_ENTITY is not issued on a
 * vehicle whose delete is still queued. */
static int vehicle_delete_start(void)
{
    uint64_t a[4];
    if ((D.veh[0] == 0 && D.veh[1] == 0) || (D.veh[0] == D.player[0] && D.veh[1] == D.player[1])) {
        return 0;
    }
    if (!veh_exists()) {
        return 1;
    }
    if (!D.veh_mission_done) {
        a[0] = D.veh[0];
        a[1] = D.veh[1];
        a[2] = 1;
        a[3] = 1;
        D.veh_mission_done = 1;
        call(LB_DN_VEH_MISSION, a, LB_DNATIVES[LB_DNI_VEH_MISSION].nargs, NULL, 0);
    }
    vehicle_delete_ref(0);
    if (!veh_exists()) {
        return 1;
    }
    D.veh_wait = 1;
    D.veh_wait_n = 0;
    return 2;
}

/* R20 S3a (SECST-3): one step of the wait (one DOES_ENTITY_EXIST, fail
 * closed). Gone: 1. Still there after LB_VEH_DEL_STEPS steps of
 * DELETE_VEHICLE: the DELETE_ENTITY fallback, then the wait again (2). Still
 * there after LB_VEH_DEL_STEPS steps of the fallback: 0, a leftover. */
static int vehicle_delete_poll(void)
{
    if (!veh_exists()) {
        D.veh_wait = 0;
        return 1;
    }
    if (++D.veh_wait_n < LB_VEH_DEL_STEPS) {
        return 2;
    }
    if (D.veh_wait == 1) {
        vehicle_delete_ref(1);
        D.veh_wait = 2;
        D.veh_wait_n = 0;
        return 2;
    }
    D.veh_wait = 0;
    return 0;
}

static void teardown_finish(void);

/* Teardown: only the natives whose handle exists. complete = every issued.
 * Returns 1 when finished; 0 while a vehicle delete awaits its confirmation
 * (td_open: each later call is one step of that wait, then the finish). */
/* R21 S4b (SECDR-7): the vehicle stopped before the unseat: forward speed 0,
 * then FREEZE(vehicle, 1) (the veh_frozen flag first), every cell checked. */
static void stop_start(void)
{
    uint64_t a[LB_PLAN_K];
    memset(a, 0, sizeof a);
    D.stop_n = 0;
    D.stop_have = 0;
    if (check_cells(LB_DNATIVES[LB_DNI_VEH_STOP].args, LB_DNATIVES[LB_DNI_VEH_STOP].nargs, a) == 0) {
        a[0] = D.veh[0];
        a[1] = D.veh[1];
        call(LB_DN_VEH_STOP, a, LB_DNATIVES[LB_DNI_VEH_STOP].nargs, NULL, 0);
    }
    a[0] = D.veh[0];
    a[1] = D.veh[1];
    a[2] = 1;
    D.veh_frozen = 1;
    call(LB_DN_VEH_FREEZE, a, LB_DNATIVES[LB_DNI_VEH_FREEZE].nargs, NULL, 0);
}

/* SECDR-7: one step of the stillness wait: every LB_STOP_POLL_STEPS steps
 * the vehicle pose (finite, non-zero, within LB_DRIVE_JUMP_M of the last
 * trusted pose); two such polls in a row under LB_STOP_STILL_M apart: 1
 * (still); not within LB_STOP_STEPS: 0 (no unseat); else 2 (wait). */
static int stop_poll(void)
{
    float p[3];
    D.stop_n++;
    if (D.stop_n % LB_STOP_POLL_STEPS == 0u) {
        int ok = veh_pose(p) && (!D.have_pose || dist2(p, D.pose) <= LB_DRIVE_JUMP_M * LB_DRIVE_JUMP_M);
        if (ok && D.stop_have && dist2(p, D.stop_prev) < LB_STOP_STILL_M * LB_STOP_STILL_M) {
            return 1;
        }
        D.stop_have = ok;
        if (ok) {
            memcpy(D.stop_prev, p, sizeof D.stop_prev);
        }
    }
    return D.stop_n >= LB_STOP_STEPS ? 0 : 2;
}

/* No confirmed stop or no usable player: no unseat and no delete; the
 * vehicle (and the player in it) are left; UNSEAT_FAILED, VEHICLE_LEFTOVER,
 * TEARDOWN 0, END. */
static void unseat_give_up(void)
{
    D.seated = 0;
    D.td_complete = 0;
    D.veh_leftover = 1;
    D.unseat_failed = 1;
}

/* R23 find 2 (VISE entity-lifecycle-1.0.2.1.md:123-128): the occupants are
 * out before the vehicle is deleted, and never a delete with the player
 * seated. Seats -1..2 (VISE trainer.cpp:2453-2462): 1 all empty; 0 a seat
 * holds the player (UNSEAT_FAILED) or another ped (the Director deletes no
 * ped): no delete, a leftover. */
static int seats_empty(void)
{
    int32_t s;
    for (s = -1; s <= 2; s++) {
        uint64_t occ[2];
        if (!seat_occupant(s, occ)) {
            return 0;
        }
        if (occ[0] == D.player[0] && occ[1] == D.player[1] && !(occ[0] == 0 && occ[1] == 0)) {
            D.unseat_failed = 1;
            return 0;
        }
        if (occ[0] != 0 || occ[1] != 0) {
            return 0;
        }
    }
    return 1;
}

/* R21 S4a (SECDR-3): after the on-foot check (or with no seat), the seat
 * scan, then the delete sequence: 1 finished, 0 the delete wait begins
 * (td_open, TD_DELETE). */
static int teardown_delete(void)
{
    int v = seats_empty() ? vehicle_delete_start() : 0;
    if (v == 0) {
        D.td_complete = 0;
        D.veh_leftover = 1;
    } else if (v == 2) {
        D.td_open = 1;
        D.td_stage = TD_DELETE;
        return 0;
    }
    return 1;
}

/* G2: the delete sequence of every further spawned vehicle in turn (each
 * loaded into veh: mission entity first, the seat scan, DELETE_VEHICLE, the
 * confirmed wait, the DELETE_ENTITY fallback; never the player). 1 when all
 * are done; 0 while a delete awaits its confirmation (td_open, TD_DELETE). */
static int teardown_next(void)
{
    while (D.veh_next < D.nveh) {
        D.veh[0] = D.vehs[D.veh_next][0];
        D.veh[1] = D.vehs[D.veh_next][1];
        D.veh_next++;
        D.veh_mission_done = 0;
        if (!teardown_delete()) {
            return 0;
        }
    }
    return 1;
}

static int teardown(void)
{
    int complete = 1;
    if (D.td_open) {
        if (D.td_stage == TD_STOP) {
            int st = stop_poll();
            if (st == 2) {
                return 0;
            }
            if (st == 1 && unseat_start() == 2) {
                D.td_stage = TD_UNSEAT;
                return 0;
            }
            unseat_give_up();
            teardown_finish();
            return 1;
        }
        if (D.td_stage == TD_UNSEAT) {
            int u = unseat_poll();
            if (u == 2) {
                return 0;
            }
            if (u == 0) {
                /* SECDR-3: no confirmed on-foot: no delete; a leftover. */
                D.td_complete = 0;
                D.veh_leftover = 1;
                D.unseat_failed = 1;
            } else if (!teardown_delete() || !teardown_next()) {
                return 0;
            }
            teardown_finish();
            return 1;
        }
        {
            int v = vehicle_delete_poll();
            if (v == 2) {
                return 0;
            }
            if (v == 0) {
                D.td_complete = 0;
                D.veh_leftover = 1;
            }
        }
        /* G2: then the next spawned vehicle's sequence, if any. */
        if (!teardown_next()) {
            return 0;
        }
        teardown_finish();
        return 1;
    }
    D.in_teardown = 1;
    /* R21 S4b/S6: the route lines of the scene (log only). */
    route_close();
    if (camera_ok()) {
        uint64_t off[6] = {0, 0, 0, 1, 0, 0};
        uint64_t des[2];
        complete &= call(LB_DN_CAM_RENDER_OFF, off, 6, NULL, 0) == LB_OK;
        des[0] = D.camera;
        des[1] = 0;
        complete &= call(LB_DN_CAM_DESTROY, des, 2, NULL, 0) == LB_OK;
    }
    D.have_camera = 0;
    D.camera = 0;
    /* V1-8 (SECMO-4): CLEAR_FOCUS exactly once iff the Director set the
     * focus, independent of the camera, after render off and destroy and
     * before the unfreeze; never a clear without a set. */
    if (D.focused) {
        D.focused = 0;
        complete &= call(LB_DN_FOCUS_CLEAR, NULL, 0, NULL, 0) == LB_OK;
    }
    /* MO-3 (SECMO3-7): the world releases, each exactly once iff its state was
     * set (the flag is set immediately before the native), independent of the
     * camera, after the camera/focus sequence and before the unfreeze. The
     * clock is not restored (residual SECMO3-15). */
    /* MO-4 (SECMO4-1, -7): iff an explosion or fire was issued (the flag is set
     * before the first fx native), one STOP_FIRE_IN_RANGE per distinct fx record
     * position of the scene (the plan's own decoder-checked cells, compiled-in
     * radius), then the fire count at the same positions; after CLEAR_FOCUS,
     * before the world releases and the unfreeze. Positions are never logged. */
    if (D.fx_issued) {
        D.fx_issued = 0;
        complete &= fire_stop_all();
    }
    /* R20 S3a (SECST-3): iff a vehicle came back from the spawn (the flag is
     * set right after the call returned it), exactly one delete sequence:
     * after the camera, focus and fire stop, before the world releases and the
     * unfreeze; never for the player. A vehicle still there after the bounded
     * wait (both deletes) is a leftover; the rest of the teardown waits for it. */
    /* R21 S4a (SECDR-3): a seated player is unseated first and must pass
     * the positive on-foot check (a bounded wait over the next steps) before
     * any delete; never a delete with the player inside. */
    D.td_complete = complete;
    if (D.veh_live) {
        D.veh_live = 0;
        /* R23 find 2 (VISE entity-lifecycle-1.0.2.1.md:12, :123): the vehicle
         * is a mission entity first, before the stop, the unseat and the
         * delete; only a vehicle that reads as existing. */
        if (!D.veh_mission_done && veh_exists_strict()) {
            uint64_t m[4];
            m[0] = D.veh[0];
            m[1] = D.veh[1];
            m[2] = 1;
            m[3] = 1;
            D.veh_mission_done = 1;
            call(LB_DN_VEH_MISSION, m, LB_DNATIVES[LB_DNI_VEH_MISSION].nargs, NULL, 0);
        }
        if (D.seated && D.drive_wrote) {
            /* SECDR-7: a driven vehicle is stopped and frozen first. */
            stop_start();
            D.td_open = 1;
            D.td_stage = TD_STOP;
            return 0;
        }
        if (D.seated) {
            if (unseat_start() == 2) {
                D.td_open = 1;
                D.td_stage = TD_UNSEAT;
                return 0;
            }
            unseat_give_up();
        } else if (!teardown_delete() || !teardown_next()) {
            return 0;
        }
    } else if (D.seated) {
        /* Never: the seat needs the vehicle. No native; a leftover state. */
        D.seated = 0;
        D.td_complete = 0;
        D.unseat_failed = 1;
        D.veh_leftover = 1;
    }
    teardown_finish();
    return 1;
}

/* The rest of the teardown: the world releases, the unfreeze, the lines. */
static void teardown_finish(void)
{
    int complete = D.td_complete;
    D.td_open = 0;
    /* R23 find 3 (VISE world_director.luau:181-188, MIT, (c) 2026 letilav0):
     * the weather override cleared before the persist release, then the
     * weather unfrozen, the default wind (-1), time scale 1 and the clock
     * unpaused; exactly once iff the scene's weather record was issued; every
     * cell checked against its row. */
    if (D.world_restore) {
        D.world_restore = 0;
        complete &= call(LB_DN_WEATHER_OVERRIDE_CLEAR, NULL, 0, NULL, 0) == LB_OK;
    }
    if (D.weather_pinned) {
        D.weather_pinned = 0;
        complete &= call(LB_DN_WEATHER_CLEAR_PERSIST, NULL, 0, NULL, 0) == LB_OK;
        if (allowed(LB_DN_WEATHER_UNFREEZE)) {
            uint64_t z[LB_PLAN_K];
            memset(z, 0, sizeof z);
            complete &= check_cells(LB_DNATIVES[LB_DNI_WEATHER_UNFREEZE].args, LB_DNATIVES[LB_DNI_WEATHER_UNFREEZE].nargs, z) == 0 &&
                        call(LB_DN_WEATHER_UNFREEZE, z, LB_DNATIVES[LB_DNI_WEATHER_UNFREEZE].nargs, NULL, 0) == LB_OK;
            z[0] = f32cell(-1.0f);
            complete &= check_cells(LB_DNATIVES[LB_DNI_WIND_RESET].args, LB_DNATIVES[LB_DNI_WIND_RESET].nargs, z) == 0 &&
                        call(LB_DN_WIND_RESET, z, LB_DNATIVES[LB_DNI_WIND_RESET].nargs, NULL, 0) == LB_OK;
            z[0] = f32cell(1.0f);
            complete &= check_cells(LB_DNATIVES[LB_DNI_TIME_SCALE_RESET].args, LB_DNATIVES[LB_DNI_TIME_SCALE_RESET].nargs, z) == 0 &&
                        call(LB_DN_TIME_SCALE_RESET, z, LB_DNATIVES[LB_DNI_TIME_SCALE_RESET].nargs, NULL, 0) == LB_OK;
            z[0] = 0;
            complete &= check_cells(LB_DNATIVES[LB_DNI_CLOCK_UNPAUSE].args, LB_DNATIVES[LB_DNI_CLOCK_UNPAUSE].nargs, z) == 0 &&
                        call(LB_DN_CLOCK_UNPAUSE, z, LB_DNATIVES[LB_DNI_CLOCK_UNPAUSE].nargs, NULL, 0) == LB_OK;
        }
    }
    /* R21 SECDR-9 (SECST-6): the wanted cap back to the value read before
     * the set, exactly once iff it was saved. */
    if (D.wanted_saved) {
        uint64_t w[LB_PLAN_K];
        memset(w, 0, sizeof w);
        w[0] = D.wanted_prev;
        D.wanted_saved = 0;
        complete &= check_cells(LB_DNATIVES[LB_DNI_WANTED_RESTORE].args, LB_DNATIVES[LB_DNI_WANTED_RESTORE].nargs, w) == 0 &&
                    call(LB_DN_WANTED_RESTORE, w, LB_DNATIVES[LB_DNI_WANTED_RESTORE].nargs, NULL, 0) == LB_OK;
    }
    if (D.cap_set) {
        uint64_t one[LB_PLAN_K];
        memset(one, 0, sizeof one);
        one[0] = f32cell(1.0f); /* the default cap (manifest density_cap_restore, f32 1 1) */
        D.cap_set = 0;
        complete &= check_cells(LB_DNATIVES[LB_DNI_DENSITY_CAP_RESTORE].args, LB_DNATIVES[LB_DNI_DENSITY_CAP_RESTORE].nargs, one) == 0 &&
                    call(LB_DN_DENSITY_CAP_RESTORE, one, LB_DNATIVES[LB_DNI_DENSITY_CAP_RESTORE].nargs, NULL, 0) == LB_OK;
    }
    /* R23 combat: the player's invincibility undone exactly once iff set. */
    if (D.invincible) {
        uint64_t iv[3];
        iv[0] = D.player[0];
        iv[1] = D.player[1];
        iv[2] = 0;
        D.invincible = 0;
        complete &= call(LB_DN_PLAYER_INVINCIBLE, iv, LB_DNATIVES[LB_DNI_PLAYER_INVINCIBLE].nargs, NULL, 0) == LB_OK;
    }
    /* SECVS-4: undo our freeze exactly once, independent of the camera;
     * never an unfreeze without a freeze. */
    if (D.frozen) {
        D.frozen = 0;
        complete &= freeze(0);
    }
    D.in_teardown = 0;
    D.veh_mission_done = 0;
    /* OL1: after a seated scene's teardown the next scene starts with RESET. */
    if (D.seat_scene) {
        D.seat_scene = 0;
        D.reset_due = 1;
    }
    D.reset_on = 0;
    D.td_stage = TD_DELETE;
    D.seat_ok = 0;
    D.drive = 0;
    D.drive_wrote = 0;
    D.have_path = 0;
    D.have_last = 0;
    if (complete) {
        lb_rt_teardown_complete(&D.rt);
    }
    lb_dlog_hold(&D.log, 0);
    if (D.fx_logged) {
        lb_line l;
        D.fx_logged = 0;
        lb_line_start(&l, now_ms(), "FIRES");
        lb_line_str(&l, " ");
        lb_line_u64(&l, (uint64_t)(D.scene < 0 ? 0 : D.scene));
        lb_line_str(&l, " stops=");
        lb_line_u64(&l, D.fx_stops);
        lb_line_str(&l, " left=");
        lb_line_u64(&l, D.fx_left);
        lb_dlog_line(&D.log, &l);
    }
    if (D.unseat_failed) {
        /* SECDR-3: one SKIP <s> UNSEAT_FAILED before VEHICLE_LEFTOVER. */
        D.unseat_failed = 0;
        complete = 0;
        D.end_run = 1;
        line_scene("SKIP", D.scene < 0 ? 0 : D.scene, "UNSEAT_FAILED");
    }
    if (D.veh_leftover) {
        /* SECST-3: one SKIP <s> VEHICLE_LEFTOVER before the result line, which is 0;
         * the launch ends after this teardown. */
        D.veh_leftover = 0;
        D.end_run = 1;
        complete = 0;
        line_scene("SKIP", D.scene < 0 ? 0 : D.scene, "VEHICLE_LEFTOVER");
    }
    {
        lb_line l;
        lb_line_start(&l, now_ms(), "TEARDOWN");
        lb_line_str(&l, " ");
        lb_line_u64(&l, (uint64_t)(D.scene < 0 ? 0 : D.scene));
        lb_line_str(&l, complete ? " 1" : " 0");
        lb_dlog_line(&D.log, &l);
    }
}

/* R20 S3a (SECST-11): the gate marker in ViceHook.log right before the
 * spawn call: "lbench-director: SPAWN_GATE <scene>" (no value, no position). */
static void spawn_gate_line(void)
{
    char m[48];
    const char *pre = "lbench-director: SPAWN_GATE ";
    size_t n = 0, k;
    uint32_t s = (uint32_t)(D.scene < 0 ? 0 : D.scene), div = 10000u;
    int lead = 1;
    while (pre[n]) {
        m[n] = pre[n];
        n++;
    }
    for (k = 0; k < 5; k++, div /= 10u) {
        uint32_t d = (s / div) % 10u;
        if (d != 0 || !lead || div == 1u) {
            m[n++] = (char)('0' + d);
            lead = 0;
        }
    }
    m[n] = 0;
    D.hook->log(m);
}

/* The stop's end, after its teardown finished. */
static void stop_finish(void)
{
    D.td_stop = 0;
    D.last_code = D.td_code;
    D.state = LB_ST_DORMANT;
}

/* Stop the run: a REFUSE line, teardown, dormant. A vehicle delete awaiting
 * its confirmation keeps the state RUN until the teardown finished (only the
 * wait runs on those steps), then DORMANT. Once per run: a stop while one is
 * finishing is nothing. */
static void stop(int code)
{
    if (D.td_stop) {
        return;
    }
    lb_dlog_hold(&D.log, 0);
    line_code("REFUSE", code);
    D.td_stop = 1;
    D.td_code = code;
    if (teardown()) {
        stop_finish();
    }
}

/* Issue one plan record (args from its cells; keys and handles are
 * Director-owned). Returns 0, or a stop code. V1-5b.1: one header entry per
 * cell (nargs = cells pushed); every tag is listed (SECV15B1-8). */
static int issue(const lb_record *r)
{
    const lb_native_t *e = &LB_NATIVES[r->index];
    uint64_t args[LB_PLAN_K], ret[4] = {0, 0, 0, 0};
    uint32_t k;
    int player = handle_index("player"), camera = handle_index("camera"), nobody = handle_index("nobody");
    /* R20 S3a (SECST-1): a spawn record is never issued as a native (its
     * REQUEST_MODEL id is the plan's carrier only); spawn_stage() spawns. */
    if (r->budget == LB_BUDGET_SPAWN) {
        return LB_D_INTERNAL;
    }
    /* R21 S4a (SECDR-4): the seat carrier is never issued as a native; (SECDR-5)
     * no teleport or heading native on a seated player. */
    if (r->index == LB_IDX_SEAT_VEHICLE || (D.seated && (is_action(r->index, "teleport") || is_action(r->index, "heading")))) {
        return LB_D_INTERNAL;
    }
    /* R26 S8: the crowd carrier is never issued as a native (crowd_step counts). */
    if (r->index == LB_IDX_CROWD) {
        return LB_D_INTERNAL;
    }
    for (k = 0; k < e->nargs; k++) {
        const lb_arg_t *a = &e->args[k];
        switch (a->type) {
        case LB_ARG_I32:
        case LB_ARG_F32:
        case LB_ARG_BOOL:
        case LB_ARG_V3_XY:
        case LB_ARG_V3_Z:
        case LB_ARG_RAD:
            args[k] = r->cells[k]; /* checked by the decoder */
            break;
        case LB_ARG_ENUM:
        case LB_ARG_MODEL:
            args[k] = LB_LISTS[a->a].keys[(uint32_t)r->cells[k]];
            break;
        case LB_ARG_HANDLE:
            if (a->a != camera || !camera_ok()) {
                return LB_D_ZERO_HANDLE;
            }
            args[k] = D.camera;
            break;
        case LB_ARG_ENTITY_LO:
        case LB_ARG_ENTITY_HI:
            /* G1: the null entity (an ownerless bullet): both cells zero. */
            if (nobody >= 0 && a->a == nobody) {
                args[k] = 0;
                break;
            }
            /* The player entity: "none" only when both cells are zero. */
            if (a->a != player || (D.player[0] == 0 && D.player[1] == 0)) {
                return LB_D_ZERO_HANDLE;
            }
            args[k] = D.player[a->type == LB_ARG_ENTITY_HI ? 1 : 0];
            break;
        case LB_ARG_BUFFER:
            return LB_D_BUFFER_DISABLED;
        default:
            return LB_D_INTERNAL;
        }
    }
    if (r->budget != LB_BUDGET_NONE) {
        if (lb_rt_admit(&D.rt, r->budget, game_timer(), D.step_id) != 0) {
            return LB_D_EFFECT_BUDGET_RT;
        }
    }
    /* R21 S7: an explosion only with the player's live position at least
     * LB_FX_PLAYER_MIN_M from its point (cells 0-1, decoder-checked); a zero,
     * non-finite or near reading stops the run before the native (FX_NEAR). */
    if (r->budget == LB_BUDGET_EXPLOSION) {
        float pp[3], q[3], min_m;
        player_coords(pp);
        q[0] = cellf((uint32_t)r->cells[0]);
        q[1] = cellf((uint32_t)(r->cells[0] >> 32));
        q[2] = cellf((uint32_t)r->cells[1]);
        /* R23 combat: no scripted camera (gameplay camera, the player the
         * subject) -> the combat distance. */
        min_m = (camera_ok() && !D.combat) ? LB_FX_PLAYER_MIN_M : LB_FX_COMBAT_PLAYER_MIN_M;
        if (!fin3(pp) || (pp[0] == 0.0f && pp[1] == 0.0f && pp[2] == 0.0f) || !(dist2(pp, q) >= min_m * min_m)) {
            /* G1/G3: the walking player of a combat scene: the blast is
             * skipped (never issued near the player), not a stop. */
            if (D.combat) {
                D.blast_skips++;
                return 0;
            }
            return LB_D_FX_NEAR;
        }
        D.blasts++;
    }
    /* G1: a bullet only while the live player is at least
     * LB_SHOT_PLAYER_MIN_M from its whole line (from cells 0-1, to cells 2-3,
     * decoder-checked); a zero, non-finite or near reading skips it. */
    if (is_action(r->index, "gunfire")) {
        float pp[3], a3[3], b3[3];
        player_coords(pp);
        a3[0] = cellf((uint32_t)r->cells[0]);
        a3[1] = cellf((uint32_t)(r->cells[0] >> 32));
        a3[2] = cellf((uint32_t)r->cells[1]);
        b3[0] = cellf((uint32_t)r->cells[2]);
        b3[1] = cellf((uint32_t)(r->cells[2] >> 32));
        b3[2] = cellf((uint32_t)r->cells[3]);
        if (!fin3(pp) || (pp[0] == 0.0f && pp[1] == 0.0f && pp[2] == 0.0f) || !(seg3_dist2(pp, a3, b3) >= LB_SHOT_PLAYER_MIN_M * LB_SHOT_PLAYER_MIN_M)) {
            D.shot_skips++;
            return 0;
        }
        D.shots++;
    }
    /* G3: the walk needs the player unfrozen (our freeze undone here,
     * exactly once; the teardown then has none to undo). */
    if (is_action(r->index, "walk") && D.frozen) {
        D.frozen = 0;
        (void)freeze(0);
    }
    /* R23 combat: the player invincible before the scene's first fx native
     * (the release flag first); undone at the teardown. */
    if ((r->budget == LB_BUDGET_EXPLOSION || r->budget == LB_BUDGET_FIRE) && !D.invincible && allowed(LB_DN_PLAYER_INVINCIBLE) && !(D.player[0] == 0 && D.player[1] == 0)) {
        uint64_t iv[3];
        iv[0] = D.player[0];
        iv[1] = D.player[1];
        iv[2] = 1;
        D.invincible = 1;
        call(LB_DN_PLAYER_INVINCIBLE, iv, LB_DNATIVES[LB_DNI_PLAYER_INVINCIBLE].nargs, NULL, 0);
    }
    /* MO-4 (SECMO4-1): the fire stop flag is set before the first fx native. */
    if (r->budget == LB_BUDGET_EXPLOSION || r->budget == LB_BUDGET_FIRE) {
        D.fx_issued = 1;
    }
    /* MO-3 (SECMO3-7): each release flag is set immediately before its native. */
    if (is_action(r->index, "weather")) {
        D.weather_pinned = 1;
        D.world_restore = allowed(LB_DN_WEATHER_OVERRIDE_CLEAR);
    } else if (is_action(r->index, "density_cap")) {
        D.cap_set = 1;
    } else if (is_action(r->index, "wanted_max") && allowed(LB_DN_WANTED_GET_MAX) && !D.wanted_saved) {
        /* R21 SECDR-9: read the cap before the first set of the scene (an
         * i32, clamped into the restore's 0..5 domain), then the flag. */
        uint64_t w[1] = {0};
        int32_t v;
        call(LB_DN_WANTED_GET_MAX, NULL, 0, w, 1);
        v = (int32_t)(uint32_t)w[0];
        D.wanted_prev = (uint64_t)(uint32_t)(v < 0 ? 0 : (v > 5 ? 5 : v));
        D.wanted_saved = 1;
    }
    call(r->native_id, args, e->nargs, ret, 1);
    if (is_action(r->index, "clock")) {
        D.clock_set_us = D.os->qpc_us();
    } else if (is_action(r->index, "clear_area")) {
        D.cleared = 1;
    }
    if (is_action(r->index, "cam_create")) {
        D.camera = (uint32_t)ret[0]; /* CREATE_CAMERA returns an int (natives.h) */
        D.have_camera = 1;
        if (!camera_ok()) {
            return LB_D_ZERO_HANDLE; /* -1, 0, any negative: no camera native in the run */
        }
    }
    return 0;
}

/* Issue the scene's stage-time records matching `want(action)`. */
typedef int (*rec_filter)(uint16_t index);
/* V1-5b.1 (D5): clear_area is issued at STAGE (after the move); heading
 * right after the teleport (record order). MO-3 (SECMO3-6): every phase
 * filter is an allow-list; PIN issues only clock, weather and wanted_max, the
 * cap goes at STAGE after the clear; a one-shot no filter names is never
 * issued (the first window step stops the run with INTERNAL). */
static int f_pin(uint16_t i) { return is_action(i, "clock") || is_action(i, "weather") || is_action(i, "wanted_max"); }
static int f_cap(uint16_t i) { return is_action(i, "density_cap"); }
static int f_teleport(uint16_t i) { return is_action(i, "teleport") || is_action(i, "heading"); }
static int f_clear(uint16_t i) { return is_action(i, "clear_area"); }
static int f_camera(uint16_t i) { return lb_strneq(LB_NATIVES[i].action, "cam_", 4) || is_action(i, "render_cams"); }

static int issue_stage(rec_filter f)
{
    uint32_t i;
    for (i = 0; i < D.plan.count; i++) {
        lb_record r;
        int c;
        lb_plan_record(&D.plan, i, &r);
        /* V1-8 (SECMO-5): path records (kind != 0) are never issued as records. */
        if (r.kind != LB_PLAN_KIND_ACTION || r.scene != D.scene || D.issued[i] || r.every_frames != 0 || r.at_frame != 0 || r.at_ms != 0 || !f(r.index)) {
            continue;
        }
        D.issued[i] = 1;
        c = issue(&r);
        if (c != 0) {
            return c;
        }
    }
    return 0;
}

/* ------------------------------------------------- V1-8 MO-1b motion */

static uint64_t f32cell(float f)
{
    uint32_t b;
    memcpy(&b, &f, 4);
    return b;
}

static float cellf(uint32_t b)
{
    float f;
    memcpy(&f, &b, 4);
    return f;
}

/* GET_FRAME_COUNT (i32, used as a wrapping u32 counter). */
static uint32_t frame_count(void)
{
    uint64_t r[1] = {0};
    call(LB_DN_FRAME_COUNT, NULL, 0, r, 1);
    return (uint32_t)r[0];
}

/* SECMO-6: the host checks of one 1 Hz poll, before that tick's natives:
 * the arm event (HOST_LOST), then the plan expiry (PLAN_EXPIRED). */
static int host_poll(void)
{
    if (!D.os->event_exists(D.event_name)) {
        return LB_PLAN_E_HOST_LOST;
    }
    if (D.os->wall_ms() >= D.plan.expiry_ms) {
        return LB_PLAN_E_PLAN_EXPIRED;
    }
    return 0;
}

/* SECMO-1: every Director-computed cell of one native through its arg shape
 * (lb_check_cell, the decoder's own rule; handle cells are 0 here and the
 * Director's handle is substituted at push). Any failure is ARG_DOMAIN. */
static int check_cells(const lb_arg_t *args, uint32_t nargs, const uint64_t *cells)
{
    uint32_t k;
    for (k = 0; k < nargs; k++) {
        if (lb_check_cell(&args[k], cells[k]) != LB_PLAN_E_OK) {
            return LB_PLAN_E_ARG_DOMAIN;
        }
    }
    return 0;
}

/* Push one checked plan-native cell set (handles are Director-owned). */
static int push_cells(uint16_t index, const uint64_t *cells)
{
    lb_record r;
    memset(&r, 0, sizeof r);
    r.index = index;
    r.native_id = LB_NATIVES[index].native_id;
    r.budget = LB_BUDGET_NONE;
    memcpy(r.cells, cells, sizeof r.cells);
    return issue(&r);
}

/* The pose of path time t_us: evaluate (and 0.5 s ahead for the velocity),
 * encode every cell, check them all (SECMO-1), and only then push
 * SET_CAM_COORD, SET_CAM_ROT, SET_CAM_FOV and, when `focus`, the focus pair
 * cell set to SET_FOCUS_POS_AND_VEL. Nothing is pushed on any failure. */
static int motion_push(uint64_t t_us, int focus)
{
    lb_pose ps, ah;
    uint64_t cc[LB_PLAN_K], cr[LB_PLAN_K], cf[LB_PLAN_K], fs[LB_PLAN_K];
    float vel[3], s2 = 0.0f;
    int k, c;
    if (!camera_ok()) {
        return LB_D_ZERO_HANDLE; /* no camera: no camera or focus native (SECMO-4) */
    }
    if (!D.have_path) {
        return LB_D_INTERNAL;
    }
    if (lb_path_eval(&D.path, t_us, &ps) != LB_EVAL_OK || lb_path_eval(&D.path, t_us + (uint64_t)LB_FOCUS_AHEAD_MS * 1000u, &ah) != LB_EVAL_OK) {
        return LB_PLAN_E_ARG_DOMAIN; /* SECMO-8: a guarded divisor or a non-finite pose */
    }
    for (k = 0; k < 3; k++) {
        vel[k] = (ah.pos[k] - ps.pos[k]) * LB_FOCUS_VEL_SCALE;
        s2 += vel[k] * vel[k];
    }
    memset(cc, 0, sizeof cc);
    memset(cr, 0, sizeof cr);
    memset(cf, 0, sizeof cf);
    memset(fs, 0, sizeof fs);
    cc[1] = f32cell(ps.pos[0]) | (f32cell(ps.pos[1]) << 32);
    cc[2] = f32cell(ps.pos[2]);
    cc[3] = D.path.coord_flag;
    cr[1] = f32cell(ps.rot[0]) | (f32cell(ps.rot[1]) << 32);
    cr[2] = f32cell(ps.rot[2]);
    cr[3] = D.path.rot_order;
    cr[4] = D.path.rot_flag;
    cf[1] = f32cell(ps.fov);
    fs[0] = cc[1];
    fs[1] = cc[2];
    fs[2] = f32cell(vel[0]) | (f32cell(vel[1]) << 32);
    fs[3] = f32cell(vel[2]);
    c = check_cells(LB_NATIVES[LB_IDX_CAM_COORD].args, LB_NATIVES[LB_IDX_CAM_COORD].nargs, cc);
    if (c == 0) {
        c = check_cells(LB_NATIVES[LB_IDX_CAM_ROT].args, LB_NATIVES[LB_IDX_CAM_ROT].nargs, cr);
    }
    if (c == 0) {
        c = check_cells(LB_NATIVES[LB_IDX_CAM_FOV].args, LB_NATIVES[LB_IDX_CAM_FOV].nargs, cf);
    }
    if (c == 0 && focus) {
        c = check_cells(LB_DNATIVES[LB_DNI_FOCUS_SET].args, LB_DNATIVES[LB_DNI_FOCUS_SET].nargs, fs);
    }
    if (c != 0) {
        return c;
    }
    c = push_cells(LB_IDX_CAM_COORD, cc);
    if (c == 0) {
        c = push_cells(LB_IDX_CAM_ROT, cr);
    }
    if (c == 0) {
        c = push_cells(LB_IDX_CAM_FOV, cf);
    }
    if (c != 0) {
        return c;
    }
    memcpy(D.last_pos, ps.pos, sizeof D.last_pos);
    D.last_speed2 = lb_f32_finite(s2) ? s2 : 0.0f;
    D.have_last = 1;
    if (ps.exhausted && D.phase == PH_MEASURE) {
        D.m_exhausted = 1; /* SECMO-10: the last pose is held; the window is excluded */
    }
    if (focus) {
        /* SECMO-4: the flag is set immediately before the first SET_FOCUS. */
        D.focused = 1;
        call(LB_DN_FOCUS_SET, fs, LB_DNATIVES[LB_DNI_FOCUS_SET].nargs, NULL, 0);
    }
    return 0;
}

/* The 1 Hz deviation readback in a window (counts only, no pose is logged):
 * GET_FINAL_RENDERED_CAM_COORD against the last pushed position; off-path
 * when |d|^2 > max(2 m, speed x 0.25 s)^2 (or not finite). dev_max_dm is the
 * largest per-axis |d| in decimetres, capped (BUILD-DECISION: no square root
 * in the Director); off_ms the longest run of consecutive off-path readbacks,
 * first to last. */
static void readback_deviation(uint64_t now)
{
    uint64_t v[2] = {0, 0};
    float p[3], d2 = 0.0f, dmax = 0.0f, tol2;
    uint32_t dm;
    int k, off;
    call(LB_DN_FINAL_CAM_COORD, NULL, 0, v, 2);
    if (!D.have_last) {
        return;
    }
    p[0] = cellf((uint32_t)v[0]);
    p[1] = cellf((uint32_t)(v[0] >> 32));
    p[2] = cellf((uint32_t)v[1]);
    for (k = 0; k < 3; k++) {
        float d = p[k] - D.last_pos[k];
        float a = d < 0.0f ? -d : d;
        d2 += d * d;
        if (!(a <= dmax)) {
            dmax = a; /* NaN propagates: not <= */
        }
    }
    tol2 = LB_DEV_MIN_M * LB_DEV_MIN_M;
    if (D.last_speed2 * (LB_DEV_LAG_S * LB_DEV_LAG_S) > tol2) {
        tol2 = D.last_speed2 * (LB_DEV_LAG_S * LB_DEV_LAG_S);
    }
    off = !(d2 <= tol2);
    if (!lb_f32_finite(dmax) || !(dmax * 10.0f < (float)LB_DEV_CAP_DM)) {
        dm = LB_DEV_CAP_DM;
    } else {
        dm = (uint32_t)(dmax * 10.0f);
    }
    D.m_readbacks++;
    if (dm > D.m_dev_max_dm) {
        D.m_dev_max_dm = dm;
    }
    if (off) {
        if (!D.m_off) {
            D.m_off = 1;
            D.m_off_t0_us = now;
        }
        if ((now - D.m_off_t0_us) / 1000u > D.m_off_ms) {
            D.m_off_ms = (now - D.m_off_t0_us) / 1000u;
        }
    } else {
        D.m_off = 0;
    }
}

/* GET_ENTITY_COORDS result: a Vector3 in ViceHook's cell layout (sdk/inc/
 * types.h at the pin: x and y packed in cell 0, z in the low half of cell 1). */
static int coords_near(float radius)
{
    uint64_t args[3], v[2] = {0, 0};
    uint32_t bits[3];
    float p[3], d2 = 0.0f;
    int k;
    args[0] = D.player[0]; /* V1-5b.1: the entity's two cells, then alive = 0 */
    args[1] = D.player[1];
    args[2] = 0;
    call(LB_DN_ENTITY_COORDS, args, LB_DNATIVES[LB_DNI_ENTITY_COORDS].nargs, v, 2);
    bits[0] = (uint32_t)v[0];
    bits[1] = (uint32_t)(v[0] >> 32);
    bits[2] = (uint32_t)v[1];
    for (k = 0; k < 3; k++) {
        memcpy(&p[k], &bits[k], 4);
        d2 += (p[k] - D.target[k]) * (p[k] - D.target[k]);
    }
    return d2 < radius * radius; /* NaN: not near */
}

static uint64_t elapsed_ms(uint64_t since_us) { return (D.os->qpc_us() - since_us) / 1000u; }

/* ------------------------------------------------- MO-3 world pin */

/* MO-3: the scene's every-frame records and its pinned clock and weather
 * (one-shot kind-0 records at 0/0), read once at GATE. */
static void world_scan(void)
{
    uint32_t i;
    D.have_tick = D.have_clock = D.have_weather = 0;
    D.cleared = 0;
    D.rb_due = 0;
    D.combat = 0;
    D.shots = D.shot_skips = D.blasts = D.blast_skips = 0;
    D.crowd = 0;
    D.crowd_due = 0;
    for (i = 0; i < D.plan.count; i++) {
        lb_record r;
        lb_plan_record(&D.plan, i, &r);
        if (r.kind != LB_PLAN_KIND_ACTION || r.scene != D.scene) {
            continue;
        }
        /* R26 S8: the crowd carrier marks the scene and is never issued. */
        if (r.index == LB_IDX_CROWD) {
            D.crowd = allowed(LB_DN_CROWD_SET_NEW) && allowed(LB_DN_CROWD_NEAR) && allowed(LB_DN_CROWD_SIZE) && allowed(LB_DN_CROWD_SET_FREE);
            D.issued[i] = 1;
            continue;
        }
        /* G1/G3: a gunfire or walk record marks the combat scene. */
        if (is_action(r.index, "gunfire") || is_action(r.index, "walk")) {
            D.combat = 1;
        }
        if (r.every_frames == 1u) {
            D.have_tick = 1;
            continue;
        }
        if (r.at_frame != 0 || r.at_ms != 0) {
            continue;
        }
        if (is_action(r.index, "clock")) {
            D.have_clock = 1;
            D.clock_min = (uint32_t)r.cells[0] * 60u + (uint32_t)r.cells[1]; /* i32 0 23, i32 0 59 (decoder) */
        } else if (is_action(r.index, "weather")) {
            const lb_arg_t *a = &LB_NATIVES[r.index].args[0];
            D.have_weather = 1;
            D.weather_key = LB_LISTS[a->a].keys[(uint32_t)r.cells[0]]; /* enum index checked by the decoder */
        }
    }
}

/* SECMO3-12: the game clock against the pinned time (hours and minutes), with
 * the drift the clock may have run since the last set (director.h). */
static int clock_matches(void)
{
    uint64_t h[1] = {0}, m[1] = {0};
    uint32_t hh, mm, d, allow;
    uint64_t el;
    call(LB_DN_CLOCK_HOURS, NULL, 0, h, 1);
    call(LB_DN_CLOCK_MINUTES, NULL, 0, m, 1);
    hh = (uint32_t)h[0];
    mm = (uint32_t)m[0];
    if (hh > 23u || mm > 59u) {
        return 0;
    }
    d = (hh * 60u + mm + 1440u - D.clock_min) % 1440u;
    el = elapsed_ms(D.clock_set_us) / LB_CLOCK_FAST_MS_PER_MIN;
    allow = (el > 600u ? 600u : (uint32_t)el) + LB_CLOCK_SLACK_MIN;
    return d <= allow || d >= 1440u - LB_CLOCK_SLACK_MIN;
}

/* SECMO3-11: GET_NEXT_WEATHER_TYPE_HASH_NAME (low 32 bits) == the enum key. */
static int weather_matches(void)
{
    uint64_t r[1] = {0};
    call(LB_DN_WEATHER_NEXT, NULL, 0, r, 1);
    return (uint32_t)r[0] == (uint32_t)D.weather_key;
}

/* SECMO3-8: the closed-grammar readback lines (integers and codes only). */
static void readback_world(void)
{
    D.rb_due = 0;
    if (D.have_clock) {
        line_scene("READBACK", D.scene, clock_matches() ? "clock 1" : "clock 0");
    }
    if (D.have_weather) {
        line_scene("READBACK", D.scene, weather_matches() ? "weather 1" : "weather 0");
    }
}

/* SECMO3-5: at SETTLE start, the scene's clock and weather records are issued
 * a second time through the same issue path (the record's own cells, checked
 * again cell by cell, SECMO-1), so the settle absorbs the transition; never a
 * first issue here, never inside a window, not again on a settle restart. */
static int reassert_world(void)
{
    uint32_t i;
    int c;
    for (i = 0; i < D.plan.count; i++) {
        lb_record r;
        lb_plan_record(&D.plan, i, &r);
        if (r.kind != LB_PLAN_KIND_ACTION || r.scene != D.scene || r.every_frames != 0 || r.at_frame != 0 || r.at_ms != 0 || !(is_action(r.index, "clock") || is_action(r.index, "weather"))) {
            continue;
        }
        if (!D.issued[i]) {
            return LB_D_INTERNAL;
        }
        c = check_cells(LB_NATIVES[r.index].args, LB_NATIVES[r.index].nargs, r.cells);
        if (c == 0) {
            c = issue(&r);
        }
        if (c != 0) {
            return c;
        }
    }
    return 0;
}

/* SECMO3-4: the scene's every-frame records, every tick from the end of STAGE
 * through MEASURE_CLOSE (READY and SETTLE here; MEASURE in measure_step). */
static int tick_records(void)
{
    uint32_t i;
    int c;
    for (i = 0; i < D.plan.count; i++) {
        lb_record r;
        lb_plan_record(&D.plan, i, &r);
        if (r.kind != LB_PLAN_KIND_ACTION || r.scene != D.scene || r.every_frames != 1u) {
            continue;
        }
        c = issue(&r);
        if (c != 0) {
            return c;
        }
    }
    return 0;
}

/* SECMO3-3 disposition: after a CLEAR_AREA, PLAYER_PED_ID again; a changed
 * player is ZERO_HANDLE, and the old handle is not unfrozen (BUILD-DECISION:
 * it may be stale; the launch ends with the run). */
static int player_unchanged(void)
{
    uint64_t r[2] = {0, 0};
    call(LB_DN_PLAYER_PED_ID, NULL, 0, r, 2);
    if (r[0] == D.player[0] && r[1] == D.player[1]) {
        return 1;
    }
    D.frozen = 0;
    return 0;
}

/* v0.3: the settle ends at settle_max, or from settle_min on once streaming is
 * ready: collision loaded around the player (the ARRIVE gate's check) on
 * LB_ARRIVE_HOLD consecutive 1 Hz polls. A scene with min == max (and a plan
 * whose call set lacks HAS_COLLISION) never polls: a fixed settle. Before each
 * poll's native (FIX-8, SECFIX8-2/-3): the arm event (-1: HOST_LOST) and the
 * plan expiry (-2: PLAN_EXPIRED). Returns 1 when the settle is over. */
static int settle_done(uint64_t now)
{
    uint64_t el = elapsed_ms(D.phase_t0_us);
    if (el >= D.settle_max_ms) {
        return 1;
    }
    if (D.settle_min_ms >= D.settle_max_ms || !allowed(LB_DN_HAS_COLLISION)) {
        return 0;
    }
    if (now - D.settle_poll_us >= (uint64_t)LB_POLL_MS * 1000u) {
        D.settle_poll_us = now;
        if (!D.os->event_exists(D.event_name)) {
            return -1;
        }
        if (D.os->wall_ms() >= D.plan.expiry_ms) {
            return -2;
        }
        D.hold = has_collision() ? D.hold + 1u : 0u;
    }
    return el >= D.settle_min_ms && D.hold >= LB_ARRIVE_HOLD;
}

/* v0.3: the scene's settle bounds from its settle record (kind
 * LB_PLAN_KIND_SETTLE, checked at decode; never issued); without one the
 * scene settles the fixed LB_SETTLE_MS. */
static void settle_scan(void)
{
    uint32_t i;
    D.settle_min_ms = LB_SETTLE_MS;
    D.settle_max_ms = LB_SETTLE_MS;
    for (i = 0; i < D.plan.count; i++) {
        lb_record r;
        uint8_t lo, hi;
        lb_plan_record(&D.plan, i, &r);
        if (r.kind == LB_PLAN_KIND_SETTLE && (int32_t)r.scene == D.scene && lb_settle_fields(r.cells[0], &lo, &hi)) {
            D.settle_min_ms = (uint32_t)lo * 1000u;
            D.settle_max_ms = (uint32_t)hi * 1000u;
        }
    }
}

static void enter(int phase)
{
    static const char *names[] = {"GATE", "PIN", "TELEPORT", "STREAM", "STAGE", "CAMERA", "SETTLE", "MEASURE_OPEN", "TEARDOWN", "DONE", "STREAM", NULL, NULL, NULL, "SEAT"};
    D.phase = phase;
    D.phase_t0_us = D.os->qpc_us();
    D.poll_us = D.phase_t0_us;
    D.hold = 0;
    if (phase == PH_SETTLE) {
        D.motion_t0_us = D.phase_t0_us; /* SECMO-10: motion starts at SETTLE start */
        D.settle_poll_us = D.phase_t0_us;
    }
    if (names[phase] != NULL) {
        line_scene("SCENE", D.scene, names[phase]);
    }
}

/* R26 S8: min, lower median and max of n samples (all zero for n = 0). */
static void crowd_stats(const uint16_t *src, uint32_t n, uint32_t out[3])
{
    uint16_t v[LB_CROWD_SAMPLES];
    uint32_t i, j;
    out[0] = out[1] = out[2] = 0;
    if (n == 0 || n > LB_CROWD_SAMPLES) {
        return;
    }
    for (i = 0; i < n; i++) {
        uint16_t x = src[i];
        for (j = i; j > 0 && v[j - 1] > x; j--) {
            v[j] = v[j - 1];
        }
        v[j] = x;
    }
    out[0] = v[0];
    out[1] = v[(n - 1) / 2];
    out[2] = v[n - 1];
}

/* R26 S8: one count of entity `type` within LB_CROWD_RADIUS_M of p through a
 * game item set: every Director-computed cell is checked against its native's
 * arg shape before anything is created (handle cells are 0 there; the set is
 * substituted at push); CREATE_ITEMSET(1) must give a handle > 0 (else no
 * count and nothing to destroy); _GET_ENTITIES_NEAR_POINT fills it;
 * GET_ITEMSET_SIZE reads the count (return cell zeroed first, accepted only
 * in 0..LB_CROWD_MAX); DESTROY_ITEMSET always follows a created set, in this
 * same step. Returns the count or -1. */
static int32_t crowd_count(const float p[3], int32_t type)
{
    uint64_t nb[LB_PLAN_K], one[LB_PLAN_K], r[1];
    uint32_t xb, yb, zb;
    int32_t set, n = -1, v;
    int ok;
    memset(nb, 0, sizeof nb);
    memset(one, 0, sizeof one);
    memcpy(&xb, &p[0], 4);
    memcpy(&yb, &p[1], 4);
    memcpy(&zb, &p[2], 4);
    nb[0] = (uint64_t)xb | ((uint64_t)yb << 32); /* v3 world: x | y << 32, then z */
    nb[1] = zb;
    nb[2] = f32cell(LB_CROWD_RADIUS_M);
    nb[3] = 0; /* the item set, substituted below */
    nb[4] = (uint64_t)(uint32_t)type;
    one[0] = 1u; /* CREATE_ITEMSET(true), as Cron in game */
    if (check_cells(LB_DNATIVES[LB_DNI_CROWD_NEAR].args, LB_DNATIVES[LB_DNI_CROWD_NEAR].nargs, nb) != 0 ||
        check_cells(LB_DNATIVES[LB_DNI_CROWD_SET_NEW].args, LB_DNATIVES[LB_DNI_CROWD_SET_NEW].nargs, one) != 0) {
        return -1;
    }
    r[0] = 0;
    if (call(LB_DN_CROWD_SET_NEW, one, LB_DNATIVES[LB_DNI_CROWD_SET_NEW].nargs, r, 1) != LB_OK) {
        return -1;
    }
    set = (int32_t)(uint32_t)r[0];
    if (set <= 0) {
        return -1;
    }
    nb[3] = (uint64_t)(uint32_t)set;
    r[0] = 0;
    (void)call(LB_DN_CROWD_NEAR, nb, LB_DNATIVES[LB_DNI_CROWD_NEAR].nargs, r, 1);
    one[0] = (uint64_t)(uint32_t)set;
    r[0] = 0;
    ok = call(LB_DN_CROWD_SIZE, one, LB_DNATIVES[LB_DNI_CROWD_SIZE].nargs, r, 1) == LB_OK;
    v = (int32_t)(uint32_t)r[0];
    (void)call(LB_DN_CROWD_SET_FREE, one, LB_DNATIVES[LB_DNI_CROWD_SET_FREE].nargs, NULL, 0);
    if (ok && v >= 0 && v <= LB_CROWD_MAX) {
        n = v;
    }
    return n;
}

/* R26 S8: the due half of a crowd sample (peds, then vehicles on the next
 * step); called once per window step after the plan records. */
static void crowd_step(void)
{
    int32_t c;
    if (!D.crowd || D.crowd_due == 0) {
        return;
    }
    if (D.crowd_due == 1) {
        D.crowd_due = 0;
        if (D.crowd_n >= LB_CROWD_SAMPLES) {
            return;
        }
        if (!player_unchanged()) {
            D.crowd_bad++;
            return;
        }
        player_coords(D.crowd_pos);
        if (!fin3(D.crowd_pos) || (D.crowd_pos[0] == 0.0f && D.crowd_pos[1] == 0.0f && D.crowd_pos[2] == 0.0f)) {
            D.crowd_bad++;
            return;
        }
        c = crowd_count(D.crowd_pos, LB_CROWD_TYPE_PEDS);
        if (c < 0) {
            D.crowd_bad++;
            return;
        }
        D.crowd_peds = c;
        D.crowd_due = 2;
        return;
    }
    D.crowd_due = 0;
    if (!player_unchanged()) {
        D.crowd_bad++;
        return;
    }
    c = crowd_count(D.crowd_pos, LB_CROWD_TYPE_VEHICLES);
    if (c < 0) {
        D.crowd_bad++;
        return;
    }
    D.crowd_p[D.crowd_n] = (uint16_t)D.crowd_peds;
    D.crowd_v[D.crowd_n] = (uint16_t)c;
    D.crowd_n++;
}

static void window_open(void)
{
    uint32_t i, last = 0;
    D.frames = 0;
    D.self_steps = D.self_total_us = D.self_max_us = 0;
    memset(D.hist, 0, sizeof D.hist);
    for (i = 0; i < D.plan.count; i++) {
        lb_record r;
        lb_plan_record(&D.plan, i, &r);
        /* SECMO-5: path key times never stretch the window. */
        if (r.kind == LB_PLAN_KIND_ACTION && r.scene == D.scene && r.at_ms > last) {
            last = r.at_ms;
        }
    }
    D.window_ms = LB_WINDOW_MS > last + 1000u ? LB_WINDOW_MS : last + 1000u;
    D.game_ms0 = game_timer();
    D.win_open_us = D.os->qpc_us();
    D.qpc_ms0 = D.win_open_us / 1000u;
    D.clamp_us = 0;
    D.last_readback_us = D.os->qpc_us();
    /* V1-8 (SECMO-21, SECMO-10): the window's motion statistics. */
    D.m_readbacks = 0;
    D.m_dev_max_dm = 0;
    D.m_off_ms = 0;
    D.m_off_t0_us = 0;
    D.m_off = 0;
    D.m_exhausted = 0;
    /* R21 S4a: the window's DRIVE bits; S4b: writes that already ended
     * leave the vehicle undriven: the window is excluded. */
    D.drive_bits = (D.drive && D.drive_halt && !D.probe_done) ? LB_DRIVE_ROUTE : 0u;
    /* R21 player guard: the reference sample at the window open. */
    D.guard_bits = 0;
    D.guard_have = 0;
    D.guard_zmin = 0.0f;
    D.guard_drop = 0.0f;
    player_guard();
    /* R26 S8: the window's crowd samples (the first is due at the first 1 Hz readback). */
    D.crowd_due = 0;
    D.crowd_n = 0;
    D.crowd_bad = 0;
    if (D.have_path || D.have_tick) {
        D.frame0 = frame_count();
    }
    lb_dlog_hold(&D.log, 1);
}

static void window_close(void)
{
    uint32_t game_ms1 = game_timer();
    uint64_t qpc_ms1 = D.os->qpc_us() / 1000u;
    lb_line l;
    int k;
    lb_dlog_hold(&D.log, 0); /* held window lines are flushed before the MEASURE_CLOSE line */
    line_scene("SCENE", D.scene, "MEASURE_CLOSE");
    lb_line_start(&l, now_ms(), "WINDOW");
    lb_line_str(&l, " ");
    lb_line_u64(&l, (uint64_t)D.scene);
    lb_line_kv(&l, "game_ms", (uint32_t)(game_ms1 - D.game_ms0));
    lb_line_kv(&l, "qpc_ms", qpc_ms1 - D.qpc_ms0);
    /* V1-8 (SECMO-13): the absolute QPC ms of MEASURE_OPEN, for the frame-time
     * cut; raw Director log only (the analyzer never serialises it). */
    lb_line_kv(&l, "qpc0_ms", D.qpc_ms0);
    /* 0.1.1: the window's long-frame excess (director.h LB_FRAME_CAP_US),
     * whole ms rounded down, last on the line (an optional field). */
    lb_line_kv(&l, "clamp_ms", D.clamp_us / 1000u);
    lb_dlog_line(&D.log, &l);
    lb_line_start(&l, now_ms(), "SELF");
    lb_line_str(&l, " ");
    lb_line_u64(&l, (uint64_t)D.scene);
    lb_line_kv(&l, "steps", D.self_steps);
    lb_line_kv(&l, "total_us", D.self_total_us);
    lb_line_kv(&l, "max_us", D.self_max_us);
    lb_line_str(&l, " hist=");
    for (k = 0; k < 8; k++) {
        if (k) {
            lb_line_str(&l, ",");
        }
        lb_line_u64(&l, D.hist[k]);
    }
    lb_dlog_line(&D.log, &l);
    /* V1-8 (SECMO-16, -21, -10): one MOTION line per window of a path scene:
     * counts and a capped deviation only, never a pose. */
    if (D.have_path) {
        uint32_t frames = frame_count() - D.frame0;
        lb_line_start(&l, now_ms(), "MOTION");
        lb_line_str(&l, " ");
        lb_line_u64(&l, (uint64_t)D.scene);
        lb_line_kv(&l, "ticks", D.frames);
        lb_line_kv(&l, "frames", frames);
        lb_line_kv(&l, "readbacks", D.m_readbacks);
        lb_line_kv(&l, "dev_max_dm", D.m_dev_max_dm);
        lb_line_kv(&l, "off_ms", D.m_off_ms > 0xFFFFFFFFull ? 0xFFFFFFFFull : D.m_off_ms);
        lb_line_kv(&l, "exhausted", (uint64_t)(D.m_exhausted != 0));
        lb_dlog_line(&D.log, &l);
    }
    /* MO-3 (SECMO3-8, -13): one DENSITY line per window of a scene with
     * every-frame records: window ticks, the GET_FRAME_COUNT delta and the
     * frames without a tick (integers only; counts are not measured). */
    if (D.have_tick) {
        uint32_t frames = frame_count() - D.frame0;
        lb_line_start(&l, now_ms(), "DENSITY");
        lb_line_str(&l, " ");
        lb_line_u64(&l, (uint64_t)D.scene);
        lb_line_kv(&l, "ticks", D.frames);
        lb_line_kv(&l, "frames", frames);
        lb_line_kv(&l, "missed", frames > D.frames ? frames - D.frames : 0u);
        lb_dlog_line(&D.log, &l);
    }
    /* R21 S4a (SECDR-11): one DRIVE <s> <u> per window of a seated scene
     * (integers only: the bit set of the Director's own checks). */
    /* R21 player guard: one PLAYER <s> <u> per window (integers only). */
    if (allowed(LB_DN_PLAYER_DEAD)) {
        lb_line_start(&l, now_ms(), "PLAYER");
        lb_line_str(&l, " ");
        lb_line_u64(&l, (uint64_t)D.scene);
        lb_line_str(&l, " ");
        lb_line_u64(&l, D.guard_bits);
        /* z diagnostics (integers, decimetres): the window-open z and the
         * window's lowest z, both +10000 so they never go negative, and the
         * largest drop between two consecutive samples. Omitted when no
         * position was ever read. */
        if (D.guard_have) {
            lb_line_kv(&l, "z0", guard_dm(D.guard_z0, 1));
            lb_line_kv(&l, "zmin", guard_dm(D.guard_zmin, 1));
            lb_line_kv(&l, "drop", guard_dm(D.guard_drop, 0));
        }
        lb_dlog_line(&D.log, &l);
    }
    /* G1-G3: one COMBAT line per window of the combat scene (integers only):
     * shots fired and skipped, blasts issued and skipped, and the spawned
     * vehicles that still read as existing (DOES_ENTITY_EXIST == 1) of those
     * spawned: the scene's entity-count readback. */
    if (D.combat) {
        uint32_t k2, alive = 0;
        uint64_t keep0 = D.veh[0], keep1 = D.veh[1];
        if (allowed(LB_DN_VEH_EXISTS)) {
            for (k2 = 0; k2 < D.nveh; k2++) {
                D.veh[0] = D.vehs[k2][0];
                D.veh[1] = D.vehs[k2][1];
                alive += (uint32_t)veh_exists_strict();
            }
            D.veh[0] = keep0;
            D.veh[1] = keep1;
        }
        lb_line_start(&l, now_ms(), "COMBAT");
        lb_line_str(&l, " ");
        lb_line_u64(&l, (uint64_t)D.scene);
        lb_line_kv(&l, "shots", D.shots);
        lb_line_kv(&l, "shot_skips", D.shot_skips);
        lb_line_kv(&l, "blasts", D.blasts);
        lb_line_kv(&l, "blast_skips", D.blast_skips);
        lb_line_kv(&l, "cars", D.nveh);
        lb_line_kv(&l, "cars_alive", alive);
        lb_dlog_line(&D.log, &l);
    }
    /* R26 S8: one CROWD line per window of a crowd scene (counts only). */
    if (D.crowd) {
        uint32_t st[3], m[2][3];
        uint32_t k3;
        for (k3 = 0; k3 < 2; k3++) {
            const uint16_t *src = k3 == 0 ? D.crowd_p : D.crowd_v;
            crowd_stats(src, D.crowd_n, st);
            m[k3][0] = st[0];
            m[k3][1] = st[1];
            m[k3][2] = st[2];
        }
        lb_line_start(&l, now_ms(), "CROWD");
        lb_line_str(&l, " ");
        lb_line_u64(&l, (uint64_t)D.scene);
        for (k3 = 0; k3 < 2; k3++) {
            lb_line_str(&l, k3 == 0 ? " peds=" : " vehicles=");
            lb_line_u64(&l, m[k3][0]);
            lb_line_str(&l, "/");
            lb_line_u64(&l, m[k3][1]);
            lb_line_str(&l, "/");
            lb_line_u64(&l, m[k3][2]);
        }
        lb_line_kv(&l, "samples", D.crowd_n);
        lb_line_kv(&l, "bad", D.crowd_bad);
        lb_dlog_line(&D.log, &l);
    }
    if (D.seat_ok) {
        lb_line_start(&l, now_ms(), "DRIVE");
        lb_line_str(&l, " ");
        lb_line_u64(&l, (uint64_t)D.scene);
        lb_line_str(&l, " ");
        lb_line_u64(&l, D.drive_bits);
        lb_dlog_line(&D.log, &l);
    }
}

/* R21 player guard: one check (window open and 1 Hz in the window). A
 * changed player is dead (no native on the old handle); a faulted health
 * readback reads 0 (fails closed); a zero or non-finite position skips the
 * fall check (the ViceHook fault scan covers faults). */
static void player_guard(void)
{
    uint64_t a[2], r[1];
    float p[3];
    if (!allowed(LB_DN_PLAYER_DEAD)) {
        return;
    }
    if (!player_unchanged()) {
        D.guard_bits |= LB_PLAYER_DEAD;
        return;
    }
    a[0] = D.player[0];
    a[1] = D.player[1];
    r[0] = 0;
    if (call(LB_DN_PLAYER_DEAD, a, LB_DNATIVES[LB_DNI_PLAYER_DEAD].nargs, r, 1) == LB_OK && (uint32_t)r[0] == 1u) {
        D.guard_bits |= LB_PLAYER_DEAD;
    }
    r[0] = 0;
    if (call(LB_DN_PLAYER_HEALTH, a, LB_DNATIVES[LB_DNI_PLAYER_HEALTH].nargs, r, 1) != LB_OK || (int32_t)(uint32_t)r[0] <= 0) {
        D.guard_bits |= LB_PLAYER_HEALTH0;
    }
    r[0] = 0;
    if (call(LB_DN_PLAYER_WATER, a, LB_DNATIVES[LB_DNI_PLAYER_WATER].nargs, r, 1) == LB_OK && (uint32_t)r[0] == 1u) {
        D.guard_bits |= LB_PLAYER_WATER;
    }
    player_coords(p);
    if (!fin3(p) || (p[0] == 0.0f && p[1] == 0.0f && p[2] == 0.0f)) {
        return;
    }
    if (!D.guard_have) {
        D.guard_have = 1;
        D.guard_z0 = p[2];
        D.guard_zmin = p[2];
        D.guard_drop = 0.0f;
    } else if (p[2] < ((D.seat_ok || D.combat) ? D.guard_zprev : D.guard_z0) - LB_GUARD_FALL_M) {
        D.guard_bits |= LB_PLAYER_FALL;
    }
    if (D.guard_have) {
        if (p[2] < D.guard_zmin) {
            D.guard_zmin = p[2];
        }
        if (D.guard_zprev - p[2] > D.guard_drop) {
            D.guard_drop = D.guard_zprev - p[2];
        }
    }
    D.guard_zprev = p[2];
}

/* R21 S4a (SECDR-2, -9; SECST-6): the 1 Hz seat checks in a window: the
 * player still seated and the vehicle still there (positive readbacks; a
 * miss sets DRIVE_SEAT / DRIVE_VEHICLE), and (with the wanted cap in the call
 * set) GET_PLAYER_WANTED_LEVEL > 0 sets DRIVE_WANTED. */
static void seat_check(void)
{
    if (!player_unchanged()) {
        D.drive_bits |= LB_DRIVE_DEATH | LB_DRIVE_SEAT;
        return;
    }
    if (!veh_exists_strict()) {
        D.drive_bits |= LB_DRIVE_VEHICLE;
    }
    if (!veh_in_is(1u)) {
        D.drive_bits |= LB_DRIVE_SEAT;
    }
    if (allowed(LB_DN_WANTED_LEVEL)) {
        uint64_t a[2], r[1] = {0};
        a[0] = D.player[0];
        a[1] = D.player[1];
        if (call(LB_DN_WANTED_LEVEL, a, LB_DNATIVES[LB_DNI_WANTED_LEVEL].nargs, r, 1) != LB_OK || (int32_t)(uint32_t)r[0] != 0) {
            D.drive_bits |= LB_DRIVE_WANTED;
        }
    }
}

static int measure_step(void)
{
    uint32_t i;
    uint64_t now = D.os->qpc_us();
    uint64_t el = (now - D.phase_t0_us) / 1000u;
    int c;
    D.frames++;
    /* V1-8 (SECMO-6): a path scene's 1 Hz host checks come before any native
     * of the tick; MO-3 (SECMO3-4): so do an every-frame scene's. */
    if ((D.have_path || D.have_tick) && now - D.poll_us >= (uint64_t)LB_POLL_MS * 1000u) {
        D.poll_us = now;
        c = host_poll();
        if (c != 0) {
            return c;
        }
    }
    for (i = 0; i < D.plan.count; i++) {
        lb_record r;
        int due;
        lb_plan_record(&D.plan, i, &r);
        /* SECMO-5: path records never run as one-shot or per-frame records. */
        if (r.kind != LB_PLAN_KIND_ACTION || r.scene != D.scene) {
            continue;
        }
        if (r.every_frames == 1) {
            due = 1;
        } else if (D.issued[i]) {
            continue;
        } else if (r.at_frame == 0 && r.at_ms == 0) {
            /* MO-3 (SECMO3-6): a one-shot not issued in its phase is never
             * issued in a window: the run stops (INTERNAL). */
            return LB_D_INTERNAL;
        } else {
            due = (r.at_frame != 0 && D.frames >= r.at_frame) || (r.at_ms != 0 && el >= r.at_ms);
        }
        if (!due) {
            continue;
        }
        if (r.every_frames == 0) {
            D.issued[i] = 1;
        }
        c = issue(&r);
        if (c != 0) {
            return c;
        }
    }
    /* R26 S8: a due crowd count runs on its own step (never the readback's). */
    if (D.crowd_due != 0) {
        crowd_step();
    } else if ((D.os->qpc_us() - D.last_readback_us) >= 1000000u) {
        /* Readback at 1 Hz (not logged inside the window). */
        D.last_readback_us = D.os->qpc_us();
        D.crowd_due = D.crowd ? 1 : 0;
        (void)coords_near(LB_ARRIVE_RADIUS_M);
        if (D.have_path) {
            readback_deviation(D.last_readback_us);
        }
        if (D.seat_ok) {
            seat_check();
        }
        player_guard(); /* R21 */
    }
    /* V1-8 MO-1b: the pose of path time (now - SETTLE start), every tick. */
    if (D.have_path) {
        c = motion_push(now - D.motion_t0_us, D.path.focus == 1u);
        if (c != 0) {
            return c;
        }
    }
    /* R21 S4b: the drive in the window (never a skip here). */
    c = drive_step(now);
    if (c != 0 && c != LB_DRIVE_SKIPPED) {
        return c;
    }
    if (D.phase != PH_MEASURE) {
        return 0; /* H2: the window was closed early by a blocked drive */
    }
    if (el >= D.window_ms) {
        window_close();
        enter(PH_TEARDOWN);
    }
    return 0;
}

/* FIX-8: one STALL line (held inside a measure window like every line). */
static void stall_line(uint64_t gap_ms)
{
    lb_line l;
    lb_line_start(&l, now_ms(), "STALL");
    lb_line_str(&l, " ");
    lb_line_u64(&l, (uint64_t)(D.scene < 0 ? 0 : D.scene));
    lb_line_str(&l, " ");
    lb_line_u64(&l, gap_ms);
    lb_dlog_line(&D.log, &l);
}

/* R20 S3a (SECST-2, -10): SPAWN_UNRESOLVED: a SKIP line, teardown, then END
 * (the launch ends; the spawn scene is the last one anyway). */
static void spawn_skip(void)
{
    line_scene("SKIP", D.scene, "SPAWN_UNRESOLVED");
    D.end_run = 1;
    enter(PH_TEARDOWN);
}

/* The player's live position (GET_ENTITY_COORDS, ViceHook Vector3 cells). */
static void player_coords(float p[3])
{
    uint64_t args[3], v[2] = {0, 0};
    args[0] = D.player[0];
    args[1] = D.player[1];
    args[2] = 0;
    call(LB_DN_ENTITY_COORDS, args, LB_DNATIVES[LB_DNI_ENTITY_COORDS].nargs, v, 2);
    p[0] = cellf((uint32_t)v[0]);
    p[1] = cellf((uint32_t)(v[0] >> 32));
    p[2] = cellf((uint32_t)v[1]);
}

#define LB_SPAWN_SKIPPED (-1)

/* R20 S3a (SECST-1, -2, -4, -10, -11): the scene's one vehicle spawn, at STAGE
 * after the clear and the cap, before the camera. One SCENE <s> SPAWN line;
 * the host checks (arm event, expiry); the hook's spawn entry; every record
 * cell again; the player unchanged since GATE; the player's live position
 * LB_SPAWN_MIN_M..LB_SPAWN_MAX_M m from the pose (else SKIP SPAWN_UNRESOLVED,
 * no call); the run-time spawn budget; the SPAWN_GATE marker; then the one
 * blocking spawn_vehicle call. A vehicle that came back (non-zero, not the
 * player) is kept for teardown before anything else is checked; the block is
 * one STALL line; the host checks again; no vehicle -> SKIP SPAWN_UNRESOLVED.
 * Returns 0 (go on), LB_SPAWN_SKIPPED (teardown entered) or a stop code. */
/* G2: one spawn call for record r (the hook entry, every record cell again,
 * the proven key, the player unchanged since GATE, the live distance band,
 * the budget, the gate line, the blocking call). *got = 1 when a vehicle came
 * back (kept in vehs; the first also in veh). Returns 0 or a stop code; a
 * distance outside the band is no call and *got = 0. */
static int spawn_call(const lb_record *r, int *got)
{
    const lb_native_t *e = &LB_NATIVES[LB_IDX_SPAWN_VEHICLE];
    const lb_list_t *list;
    uint32_t i, idx;
    int rc;
    float pos[3], hd, p[3], d2 = 0.0f, lo2, hi2;
    uint64_t out[2] = {0, 0}, key, t0, t1, gap;
    *got = 0;
    if (!hook_can_spawn()) {
        return LB_D_SPAWN_DISABLED;
    }
    /* The generated layout: model, bool, v3 world (2 cells), rad. */
    if (e->nargs != 5u || e->args[0].type != LB_ARG_MODEL || e->args[2].type != LB_ARG_V3_XY || e->args[3].type != LB_ARG_V3_Z || e->args[4].type != LB_ARG_RAD || e->args[2].a != (int32_t)LB_V3_WORLD) {
        return LB_D_INTERNAL;
    }
    if (check_cells(e->args, e->nargs, r->cells) != 0) {
        return LB_PLAN_E_ARG_DOMAIN;
    }
    list = &LB_LISTS[e->args[0].a];
    idx = (uint32_t)r->cells[0];
    key = list->keys[idx];
    /* SECST-10: a proven model key only (the compiler's rule, again). */
    if (key == 0 || list->key_proofs[idx] != LB_PROOF_IN_GAME) {
        return LB_D_SPAWN_DISABLED;
    }
    if (!player_unchanged()) {
        return LB_D_ZERO_HANDLE;
    }
    pos[0] = cellf((uint32_t)r->cells[2]);
    pos[1] = cellf((uint32_t)(r->cells[2] >> 32));
    pos[2] = cellf((uint32_t)r->cells[3]);
    hd = cellf((uint32_t)r->cells[4]);
    player_coords(p);
    for (i = 0; i < 3; i++) {
        d2 += (p[i] - pos[i]) * (p[i] - pos[i]);
    }
    lo2 = (float)LB_SPAWN_MIN_M * (float)LB_SPAWN_MIN_M;
    hi2 = (float)LB_SPAWN_MAX_M * (float)LB_SPAWN_MAX_M;
    if (!(d2 >= lo2 && d2 <= hi2)) {
        return 0; /* NaN, too near or too far: no spawn call */
    }
    if (lb_rt_admit(&D.rt, LB_BUDGET_SPAWN, game_timer(), D.step_id) != 0) {
        return LB_D_EFFECT_BUDGET_RT;
    }
    spawn_gate_line();
    t0 = D.os->qpc_us();
    rc = D.hook->spawn_vehicle(key, pos, hd, out);
    t1 = D.os->qpc_us();
    if (rc == LB_OK && (out[0] != 0 || out[1] != 0) && !(out[0] == D.player[0] && out[1] == D.player[1]) && D.nveh < LB_SPAWNS_MAX) {
        D.vehs[D.nveh][0] = out[0];
        D.vehs[D.nveh][1] = out[1];
        if (D.nveh == 0) {
            D.veh[0] = out[0];
            D.veh[1] = out[1];
            D.veh_live = 1;
            D.veh_next = 1;
            D.hd = wrap_pi(hd); /* R21 S4b: the controller's first heading */
        }
        D.nveh++;
        *got = 1;
    }
    /* SECST-2: the blocking call is one STALL line (when over LB_GAP_MS), not a
     * lost thread at the next step. */
    gap = (t1 - t0) / 1000u;
    D.prev_step_us = t1;
    if (gap > (uint64_t)LB_GAP_MS) {
        stall_line(gap);
    }
    return host_poll();
}

/* G2: the index of the scene's next spawn record not yet issued, or -1. */
static int32_t spawn_next(void)
{
    uint32_t i;
    for (i = 0; i < D.plan.count; i++) {
        lb_record r;
        lb_plan_record(&D.plan, i, &r);
        if (r.kind == LB_PLAN_KIND_ACTION && (int32_t)r.scene == D.scene && r.index == LB_IDX_SPAWN_VEHICLE && !D.issued[i]) {
            return (int32_t)i;
        }
    }
    return -1;
}

static int spawn_stage(void)
{
    lb_record r;
    int32_t ri = spawn_next();
    int c, got = 0;
    if (ri < 0) {
        return 0;
    }
    D.issued[ri] = 1;
    lb_plan_record(&D.plan, (uint32_t)ri, &r);
    line_scene("SCENE", D.scene, "SPAWN");
    c = host_poll();
    if (c != 0) {
        return c;
    }
    c = spawn_call(&r, &got);
    if (c != 0) {
        return c;
    }
    if (!got) {
        spawn_skip();
        return LB_SPAWN_SKIPPED;
    }
    return 0;
}

/* G2: in SETTLE, the scene's further spawns, one per step once the run-time
 * spawn gap (LB_BUDGET_SPAWN_GAP_MS of game time) has passed since the last;
 * a further spawn with no vehicle back is no skip (the scene goes on with the
 * vehicles it has). Without a first vehicle none is tried. Returns 0 or a stop
 * code. */
static int spawn_more(void)
{
    lb_record r;
    int32_t ri = spawn_next();
    int got = 0;
    if (ri < 0) {
        return 0;
    }
    if (!D.veh_live) {
        D.issued[ri] = 1;
        return 0;
    }
    if (D.rt.have_spawn && (uint32_t)(game_timer() - D.rt.last_spawn) < LB_BUDGET_SPAWN_GAP_MS) {
        return 0;
    }
    D.issued[ri] = 1;
    lb_plan_record(&D.plan, (uint32_t)ri, &r);
    return spawn_call(&r, &got);
}

/* G2: at the settle's end every spawn still pending is dropped (marked
 * issued, never called): a spawn record is never issued in a window. */
static void spawn_drop(void)
{
    int32_t ri;
    while ((ri = spawn_next()) >= 0) {
        D.issued[ri] = 1;
    }
}

/* The camera records of STAGE (or after the seat), then READY or SETTLE. */
static int stage_camera(void)
{
    int c;
    enter(PH_CAMERA);
    c = issue_stage(f_camera);
    if (c == 0 && D.have_path) {
        /* V1-8 (SECMO-5): the initial pose from the evaluator at t = 0
         * (no focus before the readiness gate), then READY (SECMO-7). */
        c = motion_push(0, 0);
        if (c == 0) {
            enter(PH_READY);
        }
    } else if (c == 0) {
        enter(PH_SETTLE);
        c = reassert_world(); /* SECMO3-5 */
    }
    return c;
}

/* ------------------------------------------------- R21 S4b/S5/S6 drive */

/* Deterministic float helpers (no CRT math in the Director). */
static int fin3(const float p[3]) { return lb_f32_finite(p[0]) && lb_f32_finite(p[1]) && lb_f32_finite(p[2]); }

static float dist2(const float a[3], const float b[3])
{
    float x = a[0] - b[0], y = a[1] - b[1], z = a[2] - b[2];
    return x * x + y * y + z * z;
}

/* G1: the squared 3D distance from p to the segment a..b (a point when a ==
 * b). NaN in, NaN out (the callers' ">=" then fails closed). */
static float seg3_dist2(const float p[3], const float a[3], const float b[3])
{
    float ab[3], ap[3], q[3], l2, t;
    int k;
    for (k = 0; k < 3; k++) {
        ab[k] = b[k] - a[k];
        ap[k] = p[k] - a[k];
    }
    l2 = ab[0] * ab[0] + ab[1] * ab[1] + ab[2] * ab[2];
    t = l2 > 0.0f ? (ap[0] * ab[0] + ap[1] * ab[1] + ap[2] * ab[2]) / l2 : 0.0f;
    t = t < 0.0f ? 0.0f : (t > 1.0f ? 1.0f : t);
    for (k = 0; k < 3; k++) {
        q[k] = a[k] + ab[k] * t;
    }
    return dist2(p, q);
}

/* 1 / sqrt(x) for x >= 1 (the callers guarantee it): three Newton steps. */
static float inv_sqrt(float x)
{
    uint32_t i;
    float y;
    memcpy(&i, &x, 4);
    i = 0x5F3759DFu - (i >> 1);
    memcpy(&y, &i, 4);
    y = y * (1.5f - 0.5f * x * y * y);
    y = y * (1.5f - 0.5f * x * y * y);
    y = y * (1.5f - 0.5f * x * y * y);
    return y;
}

#define LB_PI 3.14159265f

/* atan2(y, x), max error about 0.0015 rad; 0 for (0, 0). */
static float atan2_approx(float y, float x)
{
    float ax = x < 0.0f ? -x : x, ay = y < 0.0f ? -y : y, mx = ax > ay ? ax : ay, mn = ax > ay ? ay : ax, a, sq, r;
    if (!(mx > 0.0f)) {
        return 0.0f;
    }
    a = mn / mx;
    sq = a * a;
    r = ((-0.0464964749f * sq + 0.15931422f) * sq - 0.327622764f) * sq * a + a;
    if (ay > ax) {
        r = 1.57079637f - r;
    }
    if (x < 0.0f) {
        r = LB_PI - r;
    }
    return y < 0.0f ? -r : r;
}

/* An angle into (-pi, pi] (inputs are within a few turns). */
static float wrap_pi(float a)
{
    int k;
    for (k = 0; k < 8 && a > LB_PI; k++) {
        a -= 2.0f * LB_PI;
    }
    for (k = 0; k < 8 && a <= -LB_PI; k++) {
        a += 2.0f * LB_PI;
    }
    return a;
}

static float clampf(float v, float lim) { return v > lim ? lim : (v < -lim ? -lim : v); }

/* GET_ENTITY_COORDS(vehicle, 0): 1 for a clean call with a finite, non-zero
 * pose (SECDR-2: a faulted readback is all zero, never a pose). */
static int veh_pose(float p[3])
{
    uint64_t a[3], v[2] = {0, 0};
    a[0] = D.veh[0];
    a[1] = D.veh[1];
    a[2] = 0;
    if ((D.veh[0] == 0 && D.veh[1] == 0) || call(LB_DN_VEH_COORDS, a, LB_DNATIVES[LB_DNI_VEH_COORDS].nargs, v, 2) != LB_OK) {
        return 0;
    }
    p[0] = cellf((uint32_t)v[0]);
    p[1] = cellf((uint32_t)(v[0] >> 32));
    p[2] = cellf((uint32_t)v[1]);
    return fin3(p) && !(p[0] == 0.0f && p[1] == 0.0f && p[2] == 0.0f);
}

/* Route point j of candidate k: position and target speed (decoder-checked cells). */
static void dp_get(uint32_t k, uint32_t j, float p[3], float *speed)
{
    lb_record r;
    lb_plan_record(&D.plan, D.dp[D.cand_lo[k] + j], &r);
    p[0] = cellf((uint32_t)r.cells[0]);
    p[1] = cellf((uint32_t)(r.cells[0] >> 32));
    p[2] = cellf((uint32_t)r.cells[1]);
    *speed = cellf((uint32_t)r.cells[2]);
}

/* At GATE: the scene's route points (never issued: marked issued here),
 * grouped by candidate in plan order (0, 1, ... contiguous). 0, or INTERNAL
 * for any other layout. */
static int drive_scan(void)
{
    uint32_t i;
    D.ndp = 0;
    D.ncand = 0;
    D.drive = D.drive_halt = D.drive_wrote = D.veh_frozen = 0;
    D.veh_mode = 0;
    memset(D.route_done, 0, sizeof D.route_done);
    memset(D.route_code, 0, sizeof D.route_code);
    for (i = 0; i < D.plan.count; i++) {
        lb_record r;
        uint32_t k;
        lb_plan_record(&D.plan, i, &r);
        if (r.kind != LB_PLAN_KIND_ACTION || (int32_t)r.scene != D.scene || r.index != LB_IDX_DRIVE_POINT) {
            continue;
        }
        k = (uint32_t)r.cells[3];
        if (D.ndp >= LB_DRIVE_POINTS_MAX || k >= LB_DRIVE_CAND_MAX) {
            return LB_D_INTERNAL;
        }
        if (D.ncand == 0 || k != D.ncand - 1u) {
            if (k != D.ncand) {
                return LB_D_INTERNAL; /* candidates in order, each contiguous */
            }
            D.cand_lo[k] = D.ndp;
            D.cand_n[k] = 0;
            D.ncand++;
        }
        D.cand_n[k]++;
        D.dp[D.ndp++] = (uint16_t)i;
        D.issued[i] = 1;
    }
    for (i = 0; i < D.ncand; i++) {
        if (D.cand_n[i] < 2u) {
            return LB_D_INTERNAL;
        }
    }
    return 0;
}

/* One ROUTE <s> <k> <code> line (integers only), once per candidate. */
static void route_line(uint32_t k, uint32_t code)
{
    lb_line l;
    if (k >= D.ncand || D.route_done[k]) {
        return;
    }
    D.route_done[k] = 1;
    D.route_code[k] = (uint8_t)code;
    lb_line_start(&l, now_ms(), "ROUTE");
    lb_line_str(&l, " ");
    lb_line_u64(&l, (uint64_t)D.scene);
    lb_line_str(&l, " ");
    lb_line_u64(&l, k);
    lb_line_str(&l, " ");
    lb_line_u64(&l, code);
    lb_dlog_line(&D.log, &l);
}

/* At teardown: every candidate without a line gets one (drive mode: the
 * active one was driven without a block, OK; probe mode: UNFINISHED; any
 * later one UNTRIED). Only for a scene whose seat was confirmed. */
static void route_close(void)
{
    uint32_t k;
    if (!D.drive) {
        return;
    }
    for (k = 0; k < D.ncand; k++) {
        if (k < D.cand) {
            route_line(k, LB_ROUTE_UNFINISHED); /* never: earlier candidates have their line */
        } else if (k == D.cand) {
            route_line(k, D.veh_mode == 1 ? LB_ROUTE_OK : LB_ROUTE_UNFINISHED);
        } else {
            route_line(k, LB_ROUTE_UNTRIED);
        }
    }
    D.drive = 0;
}

static int cand_is_loop(uint32_t k)
{
    float a[3], b[3], s;
    dp_get(k, 0, a, &s);
    dp_get(k, D.cand_n[k] - 1u, b, &s);
    return dist2(a, b) <= LB_DRIVE_LOOP_M * LB_DRIVE_LOOP_M;
}

static void drive_reset_checks(uint64_t now)
{
    D.have_pose = 0;
    D.stuck_n = 0;
    D.stuck_t0_us = now;
    D.dev_on = 0;
    D.drive_us = now; /* no catch-up: the next batch LB_DRIVE_WRITE_MS later */
}

/* Writes end for the scene (no catch-up, no restart). */
static void drive_halt(void) { D.drive_halt = 1; }

/* Start candidate k at its first point. */
static void cand_start(uint32_t k)
{
    D.cand = k;
    D.idx = 0;
    D.dir = 1;
    D.retrace = 0;
    D.loop = cand_is_loop(k);
    D.stuck_n = 0;
    D.dev_on = 0;
}

/* Back over the points passed to the candidate's first point, then the next
 * candidate (they all start near the spawn point; the compiler's rule). */
static void begin_retrace(void)
{
    if (D.loop) {
        cand_start(D.cand + 1u); /* a loop's first point is near its end */
        return;
    }
    D.retrace = 1;
    D.dir = -1;
    if (D.idx > 0) {
        D.idx--;
    }
    D.stuck_n = 0;
    D.dev_on = 0;
}

/* A block of the active candidate: its code, then the next candidate;
 * 1 when none is left (or the way back is blocked too): all blocked. */
static int route_block(uint32_t code)
{
    D.drive_bits |= code == LB_ROUTE_STUCK ? LB_DRIVE_STUCK : LB_DRIVE_ROUTE;
    if (D.retrace) {
        return 1;
    }
    route_line(D.cand, code);
    if (D.cand + 1u >= D.ncand) {
        return 1;
    }
    begin_retrace();
    return 0;
}

/* The target point was reached: the next one (laps, out-and-back, the way
 * back, the next candidate, or the probe's end). */
static void route_advance(void)
{
    uint32_t n = D.cand_n[D.cand];
    if (D.retrace) {
        if (D.idx == 0) {
            cand_start(D.cand + 1u);
        } else {
            D.idx--;
        }
        return;
    }
    if (D.dir > 0) {
        if (D.idx + 1u < n) {
            D.idx++;
            return;
        }
        if (D.veh_mode == 2) {
            /* R21 S6: the probe reached the candidate's end. */
            route_line(D.cand, LB_ROUTE_OK);
            if (D.cand + 1u < D.ncand) {
                begin_retrace();
            } else {
                D.probe_done = 1;
            }
            return;
        }
        if (D.loop) {
            D.idx = 0;
        } else {
            D.dir = -1;
            D.idx = n - 2u;
        }
        return;
    }
    if (D.idx > 0) {
        D.idx--;
    } else {
        D.dir = 1;
        D.idx = 1;
    }
}

/* All candidates blocked before the window: SKIP <s> ROUTE_BLOCKED, the
 * teardown (stop, unseat, delete), END. Inside a window: writes end and the
 * window is excluded (DRIVE bits); it closes on time. */
static int route_all_blocked(void)
{
    drive_halt();
    D.drive_bits |= LB_DRIVE_ROUTE;
    if (D.phase == PH_MEASURE) {
        /* H2: a blocked drive in the window ends the scene cleanly: the window
         * closes early (excluded by its DRIVE bits), then the teardown. */
        window_close();
        enter(PH_TEARDOWN);
        return LB_DRIVE_SKIPPED;
    }
    route_close();
    line_scene("SKIP", D.scene, "ROUTE_BLOCKED");
    D.end_run = 1;
    enter(PH_TEARDOWN);
    return LB_DRIVE_SKIPPED;
}

/* Squared xy distance from p to the segment a-b. */
static float seg_dist2(const float p[3], const float a[3], const float b[3])
{
    float ux = b[0] - a[0], uy = b[1] - a[1], l2 = ux * ux + uy * uy, t = 0.0f, cx, cy;
    if (l2 > 0.0f) {
        t = ((p[0] - a[0]) * ux + (p[1] - a[1]) * uy) / l2;
        t = t < 0.0f ? 0.0f : (t > 1.0f ? 1.0f : t);
    }
    cx = a[0] + t * ux - p[0];
    cy = a[1] + t * uy - p[1];
    return cx * cx + cy * cy;
}

/* H1: the route point after the target without moving along the route
 * (the cases route_advance takes inside the candidate; 0 at a candidate's
 * probe end or the way back's first point: the aim stays on the target). */
static int drive_peek(float p[3], float *speed)
{
    uint32_t n = D.cand_n[D.cand], j;
    if (D.retrace) {
        if (D.idx == 0) {
            return 0;
        }
        j = D.idx - 1u;
    } else if (D.dir > 0) {
        if (D.idx + 1u < n) {
            j = D.idx + 1u;
        } else if (D.veh_mode == 2) {
            return 0;
        } else {
            j = D.loop ? 0u : n - 2u;
        }
    } else {
        j = D.idx > 0 ? D.idx - 1u : 1u;
    }
    if (j >= n) {
        return 0;
    }
    dp_get(D.cand, j, p, speed);
    return fin3(p) && lb_f32_finite(*speed);
}

/* One write batch (SECST-4/-5, SECDR-2, -8), at most every
 * LB_DRIVE_WRITE_MS in SETTLE and MEASURE: the positive checks (player
 * unchanged, vehicle exists, player seated: any miss ends the writes), the
 * vehicle pose (zero, non-finite or a jump: a forced move, the route is
 * blocked and writes end), the 1 Hz wanted level, progress and deviation
 * checks, the target, then (H1) SET_ENTITY_HEADING when the turn needs it
 * and SET_VEHICLE_FORWARD_SPEED on the vehicle with every cell checked first. 0, LB_DRIVE_SKIPPED or a stop code. */
static int drive_step(uint64_t now)
{
    float p[3], t[3], a[3], spd, dx, dy, d2, want, delta, hd, step, err, sw;
    uint64_t cv[LB_PLAN_K], ch[LB_PLAN_K];
    uint32_t guard;
    int hd_write;
    if (!D.drive || D.drive_halt || now - D.drive_us < (uint64_t)LB_DRIVE_WRITE_MS * 1000u) {
        return 0;
    }
    D.drive_us = now;
    D.drive_batches++;
    if (!player_unchanged()) {
        D.drive_bits |= LB_DRIVE_DEATH | LB_DRIVE_SEAT;
        route_line(D.cand, LB_ROUTE_LOST);
        drive_halt();
        return 0;
    }
    if (!veh_exists_strict() || !veh_in_is(1u)) {
        D.drive_bits |= veh_exists_strict() ? LB_DRIVE_SEAT : LB_DRIVE_VEHICLE;
        route_line(D.cand, LB_ROUTE_LOST);
        drive_halt();
        return 0;
    }
    if (!veh_pose(p) || (D.have_pose && dist2(p, D.pose) > LB_DRIVE_JUMP_M * LB_DRIVE_JUMP_M)) {
        /* SECDR-2: a forced move (cutscene, story teleport) or a fault. */
        if (!D.retrace) {
            route_line(D.cand, LB_ROUTE_JUMP);
        }
        return route_all_blocked();
    }
    /* D6 (run-6 review: the car twerked uphill on a bridge): the grade from
     * this batch's move (|dz| over the horizontal distance, no pitch read).
     * SET_ENTITY_HEADING levels pitch and roll, so on a grade the heading is
     * written only for a real turn and less often, and the speed is lower. */
    if (D.have_pose) {
        float mx = p[0] - D.pose[0], my = p[1] - D.pose[1], mz = p[2] - D.pose[2], m2 = mx * mx + my * my;
        if (m2 >= LB_DRIVE_SLOPE_MIN_M * LB_DRIVE_SLOPE_MIN_M) {
            float g = (mz < 0.0f ? -mz : mz) * inv_sqrt(m2);
            D.slope_hold = !(g <= LB_DRIVE_SLOPE_GRADE) ? LB_DRIVE_SLOPE_HOLD : (D.slope_hold > 0u ? D.slope_hold - 1u : 0u);
        }
    }
    D.pose_us = now;
    memcpy(D.pose, p, sizeof D.pose);
    if (!D.have_pose) {
        D.have_pose = 1;
        memcpy(D.stuck_ref, p, sizeof D.stuck_ref);
        D.stuck_t0_us = now;
    }
    /* SECST-6: the wanted level at 1 Hz (with the cap in the call set). */
    if (allowed(LB_DN_WANTED_LEVEL) && D.drive_batches % 5u == 0u) {
        uint64_t w[2], r[1] = {0};
        w[0] = D.player[0];
        w[1] = D.player[1];
        if (call(LB_DN_WANTED_LEVEL, w, LB_DNATIVES[LB_DNI_WANTED_LEVEL].nargs, r, 1) != LB_OK || (int32_t)(uint32_t)r[0] != 0) {
            D.drive_bits |= LB_DRIVE_WANTED;
            if (route_block(LB_ROUTE_WANTED)) {
                return route_all_blocked();
            }
        }
    }
    if (D.probe_done) {
        /* R21 S6: every candidate probed: one zero velocity, then no writes. */
        memset(cv, 0, sizeof cv);
        if (check_cells(LB_DNATIVES[LB_DNI_VEH_VELOCITY].args, LB_DNATIVES[LB_DNI_VEH_VELOCITY].nargs, cv) == 0) {
            cv[0] = D.veh[0];
            cv[1] = D.veh[1];
            D.drive_wrote = 1;
            call(LB_DN_VEH_VELOCITY, cv, LB_DNATIVES[LB_DNI_VEH_VELOCITY].nargs, NULL, 0);
        }
        drive_halt();
        return 0;
    }
    /* SECST-7: progress (stuck) every LB_DRIVE_STUCK_MS. */
    if (now - D.stuck_t0_us >= (uint64_t)LB_DRIVE_STUCK_MS * 1000u) {
        D.stuck_n = dist2(p, D.stuck_ref) < LB_DRIVE_STUCK_M * LB_DRIVE_STUCK_M ? D.stuck_n + 1u : 0u;
        memcpy(D.stuck_ref, p, sizeof D.stuck_ref);
        D.stuck_t0_us = now;
        if (D.stuck_n >= LB_DRIVE_STUCK_BLOCK) {
            D.stuck_n = 0;
            if (route_block(LB_ROUTE_STUCK)) {
                return route_all_blocked();
            }
        }
    }
    /* The target: points within reach are passed (bounded). */
    dp_get(D.cand, D.idx, t, &spd);
    dx = t[0] - p[0];
    dy = t[1] - p[1];
    d2 = dx * dx + dy * dy;
    for (guard = 0; guard <= 2u * LB_DRIVE_POINTS_MAX && d2 < LB_DRIVE_REACH_M * LB_DRIVE_REACH_M; guard++) {
        route_advance();
        if (D.probe_done) {
            return 0; /* the zero velocity at the next batch */
        }
        dp_get(D.cand, D.idx, t, &spd);
        dx = t[0] - p[0];
        dy = t[1] - p[1];
        d2 = dx * dx + dy * dy;
    }
    if (!(d2 >= LB_DRIVE_REACH_M * LB_DRIVE_REACH_M)) {
        D.drive_bits |= LB_DRIVE_ROUTE; /* NaN or every point in reach: no write */
        drive_halt();
        return 0;
    }
    /* SECST-7: deviation from the segment to the target (not on the first leg). */
    if (D.idx > 0 || D.dir < 0 || D.retrace) {
        uint32_t prev = D.dir > 0 ? D.idx - 1u : (D.idx + 1u < D.cand_n[D.cand] ? D.idx + 1u : D.idx);
        float s2;
        dp_get(D.cand, prev, a, &s2);
        if (seg_dist2(p, a, t) > LB_DRIVE_DEV_M * LB_DRIVE_DEV_M) {
            if (!D.dev_on) {
                D.dev_on = 1;
                D.dev_t0_us = now;
            } else if (now - D.dev_t0_us >= (uint64_t)LB_DRIVE_DEV_BLOCK_MS * 1000u) {
                D.dev_on = 0;
                if (route_block(LB_ROUTE_DEVIATION)) {
                    return route_all_blocked();
                }
                return 0;
            }
        } else {
            D.dev_on = 0;
        }
    }
    /* H1: the aim point (look-ahead blend toward the next point). */
    {
        float nx[3], ns, d = d2 * inv_sqrt(d2), f;
        if (d < LB_DRIVE_LOOK_M && drive_peek(nx, &ns)) {
            f = (LB_DRIVE_LOOK_M - d) / (LB_DRIVE_LOOK_M - LB_DRIVE_REACH_M);
            f = f > 1.0f ? 1.0f : f;
            dx += (nx[0] - t[0]) * f;
            dy += (nx[1] - t[1]) * f;
            spd += (ns - spd) * f;
        }
    }
    /* Heading 0 faces +y, counter-clockwise (the game's convention as in the
     * spawn and teleport records; an assumption the drive probe checks). */
    want = atan2_approx(-dx, dy);
    D.hd_aim = wrap_pi(D.hd_aim + LB_DRIVE_AIM_LP * wrap_pi(want - D.hd_aim));
    delta = wrap_pi(D.hd_aim - D.hd);
    step = clampf(LB_DRIVE_TURN_GAIN * delta, LB_DRIVE_TURN_RAD);
    hd = wrap_pi(D.hd + step);
    D.hd_age++;
    hd_write = step > LB_DRIVE_HD_DEAD_RAD || step < -LB_DRIVE_HD_DEAD_RAD || D.hd_age >= LB_DRIVE_HD_REFRESH;
    if (D.slope_hold > 0u) {
        /* D6: on a grade only a real turn, at most every LB_DRIVE_SLOPE_HD_EVERY batches, no refresh. */
        hd_write = (step > LB_DRIVE_SLOPE_TURN_RAD || step < -LB_DRIVE_SLOPE_TURN_RAD) && D.hd_age >= LB_DRIVE_SLOPE_HD_EVERY;
    }
    /* H1: the speed: slower in turns, slewed, within (0, LB_DRIVE_XY_MAX]. */
    err = wrap_pi(want - D.hd);
    err = err < 0.0f ? -err : err;
    err = err > 1.0f ? 1.0f : err;
    sw = spd * (1.0f - (1.0f - LB_DRIVE_TURN_SLOW) * err);
    sw = D.slope_hold > 0u ? sw * LB_DRIVE_SLOPE_SLOW : sw;
    sw = sw > LB_DRIVE_XY_MAX ? LB_DRIVE_XY_MAX : (sw < LB_DRIVE_SPD_MIN ? LB_DRIVE_SPD_MIN : sw);
    D.spd = D.spd + (sw > D.spd ? (sw - D.spd > LB_DRIVE_ACCEL ? LB_DRIVE_ACCEL : sw - D.spd) : (D.spd - sw > LB_DRIVE_DECEL ? -LB_DRIVE_DECEL : sw - D.spd));
    D.spd = D.spd < LB_DRIVE_SPD_MIN ? LB_DRIVE_SPD_MIN : (D.spd > LB_DRIVE_XY_MAX ? LB_DRIVE_XY_MAX : D.spd);
    memset(cv, 0, sizeof cv);
    memset(ch, 0, sizeof ch);
    cv[2] = f32cell(D.spd);
    ch[2] = f32cell(hd);
    /* SECDR-8: the template cells (entity cells 0) through the arg shapes. */
    if (!lb_f32_finite(D.spd) || !lb_f32_finite(hd) || check_cells(LB_DNATIVES[LB_DNI_VEH_STOP].args, LB_DNATIVES[LB_DNI_VEH_STOP].nargs, cv) != 0 ||
        check_cells(LB_DNATIVES[LB_DNI_VEH_HEADING].args, LB_DNATIVES[LB_DNI_VEH_HEADING].nargs, ch) != 0) {
        D.drive_bits |= LB_DRIVE_ROUTE;
        drive_halt();
        return 0;
    }
    cv[0] = ch[0] = D.veh[0];
    cv[1] = ch[1] = D.veh[1];
    D.drive_wrote = 1; /* the release flag before the first write */
    if (hd_write) {
        call(LB_DN_VEH_HEADING, ch, LB_DNATIVES[LB_DNI_VEH_HEADING].nargs, NULL, 0);
        D.hd = hd;
        D.hd_age = 0;
    }
    call(LB_DN_VEH_STOP, cv, LB_DNATIVES[LB_DNI_VEH_STOP].nargs, NULL, 0);
    return 0;
}

/* The drive starts after the confirmed seat (drive or probe mode). */
static void drive_begin(uint64_t now)
{
    if (D.veh_mode == 0 || D.ncand == 0) {
        return;
    }
    D.drive = 1;
    D.probe_done = 0;
    D.drive_batches = 0;
    D.hd_aim = D.hd; /* H1: no bearing jump, a standing start */
    D.spd = 0.0f;
    D.hd_age = LB_DRIVE_HD_REFRESH; /* the first batch syncs the heading */
    D.slope_hold = 0;
    cand_start(0);
    drive_reset_checks(now);
}

/* F7: right after the confirmed seat, SET_VEHICLE_ON_GROUND_PROPERLY(vehicle,
 * 0, 0, 0) once (only when the armed call set has it; every cell checked
 * first), then the settle hold starts (vsettle_step). */
static void vsettle_begin(uint64_t now)
{
    uint64_t a[5], r[1] = {0};
    D.vs_t0_us = now;
    D.vs_last_us = now;
    D.vs_still_us = 0;
    D.vs_have = 0;
    a[0] = D.veh[0];
    a[1] = D.veh[1];
    a[2] = 0;
    a[3] = 0;
    a[4] = 0;
    if (allowed(LB_DN_VEH_GROUND) && !(D.veh[0] == 0 && D.veh[1] == 0) && check_cells(LB_DNATIVES[LB_DNI_VEH_GROUND].args + 2, 3, a + 2) == 0) {
        call(LB_DN_VEH_GROUND, a, LB_DNATIVES[LB_DNI_VEH_GROUND].nargs, r, 1);
    }
}

/* F7: one step of the settle hold. The 1 Hz host checks; then, at most every
 * LB_VSETTLE_SAMPLE_MS, the vehicle's z: a trusted pose whose z moved under
 * LB_VSETTLE_VZ m/s since the last one adds the time between them, anything
 * else (a faster z, a faulted, zero or non-finite pose) restarts the hold.
 * Returns 1 once the z speed held LB_VSETTLE_HOLD_MS or LB_VSETTLE_MAX_MS
 * passed since the confirm, 0 while it waits, or a stop code. */
static int vsettle_step(uint64_t now)
{
    float p[3];
    uint64_t dt_us;
    if (now - D.poll_us >= (uint64_t)LB_POLL_MS * 1000u) {
        int c;
        D.poll_us = now;
        c = host_poll();
        if (c != 0) {
            return c;
        }
    }
    if (now - D.vs_t0_us >= (uint64_t)LB_VSETTLE_MAX_MS * 1000u) {
        return 1;
    }
    dt_us = now - D.vs_last_us;
    if (D.vs_have && dt_us < (uint64_t)LB_VSETTLE_SAMPLE_MS * 1000u) {
        return 0;
    }
    if (!veh_pose(p)) {
        D.vs_have = 0;
        D.vs_still_us = 0;
        D.vs_last_us = now;
        return 0;
    }
    if (D.vs_have && dt_us > 0u) {
        float dz = p[2] - D.vs_z;
        float lim = LB_VSETTLE_VZ * ((float)dt_us / 1000000.0f);
        if (dz < 0.0f) {
            dz = -dz;
        }
        D.vs_still_us = dz < lim ? D.vs_still_us + dt_us : 0u;
    }
    D.vs_z = p[2];
    D.vs_have = 1;
    D.vs_last_us = now;
    return D.vs_still_us >= (uint64_t)LB_VSETTLE_HOLD_MS * 1000u ? 1 : 0;
}

/* R21 S4a (SECDR-4): the scene's seat record, marked issued (the seat phase
 * issues it; an unissued one stops the first window step with INTERNAL).
 * 1 when the scene has one; 0 when not; -1 (OL2) when it would be seat
 * record LB_PLAN_MAX_SEATS + 1 of the launch (the arm-time policy refuses
 * such a plan; checked again here, the caller stops with INTERNAL). */
static int seat_mark(void)
{
    uint32_t i;
    for (i = 0; i < D.plan.count; i++) {
        lb_record r;
        lb_plan_record(&D.plan, i, &r);
        if (r.kind == LB_PLAN_KIND_ACTION && (int32_t)r.scene == D.scene && r.index == LB_IDX_SEAT_VEHICLE && !D.issued[i]) {
            if (D.seats_n >= LB_PLAN_MAX_SEATS) {
                return -1;
            }
            D.seats_n++;
            D.issued[i] = 1;
            D.veh_mode = (int)(uint32_t)r.cells[0]; /* i32 0 2 (decoder-checked) */
            D.seat_scene = 1; /* OL1 */
            return 1;
        }
    }
    return 0;
}

/* SECDR-6: SKIP <s> SEAT_FAILED, teardown (which unseats when the flag is
 * set), then END. */
static void seat_fail(void)
{
    line_scene("SKIP", D.scene, "SEAT_FAILED");
    D.end_run = 1;
    enter(PH_TEARDOWN);
}

/* R21 S4a (SECDR-4..-6, -10): one step of PH_SEAT. Every-frame records run
 * every tick (SECMO3-4). Before the seat: at each 1 Hz poll the host checks,
 * and from LB_SEAT_AGE_MS after the spawn the preconditions (the vehicle
 * exists, the player unchanged and on foot, both handles usable); then the
 * player is unfrozen (D.frozen cleared first: no second unfreeze in the
 * teardown), the seated flag is set and SET_PED_INTO_VEHICLE(player,
 * vehicle, -1) is issued once. After it: IS_PED_IN_VEHICLE == 1 confirms
 * (then the camera records), else after LB_SEAT_STEPS steps SEAT_FAILED.
 * No re-seat. */
static int seat_step(uint64_t now)
{
    int c = 0;
    if (D.have_tick) {
        c = tick_records();
        if (c != 0) {
            return c;
        }
    }
    if (D.seated) {
        if (D.seat_ok) {
            /* F7: the settle hold, then the drive (or probe) and the camera. */
            c = vsettle_step(now);
            if (c != 1) {
                return c;
            }
            drive_begin(now); /* R21 S4b: drive or probe mode */
            return stage_camera();
        }
        if (veh_in_is(1u)) {
            D.seat_ok = 1;
            vsettle_begin(now);
            return 0;
        }
        if (++D.seat_n >= LB_SEAT_STEPS) {
            seat_fail();
        }
        return 0;
    }
    if (now - D.poll_us < (uint64_t)LB_POLL_MS * 1000u) {
        return 0;
    }
    D.poll_us = now;
    c = host_poll();
    if (c != 0) {
        return c;
    }
    if (elapsed_ms(D.phase_t0_us) < (uint64_t)LB_SEAT_AGE_MS) {
        return 0;
    }
    if (!veh_exists_strict() || !player_unchanged() || !player_cells_ok() || !on_foot()) {
        seat_fail();
        return 0;
    }
    if (D.frozen) {
        D.frozen = 0;
        (void)freeze(0);
    }
    {
        uint64_t a[5];
        a[0] = D.player[0];
        a[1] = D.player[1];
        a[2] = D.veh[0];
        a[3] = D.veh[1];
        a[4] = (uint64_t)(uint32_t)-1; /* the driver seat (i32 -1 -1) */
        if (check_cells(LB_DNATIVES[LB_DNI_VEH_SEAT].args + 4, 1, a + 4) != 0) {
            return LB_PLAN_E_ARG_DOMAIN;
        }
        /* H2: the player invincible for the seated scene (a crash can't kill
         * them); the release flag first, undone once at the teardown. */
        if (!D.invincible && allowed(LB_DN_PLAYER_INVINCIBLE)) {
            uint64_t iv[3];
            iv[0] = D.player[0];
            iv[1] = D.player[1];
            iv[2] = 1;
            D.invincible = 1;
            call(LB_DN_PLAYER_INVINCIBLE, iv, LB_DNATIVES[LB_DNI_PLAYER_INVINCIBLE].nargs, NULL, 0);
        }
        D.seated = 1;
        D.seat_n = 0;
        call(LB_DN_VEH_SEAT, a, LB_DNATIVES[LB_DNI_VEH_SEAT].nargs, NULL, 0);
    }
    return 0;
}

/* OL1: one sample of the reset settle (see LB_RESET_HOLD_MS): at most every
 * LB_VSETTLE_SAMPLE_MS the player's z; a z that moved under LB_VSETTLE_VZ
 * m/s since the last sample adds the time between them, anything else (a
 * faster z, a non-finite or all-zero position) restarts the hold. 1 once
 * the player held still LB_RESET_HOLD_MS. */
static int reset_step(uint64_t now)
{
    float p[3];
    uint64_t dt_us = now - D.rs_last_us;
    if (D.rs_still_us >= (uint64_t)LB_RESET_HOLD_MS * 1000u) {
        return 1;
    }
    if (D.rs_have && dt_us < (uint64_t)LB_VSETTLE_SAMPLE_MS * 1000u) {
        return 0;
    }
    player_coords(p);
    if (!fin3(p) || (p[0] == 0.0f && p[1] == 0.0f && p[2] == 0.0f)) {
        D.rs_have = 0;
        D.rs_still_us = 0;
        D.rs_last_us = now;
        return 0;
    }
    if (D.rs_have && dt_us > 0u) {
        float dz = p[2] - D.rs_z;
        float lim = LB_VSETTLE_VZ * ((float)dt_us / 1000000.0f);
        if (dz < 0.0f) {
            dz = -dz;
        }
        D.rs_still_us = dz < lim ? D.rs_still_us + dt_us : 0u;
    }
    D.rs_z = p[2];
    D.rs_have = 1;
    D.rs_last_us = now;
    return D.rs_still_us >= (uint64_t)LB_RESET_HOLD_MS * 1000u;
}

/* The scene's end after its teardown finished: DONE, then the next scene's
 * GATE or END. */
static void scene_done(void)
{
    line_scene("SCENE", D.scene, "DONE");
    D.have_target = 0;
    /* R20 S3a (SECST-2, -3): SPAWN_UNRESOLVED or VEHICLE_LEFTOVER ends the launch. */
    D.scene = D.end_run ? -1 : next_scene(D.scene + 1);
    if (D.scene < 0) {
        line0("END");
        D.state = LB_ST_DONE;
        return;
    }
    D.phase = PH_GATE;
}

/* 0.1.1: one step gap of the open window into clamp_us (director.h
 * LB_FRAME_CAP_US): the part of the gap from max(previous step, MEASURE_OPEN)
 * to now beyond the cap; a gap at or under the cap adds nothing. QPC only (no
 * native, no allocation); the sum saturates at LB_CLAMP_MAX_MS, and one gap
 * here is at most LB_LOST_WINDOW_MS (a longer one is GAP + THREAD_LOST). */
static void clamp_add(uint64_t prev_us, uint64_t now)
{
    const uint64_t max = (uint64_t)LB_CLAMP_MAX_MS * 1000u;
    uint64_t from = prev_us > D.win_open_us ? prev_us : D.win_open_us;
    uint64_t x;
    if (now <= from || now - from <= (uint64_t)LB_FRAME_CAP_US) {
        return;
    }
    x = now - from - (uint64_t)LB_FRAME_CAP_US;
    D.clamp_us = (D.clamp_us >= max || x >= max - D.clamp_us) ? max : D.clamp_us + x;
}

#ifdef LB_DIRECTOR_TESTS
/* Test support: clamp_add on a given open-window state (the accumulation
 * edges without a full run); returns the new clamp_us. */
uint64_t lb_director_test_clamp(uint64_t win_open_us, uint64_t clamp_us, uint64_t prev_us, uint64_t now)
{
    D.win_open_us = win_open_us;
    D.clamp_us = clamp_us;
    clamp_add(prev_us, now);
    return D.clamp_us;
}
#endif

static void run_step(void)
{
    int c = 0, sd;
    uint64_t now = D.os->qpc_us();
    /* FIX-8 (SECFIX8-5): the gap in whole ms, computed once. */
    uint64_t gap_ms = (now - D.prev_step_us) / 1000u;
    uint64_t lost = (D.phase == PH_MEASURE) ? (uint64_t)LB_LOST_WINDOW_MS : (uint64_t)LB_LOST_MS;
    D.step_id++;
    if (gap_ms > lost) {
        lb_line l;
        lb_dlog_hold(&D.log, 0);
        lb_line_start(&l, now_ms(), "GAP");
        lb_line_str(&l, " ");
        lb_line_u64(&l, gap_ms);
        lb_dlog_line(&D.log, &l);
        D.prev_step_us = now;
        stop(LB_D_THREAD_LOST);
        return;
    }
    if (D.phase == PH_MEASURE) {
        clamp_add(D.prev_step_us, now);
    }
    D.prev_step_us = now;
    if (gap_ms > (uint64_t)LB_GAP_MS) {
        /* FIX-8: a tolerated stall. Before any native of this step: the host
         * still holds the arm event (SECFIX8-2) and the plan has not expired
         * (SECFIX8-3); then one STALL line; a stall in SETTLE restarts the
         * settle time (SECFIX8-4). */
        if (!D.os->event_exists(D.event_name)) {
            stop(LB_PLAN_E_HOST_LOST);
            return;
        }
        if (D.os->wall_ms() >= D.plan.expiry_ms) {
            stop(LB_PLAN_E_PLAN_EXPIRED);
            return;
        }
        stall_line(gap_ms);
        if (D.phase == PH_SETTLE) {
            D.phase_t0_us = now;
            D.motion_t0_us = now; /* SECMO-10: the motion restarts with the settle */
            D.settle_poll_us = now;
            D.hold = 0; /* v0.3: the readiness hold restarts too */
        }
        if (D.drive) {
            drive_reset_checks(now); /* SECDR-8: no catch-up after a stall */
        }
    }
    if (now - D.last_heartbeat_us >= (uint64_t)LB_HEARTBEAT_MS * 1000u) {
        D.last_heartbeat_us = now;
        line0("HEARTBEAT");
    }
    switch (D.phase) {
    case PH_GO:
        /* SECVS-3: at 1 Hz, no native: arm event, expiry, go event, cap. */
        if (now - D.poll_us < (uint64_t)LB_POLL_MS * 1000u) {
            break;
        }
        D.poll_us = now;
        if (!D.os->event_exists(D.event_name)) {
            stop(LB_PLAN_E_HOST_LOST);
            return;
        }
        if (D.os->wall_ms() >= D.plan.expiry_ms) {
            stop(LB_PLAN_E_PLAN_EXPIRED);
            return;
        }
        if (D.os->event_exists(D.go_name)) {
            line0("GO");
            D.phase = PH_GATE;
            break;
        }
        if ((now - D.armed_us) / 1000u >= (uint64_t)LB_GO_TIMEOUT_MS) {
            stop(LB_D_TIMEOUT);
            return;
        }
        break;
    case PH_GATE: {
        uint64_t r[2] = {0, 0};
        if (!D.os->event_exists(D.event_name)) {
            stop(LB_PLAN_E_HOST_LOST);
            return;
        }
        /* FIX-8 (SECFIX8-3): the plan expiry at every scene gate. */
        if (D.os->wall_ms() >= D.plan.expiry_ms) {
            stop(LB_PLAN_E_PLAN_EXPIRED);
            return;
        }
        line_scene("SCENE", D.scene, "GATE");
        /* OL1: every scene starts with no vehicle of its own (the previous
         * teardown ran the delete sequence of each, or ended the launch).
         * OL2: also after each of several seated scenes. */
        D.nveh = 0;
        D.veh_next = 0;
        D.veh[0] = 0;
        D.veh[1] = 0;
        D.seat_scene = 0;
        D.reset_on = 0;
        if (D.reset_due) {
            /* OL1/OL2: the first scene after a seated scene that was not the
             * last (a combat scene or the next drive). */
            D.reset_due = 0;
            D.reset_on = 1;
            D.rs_have = 0;
            D.rs_still_us = 0;
            line_scene("SCENE", D.scene, "RESET");
        }
        /* V1-8 MO-1b: the scene's camera path (decoded and checked at arm). */
        {
            int lp = lb_path_load(&D.plan, (uint16_t)D.scene, &D.path);
            if (lp < 0) {
                stop(LB_D_INTERNAL);
                return;
            }
            D.have_path = lp == 1;
            D.have_last = 0;
        }
        world_scan();
        settle_scan();
        /* R21 S4b: the scene's route points (never issued). */
        if (drive_scan() != 0) {
            stop(LB_D_INTERNAL);
            return;
        }
        /* An entity is two cells in ViceHook (types.h); all zero is "none". */
        call(LB_DN_PLAYER_PED_ID, NULL, 0, r, 2);
        D.player[0] = r[0]; /* V1-5b.1: both cells kept */
        D.player[1] = r[1];
        if (r[0] == 0 && r[1] == 0) {
            stop(LB_D_ZERO_HANDLE);
            return;
        }
        enter(PH_PIN);
        c = issue_stage(f_pin);
        if (c == 0) {
            /* SECMO3-14: the PIN readback at the next 1 Hz poll (end of step). */
            D.rb_due = D.have_clock || D.have_weather;
            D.rb_us = now;
            D.have_target = teleports_in(D.scene) == 1u;
            if (D.have_target) {
                /* V1-5b.VS (SECVS-4): freeze, then PRESTREAM. */
                D.frozen = 1;
                (void)freeze(1);
                enter(PH_PRESTREAM);
            } else {
                enter(PH_TELEPORT);
            }
        }
        break;
    }
    case PH_PRESTREAM:
    case PH_ARRIVE: {
        /* V1-5b.VS (SECVS-5): the arm event every step and the expiry at
         * each 1 Hz poll, both before this step's natives. */
        int poll = 0;
        if (!D.os->event_exists(D.event_name)) {
            stop(LB_PLAN_E_HOST_LOST);
            return;
        }
        if (now - D.poll_us >= (uint64_t)LB_POLL_MS * 1000u) {
            D.poll_us = now;
            if (D.os->wall_ms() >= D.plan.expiry_ms) {
                stop(LB_PLAN_E_PLAN_EXPIRED);
                return;
            }
            poll = 1;
        }
        request_collision();
        if (D.phase == PH_PRESTREAM) {
            if (elapsed_ms(D.phase_t0_us) >= LB_PRESTREAM_MS) {
                enter(PH_TELEPORT);
                c = issue_stage(f_teleport);
                if (c == 0) {
                    enter(PH_ARRIVE);
                }
            }
            break;
        }
        if (poll) {
            /* Both conditions on every poll; any miss (or a NaN) resets. */
            int at = coords_near(LB_ARRIVE_RADIUS_M);
            int loaded = has_collision();
            D.hold = (at && loaded) ? D.hold + 1u : 0u;
            if (D.hold >= LB_ARRIVE_HOLD) {
                line_scene("READBACK", D.scene, "coords 1");
                enter(PH_STAGE);
            } else if (elapsed_ms(D.phase_t0_us) >= LB_ARRIVE_CAP_MS) {
                /* SECVS-2/-17: skipped; teardown unfreezes, next scene. */
                line_scene("READBACK", D.scene, "coords 0");
                line_scene("SKIP", D.scene, "ANCHOR_UNREACHED");
                enter(PH_TEARDOWN);
            }
        }
        break;
    }
    case PH_TELEPORT:
        /* A scene without a teleport (its heading records, if any). */
        c = issue_stage(f_teleport);
        if (c == 0) {
            enter(PH_STREAM);
        }
        break;
    case PH_STREAM:
        enter(PH_STAGE);
        break;
    case PH_STAGE:
        /* FIX-8 (SECFIX8-2): before the camera records. */
        if (!D.os->event_exists(D.event_name)) {
            stop(LB_PLAN_E_HOST_LOST);
            return;
        }
        /* V1-5b.1 (SECV15B1-7): the plan expiry before CLEAR_AREA. */
        if (D.os->wall_ms() >= D.plan.expiry_ms) {
            stop(LB_PLAN_E_PLAN_EXPIRED);
            return;
        }
        /* V1-5b.1 (D5): clear_area after the move, before the camera. */
        c = issue_stage(f_clear);
        if (c != 0) {
            break;
        }
        /* MO-3 (SECMO3-3 disposition): the player again after a clear. */
        if (D.cleared && !player_unchanged()) {
            c = LB_D_ZERO_HANDLE;
            break;
        }
        /* MO-3 (SECMO3-6): the cap at STAGE; then the every-frame records
         * start (SECMO3-4) and run every tick through MEASURE_CLOSE. */
        c = issue_stage(f_cap);
        if (c == 0 && D.have_tick) {
            c = tick_records();
        }
        if (c != 0) {
            break;
        }
        /* R20 S3a (SECST-10): the vehicle spawn after the clear, before the camera. */
        c = spawn_stage();
        if (c == LB_SPAWN_SKIPPED) {
            c = 0;
            break;
        }
        if (c != 0) {
            break;
        }
        /* R21 S4a (SECDR-6): a scene with the seat record seats the player
         * in the spawned vehicle before the camera. OL2: never more than
         * LB_PLAN_MAX_SEATS seats per launch (INTERNAL stop, which tears the
         * scene's vehicle down). */
        if (D.veh_live) {
            int sm = seat_mark();
            if (sm < 0) {
                c = LB_D_INTERNAL;
                break;
            }
            if (sm == 1) {
                enter(PH_SEAT);
                break;
            }
        }
        c = stage_camera();
        break;
    case PH_SEAT:
        c = seat_step(now);
        break;
    case PH_READY:
        /* V1-8 (SECMO-7): at 1 Hz, the host checks (SECMO-6), then
         * IS_CAM_RENDERING(camera) with low 32 bits == 1 on LB_READY_HOLD
         * consecutive polls; else after LB_READY_CAP_MS the scene is skipped
         * (SKIP <s> CAMERA_NOT_RENDERING; teardown, 0 focus calls). */
        if (now - D.poll_us < (uint64_t)LB_POLL_MS * 1000u) {
            if (D.have_tick) {
                c = tick_records(); /* SECMO3-4 */
            }
            break;
        }
        D.poll_us = now;
        c = host_poll();
        if (c == 0 && D.have_tick) {
            c = tick_records();
        }
        if (c != 0) {
            break;
        }
        if (!camera_ok()) {
            c = LB_D_ZERO_HANDLE; /* never without a camera */
            break;
        }
        {
            uint64_t a[1], r[1] = {0};
            a[0] = D.camera;
            call(LB_DN_CAM_RENDERING, a, LB_DNATIVES[LB_DNI_CAM_RENDERING].nargs, r, 1);
            D.hold = (uint32_t)r[0] == 1u ? D.hold + 1u : 0u;
        }
        if (D.hold >= LB_READY_HOLD) {
            enter(PH_SETTLE);
            c = reassert_world(); /* SECMO3-5 */
        } else if (elapsed_ms(D.phase_t0_us) >= LB_READY_CAP_MS) {
            line_scene("SKIP", D.scene, "CAMERA_NOT_RENDERING");
            enter(PH_TEARDOWN);
        }
        break;
    case PH_SETTLE:
        /* SECMO-6 / SECMO3-4: the 1 Hz host checks before this tick's natives. */
        if ((D.have_path || D.have_tick) && now - D.poll_us >= (uint64_t)LB_POLL_MS * 1000u) {
            D.poll_us = now;
            c = host_poll();
            if (c != 0) {
                break;
            }
        }
        if (D.have_path) {
            c = motion_push(now - D.motion_t0_us, D.path.focus == 1u);
            if (c != 0) {
                break;
            }
        }
        if (D.have_tick) {
            c = tick_records();
            if (c != 0) {
                break;
            }
        }
        /* R21 S4b: the warm drive (the route gate: a block here falls back). */
        c = drive_step(now);
        if (c == LB_DRIVE_SKIPPED) {
            c = 0;
            break;
        }
        if (c != 0) {
            break;
        }
        /* G2: the further spawns of the scene, 3 s apart, inside the settle. */
        c = spawn_more();
        if (c != 0) {
            break;
        }
        sd = settle_done(now);
        if (sd < 0) {
            stop(sd == -1 ? LB_PLAN_E_HOST_LOST : LB_PLAN_E_PLAN_EXPIRED);
            return;
        }
        /* OL1: after a reset the window also waits for the player z settle,
         * at most LB_RESET_MAX_MS from SETTLE start. */
        if (D.reset_on && !reset_step(now) && sd == 1 && elapsed_ms(D.phase_t0_us) < (uint64_t)LB_RESET_MAX_MS) {
            sd = 0;
        }
        /* G2: the settle waits for the pending spawns until its max. */
        if (sd == 1 && spawn_next() >= 0 && elapsed_ms(D.phase_t0_us) < D.settle_max_ms) {
            sd = 0;
        }
        if (sd == 1) {
            spawn_drop();
            /* FIX-8 (SECFIX8-2): before MEASURE_OPEN and the window's first native. */
            if (!D.os->event_exists(D.event_name)) {
                stop(LB_PLAN_E_HOST_LOST);
                return;
            }
            /* SECMO3-5 / -8: the window-open readback (read only, never a
             * set), logged right before MEASURE_OPEN and the log hold. */
            readback_world();
            enter(PH_MEASURE);
            window_open();
        }
        break;
    case PH_MEASURE:
        c = measure_step();
        break;
    case PH_TEARDOWN:
        if (!teardown()) {
            return; /* SECST-3: the vehicle delete awaits; lb_director_step polls it */
        }
        scene_done();
        if (D.state != LB_ST_RUN) {
            return;
        }
        break;
    default:
        D.phase = PH_GATE;
        break;
    }
    /* MO-3 (SECMO3-14): the PIN readback at the first 1 Hz poll after PIN,
     * after this step's own host checks and natives, never in a window. */
    if (c == 0 && !D.miss && D.state == LB_ST_RUN && D.rb_due && D.phase != PH_MEASURE && D.phase != PH_TEARDOWN && D.phase != PH_GATE && now - D.rb_us >= (uint64_t)LB_POLL_MS * 1000u) {
        readback_world();
    }
    /* SECMO-17: a call outside the armed set ends the step with INTERNAL. */
    if (c == 0 && D.miss && D.state == LB_ST_RUN) {
        c = LB_D_INTERNAL;
    }
    if (c != 0) {
        stop(c);
    }
}

void lb_director_step(void)
{
    uint64_t t;
    int k;
    if (D.state == LB_ST_IDLE || D.state == LB_ST_DORMANT || D.state == LB_ST_DONE) {
        return; /* one state check: no native, no I/O */
    }
    if (D.state == LB_ST_INIT) {
        init_step();
        return;
    }
    /* R20 S3a (SECST-3): a vehicle delete awaiting its confirmation: this
     * step is one poll of it (no other native, no host check; bounded by
     * 2 * LB_VEH_DEL_STEPS steps), then the teardown's finish and the scene's
     * or the stop's end. The thread is alive: no GAP/STALL after the wait. */
    if (D.td_open) {
        D.prev_step_us = D.os->qpc_us();
        if (teardown()) {
            if (D.td_stop) {
                stop_finish();
            } else {
                scene_done();
            }
        }
        return;
    }
    t = D.os->qpc_us();
    run_step();
    /* SECMO-17: a miss on a path that returned early. */
    if (D.miss && D.state == LB_ST_RUN) {
        stop(LB_D_INTERNAL);
    }
    if (D.state == LB_ST_RUN && D.phase == PH_MEASURE) {
        uint64_t us = D.os->qpc_us() - t;
        D.self_steps++;
        D.self_total_us += us;
        if (us > D.self_max_us) {
            D.self_max_us = us;
        }
        for (k = 0; k < 7 && us >= HIST_BOUNDS[k]; k++) {
        }
        D.hist[k]++;
    }
}

#ifdef LB_DIRECTOR_TESTS
/* MO-4 (SECMO4-7): the pre-window phase filters (PIN, TELEPORT, STAGE clear and
 * cap, CAMERA) as one predicate, for the "fx records MEASURE-only" check. */
int lb_director_test_phase_admits(uint16_t index)
{
    return f_pin(index) || f_cap(index) || f_teleport(index) || f_clear(index) || f_camera(index);
}
#endif

#ifdef LB_DIRECTOR_TESTS
/* Test support (director/tests only; never in the shipped build): the live
 * path of the running scene, a lost camera handle, and one Director call of
 * the generated Director native `dni` as a run step would make it
 * (SECMO-17; ids only from the generated tables, v1_4 gate 1). */
void *lb_director_test_path_ptr(void) { return &D.path; }

void lb_director_test_forget_camera(void)
{
    D.have_camera = 0;
}

/* OL2: the seat records issued since arming (the run-time seat cap test). */
void lb_director_test_set_seats(uint32_t n)
{
    D.seats_n = n;
}

int lb_director_test_call(uint32_t dni)
{
    uint64_t r[2] = {0, 0};
    int rc;
    if (D.state != LB_ST_RUN || dni >= LB_DNATIVE_COUNT) {
        return LB_E_UNKNOWN;
    }
    rc = call(LB_DNATIVES[dni].native_id, NULL, 0, r, 2);
    if (D.miss && D.state == LB_ST_RUN) {
        stop(LB_D_INTERNAL);
    }
    return rc;
}
#endif
