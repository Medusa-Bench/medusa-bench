/* SPDX-License-Identifier: MIT */
#include "mock.h"
#include "pe_build.h"
#include "../gen/manifest_1_0_2_1.h"
#include <string.h>
#include <wchar.h>

/* H1: sin for the mock's forward speed (range-reduced Taylor, |err| < 1e-4). */
static float mock_sin(float x)
{
    float x2;
    while (x > 3.14159265f) {
        x -= 6.2831853f;
    }
    while (x < -3.14159265f) {
        x += 6.2831853f;
    }
    if (x > 1.57079633f) {
        x = 3.14159265f - x;
    } else if (x < -1.57079633f) {
        x = -3.14159265f - x;
    }
    x2 = x * x;
    return x * (1.0f - x2 / 6.0f * (1.0f - x2 / 20.0f * (1.0f - x2 / 42.0f * (1.0f - x2 / 72.0f))));
}

mock_state M;
static pe_pair PE;
/* The mapped game image: PE.map with FileHeader.TimeDateStamp = LB_GAME_BUILD_TS (FIX-6). */
static uint8_t GAME_MAP[PE_MAP_CAP];
static uint8_t HDR[MOCK_HDR_SLOTS][4096];
static int NHDR;

uint8_t *mock_header(uint16_t machine, uint32_t ts)
{
    uint8_t *h;
    if (NHDR >= MOCK_HDR_SLOTS) {
        return NULL;
    }
    h = HDR[NHDR++];
    memset(h, 0, 4096);
    h[0] = 'M';
    h[1] = 'Z';
    h[0x3C] = 0x80;
    memcpy(h + 0x80, "PE\0\0", 4);
    memcpy(h + 0x84, &machine, 2);
    memcpy(h + 0x88, &ts, 4);
    return h;
}

int mock_mod_add(const wchar_t *path, const uint8_t *base)
{
    if (M.nmods >= MOCK_MAX_MODS || wcslen(path) >= 300) {
        return -1;
    }
    wcscpy(M.mods[M.nmods].path, path);
    M.mods[M.nmods].len = 0;
    M.mods[M.nmods].base = base;
    return M.nmods++;
}

int mock_mod_find(const wchar_t *path)
{
    int i;
    for (i = 0; i < M.nmods; i++) {
        if (wcscmp(M.mods[i].path, path) == 0) {
            return i;
        }
    }
    return -1;
}

void mock_mods_drop_images(void)
{
    int i, k = 0;
    for (i = 0; i < M.nmods; i++) {
        if (wcsstr(M.mods[i].path, L"\\cache\\images\\") == NULL) {
            M.mods[k++] = M.mods[i];
        }
    }
    M.nmods = k;
}

static void mock_mods_default(void)
{
    static const wchar_t *const leaves[5] = {L"larp-image-2d3fbea0ca5034e7.dll", L"larp-image-45D7EBA75627FECC.dll", MOCK_GAME_LEAF, L"larp-image-cb71456919aada87.dll",
                                             L"larp-image-f2a1938cf34f2ba6.dll"};
    static const uint32_t stamps[5] = {1774626939u, 1788187886u, 0u, 1675838182u, 1783992619u};
    wchar_t p[300];
    int i;
    NHDR = 0;
    mock_mod_add(L"C:\\fake\\Larp\\bin\\larp.exe", mock_header(0x8664, 1u));
    mock_mod_add(L"C:\\Windows\\SYSTEM32\\ntdll.dll", mock_header(0x8664, 2u));
    mock_mod_add(L"C:\\Windows\\System32\\KERNEL32.DLL", mock_header(0x8664, 3u));
    mock_mod_add(L"C:\\fake\\Larp\\bin\\ViceHook.dll", mock_header(0x8664, 4u));
    for (i = 0; i < 5; i++) {
        wcscpy(p, L"C:\\fake\\Larp\\cache\\images\\");
        wcscat(p, leaves[i]);
        mock_mod_add(p, stamps[i] == 0 ? NULL : mock_header(0x8664, stamps[i]));
        wcscpy(M.disk[M.ndisk++], leaves[i]);
    }
}

