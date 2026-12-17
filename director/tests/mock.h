/* SPDX-License-Identifier: MIT */
/* Mock lb_hook_v1 and lb_os for the Director tests (test code only). */
#ifndef LB_TEST_MOCK_H
#define LB_TEST_MOCK_H

#include <stddef.h>
#include <stdint.h>
#include "../lb_hook_v1.h"
#include "../lb_os.h"

#define MOCK_MAX_NAMES 32
#define MOCK_LOG_CAP (256u * 1024u)
#define MOCK_MAX_MODS 16
#define MOCK_MAX_DISK 8
#define MOCK_HDR_SLOTS 16

/* FIX-6: one loaded module of the mock process. base NULL: the game map (M.image_mapped). */
typedef struct {
    wchar_t path[300];
    size_t len; /* 0: wcslen(path); else the reported length (an embedded NUL) */
    const uint8_t *base;
} mock_mod;

typedef struct {
    /* Hook. */
    uint32_t game_build, hook_version;
    uint64_t missing_id;     /* nativeExists false for this id */
    uint64_t player;         /* PLAYER_PED_ID result, cell 0 */
    uint64_t player_hi;      /* V1-5b.1: PLAYER_PED_ID result, cell 1 */
    uint64_t camera;         /* CREATE_CAMERA result */
    int32_t clock_hours;     /* GET_CLOCK_HOURS result; -1 = echo the last SET_CLOCK_TIME hour */
    /* MO-3: GET_CLOCK_MINUTES (-1 = echo the last SET_CLOCK_TIME minute); the
     * weather readback (0 = echo the last SET_WEATHER_TYPE key); clock_stale:
     * while the QPC is still the step of the last set, the clock getters
     * return the values from before it (a set applied from the next step). */
    int32_t clock_minutes;
    int32_t fires_left;      /* MO-4: GET_NUMBER_OF_FIRES_IN_RANGE result */
    uint64_t last_min, prev_hour, prev_min, clock_set_qpc;
    int clock_stale;
    uint64_t last_weather, weather_next;
    uint64_t calls;          /* native calls */
    uint64_t calls_by_id_id; /* count calls of this id into calls_by_id */
    uint64_t calls_by_id;
    uint64_t last_hour;
    /* FIX-8: a trace of the calls of trace_id (0: off): args[trace_arg] and M.qpc of each. */
    uint64_t trace_id;
    /* R23: ex_watch (0: off): M.qpc of its first call in ex_first_qpc (0: none yet). */
    uint64_t ex_watch, ex_first_qpc;
    uint32_t trace_arg;
    uint32_t trace_n;
    uint64_t trace_val[64];
    uint64_t trace_qpc[64];
    /* V1-5b.1: the args of the last call of cap_id (0: off) and the log length
     * at that call; seq: the id of every native call, in order. */
    uint64_t cap_id;
    uint64_t cap_args[16];
    uint32_t cap_n;
    uint32_t cap_calls;
    size_t cap_log_len;
    uint64_t seq[16384]; /* V1-5b.VS: PRESTREAM/ARRIVE issue a request per step */
    uint32_t nseq;
    float coords[3];
    int coords_follow_teleport;
    uint64_t has_collision; /* V1-5b.VS: HAS_COLLISION_LOADED_AROUND_ENTITY cell 0 (default 1) */
    /* V1-8 MO-1b: IS_CAM_RENDERING cell 0 (default 1); GET_FRAME_COUNT (the
     * test's steps() advances it by frame_step, default 1); the last
     * SET_CAM_COORD position and GET_FINAL_RENDERED_CAM_COORD = that plus
     * cam_off; the number of event_exists calls. */
    uint64_t cam_rendering;
    uint32_t frame_count;
    uint32_t frame_step;
    float cam_pos[3];
    float cam_off[3];
    uint64_t event_calls;
    /* V1-8 MO-1b: every distinct id called: its count and the M.calls number
     * of its last call (mock_calls_of / mock_last_call_of). */
    uint64_t cnt_id[128]; /* R23: 64 -> 128 */
    uint64_t cnt[128];
    uint64_t cnt_last[128];
    int ncnt;
    /* R20 S3a: the hook's spawn entry. no_spawn_cap: caps.spawn = 0; old_hook:
     * the table is the minor-0 size. spawn_rc / spawn_out: the result
     * (spawn_out all zero by default means {0x5A11, 0x7E1}); spawn_block_us: the
     * QPC the call takes; spawn_drop_event: the host's arm event is gone when
     * the call returns. spawn_calls, spawn_key, spawn_pos, spawn_hd: the calls;
     * spawn_at: M.calls at the last call; gate_at: M.calls at the last
     * SPAWN_GATE hook line, gate_n their count. veh_exists: the vehicle exists
     * (DOES_ENTITY_EXIST on its cells); veh_sticky: 1 survives DELETE_VEHICLE,
     * 2 also DELETE_ENTITY; del_bad: a delete got a misaligned buffer or other
     * cells; mission_args: the SET_ENTITY_AS_MISSION_ENTITY cells; hook_log:
     * every hook log line. */
    int no_spawn_cap, old_hook;
    int spawn_rc;
    uint64_t spawn_out[2];
    uint64_t spawn_block_us;
    int spawn_drop_event;
    uint64_t spawn_set_wall; /* nonzero: M.wall is set to it when the spawn call returns (plan expiry) */
    int veh_exists_fail;     /* LB_DN_VEH_EXISTS returns LB_E_FAULT */
    uint32_t spawn_calls;
    uint64_t spawn_key;
    float spawn_pos[3], spawn_hd;
    uint64_t spawn_at, gate_at;
    uint32_t gate_n;
    int veh_exists, veh_sticky;
    /* R20 S3a fix: veh_defer > 0: an accepted delete only queues (as the game's
     * DELETE_VEHICLE does); the vehicle is gone veh_defer frames later
     * (veh_queued, veh_gone_at); the game zeroes the 16-byte buffer. */
    uint32_t veh_defer, veh_gone_at;
    int veh_queued;
    uint64_t veh_cells[2];
    uint32_t del_bad;
    uint64_t mission_args[4];
    /* R21 S4a: the seat. seat_takes (default 1): SET_PED_INTO_VEHICLE seats
     * the player (seated); unseat_takes (default 1): CLEAR_PED_TASKS_IMMEDIATELY
     * unseats; foot_never: IS_PED_ON_FOOT always 0; all_zero: from now on every
     * native returns zeros (ViceHook's fault behaviour, SECDR-2); seat_args: the
     * SET_PED_INTO_VEHICLE cells; seat_player_change: after the seat call
     * PLAYER_PED_ID returns another handle (SECDR-10); wanted_max_read: the
     * GET_MAX_WANTED_LEVEL result; wanted_sets / wanted_vals: the
     * SET_MAX_WANTED_LEVEL calls and their args in order; wanted_level: the
     * GET_PLAYER_WANTED_LEVEL result. */
    int seat_takes, unseat_takes, foot_never, all_zero, seated, seat_player_change;
    /* D6: leave_takes (default 0): TASK_LEAVE_ANY_VEHICLE unseats (the normal exit). */
    int leave_takes;
    /* R23 find 1: place_takes (default 0): SET_ENTITY_COORDS_NO_OFFSET on the
     * player unseats it (the fallback works where the unseat does not);
     * place_args: its last cells; place_n: its calls on the player. */
    int place_takes;
    /* R23 find 2: other_ped: a non-player ped (both cells) GET_PED_IN_VEHICLE_SEAT
     * reports in seat 0 of the vehicle (0: empty). */
    uint64_t other_ped;
    uint64_t place_args[8];
    uint32_t place_n;
    uint64_t seat_args[5];
    uint64_t seat_qpc, spawn_qpc; /* M.qpc at the seat call and at the spawn call */
    /* R21 S4b: the spawned vehicle's motion. veh_pos moves by veh_vel (the
     * last SET_ENTITY_VELOCITY on the vehicle) between pose reads unless
     * frozen (FREEZE on the vehicle) or stuck (veh_stuck, until the QPC
     * veh_stuck_until when nonzero); SET_VEHICLE_FORWARD_SPEED 0 zeroes it,
     * any other speed (H1) sets it along veh_hd. vel_n: velocity-setting
     * writes (either native; fwd_n: the forward-speed ones); hd_n / stop_n:
     * heading writes / speed-0 stops; veh_hd: the last heading written. */
    float veh_pos[3], veh_vel[3], veh_hd;
    /* D6: veh_grade: the climb per metre of a forward-speed write (0 flat). */
    float veh_grade;
    /* F7: veh_fall: the vehicle sinks at this many m/s (pose reads, unless
     * frozen) while M.qpc < veh_fall_until; ground_takes: SET_VEHICLE_ON_GROUND_PROPERLY
     * on the vehicle ends the fall; ground_n / ground_args / ground_qpc: its
     * calls, last cells and the M.qpc of the last one. */
    float veh_fall;
    uint64_t veh_fall_until;
    int ground_takes;
    uint32_t ground_n;
    uint64_t ground_args[5];
    uint64_t ground_qpc;
    uint64_t veh_t, veh_stuck_until;
    int veh_frozen_m, veh_stuck;
    uint32_t vel_n, hd_n, stop_n, veh_freeze_n, fwd_n;
    /* R21 player guard: IS_ENTITY_DEAD, GET_ENTITY_HEALTH (default 200),
     * IS_ENTITY_IN_WATER of the player; guard_calls counts the three. */
    int player_dead, player_water;
    int32_t player_health;
    uint32_t guard_calls;
    int32_t wanted_max_read, wanted_level;
    /* R26 S8: the crowd item sets. CREATE_ITEMSET returns crowd_handle when
     * crowd_handle_set (0 or negative: no set), else 0x40 + crowd_new. One set
     * is live at a time: _GET_ENTITIES_NEAR_POINT fills it with type 1 (peds:
     * crowd_peds) or 2 (vehicles: crowd_vehs) and returns the count + 100;
     * GET_ITEMSET_SIZE reads that size (crowd_noret: it leaves the return
     * cell untouched, no zeroing either); DESTROY_ITEMSET frees it.
     * crowd_new / crowd_free: sets created / destroyed; crowd_near_n: near
     * calls; crowd_bad_arg: a crowd native with a handle that is not the live
     * set, a radius other than 50 m, a type outside 1..2, a position other
     * than M.coords, or a create while a set is live; crowd_same_step: two
     * creates in one step (same M.qpc); crowd_types: the near types in order. */
    int crowd_handle_set, crowd_noret;
    int32_t crowd_handle, crowd_peds, crowd_vehs;
    uint64_t crowd_live, crowd_live_type, crowd_last_qpc;
    uint32_t crowd_new, crowd_free, crowd_near_n, crowd_bad_arg, crowd_same_step;
    uint8_t crowd_types[64];
    uint32_t wanted_sets;
    uint64_t wanted_vals[16];
    char hook_log[4096];
    size_t hook_log_len;
    /* Timer: GET_GAME_TIMER = timer_ms; the test advances it. */
    uint32_t timer_ms;
    /* OS. */
    uint64_t os_calls;
    wchar_t names[MOCK_MAX_NAMES][80];
    int nnames;
    const uint8_t *plan;
    size_t plan_len;
    int plan_mode; /* 0 present, 1 missing, 2 short read, 3 too large */
    int log_exists;
    char log[MOCK_LOG_CAP];
    size_t log_len;
    const wchar_t *env_sha;
    long env_sha_len;
    const wchar_t *env_nonce;
    long env_nonce_len;
    uint64_t wall;
    uint64_t qpc;   /* us; advanced by mock_tick */
    /* FIX-6: the module list (default: four non-image modules and five image modules
     * C:\fake\Larp\cache\images\larp-image-<hex>.dll; only ...0123456789abcdef.dll, based at
     * M.image_mapped, carries LB_GAME_BUILD_TS), the snapshot and name failures, the disk
     * that o_open accepts (five leaves), the leaf o_open was given, and o_base's override. */
    mock_mod mods[MOCK_MAX_MODS];
    int nmods;
    int snapshot_fails;
    int path_fails_at; /* 1-based module index whose name read fails; 0 none */
    wchar_t disk[MOCK_MAX_DISK][40];
    int ndisk;
    wchar_t opened[64];
    const uint8_t *base_override;
    int image_open_fails;
    const uint8_t *image_file;
    size_t image_file_len;
    const uint8_t *image_mapped;
} mock_state;

