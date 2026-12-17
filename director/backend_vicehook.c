/* SPDX-License-Identifier: MIT */
/* Backend B1: ViceHook 0.6.0 (scriptRegister fiber loop, nativeInit /
 * nativePush64 / nativeCall), behind lb_hook_v1. Caps are reported
 * honestly: per_call_fault_status = 0, so the host scans ViceHook.log
 * (zero-fault budget). DllMain only registers the script (the SDK requires
 * registration at attach, README "DllMain ... scriptRegister"); every check
 * runs in the first fiber step. */
#include "vh_sdk.h"
#include "director.h"
#include <string.h>

extern const lb_os LB_OS_WIN;

static const char *vh_backend(void) { return "vicehook 0.6.0 61ea9b70"; }
static uint32_t vh_game_build(void) { return getGameVersion(); }
static uint32_t vh_hook_version(void) { return getHookVersion(); }

static void vh_caps(lb_caps *c)
{
    memset(c, 0, sizeof *c);
    c->size = sizeof *c;
    c->per_frame_tick = 1;
    c->per_call_fault_status = 0;
    c->max_arg_cells = 32;
    c->spawn = 1; /* R20 S3a: spawnVehicle (pinned 61ea9b70 src/spawn.cpp) */
}

static int vh_native_exists(uint64_t id) { return nativeExists(id) ? 1 : 0; }

/* The shim's one nativeInit call: its id is the caller's, which is always a
 * generated LB_DN_* constant or a decoded record's native_id (source gate). */
static int vh_native_call(uint64_t id, const uint64_t *args, uint32_t nargs, uint64_t *ret, uint32_t nret)
{
    uint64_t *r;
    uint32_t i;
    nativeInit(id);
    for (i = 0; i < nargs; i++) {
        nativePush64(args[i]);
    }
    r = nativeCall();
    for (i = 0; i < nret && i < 16; i++) {
        ret[i] = r ? r[i] : 0;
    }
    return LB_OK;
}

static int vh_owner_ready(void) { return 2; /* LB_ASSUMED: B1 has no owner query */ }
static int vh_entity_count(uint32_t kind) { (void)kind; return LB_E_UNSUPPORTED; }
static uint32_t vh_faults_since(uint32_t mark) { (void)mark; return 0; }
static void vh_log(const char *line) { logLine(line); }

/* R20 S3a (SECST-1, -2): the pinned spawnVehicle export, the only spawn path.
 * It runs on this script fiber and calls scriptWait itself until the create
 * task is done (at most 300 frames; a task still running then stays pinned
 * by ViceHook and FALSE comes back). */
static int vh_spawn_vehicle(uint64_t model_key, const float pos[3], float heading, uint64_t out[2])
{
    Vector3 p;
    Vehicle v;
    memset(&p, 0, sizeof p);
    memset(&v, 0, sizeof v);
    p.x = pos[0];
    p.y = pos[1];
    p.z = pos[2];
    out[0] = 0;
    out[1] = 0;
    if (!spawnVehicle(model_key, p, heading, &v)) {
        return LB_E_FAULT;
    }
    out[0] = v.a;
    out[1] = v.b;
    return LB_OK;
}

static const lb_hook_v1 HOOK = {
    sizeof(lb_hook_v1), LB_HOOK_ABI, LB_HOOK_MINOR, vh_backend, vh_game_build, vh_hook_version, vh_caps, vh_native_exists, vh_native_call, vh_owner_ready, vh_entity_count, vh_faults_since, vh_log, vh_spawn_vehicle,
};

static void script_main(void)
{
    lb_director_bind(&HOOK, &LB_OS_WIN);
    for (;;) {
        lb_director_step();
        scriptWait(0);
    }
}

/* The DLL entry (link /ENTRY:lb_dll_entry, no CRT startup: BUILD-DECISION,
 * the static UCRT startup imports the dynamic-loader lookups banned by
 * SECV14-4). It seeds the /GS cookie exactly as the CRT entry does, then
 * calls DllMain. */
void __cdecl __security_init_cookie(void);
BOOL APIENTRY DllMain(HMODULE module, DWORD reason, LPVOID reserved);

BOOL APIENTRY lb_dll_entry(HMODULE module, DWORD reason, LPVOID reserved)
{
    if (reason == DLL_PROCESS_ATTACH) {
        __security_init_cookie();
    }
    return DllMain(module, reason, reserved);
}

BOOL APIENTRY DllMain(HMODULE module, DWORD reason, LPVOID reserved)
{
    (void)reserved;
    if (reason == DLL_PROCESS_ATTACH) {
        scriptRegister(module, script_main);
    }
    if (reason == DLL_PROCESS_DETACH) {
        /* SECV14-1: nothing. No handle is closed (the mutex and the
         * consumed-arm marker outlive a reload), nothing freed, no native. */
    }
    return TRUE;
}