void mock_reset(void)
{
    memset(&M, 0, sizeof M);
    M.game_build = (uint32_t)LB_GAME_BUILD_TS;
    M.hook_version = 0x000600u;
    M.player = 7;
    M.camera = 5;
    M.clock_hours = -1;
    M.clock_minutes = -1;
    M.coords_follow_teleport = 1;
    M.has_collision = 1;
    M.cam_rendering = 1;
    M.frame_step = 1;
    M.seat_takes = 1;
    M.unseat_takes = 1;
    M.player_health = 200;
    M.wall = 1800000000000ull + 1000u;
    M.qpc = 1000000u;
    M.env_sha_len = -1;
    M.env_nonce_len = -1;
    mock_image_build();
    mock_mods_default();
}

static int wsame(const wchar_t *a, const wchar_t *b) { return wcscmp(a, b) == 0; }

void mock_name_add(const wchar_t *name)
{
    if (M.nnames < MOCK_MAX_NAMES && !mock_name_has(name)) {
        wcsncpy(M.names[M.nnames], name, 79);
        M.names[M.nnames][79] = 0;
        M.nnames++;
    }
}

void mock_name_remove(const wchar_t *name)
{
    int i;
    for (i = 0; i < M.nnames; i++) {
        if (wsame(M.names[i], name)) {
            memmove(M.names[i], M.names[M.nnames - 1], sizeof M.names[0]);
            M.nnames--;
            return;
        }
    }
}

int mock_name_has(const wchar_t *name)
{
    int i;
    for (i = 0; i < M.nnames; i++) {
        if (wsame(M.names[i], name)) {
            return 1;
        }
    }
    return 0;
}

/* ---------------------------------------------------------------- hook */

static const char *h_backend(void) { return "mock"; }
static uint32_t h_build(void) { return M.game_build; }
static uint32_t h_hookv(void) { return M.hook_version; }
static void h_caps(lb_caps *c)
{
    memset(c, 0, sizeof *c);
    c->size = sizeof *c;
    c->spawn = M.no_spawn_cap ? 0 : 1; /* R20 S3a */
}
static int h_exists(uint64_t id) { return id != M.missing_id; }

static uint64_t fbits(float f)
{
    uint32_t b;
    memcpy(&b, &f, 4);
    return b;
}