extern mock_state M;
extern const lb_hook_v1 MOCK_HOOK;
/* R20 S3a: the hook table without the minor-1 spawn entry (an old backend). */
extern const lb_hook_v1 MOCK_HOOK_OLD;
extern const lb_os MOCK_OS;

void mock_reset(void);
/* Named objects (the host's arm event, a pre-existing marker or mutex). */
void mock_name_add(const wchar_t *name);
void mock_name_remove(const wchar_t *name);
int mock_name_has(const wchar_t *name);
/* FIX-6: modules. Add one (base NULL = the game map); find one by path; drop every
 * "\cache\images\" module. mock_header: a fresh 4096-byte header page (MZ, PE, machine,
 * TimeDateStamp) from a pool of MOCK_HDR_SLOTS, reset by mock_reset. */
int mock_mod_add(const wchar_t *path, const uint8_t *base);
int mock_mod_find(const wchar_t *path);
void mock_mods_drop_images(void);
uint8_t *mock_header(uint16_t machine, uint32_t ts);
#define MOCK_GAME_PATH L"C:\\fake\\Larp\\cache\\images\\larp-image-0123456789abcdef.dll"
#define MOCK_GAME_LEAF L"larp-image-0123456789abcdef.dll"
/* Build the synthetic image pair holding handlers for every manifest id. */
void mock_image_build(void);
/* Count the log lines starting (after "<t> ") with `event`. */
int mock_log_count(const char *event);
int mock_log_has(const char *text);
/* V1-8 MO-1b: calls of `id` so far, and the M.calls number of its last call (0: none). */
uint64_t mock_calls_of(uint64_t id);
uint64_t mock_last_call_of(uint64_t id);

#endif
