/* SPDX-License-Identifier: MIT */
/* lb_hook_v1 (R11 6.2, append-only, versioned): the one table the Director
 * sees. Backend B1 (ViceHook 0.6.0) fills it in backend_vicehook.c; the
 * tests fill it with a mock. */
#ifndef LB_HOOK_V1_H
#define LB_HOOK_V1_H

#include <stdint.h>

#define LB_HOOK_ABI 1u
#define LB_HOOK_MINOR 1u /* R20 S3a: spawn_vehicle appended */

enum { LB_OK = 0, LB_E_UNSUPPORTED = -1, LB_E_NOT_READY = -2, LB_E_FAULT = -3, LB_E_UNBOUND = -4, LB_E_UNKNOWN = -5 };

typedef struct lb_caps {
    uint32_t size;
    uint8_t per_frame_tick;
    uint8_t per_call_fault_status; /* B1: 0 (the host scans ViceHook.log after each scene) */
    uint8_t owner_query;
    uint8_t entity_enum;
    uint8_t spawn;
    uint8_t overlay_text;
    uint8_t game_hud_text;
    uint32_t max_arg_cells;
} lb_caps;

typedef struct lb_hook_v1 {
    uint32_t size;
    uint16_t abi, minor;
    const char *(*backend)(void);
    uint32_t (*game_build)(void);   /* getGameVersion(): the title PE timestamp */
    uint32_t (*hook_version)(void); /* getHookVersion(): 0xMMmmpp */
    void (*get_caps)(lb_caps *);
    int (*native_exists)(uint64_t id);
    int (*native_call)(uint64_t id, const uint64_t *args, uint32_t nargs, uint64_t *ret, uint32_t nret);
    int (*owner_ready)(void);
    int (*entity_count)(uint32_t kind);
    uint32_t (*faults_since)(uint32_t mark);
    void (*log)(const char *line);
    /* Minor 1 (R20 S3a, SECST-1, -2): one vehicle through the backend's pinned
     * spawn export (B1: ViceHook spawnVehicle). Blocks until the game finished
     * the create task or the backend's frame cap ran out (B1: 300 frames).
     * pos = x, y, z (m), heading in radians; out = the entity's 2 cells (all
     * zero = none). LB_OK only when the backend reported success; the
     * Director checks the cells itself. A backend without caps.spawn leaves
     * it NULL; the Director reads it only when size, minor and caps.spawn say
     * it is there. */
    int (*spawn_vehicle)(uint64_t model_key, const float pos[3], float heading, uint64_t out[2]);
} lb_hook_v1;

#endif