static int h_call(uint64_t id, const uint64_t *args, uint32_t nargs, uint64_t *ret, uint32_t nret)
{
    uint32_t i;
    M.calls++;
    {
        int k;
        for (k = 0; k < M.ncnt && M.cnt_id[k] != id; k++) {
        }
        if (k == M.ncnt && M.ncnt < (int)(sizeof M.cnt_id / sizeof M.cnt_id[0])) {
            M.cnt_id[M.ncnt++] = id;
        }
        if (k < M.ncnt) {
            M.cnt[k]++;
            M.cnt_last[k] = M.calls;
        }
    }
    if (M.ex_watch != 0 && id == M.ex_watch && M.ex_first_qpc == 0) {
        M.ex_first_qpc = M.qpc;
    }
    if (id == M.calls_by_id_id) {
        M.calls_by_id++;
    }
    if (M.trace_id != 0 && id == M.trace_id && M.trace_n < 64) {
        M.trace_val[M.trace_n] = M.trace_arg < nargs ? args[M.trace_arg] : 0;
        M.trace_qpc[M.trace_n] = M.qpc;
        M.trace_n++;
    }
    if (M.nseq < sizeof M.seq / sizeof M.seq[0]) {
        M.seq[M.nseq++] = id;
    }
    if (M.cap_id != 0 && id == M.cap_id) {
        M.cap_n = nargs;
        M.cap_calls++;
        M.cap_log_len = M.log_len;
        for (i = 0; i < nargs && i < 16; i++) {
            M.cap_args[i] = args[i];
        }
    }
    for (i = 0; i < nret && !(M.crowd_noret && id == LB_DN_CROWD_SIZE); i++) {
        ret[i] = 0;
    }
    if (M.all_zero) {
        return LB_OK; /* SECDR-2: a faulted native reads as zeros */
    }
    if (id == LB_DN_VEH_SEAT && nargs >= 5) {
        for (i = 0; i < 5; i++) {
            M.seat_args[i] = args[i];
        }
        M.seat_qpc = M.qpc;
        if (M.seat_takes && args[0] == M.player && args[1] == M.player_hi && args[2] == M.veh_cells[0] && args[3] == M.veh_cells[1]) {
            M.seated = 1;
        }
        if (M.seat_player_change) {
            M.player += 100;
        }
        return LB_OK;
    }
    if (id == LB_DN_VEH_IN && nargs >= 7 && nret) {
        ret[0] = (M.seated && args[0] == M.player && args[1] == M.player_hi && args[2] == M.veh_cells[0] && args[3] == M.veh_cells[1]) ? 1u : 0u;
        return LB_OK;
    }
    if (id == LB_DN_PED_IN_ANY && nargs >= 5 && nret) {
        ret[0] = (M.seated && args[0] == M.player && args[1] == M.player_hi) ? 1u : 0u;
        return LB_OK;
    }
    if (id == LB_DN_SEAT_PED && nargs >= 3 && nret >= 2) {
        int drv = (uint32_t)args[2] == 0xFFFFFFFFu && args[0] == M.veh_cells[0] && args[1] == M.veh_cells[1] && M.seated;
        int s0 = (uint32_t)args[2] == 0u && M.other_ped != 0;
        ret[0] = drv ? M.player : (s0 ? M.other_ped : 0u);
        ret[1] = drv ? M.player_hi : (s0 ? M.other_ped : 0u);
        return LB_OK;
    }
    if (id == LB_DN_PED_PLACE && nargs >= 8) {
        for (i = 0; i < 8; i++) {
            M.place_args[i] = args[i];
        }
        if (args[0] == M.player && args[1] == M.player_hi) {
            M.place_n++;
            if (M.place_takes) {
                M.seated = 0;
            }
        }
        return LB_OK;
    }
    if (id == LB_DN_ON_FOOT && nargs >= 2 && nret) {
        ret[0] = (!M.foot_never && !M.seated && args[0] == M.player && args[1] == M.player_hi) ? 1u : 0u;
        return LB_OK;
    }
    if (id == LB_DN_LEAVE && nargs >= 4) {
        if (M.leave_takes && args[0] == M.player && args[1] == M.player_hi && args[2] == 0 && args[3] == 0) {
            M.seated = 0;
        }
        return LB_OK;
    }
    if (id == LB_DN_UNSEAT && nargs >= 4) {
        if (M.unseat_takes && args[0] == M.player && args[1] == M.player_hi) {
            M.seated = 0;
        }
        return LB_OK;
    }
    if ((id == LB_DN_PLAYER_DEAD || id == LB_DN_PLAYER_HEALTH || id == LB_DN_PLAYER_WATER) && nargs >= 2 && nret) {
        int me = args[0] == M.player && args[1] == M.player_hi;
        M.guard_calls++;
        ret[0] = id == LB_DN_PLAYER_HEALTH ? (uint64_t)(uint32_t)(me ? M.player_health : 0) : (uint64_t)(me && (id == LB_DN_PLAYER_DEAD ? M.player_dead : M.player_water));
        return LB_OK;
    }
    if (id == LB_DN_WANTED_GET_MAX && nret) {
        ret[0] = (uint64_t)(uint32_t)M.wanted_max_read;
        return LB_OK;
    }
    if (id == LB_DN_WANTED_LEVEL && nret) {
        ret[0] = (uint64_t)(uint32_t)M.wanted_level;
        return LB_OK;
    }
    /* R26 S8: the crowd item sets. */
    if (id == LB_DN_CROWD_SET_NEW && nargs == 1 && nret) {
        int32_t h = M.crowd_handle_set ? M.crowd_handle : (int32_t)(0x40 + M.crowd_new + 1);
        if (args[0] != 1u || M.crowd_live != 0) {
            M.crowd_bad_arg++;
        }
        if (M.crowd_new > 0 && M.crowd_last_qpc == M.qpc) {
            M.crowd_same_step++;
        }
        M.crowd_last_qpc = M.qpc;
        ret[0] = (uint64_t)(uint32_t)h;
        if (h > 0) {
            M.crowd_new++;
            M.crowd_live = (uint64_t)(uint32_t)h;
            M.crowd_live_type = 0;
        }
        return LB_OK;
    }
    if (id == LB_DN_CROWD_NEAR && nargs == 5 && nret) {
        uint64_t xy = fbits(M.coords[0]) | (fbits(M.coords[1]) << 32);
        if (M.crowd_live == 0 || args[3] != M.crowd_live || args[2] != fbits(50.0f) || (args[4] != 1u && args[4] != 2u) || args[0] != xy || args[1] != fbits(M.coords[2])) {
            M.crowd_bad_arg++;
            return LB_OK;
        }
        if (M.crowd_near_n < sizeof M.crowd_types) {
            M.crowd_types[M.crowd_near_n] = (uint8_t)args[4];
        }
        M.crowd_near_n++;
        M.crowd_live_type = args[4];
        ret[0] = (uint64_t)(uint32_t)((args[4] == 1u ? M.crowd_peds : M.crowd_vehs) + 100);
        return LB_OK;
    }
    if (id == LB_DN_CROWD_SIZE && nargs == 1 && nret) {
        if (M.crowd_live == 0 || args[0] != M.crowd_live) {
            M.crowd_bad_arg++;
            return LB_OK;
        }
        if (!M.crowd_noret) {
            ret[0] = M.crowd_live_type == 1u ? (uint64_t)(uint32_t)M.crowd_peds : (M.crowd_live_type == 2u ? (uint64_t)(uint32_t)M.crowd_vehs : 0u);
        }
        return LB_OK;
    }
    if (id == LB_DN_CROWD_SET_FREE && nargs == 1) {
        if (M.crowd_live == 0 || args[0] != M.crowd_live) {
            M.crowd_bad_arg++;
            return LB_OK;
        }
        M.crowd_live = 0;
        M.crowd_free++;
        return LB_OK;
    }
    if (id == LB_DN_WANTED_RESTORE && nargs >= 1) {
        /* SET_MAX_WANTED_LEVEL: the plan's wanted_max and the restore share the id. */
        if (M.wanted_sets < 16) {
            M.wanted_vals[M.wanted_sets] = args[0];
        }
        M.wanted_sets++;
        return LB_OK;
    }
    if (nargs >= 2 && M.veh_cells[0] != 0 && args[0] == M.veh_cells[0] && args[1] == M.veh_cells[1]) {
        /* R21 S4b: a native on the spawned vehicle. */
        if (id == LB_DN_VEH_COORDS && nret >= 2) {
            float dt = (float)(M.qpc - M.veh_t) / 1000000.0f;
            int moving = !M.veh_frozen_m && !(M.veh_stuck && (M.veh_stuck_until == 0 || M.qpc < M.veh_stuck_until));
            for (i = 0; i < 3 && moving; i++) {
                M.veh_pos[i] += M.veh_vel[i] * dt;
            }
            if (M.veh_fall != 0.0f && M.veh_t < M.veh_fall_until && !M.veh_frozen_m) {
                /* F7: airborne after the spawn, until veh_fall_until (the part of this read's span before it). */
                uint64_t end = M.qpc < M.veh_fall_until ? M.qpc : M.veh_fall_until;
                M.veh_pos[2] -= M.veh_fall * ((float)(end - M.veh_t) / 1000000.0f);
            }
            M.veh_t = M.qpc;
            ret[0] = fbits(M.veh_pos[0]) | (fbits(M.veh_pos[1]) << 32);
            ret[1] = fbits(M.veh_pos[2]);
            return LB_OK;
        }
        if (id == LB_DN_VEH_GROUND && nargs >= 5) {
            /* F7: SET_VEHICLE_ON_GROUND_PROPERLY: returns 1; ends the fall when it takes. */
            for (i = 0; i < 5; i++) {
                M.ground_args[i] = args[i];
            }
            M.ground_n++;
            M.ground_qpc = M.qpc;
            if (M.ground_takes) {
                M.veh_fall_until = 0;
            }
            if (nret >= 1) {
                ret[0] = 1;
            }
            return LB_OK;
        }
        if (id == LB_DN_VEH_VELOCITY && nargs >= 4) {
            uint32_t b[3];
            b[0] = (uint32_t)args[2];
            b[1] = (uint32_t)(args[2] >> 32);
            b[2] = (uint32_t)args[3];
            for (i = 0; i < 3; i++) {
                memcpy(&M.veh_vel[i], &b[i], 4);
            }
            M.vel_n++;
            return LB_OK;
        }
        if (id == LB_DN_VEH_HEADING && nargs >= 3) {
            uint32_t b = (uint32_t)args[2];
            memcpy(&M.veh_hd, &b, 4);
            M.hd_n++;
            return LB_OK;
        }
        if (id == LB_DN_VEH_STOP && nargs >= 3) {
            /* H1: SET_VEHICLE_FORWARD_SPEED: speed 0 is the teardown stop;
             * otherwise the velocity is the speed along the last heading
             * (0 faces +y, counter-clockwise), nothing vertical. */
            uint32_t b = (uint32_t)args[2];
            float sp;
            memcpy(&sp, &b, 4);
            if (sp == 0.0f) {
                M.veh_vel[0] = M.veh_vel[1] = M.veh_vel[2] = 0.0f;
                M.stop_n++;
            } else {
                M.veh_vel[0] = -sp * mock_sin(M.veh_hd);
                M.veh_vel[1] = sp * mock_sin(M.veh_hd + 1.57079633f);
                M.veh_vel[2] = sp * M.veh_grade;
                M.vel_n++;
                M.fwd_n++;
            }
            return LB_OK;
        }
        if (id == LB_DN_VEH_FREEZE && nargs >= 3) {
            M.veh_frozen_m = args[2] != 0;
            M.veh_freeze_n++;
            return LB_OK;
        }
    }
    if (id == LB_DN_PLAYER_PED_ID && nret) {
        ret[0] = M.player; /* V1-5b.1: an entity is two cells */
        if (nret >= 2) {
            ret[1] = M.player_hi;
        }
    } else if (id == LB_DN_GAME_TIMER && nret) {
        ret[0] = M.timer_ms;
    } else if (id == LB_DN_ENTITY_COORDS && nret >= 2) {
        /* ViceHook Vector3: x, y packed in cell 0; z in cell 1. */
        ret[0] = fbits(M.coords[0]) | (fbits(M.coords[1]) << 32);
        ret[1] = fbits(M.coords[2]);
    } else if (id == LB_DN_HAS_COLLISION && nret) {
        ret[0] = M.has_collision;
    } else if (id == LB_DN_CLOCK_HOURS && nret) {
        int stale = M.clock_stale && M.qpc == M.clock_set_qpc;
        ret[0] = M.clock_hours >= 0 ? (uint64_t)M.clock_hours : (stale ? M.prev_hour : M.last_hour);
    } else if (id == LB_DN_CLOCK_MINUTES && nret) {
        int stale = M.clock_stale && M.qpc == M.clock_set_qpc;
        ret[0] = M.clock_minutes >= 0 ? (uint64_t)M.clock_minutes : (stale ? M.prev_min : M.last_min);
    } else if (id == LB_DN_FIRE_COUNT && nret) {
        ret[0] = (uint64_t)(int64_t)M.fires_left;
    } else if (id == LB_DN_WEATHER_NEXT && nret) {
        ret[0] = M.weather_next != 0 ? M.weather_next : M.last_weather;
    } else if (id == LB_NATIVES[LB_IDX_WEATHER].native_id && nargs >= 1) {
        M.last_weather = args[0];
    } else if (id == LB_NATIVES[LB_IDX_CLOCK].native_id && nargs >= 2) {
        M.prev_hour = M.last_hour;
        M.prev_min = M.last_min;
        M.last_hour = args[0];
        M.last_min = args[1];
        M.clock_set_qpc = M.qpc;
    } else if (id == LB_NATIVES[LB_IDX_TELEPORT].native_id && nargs >= 4 && M.coords_follow_teleport) {
        /* V1-5b.1: entity in args[0..1], the packed v3 in args[2] (x | y << 32) and args[3] (z). */
        uint32_t b[3];
        b[0] = (uint32_t)args[2];
        b[1] = (uint32_t)(args[2] >> 32);
        b[2] = (uint32_t)args[3];
        for (i = 0; i < 3; i++) {
            memcpy(&M.coords[i], &b[i], 4);
        }
    } else if (id == LB_NATIVES[LB_IDX_CAM_CREATE].native_id && nret) {
        ret[0] = M.camera;
    } else if (id == LB_NATIVES[LB_IDX_CAM_COORD].native_id && nargs >= 3) {
        /* V1-8: handle, packed x | y << 32, z. */
        uint32_t b[3];
        b[0] = (uint32_t)args[1];
        b[1] = (uint32_t)(args[1] >> 32);
        b[2] = (uint32_t)args[2];
        for (i = 0; i < 3; i++) {
            memcpy(&M.cam_pos[i], &b[i], 4);
        }
    } else if (id == LB_DN_CAM_RENDERING && nret) {
        ret[0] = M.cam_rendering;
    } else if (id == LB_DN_FRAME_COUNT && nret) {
        ret[0] = M.frame_count;
    } else if (id == LB_DN_VEH_EXISTS && M.veh_exists_fail) {
        return LB_E_FAULT;
    } else if (id == LB_DN_VEH_EXISTS && nargs >= 2 && nret) {
        /* R20 S3a: true only for the spawned vehicle's cells while it exists. */
        if (M.veh_queued && M.frame_count >= M.veh_gone_at) {
            M.veh_exists = 0;
        }
        ret[0] = (M.veh_exists && args[0] == M.veh_cells[0] && args[1] == M.veh_cells[1]) ? 1u : 0u;
    } else if (id == LB_DN_VEH_MISSION && nargs >= 4) {
        for (i = 0; i < 4; i++) {
            M.mission_args[i] = args[i];
        }
    } else if ((id == LB_DN_VEH_DELETE || id == LB_DN_VEH_DELETE_ENTITY) && nargs >= 1) {
        /* R20 S3a: the pointer to the Director's 16-byte aligned 2-cell buffer. */
        uint64_t *buf = (uint64_t *)(uintptr_t)args[0];
        if (buf == NULL || ((uintptr_t)buf & 15u) != 0 || buf[0] != M.veh_cells[0] || buf[1] != M.veh_cells[1]) {
            M.del_bad++;
        } else if (M.veh_sticky < (id == LB_DN_VEH_DELETE ? 1 : 2)) {
            if (M.veh_defer == 0) {
                M.veh_exists = 0;
            } else if (!M.veh_queued) {
                M.veh_queued = 1;
                M.veh_gone_at = M.frame_count + M.veh_defer;
            }
            buf[0] = 0;
            buf[1] = 0;
        }
    } else if (id == LB_DN_FINAL_CAM_COORD && nret >= 2) {
        ret[0] = fbits(M.cam_pos[0] + M.cam_off[0]) | (fbits(M.cam_pos[1] + M.cam_off[1]) << 32);
        ret[1] = fbits(M.cam_pos[2] + M.cam_off[2]);
    }
    return LB_OK;
}

static int h_owner(void) { return 2; }
static int h_entities(uint32_t k) { (void)k; return LB_E_UNSUPPORTED; }
static uint32_t h_faults(uint32_t m) { (void)m; return 0; }
static void h_log(const char *l)
{
    size_t n = strlen(l);
    if (strncmp(l, "lbench-director: SPAWN_GATE ", 28) == 0) {
        M.gate_at = M.calls;
        M.gate_n++;
    }
    if (M.hook_log_len + n + 1 < sizeof M.hook_log) {
        memcpy(M.hook_log + M.hook_log_len, l, n);
        M.hook_log_len += n;
        M.hook_log[M.hook_log_len++] = '\n';
        M.hook_log[M.hook_log_len] = 0;
    }
}

/* R20 S3a: the spawn entry (blocking in the real backend: here M.qpc moves on). */
static int h_spawn(uint64_t key, const float pos[3], float heading, uint64_t out[2])
{
    M.spawn_calls++;
    M.spawn_key = key;
    M.spawn_pos[0] = pos[0];
    M.spawn_pos[1] = pos[1];
    M.spawn_pos[2] = pos[2];
    M.spawn_hd = heading;
    M.spawn_at = M.calls;
    M.spawn_qpc = M.qpc;
    M.veh_pos[0] = pos[0];
    M.veh_pos[1] = pos[1];
    M.veh_pos[2] = pos[2];
    /* OL2: a new vehicle is never frozen and stands still (the mock models one
     * vehicle at a time; an earlier drive's teardown froze its own). */
    M.veh_frozen_m = 0;
    M.veh_vel[0] = M.veh_vel[1] = M.veh_vel[2] = 0.0f;
    M.veh_t = M.qpc;
    M.qpc += M.spawn_block_us;
    M.timer_ms = (uint32_t)(M.qpc / 1000u);
    if (M.spawn_set_wall != 0) {
        M.wall = M.spawn_set_wall;
    }
    if (M.spawn_drop_event) {
        int i;
        for (i = M.nnames - 1; i >= 0; i--) {
            if (wcsncmp(M.names[i], L"Local\\lbench-arm-", 17) == 0) {
                memmove(M.names[i], M.names[M.nnames - 1], sizeof M.names[0]);
                M.nnames--;
            }
        }
    }
    out[0] = 0;
    out[1] = 0;
    if (M.spawn_rc != LB_OK) {
        return M.spawn_rc;
    }
    if (M.spawn_out[0] == 0 && M.spawn_out[1] == 0) {
        M.spawn_out[0] = 0x5A11u;
        M.spawn_out[1] = 0x7E1u;
    }
    out[0] = M.spawn_out[0];
    out[1] = M.spawn_out[1];
    M.veh_cells[0] = out[0];
    M.veh_cells[1] = out[1];
    M.veh_exists = 1;
    return LB_OK;
}

const lb_hook_v1 MOCK_HOOK = {sizeof(lb_hook_v1), LB_HOOK_ABI, LB_HOOK_MINOR, h_backend, h_build, h_hookv, h_caps, h_exists, h_call, h_owner, h_entities, h_faults, h_log, h_spawn};
/* R20 S3a: a minor-0 table (size up to log; no spawn entry). */
const lb_hook_v1 MOCK_HOOK_OLD = {(uint32_t)offsetof(lb_hook_v1, spawn_vehicle), LB_HOOK_ABI, 0u, h_backend, h_build, h_hookv, h_caps, h_exists, h_call, h_owner, h_entities, h_faults, h_log, NULL};

/* ---------------------------------------------------------------- os */

static int named(const wchar_t *name)
{
    M.os_calls++;
    if (mock_name_has(name)) {
        return LB_OBJ_EXISTS;
    }
    mock_name_add(name);
    return LB_OBJ_CREATED;
}

static int o_mutex(const wchar_t *n) { return named(n); }
static int o_marker(const wchar_t *n) { return named(n); }
static int o_event(const wchar_t *n) { M.os_calls++; M.event_calls++; return mock_name_has(n); }

static int o_root(wchar_t *out, size_t cap)
{
    M.os_calls++;
    if (cap < 16) {
        return 0;
    }
    wcscpy(out, L"C:\\fake\\Larp");
    return 1;
}

static int o_read(const wchar_t *path, uint8_t *buf, size_t cap, size_t *len)
{
    (void)path;
    M.os_calls++;
    if (M.plan_mode == 1 || M.plan == NULL) {
        return LB_READ_MISSING;
    }
    if (M.plan_mode == 3 || M.plan_len > cap) {
        return LB_READ_TOO_LARGE;
    }
    if (M.plan_mode == 2) {
        return LB_READ_SHORT;
    }
    memcpy(buf, M.plan, M.plan_len);
    *len = M.plan_len;
    return LB_READ_OK;
}

static int o_log_create(const wchar_t *p)
{
    (void)p;
    M.os_calls++;
    return M.log_exists ? LB_OBJ_EXISTS : 0;
}

static int o_log_write(const char *b, size_t n)
{
    M.os_calls++;
    if (M.log_len + n > MOCK_LOG_CAP) {
        return -1;
    }
    memcpy(M.log + M.log_len, b, n);
    M.log_len += n;
    return 0;
}

static long env(const wchar_t *v, long len, wchar_t *buf, size_t cap)
{
    if (len < 0) {
        return -1;
    }
    if ((size_t)len + 1 > cap) {
        return len + 1;
    }
    memcpy(buf, v, (size_t)len * sizeof(wchar_t));
    buf[len] = 0;
    return len;
}

static long o_env(const wchar_t *name, wchar_t *buf, size_t cap)
{
    M.os_calls++;
    if (wcscmp(name, L"LBENCH_PLAN_SHA256") == 0) {
        return env(M.env_sha, M.env_sha_len, buf, cap);
    }
    if (wcscmp(name, L"LBENCH_PLAN_NONCE") == 0) {
        return env(M.env_nonce, M.env_nonce_len, buf, cap);
    }
    return -1;
}

static uint64_t o_wall(void) { M.os_calls++; return M.wall; }
static uint64_t o_qpc(void) { return M.qpc; }

static int o_snapshot(void)
{
    M.os_calls++;
    return M.snapshot_fails ? -1 : M.nmods;
}

static int o_mpath(uint32_t i, wchar_t *path, size_t cap, size_t *len, const uint8_t **base)
{
    size_t n;
    M.os_calls++;
    if (i >= (uint32_t)M.nmods || (M.path_fails_at != 0 && i + 1 == (uint32_t)M.path_fails_at)) {
        return -1;
    }
    n = M.mods[i].len != 0 ? M.mods[i].len : wcslen(M.mods[i].path);
    if (n + 1 > cap || n + 1 > 300) {
        return -1;
    }
    memcpy(path, M.mods[i].path, (n + 1) * sizeof(wchar_t));
    *len = n;
    *base = M.mods[i].base != NULL ? M.mods[i].base : M.image_mapped;
    return 0;
}

static int o_open(const wchar_t *root, const wchar_t *name, uint64_t *size)
{
    int i, on_disk = 0;
    (void)root;
    M.os_calls++;
    wcsncpy(M.opened, name, 63);
    M.opened[63] = 0;
    if (M.image_open_fails) {
        return -1;
    }
    for (i = 0; i < M.ndisk; i++) {
        on_disk |= wcscmp(M.disk[i], name) == 0;
    }
    if (!on_disk) {
        return -1;
    }
    *size = M.image_file_len;
    return 0;
}

static int o_iread(uint64_t off, uint8_t *buf, uint32_t len)
{
    if (off > M.image_file_len || len > M.image_file_len - off) {
        return -1;
    }
    memcpy(buf, M.image_file + off, len);
    return 0;
}

static void o_close(void) {}
static const uint8_t *o_base(const wchar_t *name) { (void)name; return M.base_override != NULL ? M.base_override : M.image_mapped; }

const lb_os MOCK_OS = {o_mutex, o_marker, o_event, o_root, o_read, o_log_create, o_log_write, o_env, o_wall, o_qpc, o_snapshot, o_mpath, o_open, o_iread, o_close, o_base};

void mock_image_build(void)
{
    uint64_t ids[128]; /* R23: 64 -> 128 (more Director natives) */
    int n = 0;
    uint32_t i;
    int k, seen;
    for (i = 0; i < LB_NATIVE_COUNT + LB_DNATIVE_COUNT; i++) {
        uint64_t id = i < LB_NATIVE_COUNT ? LB_NATIVES[i].native_id : LB_DNATIVES[i - LB_NATIVE_COUNT].native_id;
        seen = 0;
        for (k = 0; k < n; k++) {
            seen |= ids[k] == id;
        }
        if (!seen && n < (int)(sizeof ids / sizeof ids[0])) {
            ids[n++] = id;
        }
    }
    pe_build(&PE, ids, n);
    M.image_file = PE.file;
    M.image_file_len = PE.file_len;
    /* FIX-6: the mapped game header carries the game build stamp. */
    {
        uint32_t lfanew, ts = (uint32_t)LB_GAME_BUILD_TS;
        memcpy(GAME_MAP, PE.map, PE_MAP_CAP);
        memcpy(&lfanew, GAME_MAP + 0x3C, 4);
        memcpy(GAME_MAP + lfanew + 8, &ts, 4);
    }
    M.image_mapped = GAME_MAP;
}

int mock_log_count(const char *event)
{
    int n = 0;
    size_t i = 0, el = strlen(event);
    while (i < M.log_len) {
        size_t j = i;
        while (j < M.log_len && M.log[j] != '\n') {
            j++;
        }
        {
            size_t s = i;
            while (s < j && M.log[s] != ' ') {
                s++;
            }
            if (s + 1 + el <= j && memcmp(M.log + s + 1, event, el) == 0 && (s + 1 + el == j || M.log[s + 1 + el] == ' ')) {
                n++;
            }
        }
        i = j + 1;
    }
    return n;
}

int mock_log_has(const char *text)
{
    size_t n = strlen(text), i;
    for (i = 0; i + n <= M.log_len; i++) {
        if (memcmp(M.log + i, text, n) == 0) {
            return 1;
        }
    }
    return 0;
}

uint64_t mock_calls_of(uint64_t id)
{
    int k;
    for (k = 0; k < M.ncnt; k++) {
        if (M.cnt_id[k] == id) {
            return M.cnt[k];
        }
    }
    return 0;
}

uint64_t mock_last_call_of(uint64_t id)
{
    int k;
    for (k = 0; k < M.ncnt; k++) {
        if (M.cnt_id[k] == id) {
            return M.cnt_last[k];
        }
    }
    return 0;
}
