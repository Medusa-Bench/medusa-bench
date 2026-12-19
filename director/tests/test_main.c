/* SPDX-License-Identifier: MIT */
/* Director build acceptance A2-A5 (offline, mock lb_hook_v1 and lb_os) and
 * the decoder/env/budget parity harness. Built twice by
 * tools/director/test.cmd: x64, and x86 under MSVC /fsanitize=address.
 *
 *   director_tests.exe <fixtures.txt> <env-cases> <corpus dir> <v15b1-cases> <motion-cases> <motion-poses>
 *                      [<log out dir> [<stall log out dir> [<motion log out dir> [<world log out dir> [<seat log out dir>]]]]]
 *
 * Exit 0 only when every check passes. */
#include "../director.h"
#include "../image.h"
#include "../motion.h"
#include "../plan.h"
#include "../sha256.h"
#include "../dlog.h"
#include "mock.h"
#include "pe_build.h"

/* v0.3: the smoke fixture scene's settle record (packs/test/ld3-smoke timeline). */
#define SMOKE_SETTLE_MIN_MS 5000u
#define SMOKE_SETTLE_MAX_MS 10000u
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static int FAILS, PASSES;

#define CHECK(c, what)                                                     \
    do {                                                                   \
        if (c) {                                                           \
            PASSES++;                                                      \
        } else {                                                           \
            FAILS++;                                                       \
            printf("FAIL %s:%d %s\n", __FILE__, __LINE__, (what));         \
        }                                                                  \
    } while (0)

/* ---------------------------------------------------------------- fixtures */

/* R23 find 3: the world restore natives a weather scene's teardown adds
 * (override, unfreeze, wind, time scale, clock pause). */
#define WORLD_RESTORE_CALLS 5u
#define MAX_FIX 96
typedef struct {
    char name[40];
    char expect[40];
    uint8_t *b;
    size_t len;
} fixture;
static fixture FIX[MAX_FIX];
static int NFIX;

static int hexval(int c) { return c >= '0' && c <= '9' ? c - '0' : (c >= 'a' && c <= 'f' ? c - 'a' + 10 : (c >= 'A' && c <= 'F' ? c - 'A' + 10 : -1)); }

static size_t unhex(const char *s, size_t n, uint8_t *out)
{
    size_t i;
    for (i = 0; i + 1 < n + 1 && 2 * i + 1 < n; i++) {
        out[i] = (uint8_t)((hexval(s[2 * i]) << 4) | hexval(s[2 * i + 1]));
    }
    return n / 2;
}

static char *read_all(const char *path, size_t *len)
{
    FILE *f = fopen(path, "rb");
    char *b;
    long n;
    if (!f) {
        return NULL;
    }
    fseek(f, 0, SEEK_END);
    n = ftell(f);
    fseek(f, 0, SEEK_SET);
    b = (char *)malloc((size_t)n + 1);
    if (fread(b, 1, (size_t)n, f) != (size_t)n) {
        n = 0;
    }
    b[n] = 0;
    fclose(f);
    *len = (size_t)n;
    return b;
}

static void load_fixtures(const char *path)
{
    size_t len;
    char *t = read_all(path, &len), *line, *save = NULL;
    if (!t) {
        printf("FAIL cannot read %s\n", path);
        FAILS++;
        return;
    }
    for (line = strtok_s(t, "\r\n", &save); line; line = strtok_s(NULL, "\r\n", &save)) {
        char *a, *b;
        if (line[0] == '#') {
            continue;
        }
        if (NFIX >= MAX_FIX) {
            /* OL2: never drop a fixture silently (the table was full at 64). */
            printf("FAIL fixture table full: %.39s dropped\n", line);
            FAILS++;
            continue;
        }
        a = strchr(line, '\t');
        b = a ? strchr(a + 1, '\t') : NULL;
        if (!b) {
            continue;
        }
        *a = 0;
        *b = 0;
        strncpy(FIX[NFIX].name, line, 39);
        strncpy(FIX[NFIX].expect, a + 1, 39);
        FIX[NFIX].b = (uint8_t *)malloc(strlen(b + 1) / 2 + 1);
        FIX[NFIX].len = unhex(b + 1, strlen(b + 1), FIX[NFIX].b);
        NFIX++;
    }
}

static const fixture *fix(const char *name)
{
    int i;
    for (i = 0; i < NFIX; i++) {
        if (strcmp(FIX[i].name, name) == 0) {
            return &FIX[i];
        }
    }
    printf("FAIL no fixture %s\n", name);
    FAILS++;
    return &FIX[0];
}

/* ---------------------------------------------------------------- runs */

static wchar_t SHA_W[80], NONCE_W[40], EVENT_W[64], GO_W[64];
static uint8_t PLAN_COPY[LB_PLAN_MAX_FILE + 16];

static void whex(wchar_t *out, const uint8_t *b, size_t n)
{
    static const wchar_t hx[] = L"0123456789abcdef";
    size_t i;
    for (i = 0; i < n; i++) {
        out[2 * i] = hx[b[i] >> 4];
        out[2 * i + 1] = hx[b[i] & 15];
    }
    out[2 * n] = 0;
}

/* A run of `b` with a valid environment: digest, nonce, event, clock, build. */
static void setup(const uint8_t *b, size_t len)
{
    uint8_t d[32];
    wchar_t nonce[33];
    mock_reset();
    memcpy(PLAN_COPY, b, len);
    M.plan = PLAN_COPY;
    M.plan_len = len;
    lb_sha256(b, len, d);
    whex(SHA_W, d, 32);
    M.env_sha = SHA_W;
    M.env_sha_len = 64;
    if (len >= 64) {
        whex(NONCE_W, b + 48, 16);
    }
    M.env_nonce = NONCE_W;
    M.env_nonce_len = 32;
    wcscpy(nonce, NONCE_W);
    wcscpy(EVENT_W, L"Local\\lbench-arm-");
    wcscat(EVENT_W, nonce);
    mock_name_add(EVENT_W);
    /* V1-5b.VS: the host's go event (removed by the go-wait tests). */
    wcscpy(GO_W, L"Local\\lbench-go-");
    wcscat(GO_W, nonce);
    mock_name_add(GO_W);
    lb_director_reset();
    lb_director_bind(&MOCK_HOOK, &MOCK_OS);
}

/* One fiber tick at 480 fps: the QPC and the game timer advance together. */
static void steps(int n)
{
    int i;
    for (i = 0; i < n; i++) {
        lb_director_step();
        M.qpc += 2083;
        M.timer_ms = (uint32_t)(M.qpc / 1000u);
        M.frame_count += M.frame_step; /* V1-8: one game frame per tick by default */
    }
}

static void run_to_end(int max)
{
    int i;
    for (i = 0; i < max && lb_director_state() == LB_ST_RUN; i++) {
        steps(1);
    }
}

static int dormant_with(const char *code)
{
    char want[64];
    snprintf(want, sizeof want, " DORMANT %s\n", code);
    return lb_director_state() == LB_ST_DORMANT && mock_log_has(want) && mock_log_count("DORMANT") == 1 && mock_log_count("ARMED") == 0;
}

static void test_fixtures(void)
{
    int i;
    for (i = 0; i < NFIX; i++) {
        setup(FIX[i].b, FIX[i].len);
        steps(1);
        if (strcmp(FIX[i].expect, "ARMED") == 0) {
            CHECK(lb_director_state() == LB_ST_RUN && mock_log_count("ARMED") == 1, FIX[i].name);
            CHECK(M.calls == 0, "arming makes no native call before the first step");
        } else {
            CHECK(dormant_with(FIX[i].expect), FIX[i].name);
            CHECK(M.calls == 0, FIX[i].name);
        }
    }
}

/* A2: no plan -> dormant; the tick is one state check (no hook or OS call). */
static void test_no_plan(void)
{
    uint64_t os0;
    setup(fix("smoke")->b, fix("smoke")->len);
    M.plan_mode = 1;
    steps(1);
    CHECK(dormant_with("NO_PLAN"), "no plan -> DORMANT NO_PLAN");
    os0 = M.os_calls;
    steps(1000);
    CHECK(M.calls == 0 && M.os_calls == os0, "dormant ticks make no hook or OS call");
    /* L-D1 / short reads. */
    setup(fix("smoke")->b, fix("smoke")->len);
    M.plan_mode = 2;
    steps(1);
    CHECK(dormant_with("PLAN_READ") && M.calls == 0, "short read -> PLAN_READ");
    setup(fix("smoke")->b, fix("smoke")->len);
    M.plan_mode = 3;
    steps(1);
    CHECK(dormant_with("PLAN_SIZE") && M.calls == 0, "oversize -> PLAN_SIZE");
    setup(fix("smoke")->b, 100);
    steps(1);
    CHECK(dormant_with("PLAN_SIZE") && M.calls == 0, "file smaller than the header -> PLAN_SIZE");
}

static void env_case(const char *what, const char *code, void (*mutate)(void))
{
    setup(fix("smoke")->b, fix("smoke")->len);
    mutate();
    steps(1);
    CHECK(dormant_with(code) && M.calls == 0, what);
}

static void m_nonce(void) { NONCE_W[0] = NONCE_W[0] == L'0' ? L'1' : L'0'; }
static void m_nonce_absent(void) { M.env_nonce_len = -1; }
static void m_expired(void) { M.wall = 1800000000000ull + 21600000ull; }
static void m_event(void) { mock_name_remove(EVENT_W); }
static void m_build(void) { M.game_build = 1; }
static void m_hook(void) { M.hook_version = 0x000601u; }
static void m_sha(void) { SHA_W[0] = SHA_W[0] == L'0' ? L'1' : L'0'; }
static void m_sha_upper(void) { SHA_W[10] = L'A'; }
static void m_sha_oversize(void) { M.env_sha_len = 200; }
static void m_missing_native(void) { M.missing_id = LB_DN_CLOCK_HOURS; }
static void m_missing_plan_native(void) { M.missing_id = LB_NATIVES[LB_IDX_WEATHER].native_id; }
static void m_log_exists(void) { M.log_exists = 1; }

static void test_env_and_identity(void)
{
    env_case("nonce mismatch", "NONCE_MISMATCH", m_nonce);
    env_case("nonce env absent (OmitEnvNonce knob)", "NONCE_MISMATCH", m_nonce_absent);
    env_case("expired (PastExpiry knob)", "PLAN_EXPIRED", m_expired);
    env_case("missing event (OmitEvent knob)", "HOST_LOST", m_event);
    env_case("wrong build", "WRONG_BUILD", m_build);
    env_case("wrong hook (SECV14-8)", "WRONG_HOOK", m_hook);
    env_case("digest mismatch", "PLAN_DIGEST", m_sha);
    env_case("sha upper case", "PLAN_DIGEST", m_sha_upper);
    env_case("sha oversize", "PLAN_DIGEST", m_sha_oversize);
    env_case("nativeExists false for a Director native", "NATIVE_MISSING", m_missing_native);
    env_case("nativeExists false for a plan native", "NATIVE_MISSING", m_missing_plan_native);
    /* LOG_EXISTS: dormant, nothing written to the existing log. */
    setup(fix("smoke")->b, fix("smoke")->len);
    m_log_exists();
    steps(1);
    CHECK(lb_director_state() == LB_ST_DORMANT && lb_director_last_code() == LB_D_LOG_EXISTS && M.log_len == 0 && M.calls == 0, "LOG_EXISTS");
    /* Wrong manifest hash: bytes 64..96 changed, CRC fixed, digest over the new bytes. */
    {
        const fixture *f = fix("smoke");
        static uint8_t b[LB_PLAN_MAX_FILE];
        uint32_t c = 0xFFFFFFFFu;
        size_t i;
        int k;
        memcpy(b, f->b, f->len);
        b[70] ^= 1;
        for (i = 0; i < f->len; i++) {
            uint8_t x = (i >= 20 && i < 24) ? 0 : b[i];
            c ^= x;
            for (k = 0; k < 8; k++) {
                c = (c & 1u) ? (0xEDB88320u ^ (c >> 1)) : (c >> 1);
            }
        }
        c = ~c;
        b[20] = (uint8_t)c;
        b[21] = (uint8_t)(c >> 8);
        b[22] = (uint8_t)(c >> 16);
        b[23] = (uint8_t)(c >> 24);
        setup(b, f->len);
        steps(1);
        CHECK(dormant_with("WRONG_MANIFEST") && M.calls == 0, "wrong manifest hash");
    }
}

/* A2: id-index mismatch, non-allowlisted index, budget overflow: refused before any native. */
static void test_structure(void)
{
    const fixture *f = fix("smoke");
    static uint8_t b[LB_PLAN_MAX_FILE];
    memcpy(b, f->b, f->len);
    b[128 + 8] ^= 1; /* record 0 native_id */
    {
        /* recompute CRC */
        uint32_t c = 0xFFFFFFFFu;
        size_t i;
        int k;
        for (i = 0; i < f->len; i++) {
            uint8_t x = (i >= 20 && i < 24) ? 0 : b[i];
            c ^= x;
            for (k = 0; k < 8; k++) {
                c = (c & 1u) ? (0xEDB88320u ^ (c >> 1)) : (c >> 1);
            }
        }
        c = ~c;
        memcpy(b + 20, &c, 4);
    }
    setup(b, f->len);
    steps(1);
    CHECK(dormant_with("PLAN_INDEX_ID") && M.calls == 0, "id-index mismatch");
    memcpy(b, f->b, f->len);
    b[128] = 0xFF; /* index 255: not in the table */
    {
        uint32_t c = 0xFFFFFFFFu;
        size_t i;
        int k;
        for (i = 0; i < f->len; i++) {
            uint8_t x = (i >= 20 && i < 24) ? 0 : b[i];
            c ^= x;
            for (k = 0; k < 8; k++) {
                c = (c & 1u) ? (0xEDB88320u ^ (c >> 1)) : (c >> 1);
            }
        }
        c = ~c;
        memcpy(b + 20, &c, 4);
    }
    setup(b, f->len);
    steps(1);
    CHECK(dormant_with("PLAN_INDEX") && M.calls == 0, "non-allowlisted index");
}

/* The happy path (L-D3 shape): ARMED once, two scenes, readbacks, teardown, END. */
static void test_smoke_run(const char *log_out)
{
    const fixture *f = fix("smoke");
    char hexn[33];
    int i;
    setup(f->b, f->len);
    steps(1);
    CHECK(lb_director_state() == LB_ST_RUN, "smoke arms");
    run_to_end(200000);
    CHECK(lb_director_state() == LB_ST_DONE, "smoke runs to END");
    CHECK(mock_log_count("ARMED") == 1 && mock_log_count("END") == 1, "one ARMED, one END");
    CHECK(mock_log_count("TEARDOWN") == 2 && mock_log_count("WINDOW") == 2 && mock_log_count("SELF") == 2, "two scenes measured and torn down");
    CHECK(mock_log_has(" READBACK 0 clock 1\n") && mock_log_has(" READBACK 0 coords 1\n") && mock_log_has(" READBACK 1 clock 1\n"), "readbacks match");
    CHECK(!mock_log_has("REFUSE") && !mock_log_has("DORMANT"), "no refusal");
    for (i = 0; i < 16; i++) {
        snprintf(hexn + 2 * i, 3, "%02x", f->b[48 + i]);
    }
    CHECK(!mock_log_has(hexn), "the log never holds the nonce");
    CHECK(!mock_log_has("1111.") && !mock_log_has("2222."), "the log never holds a coordinate");
    if (log_out) {
        char p[600];
        FILE *o;
        snprintf(p, sizeof p, "%s\\lbench-director.log", log_out);
        o = fopen(p, "wb");
        if (o) {
            fwrite(M.log, 1, M.log_len, o);
            fclose(o);
        }
    }
    /* Camera plan: CREATE_CAMERA's handle is used and destroyed at teardown. */
    setup(fix("camera")->b, fix("camera")->len);
    M.calls_by_id_id = LB_DN_CAM_DESTROY;
    steps(1);
    run_to_end(200000);
    CHECK(lb_director_state() == LB_ST_DONE && M.calls_by_id == 1 && mock_log_has(" TEARDOWN 0 1\n"), "camera torn down");
}

/* SECV14-7: zero handles and HOST_LOST. */
static void test_handles_and_host(void)
{
    uint64_t c0;
    setup(fix("smoke")->b, fix("smoke")->len);
    M.player = 0;
    steps(3); /* V1-5b.VS: init, GO, GATE */
    CHECK(lb_director_state() == LB_ST_DORMANT && lb_director_last_code() == LB_D_ZERO_HANDLE && M.calls == 1, "player 0 -> ZERO_HANDLE after PLAYER_PED_ID only");
    c0 = M.calls;
    steps(100);
    CHECK(M.calls == c0, "no further call");
    /* Camera 0: teardown issues no camera native. */
    setup(fix("camera")->b, fix("camera")->len);
    M.camera = 0;
    M.calls_by_id_id = LB_DN_CAM_DESTROY;
    steps(1);
    run_to_end(200000);
    CHECK(lb_director_last_code() == LB_D_ZERO_HANDLE && M.calls_by_id == 0, "camera 0 -> ZERO_HANDLE, no DESTROY_CAM");
    /* V4-2: the host closes the event mid-plan -> next scene HOST_LOST. */
    setup(fix("smoke")->b, fix("smoke")->len);
    steps(1);
    while (lb_director_state() == LB_ST_RUN && !mock_log_has(" SCENE 0 DONE\n")) {
        steps(1);
    }
    mock_name_remove(EVENT_W);
    run_to_end(10);
    CHECK(lb_director_state() == LB_ST_DORMANT && lb_director_last_code() == LB_PLAN_E_HOST_LOST && mock_log_has(" REFUSE HOST_LOST\n"), "event closed -> next scene HOST_LOST");
    /* A step gap over the lost limit (FIX-8: outside a window 600,000 ms) -> THREAD_LOST. */
    setup(fix("smoke")->b, fix("smoke")->len);
    steps(5);
    M.qpc += 600001000ull;
    steps(1);
    CHECK(lb_director_last_code() == LB_D_THREAD_LOST && mock_log_count("GAP") == 1, "gap -> THREAD_LOST");
}

/* SECV14-1 A4: one arm per nonce per launch. */
static void test_single_arm(void)
{
    uint64_t c0;
    /* (a) a second instance in one process: ERROR_ALREADY_EXISTS -> idle. */
    setup(fix("smoke")->b, fix("smoke")->len);
    steps(1);
    CHECK(lb_director_state() == LB_ST_RUN, "first instance arms");
    lb_director_reset();
    lb_director_bind(&MOCK_HOOK, &MOCK_OS);
    c0 = M.calls;
    steps(50);
    CHECK(lb_director_state() == LB_ST_IDLE && M.calls == c0, "(a)/(b) second instance (or reload) idles; zero calls");
    /* (b') the mutex gone, the marker kept (never closed) -> ALREADY_ARMED. */
    mock_name_remove(L"Local\\lbench-director");
    lb_director_reset();
    lb_director_bind(&MOCK_HOOK, &MOCK_OS);
    M.log_exists = 0;
    steps(1);
    CHECK(lb_director_last_code() == LB_D_ALREADY_ARMED && M.calls == c0, "(b) reload with the same plan -> ALREADY_ARMED, zero calls");
    /* (c) a second process while the host holds the marker. */
    setup(fix("smoke")->b, fix("smoke")->len);
    {
        wchar_t mk[64];
        wcscpy(mk, L"Local\\lbench-armed-");
        wcscat(mk, NONCE_W);
        mock_name_add(mk);
    }
    steps(1);
    CHECK(dormant_with("ALREADY_ARMED") && M.calls == 0, "(c) marker held by the host -> ALREADY_ARMED");
}

/* SECV14-9: the run-time guard at exact boundaries. */
static void test_rt_guard(void)
{
    lb_rt_guard g;
    int i, ok = 1;
    /* MO-4 (SECMO4-2): <= 1 explosion per step and >= 3,000 ms apart (test_mo4 has the rest). */
    lb_rt_init(&g);
    ok &= lb_rt_admit(&g, LB_BUDGET_EXPLOSION, 0, 1) == 0;
    CHECK(ok && lb_rt_admit(&g, LB_BUDGET_EXPLOSION, 0, 1) == LB_D_EFFECT_BUDGET_RT, "2nd explosion in one step refused");
    /* R23 combat: the gap is LB_RT_EXPLOSION_GAP_MS (1,500 ms). */
    CHECK(lb_rt_admit(&g, LB_BUDGET_EXPLOSION, LB_RT_EXPLOSION_GAP_MS - 1u, 2) == LB_D_EFFECT_BUDGET_RT && lb_rt_admit(&g, LB_BUDGET_EXPLOSION, LB_RT_EXPLOSION_GAP_MS, 3) == 0, "explosions gap-1 ms apart refused, gap ms admitted");
    lb_rt_init(&g);
    CHECK(lb_rt_admit(&g, LB_BUDGET_SPAWN, 0, 1) == 0, "first spawn");
    CHECK(lb_rt_admit(&g, LB_BUDGET_SPAWN, 2999, 2) == LB_D_EFFECT_BUDGET_RT, "spawn 2,999 ms later refused");
    CHECK(lb_rt_admit(&g, LB_BUDGET_SPAWN, 3000, 3) == 0, "spawn 3,000 ms later admitted");
    lb_rt_teardown_complete(&g);
    CHECK(lb_rt_admit(&g, LB_BUDGET_SPAWN, 5999, 4) == LB_D_EFFECT_BUDGET_RT, "2,999 ms across a completed teardown still refused");
    lb_rt_init(&g);
    ok = 1;
    for (i = 0; i < 16; i++) {
        ok &= lb_rt_admit(&g, LB_BUDGET_SPAWN, (uint32_t)i * 3000u, (uint32_t)i) == 0;
    }
    CHECK(ok && lb_rt_admit(&g, LB_BUDGET_SPAWN, 16u * 3000u, 99) == LB_D_EFFECT_BUDGET_RT, "17th spawn since teardown refused");
    lb_rt_teardown_complete(&g);
    CHECK(lb_rt_admit(&g, LB_BUDGET_SPAWN, 17u * 3000u, 100) == 0, "admitted after a completed teardown");
    for (i = 1; i < 16; i++) {
        lb_rt_admit(&g, LB_BUDGET_SPAWN, (17u + (uint32_t)i) * 3000u, 100u + (uint32_t)i);
    }
    /* an incomplete teardown resets nothing */
    CHECK(lb_rt_admit(&g, LB_BUDGET_SPAWN, 40u * 3000u, 200) == LB_D_EFFECT_BUDGET_RT, "still refused after an incomplete teardown");
    lb_rt_init(&g);
    lb_rt_admit(&g, LB_BUDGET_FIRE, 0, 1);
    lb_rt_admit(&g, LB_BUDGET_FIRE, 0, 1);
    CHECK(lb_rt_admit(&g, LB_BUDGET_FIRE, 0, 1) == LB_D_EFFECT_BUDGET_RT, "3rd fire since teardown refused");
    lb_rt_init(&g);
    ok = 1;
    for (i = 0; i < 8; i++) {
        ok &= lb_rt_admit(&g, LB_BUDGET_FIRE, 0, (uint32_t)i) == 0;
        if (i % 2 == 1) {
            lb_rt_teardown_complete(&g);
        }
    }
    CHECK(ok && lb_rt_admit(&g, LB_BUDGET_FIRE, 0, 50) == LB_D_EFFECT_BUDGET_RT, "9th fire since arming refused");
    lb_rt_init(&g);
    ok = 1;
    for (i = 0; i < 460; i++) {
        ok &= lb_rt_admit(&g, LB_BUDGET_SPAWN, (uint32_t)i * 3000u, (uint32_t)i) == 0;
        if (i % 16 == 15) {
            lb_rt_teardown_complete(&g);
        }
    }
    CHECK(ok && lb_rt_admit(&g, LB_BUDGET_SPAWN, 461u * 3000u, 999) == LB_D_EFFECT_BUDGET_RT, "461st spawn since arming refused");
    /* Whole-plan mock at 480 fps: the static check passes, the 10 s cap refuses. */
    setup(fix("rt-explosions")->b, fix("rt-explosions")->len);
    M.calls_by_id_id = LB_NATIVES[LB_IDX_EXPLOSION].native_id;
    steps(1);
    CHECK(lb_director_state() == LB_ST_RUN, "rt plan arms");
    run_to_end(400000);
    CHECK(lb_director_last_code() == LB_D_EFFECT_BUDGET_RT && mock_log_has(" REFUSE EFFECT_BUDGET_RT\n") && M.calls_by_id == 1, "MO-4: the 2nd explosion of one step refused, 1 issued");
}

/* FIPS 180-4 / NIST example vectors. */
static void test_sha256(void)
{
    static const char *abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    static const char *empty = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    static const char *two = "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1";
    static const char *mil = "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0";
    static uint8_t a[1000000];
    uint8_t d[32];
    char h[65];
    int i;
#define HEX(d)                                                  \
    for (i = 0; i < 32; i++) {                                  \
        snprintf(h + 2 * i, 3, "%02x", (d)[i]);                 \
    }
    lb_sha256((const uint8_t *)"abc", 3, d);
    HEX(d);
    CHECK(strcmp(h, abc) == 0, "sha256 abc");
    lb_sha256((const uint8_t *)"", 0, d);
    HEX(d);
    CHECK(strcmp(h, empty) == 0, "sha256 empty");
    lb_sha256((const uint8_t *)"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq", 56, d);
    HEX(d);
    CHECK(strcmp(h, two) == 0, "sha256 448-bit");
    memset(a, 'a', sizeof a);
    lb_sha256(a, sizeof a, d);
    HEX(d);
    CHECK(strcmp(h, mil) == 0, "sha256 one million a");
}

/* ---------------------------------------------------------------- images */

static pe_pair P;
static uint8_t FILEBUF[PE_FILE_CAP], MAPBUF[PE_MAP_CAP];

static int rd_buf(void *ctx, uint64_t off, uint8_t *buf, uint32_t len)
{
    memcpy(buf, (const uint8_t *)ctx + off, len);
    return 0;
}

static int compare_pair(const uint8_t *file, size_t flen, const uint8_t *map, size_t mlen, uint64_t id, int known)
{
    lb_img f, m;
    lb_img_native n;
    int r;
    memset(&f, 0, sizeof f);
    memset(&m, 0, sizeof m);
    f.size = flen;
    f.read = rd_buf;
    f.ctx = (void *)file;
    m.mapped = 1;
    m.size = mlen;
    m.read = rd_buf;
    m.ctx = (void *)map;
    if (lb_img_parse(&f) != LB_IMG_OK || lb_img_parse(&m) != LB_IMG_OK) {
        return LB_IMG_PARSE;
    }
    n.id = id;
    n.known_detoured = known;
    r = lb_img_scan(&m, &n, 1);
    if (r != LB_IMG_OK) {
        return r;
    }
    return lb_img_compare(&m, &f, &n, 1);
}

static void w32(uint8_t *b, size_t o, uint32_t v) { memcpy(b + o, &v, 4); }

static void test_images(void)
{
    uint64_t ids[3] = {0x1111111111111111ull, 0x2222222222222222ull, 0x3333333333333333ull};
    uint32_t h1;
    int i;
    pe_build(&P, ids, 3);
    h1 = P.handler_rva[1];
    CHECK(compare_pair(P.file, P.file_len, P.map, P.map_len, ids[1], 0) == LB_IMG_OK, "identical pair (relocated slot differs) -> OK");
    memcpy(MAPBUF, P.map, P.map_len);
    MAPBUF[h1 + 0x11] ^= 0xFF; /* an unrelocated byte of the prologue */
    CHECK(compare_pair(P.file, P.file_len, MAPBUF, P.map_len, ids[1], 0) == LB_IMG_DETOUR, "changed prologue -> FOREIGN_DETOUR");
    CHECK(compare_pair(P.file, P.file_len, MAPBUF, P.map_len, ids[1], 1) == LB_IMG_OK, "known detoured id skipped");
    memcpy(MAPBUF, P.map, P.map_len);
    MAPBUF[h1 + 9] ^= 0xFF; /* inside the relocated imm64 */
    CHECK(compare_pair(P.file, P.file_len, MAPBUF, P.map_len, ids[1], 0) == LB_IMG_OK, "only a relocated slot differs -> OK");
    memcpy(MAPBUF, P.map, P.map_len);
    MAPBUF[h1] = 0xE9; /* a jmp detour breaks the handler pattern */
    CHECK(compare_pair(P.file, P.file_len, MAPBUF, P.map_len, ids[1], 0) == LB_IMG_DETOUR, "detoured (pattern gone) -> FOREIGN_DETOUR");
    /* Malformed set: each -> IMAGE_PARSE, never a crash. */
    {
        struct { const char *what; size_t off; uint32_t val; int map; size_t len; } mal[] = {
            {"truncated headers", 0, 0, 0, 100},
            {"e_lfanew past the end", 0x3C, 0x7FFFFFF0u, 0, 0},
            {"no sections", 0x86, 0, 0, 0},
            {"200 sections", 0x86, 200, 0, 0},
            {"pdata size not a multiple of 12", 0x98 + 112 + 28, 13, 0, 0},
            {"pdata rva past the image", 0x98 + 112 + 24, 0x7FFFFFF0u, 0, 0},
            {"overflowing pdata count", 0x98 + 112 + 28, 0xFFFFFFF0u, 0, 0},
            {"section rva+size past SizeOfImage", 0x188 + 12, 0x7FFFFFF0u, 0, 0},
            {"zero-length .text", 0x188 + 8, 0, 0, 0},
            {"reloc dir past the image", 0x98 + 112 + 40, 0x7FFFFFF0u, 0, 0},
            {"SizeOfImage over the mapped buffer", 0x98 + 56, 0x7FFFFFF0u, 1, 0},
            {"mapped e_lfanew past the end", 0x3C, 0x7FFFFFF0u, 1, 0},
        };
        for (i = 0; i < (int)(sizeof mal / sizeof mal[0]); i++) {
            int r;
            memcpy(FILEBUF, P.file, P.file_len);
            memcpy(MAPBUF, P.map, P.map_len);
            if (mal[i].len == 0) {
                if (mal[i].map) {
                    w32(MAPBUF, mal[i].off, mal[i].val);
                } else {
                    w32(FILEBUF, mal[i].off, mal[i].val);
                    if (mal[i].off != 0x3C) {
                        w32(MAPBUF, mal[i].off, mal[i].val);
                    }
                }
            }
            r = compare_pair(FILEBUF, mal[i].len ? mal[i].len : P.file_len, MAPBUF, P.map_len, ids[1], 0);
            CHECK(r == LB_IMG_PARSE, mal[i].what);
        }
    }
    /* A reloc block with a bad size. */
    {
        lb_img f;
        memcpy(FILEBUF, P.file, P.file_len);
        memset(&f, 0, sizeof f);
        f.size = P.file_len;
        f.read = rd_buf;
        f.ctx = FILEBUF;
        lb_img_parse(&f);
        {
            uint32_t rraw = 0;
            /* find .reloc raw pointer from the section table */
            memcpy(&rraw, FILEBUF + 0x188 + 80 + 20, 4);
            w32(FILEBUF, rraw + 4, 3); /* SizeOfBlock < 8 */
        }
        CHECK(compare_pair(FILEBUF, P.file_len, P.map, P.map_len, ids[1], 0) == LB_IMG_PARSE, "reloc block size < 8 -> IMAGE_PARSE");
    }
    /* Director-level IMAGE_PATH: zero or two matches, or the open refused
     * (reparse point, final path outside the root: os_win rules). FIX-6: a
     * match is a loaded image module under the root with the game stamp. */
    setup(fix("smoke")->b, fix("smoke")->len);
    mock_mods_drop_images();
    steps(1);
    CHECK(dormant_with("IMAGE_PATH") && M.calls == 0, "zero image matches -> IMAGE_PATH");
    setup(fix("smoke")->b, fix("smoke")->len);
    mock_mods_drop_images();
    mock_mod_add(MOCK_GAME_PATH, NULL);
    mock_mod_add(L"C:\\fake\\Larp\\cache\\images\\larp-image-00000000000000aa.dll", mock_header(0x8664, (uint32_t)LB_GAME_BUILD_TS));
    steps(1);
    CHECK(dormant_with("IMAGE_PATH") && M.calls == 0, "two image matches -> IMAGE_PATH");
    setup(fix("smoke")->b, fix("smoke")->len);
    M.image_open_fails = 1;
    steps(1);
    CHECK(dormant_with("IMAGE_PATH") && M.calls == 0, "image open refused -> IMAGE_PATH");
    /* Director-level FOREIGN_DETOUR on a plan native's handler. */
    setup(fix("smoke")->b, fix("smoke")->len);
    {
        static uint8_t map2[PE_MAP_CAP];
        memcpy(map2, M.image_mapped, PE_MAP_CAP);
        /* every handler's byte 0x11 (unrelocated padding) */
        for (i = 0; i < 64; i++) {
            size_t at = 0x1000 + (size_t)i * 0x40 + 0x11;
            if (at < PE_MAP_CAP) {
                map2[at] ^= 0x01;
            }
        }
        M.image_mapped = map2;
        steps(1);
        CHECK(dormant_with("FOREIGN_DETOUR") && M.calls == 0, "a changed handler -> FOREIGN_DETOUR");
    }
}

/* ---------------------------------------------------------------- FIX-6 */

static int image_path_refused(void)
{
    steps(1);
    return dormant_with("IMAGE_PATH") && M.calls == 0;
}

static void test_fix6_select(void)
{
    int g, ok;
    uint8_t *h;
    static uint8_t map3[PE_MAP_CAP];
    /* Default: five image modules loaded under the root, one is the game. */
    setup(fix("smoke")->b, fix("smoke")->len);
    steps(1);
    CHECK(lb_director_state() == LB_ST_RUN && mock_log_count("ARMED") == 1 && M.calls == 0 && M.ndisk == 5 && wcscmp(M.opened, MOCK_GAME_LEAF) == 0,
          "FIX-6: five image modules loaded, one is the game -> proceeds");
    setup(fix("smoke")->b, fix("smoke")->len);
    mock_mods_drop_images();
    CHECK(image_path_refused(), "FIX-6: no image module loaded -> IMAGE_PATH");
    setup(fix("smoke")->b, fix("smoke")->len);
    mock_mods_drop_images();
    mock_mod_add(MOCK_GAME_PATH, NULL);
    mock_mod_add(L"C:\\fake\\Larp\\cache\\images\\larp-image-00000000000000ab.dll", mock_header(0x8664, (uint32_t)LB_GAME_BUILD_TS));
    CHECK(image_path_refused(), "FIX-6: two image modules loaded -> IMAGE_PATH");
    /* Outside the root (another root; a sibling-prefix root). */
    setup(fix("smoke")->b, fix("smoke")->len);
    g = mock_mod_find(MOCK_GAME_PATH);
    wcscpy(M.mods[g].path, L"C:\\other\\Larp\\cache\\images\\larp-image-0123456789abcdef.dll");
    ok = image_path_refused();
    setup(fix("smoke")->b, fix("smoke")->len);
    g = mock_mod_find(MOCK_GAME_PATH);
    wcscpy(M.mods[g].path, L"C:\\fake\\Larpx\\cache\\images\\larp-image-0123456789abcdef.dll");
    CHECK(ok && image_path_refused(), "FIX-6: image module outside the root -> IMAGE_PATH");
    setup(fix("smoke")->b, fix("smoke")->len);
    g = mock_mod_find(MOCK_GAME_PATH);
    wcscpy(M.mods[g].path, L"C:\\fake\\Larp\\cache\\images\\larp-image-test.dll");
    wcscpy(M.disk[0], L"larp-image-test.dll");
    CHECK(image_path_refused(), "FIX-6: wrong image module name -> IMAGE_PATH");
    setup(fix("smoke")->b, fix("smoke")->len);
    M.snapshot_fails = 1;
    CHECK(image_path_refused(), "FIX-6: module snapshot fails -> IMAGE_PATH");
    setup(fix("smoke")->b, fix("smoke")->len);
    M.path_fails_at = 2; /* ntdll: not an image module, yet the whole selection fails (FIX6-D4) */
    CHECK(image_path_refused(), "FIX-6: a module name unreadable -> IMAGE_PATH");
    setup(fix("smoke")->b, fix("smoke")->len);
    g = mock_mod_find(MOCK_GAME_PATH);
    M.mods[g].len = wcslen(M.mods[g].path) + 2; /* "<valid path>\0x" */
    M.mods[g].path[M.mods[g].len - 1] = L'x';
    CHECK(image_path_refused(), "FIX-6: module name with an embedded NUL after a valid path -> IMAGE_PATH");
    /* FIX6-D2: an identical copy at another base: only the base equality refuses it. */
    setup(fix("smoke")->b, fix("smoke")->len);
    memcpy(map3, M.image_mapped, PE_MAP_CAP);
    M.base_override = map3;
    CHECK(image_path_refused(), "FIX-6: GetModuleHandleW base differs from the enumerated base -> IMAGE_PATH");
    /* SECFIX6-1: the stamp rule. */
    setup(fix("smoke")->b, fix("smoke")->len);
    mock_mod_add(L"C:\\fake\\Larp\\cache\\images\\larp-image-00000000000000ac.dll", mock_header(0x8664, (uint32_t)LB_GAME_BUILD_TS));
    CHECK(image_path_refused(), "FIX-6: two loaded image modules carry the game stamp -> IMAGE_PATH");
    setup(fix("smoke")->b, fix("smoke")->len);
    g = mock_mod_find(MOCK_GAME_PATH);
    M.mods[g].base = mock_header(0x8664, (uint32_t)LB_GAME_BUILD_TS - 1u);
    CHECK(image_path_refused(), "FIX-6: no loaded image module carries the game stamp -> IMAGE_PATH");
    setup(fix("smoke")->b, fix("smoke")->len);
    g = mock_mod_find(MOCK_GAME_PATH);
    M.mods[g].base = mock_header(0x014C, (uint32_t)LB_GAME_BUILD_TS);
    CHECK(image_path_refused(), "FIX-6: game stamp but Machine not AMD64 -> IMAGE_PATH");
    /* An unreadable header on a non-game image module could hide the game: whole selection fails. */
    setup(fix("smoke")->b, fix("smoke")->len);
    h = mock_header(0x8664, 1u);
    h[0x3C] = 0xE9; /* e_lfanew 4073: + 24 > 4096 */
    h[0x3D] = 0x0F;
    M.mods[4].base = h;
    CHECK(image_path_refused(), "FIX-6: an image module header unreadable -> IMAGE_PATH");
    setup(fix("smoke")->b, fix("smoke")->len);
    h = mock_header(0x8664, 1u);
    h[0x81] = 'X'; /* no PE\0\0 */
    M.mods[4].base = h;
    CHECK(image_path_refused(), "FIX-6: an image module header unreadable -> IMAGE_PATH");
    setup(fix("smoke")->b, fix("smoke")->len);
    g = mock_mod_find(MOCK_GAME_PATH);
    M.mods[g].base = mock_header(0x8664, 1u);
    mock_mod_add(L"C:\\other\\Larp\\cache\\images\\larp-image-0123456789abcdef.dll", mock_header(0x8664, (uint32_t)LB_GAME_BUILD_TS));
    CHECK(image_path_refused(), "FIX-6: game stamp on a module outside the root -> IMAGE_PATH");
}

typedef struct {
    const char *what;
    const wchar_t *root;
    const wchar_t *path;
    int want;
} match_row;

static void test_fix6_match(void)
{
    static const match_row rows[] = {
        {"FIX-6 match: accept lowercase hex", L"C:\\fake\\Larp", L"C:\\fake\\Larp\\cache\\images\\larp-image-0123456789abcdef.dll", 1},
        {"FIX-6 match: accept uppercase hex", L"C:\\fake\\Larp", L"C:\\fake\\Larp\\cache\\images\\larp-image-0123456789ABCDEF.dll", 1},
        {"FIX-6 match: accept root and suffix in other case", L"C:\\fake\\Larp", L"c:\\FAKE\\lARP\\Cache\\IMAGES\\LARP-IMAGE-0123456789abcdef.DLL", 1},
        {"FIX-6 match: reject 15 hex", L"C:\\fake\\Larp", L"C:\\fake\\Larp\\cache\\images\\larp-image-0123456789abcde.dll", 0},
        {"FIX-6 match: reject 17 hex", L"C:\\fake\\Larp", L"C:\\fake\\Larp\\cache\\images\\larp-image-0123456789abcdef0.dll", 0},
        {"FIX-6 match: reject a g in the hex", L"C:\\fake\\Larp", L"C:\\fake\\Larp\\cache\\images\\larp-image-0123456789abcdeg.dll", 0},
        {"FIX-6 match: reject .dll missing", L"C:\\fake\\Larp", L"C:\\fake\\Larp\\cache\\images\\larp-image-0123456789abcdef", 0},
        {"FIX-6 match: reject .dllx", L"C:\\fake\\Larp", L"C:\\fake\\Larp\\cache\\images\\larp-image-0123456789abcdef.dllx", 0},
        {"FIX-6 match: reject a trailing space", L"C:\\fake\\Larp", L"C:\\fake\\Larp\\cache\\images\\larp-image-0123456789abcdef.dll ", 0},
        {"FIX-6 match: reject :x stream suffix", L"C:\\fake\\Larp", L"C:\\fake\\Larp\\cache\\images\\larp-image-0123456789abcdef.dll:x", 0},
        {"FIX-6 match: reject \\\\?\\ prefix", L"C:\\fake\\Larp", L"\\\\?\\C:\\fake\\Larp\\cache\\images\\larp-image-0123456789abcdef.dll", 0},
        {"FIX-6 match: reject \\\\.\\ prefix", L"C:\\fake\\Larp", L"\\\\.\\C:\\fake\\Larp\\cache\\images\\larp-image-0123456789abcdef.dll", 0},
        {"FIX-6 match: reject UNC root \\\\srv\\share", L"\\\\srv\\share", L"\\\\srv\\share\\cache\\images\\larp-image-0123456789abcdef.dll", 0},
        {"FIX-6 match: reject a / separator", L"C:\\fake\\Larp", L"C:\\fake\\Larp/cache\\images\\larp-image-0123456789abcdef.dll", 0},
        {"FIX-6 match: reject an extra \\sub component", L"C:\\fake\\Larp", L"C:\\fake\\Larp\\sub\\cache\\images\\larp-image-0123456789abcdef.dll", 0},
        {"FIX-6 match: reject root-prefix C:\\fake\\Larp2", L"C:\\fake\\Larp", L"C:\\fake\\Larp2\\cache\\images\\larp-image-0123456789abcdef.dll", 0},
        {"FIX-6 match: reject root with ..", L"C:\\fake\\..\\Larp", L"C:\\fake\\..\\Larp\\cache\\images\\larp-image-0123456789abcdef.dll", 0},
        {"FIX-6 match: reject root with a . component", L"C:\\fake\\.\\Larp", L"C:\\fake\\.\\Larp\\cache\\images\\larp-image-0123456789abcdef.dll", 0},
        {"FIX-6 match: reject root with an empty component", L"C:\\fake\\\\Larp", L"C:\\fake\\\\Larp\\cache\\images\\larp-image-0123456789abcdef.dll", 0},
        {"FIX-6 match: reject root with a trailing \\", L"C:\\fake\\Larp\\", L"C:\\fake\\Larp\\\\cache\\images\\larp-image-0123456789abcdef.dll", 0},
        {"FIX-6 match: reject root C:\\", L"C:\\", L"C:\\\\cache\\images\\larp-image-0123456789abcdef.dll", 0},
        {"FIX-6 match: reject root with a / ", L"C:/fake/Larp", L"C:/fake/Larp\\cache\\images\\larp-image-0123456789abcdef.dll", 0},
        {"FIX-6 match: reject empty root", L"", L"\\cache\\images\\larp-image-0123456789abcdef.dll", 0},
        {"FIX-6 match: reject U+017F in place of s in images", L"C:\\fake\\Larp", L"C:\\fake\\Larp\\cache\\image\x017F\\larp-image-0123456789abcdef.dll", 0},
        {"FIX-6 match: reject U+FF10 fullwidth 0 in the hex", L"C:\\fake\\Larp", L"C:\\fake\\Larp\\cache\\images\\larp-image-\xFF10" L"123456789abcdef.dll", 0},
        {"FIX-6 match: reject -p<16 hex> before .dll", L"C:\\fake\\Larp", L"C:\\fake\\Larp\\cache\\images\\larp-image-0123456789abcdef-p0123456789abcdef.dll", 0},
    };
    size_t i, off;
    for (i = 0; i < sizeof rows / sizeof rows[0]; i++) {
        off = 0;
        CHECK(lb_image_path_match(rows[i].root, rows[i].path, &off) == rows[i].want && (rows[i].want == 0 || off == wcslen(rows[i].root) + 14), rows[i].what);
    }
}

/* S-GENERIC v2: rename every loaded image module (and its file on the mock disk) from larp-image-
 * to <stem>-image-. */
static void mock_images_as(const wchar_t *stem)
{
    int i;
    wchar_t t[300];
    const wchar_t *dir = L"\\cache\\images\\larp-image-";
    for (i = 0; i < M.nmods; i++) {
        wchar_t *at = wcsstr(M.mods[i].path, dir);
        if (at != NULL) {
            size_t pre = (size_t)(at - M.mods[i].path) + 14;
            wcsncpy(t, M.mods[i].path, pre);
            t[pre] = 0;
            wcscat(t, stem);
            wcscat(t, at + 18);
            wcscpy(M.mods[i].path, t);
            M.mods[i].len = wcslen(t);
        }
    }
    for (i = 0; i < M.ndisk; i++) {
        if (wcsncmp(M.disk[i], L"larp-image-", 11) == 0) {
            wcscpy(t, stem);
            wcscat(t, M.disk[i] + 4);
            wcscpy(M.disk[i], t);
        }
    }
}

/* S-GENERIC v2: the image prefix is the plan's engine family (version 3), validated again here; a
 * version-2 plan keeps larp-image-; the version-3 header refusals are fixtures (decoder parity). */
static void test_family_stem(void)
{
    size_t off = 0;
    const wchar_t *root = L"C:\\fake\\Larp";
    const wchar_t *cl = L"C:\\fake\\Larp\\cache\\images\\clancy-image-0123456789abcdef.dll";
    CHECK(lb_image_path_match_stem(root, "clancy", cl, &off) == 1 && off == wcslen(root) + 14, "family: clancy-image- matches with stem clancy");
    CHECK(lb_image_path_match_stem(root, "clancy", L"c:\\FAKE\\larp\\CACHE\\images\\CLANCY-Image-0123456789ABCDEF.DLL", &off) == 1, "family: case folded");
    CHECK(lb_image_path_match_stem(root, "larp", cl, &off) == 0 && lb_image_path_match(root, cl, &off) == 0, "family: clancy-image- does not match larp");
    CHECK(lb_image_path_match_stem(root, "clancy", L"C:\\fake\\Larp\\cache\\images\\larp-image-0123456789abcdef.dll", &off) == 0, "family: larp-image- does not match clancy");
    CHECK(lb_image_path_match_stem(root, "clancy", L"C:\\fake\\Larp\\cache\\images\\clancyx-image-0123456789abcdef.dll", &off) == 0, "family: a longer stem in the path refused");
    CHECK(lb_image_path_match_stem(root, "clancy", L"C:\\fake\\Larp\\cache\\images\\clanc-image-0123456789abcdef.dll", &off) == 0, "family: a shorter stem in the path refused");
    CHECK(lb_image_path_match_stem(root, "clancy", L"C:\\fake\\Larp\\cache\\images\\clancy", &off) == 0, "family: the path ends inside the prefix");
    CHECK(lb_image_path_match_stem(root, "Clancy", cl, &off) == 0 && lb_image_path_match_stem(root, "abc", L"C:\\fake\\Larp\\cache\\images\\abc-image-0123456789abcdef.dll", &off) == 0, "family: a stem outside the shape refused");
    CHECK(lb_image_path_match_stem(root, "abcdefghijklmnopq", cl, &off) == 0 && lb_image_path_match_stem(root, NULL, cl, &off) == 0 && lb_image_path_match_stem(root, "1abc", cl, &off) == 0, "family: a long, missing or digit-first stem refused");
    CHECK(lb_image_path_match_stem(root, "abcdefghijklmnop", L"C:\\fake\\Larp\\cache\\images\\abcdefghijklmnop-image-0123456789abcdef.dll", &off) == 1, "family: a 16-character stem (43-character leaf)");
    /* The family plan arms only on its own family's image module. */
    setup(fix("family-clancy")->b, fix("family-clancy")->len);
    mock_images_as(L"clancy");
    steps(1);
    CHECK(lb_director_state() == LB_ST_RUN && mock_log_count("ARMED") == 1 && M.calls == 0 && wcscmp(M.opened, L"clancy-image-0123456789abcdef.dll") == 0, "family: a clancy plan arms on clancy-image-");
    setup(fix("family-clancy")->b, fix("family-clancy")->len);
    CHECK(image_path_refused(), "family: a clancy plan with only larp-image- modules -> IMAGE_PATH");
    setup(fix("smoke")->b, fix("smoke")->len);
    mock_images_as(L"clancy");
    CHECK(image_path_refused(), "family: a version-2 (larp) plan with only clancy-image- modules -> IMAGE_PATH");
    setup(fix("smoke")->b, fix("smoke")->len);
    steps(1);
    CHECK(lb_director_state() == LB_ST_RUN && wcscmp(M.opened, MOCK_GAME_LEAF) == 0, "family: a version-2 plan still arms on larp-image-");
}

/* SECV14-11: the log cap. */
static void test_log_cap(void)
{
    lb_dlog g;
    lb_line l;
    int i;
    mock_reset();
    lb_dlog_init(&g, &MOCK_OS);
    lb_dlog_header(&g);
    for (i = 0; i < 20000; i++) {
        lb_line_start(&l, (uint64_t)i, "HEARTBEAT");
        lb_dlog_line(&g, &l);
    }
    CHECK(M.log_len <= LB_LOG_CAP && mock_log_has("\nLOG_CAP\n") && M.log[M.log_len - 1] == '\n' && memcmp(M.log + M.log_len - 8, "LOG_CAP\n", 8) == 0, "log capped with a final LOG_CAP line");
}

/* ---------------------------------------------------------------- FIX-8 */

/* Mock timing note (FIX-8): steps() advances the QPC by 2083 us after every
 * step, so a gap of G us before step k is made by adding G - 2083 us to
 * M.qpc after step k-1. stall_us(G) does that (and moves the game timer
 * with the QPC, as steps() does). */
static void stall_us(uint64_t g)
{
    M.qpc += g - 2083u;
    M.timer_ms = (uint32_t)(M.qpc / 1000u);
}

/* Step until the log holds `text` (or the run stops); 1 when it does. */
static int run_until(const char *text, int max)
{
    int i;
    for (i = 0; i < max && lb_director_state() == LB_ST_RUN && !mock_log_has(text); i++) {
        steps(1);
    }
    return mock_log_has(text);
}

/* Byte offset of the first `text` in the log, or -1. */
static long log_pos(const char *text)
{
    size_t n = strlen(text), i;
    for (i = 0; i + n <= M.log_len; i++) {
        if (memcmp(M.log + i, text, n) == 0) {
            return (long)i;
        }
    }
    return -1;
}

static int running(void) { return lb_director_state() == LB_ST_RUN; }

static int refused_with(int code, const char *line)
{
    return lb_director_state() == LB_ST_DORMANT && lb_director_last_code() == code && mock_log_has(line) && mock_log_count("REFUSE") == 1;
}

static int completed(void)
{
    return lb_director_state() == LB_ST_DONE && mock_log_count("END") == 1 && mock_log_count("REFUSE") == 0 && mock_log_count("GAP") == 0 && mock_log_has(" TEARDOWN 0 1\n") && mock_log_has(" TEARDOWN 1 1\n");
}

/* A smoke run stopped just after `text` (the next step runs that phase). */
static int smoke_at(const char *text)
{
    setup(fix("smoke")->b, fix("smoke")->len);
    steps(1);
    return running() && run_until(text, 200000) && running();
}

static uint64_t plan_expiry(void)
{
    uint64_t e;
    memcpy(&e, PLAN_COPY + 40, 8);
    return e;
}

/* rt-explosions with every explosion's i32 tag cell (V1-5b.1: cell 2, after the 2-cell v3) set to its record index (so
 * the issue order is visible in the mock trace); burst: records 5..12 also get
 * at_ms 3000 (static budget unchanged: it counts at_frame only), so after a
 * 5 s window stall 12 explosions are due in one step. */
static size_t rt_variant(uint8_t *b, int burst)
{
    const fixture *f = fix("rt-explosions");
    uint32_t n = 0, i, c = 0xFFFFFFFFu;
    size_t k;
    int j;
    memcpy(b, f->b, f->len);
    memcpy(&n, b + 16, 4);
    for (i = 1; i < n; i++) {
        uint8_t *r = b + LB_PLAN_HEADER_SIZE + (size_t)i * LB_PLAN_R;
        int32_t tag = (int32_t)(i % 3u); /* MO-4: the explosion_tag enum index (0..2) */
        memcpy(r + LB_PLAN_RECORD_PREFIX + 2 * LB_PLAN_CELL_SIZE, &tag, 4);
        if (burst && i >= 5) {
            uint32_t at = 3000u, old;
            memcpy(&old, r + 20, 4);
            if (old != 0) { /* MO-4: only the fx records carry at_ms */
                memcpy(r + 20, &at, 4);
            }
        }
    }
    for (k = 0; k < f->len; k++) {
        uint8_t x = (k >= 20 && k < 24) ? 0 : b[k];
        c ^= x;
        for (j = 0; j < 8; j++) {
            c = (c & 1u) ? (0xEDB88320u ^ (c >> 1)) : (c >> 1);
        }
    }
    c = ~c;
    memcpy(b + 20, &c, 4);
    return f->len;
}

/* One rt variant with a 5 s stall before the first window step: the burst
 * step issues <= 4, the run <= 8, in ascending record order; the outcome is a
 * REFUSE EFFECT_BUDGET_RT with a complete teardown, or a completed window. */
static int rt_stall_case(int burst, uint32_t want_total)
{
    static uint8_t b[LB_PLAN_MAX_FILE];
    size_t len = rt_variant(b, burst);
    uint64_t qb;
    uint32_t i, in_burst = 0;
    int asc = 1, outcome;
    setup(b, len);
    M.trace_id = LB_NATIVES[LB_IDX_EXPLOSION].native_id;
    M.trace_arg = 2;
    steps(1);
    if (!running() || !run_until(" SCENE 0 MEASURE_OPEN\n", 200000) || !running()) {
        return 0;
    }
    stall_us(5000000u);
    qb = M.qpc;
    steps(1);
    run_to_end(400000);
    for (i = 0; i < M.trace_n; i++) {
        in_burst += M.trace_qpc[i] == qb;
        if (i > 0 && !(M.trace_val[i] > M.trace_val[i - 1] && M.trace_qpc[i] >= M.trace_qpc[i - 1])) {
            asc = 0;
        }
    }
    outcome = (refused_with(LB_D_EFFECT_BUDGET_RT, " REFUSE EFFECT_BUDGET_RT\n") && mock_log_has(" TEARDOWN 0 1\n")) ||
              (lb_director_state() == LB_ST_DONE && mock_log_has(" SCENE 0 MEASURE_CLOSE\n") && mock_log_has(" TEARDOWN 0 1\n"));
    (void)asc; /* MO-4: tags are enum indices now; one explosion per step makes the order trivial */
    return in_burst == 1 && M.trace_n == want_total && mock_log_has(" STALL 0 5000\n") && outcome;
}

/* V1-5b.VS (SECVS-4): since M.cap_id = LB_DN_FREEZE was set (after the
 * freeze), exactly one FREEZE was issued, and it was (player lo, hi, false). */
static int unfroze_once(void)
{
    return M.cap_id == LB_DN_FREEZE && M.cap_calls == 1 && M.cap_n == 3 && M.cap_args[0] == M.player && M.cap_args[1] == M.player_hi && M.cap_args[2] == 0;
}

static void test_fix8(const char *log_out)
{
    const fixture *f = fix("smoke");
    float far0[3] = {0.0f, 0.0f, 0.0f}, tgt[3];
    char hexn[33];
    uint64_t c0, q0, qs, qo;
    size_t len0;
    long po, ps, pc;
    int ok, i;
    lb_rt_guard g;

    /* 1-3: outside a window (the stall step is a STREAM step). */
    ok = smoke_at(" SCENE 0 STREAM\n");
    stall_us(2083000u);
    steps(1);
    ok = ok && running() && mock_log_has(" STALL 0 2083\n");
    run_to_end(200000);
    CHECK(ok && completed() && mock_log_count("STALL") == 1, "FIX-8: 2083 ms stall in STREAM -> STALL 0 2083, no refusal");

    ok = smoke_at(" SCENE 0 STREAM\n");
    stall_us(540000000ull);
    steps(1);
    ok = ok && running() && mock_log_has(" STALL 0 540000\n");
    run_to_end(200000);
    CHECK(ok && completed() && mock_log_count("STALL") == 1, "FIX-8: 9 min stall outside a window -> STALL, run continues");

    ok = smoke_at(" SCENE 0 STREAM\n");
    stall_us(600001000ull);
    steps(1);
    CHECK(ok && refused_with(LB_D_THREAD_LOST, " REFUSE THREAD_LOST\n") && mock_log_has(" GAP 600001\n") && mock_log_count("GAP") == 1 && mock_log_count("STALL") == 0,
          "FIX-8: 600001 ms stall outside a window -> GAP + THREAD_LOST");

    /* 4-5: inside a window. */
    ok = smoke_at(" SCENE 0 MEASURE_OPEN\n");
    steps(10);
    stall_us(5000000u);
    steps(1);
    ok = ok && running();
    run_to_end(200000);
    po = log_pos(" SCENE 0 MEASURE_OPEN\n");
    ps = log_pos(" STALL 0 5000\n");
    pc = log_pos(" SCENE 0 MEASURE_CLOSE\n");
    CHECK(ok && completed() && mock_log_count("STALL") == 1 && po >= 0 && po < ps && ps < pc && mock_log_count("WINDOW") == 2,
          "FIX-8: 5 s stall in a window -> STALL between MEASURE_OPEN and MEASURE_CLOSE, window completes");

    ok = smoke_at(" SCENE 0 MEASURE_OPEN\n");
    steps(10);
    stall_us(10001000u);
    steps(1);
    CHECK(ok && refused_with(LB_D_THREAD_LOST, " REFUSE THREAD_LOST\n") && mock_log_has(" GAP 10001\n") && mock_log_count("STALL") == 0 && !mock_log_has("MEASURE_CLOSE"),
          "FIX-8: 10001 ms stall in a window -> GAP + THREAD_LOST");

    /* 6-9: the ms boundaries (SECFIX8-5). 6 and 7 run in SETTLE, where the step writes no other line. */
    ok = smoke_at(" SCENE 0 SETTLE\n");
    len0 = M.log_len;
    stall_us(2000500u);
    steps(1);
    CHECK(ok && running() && M.log_len == len0 && mock_log_count("STALL") == 0 && mock_log_count("GAP") == 0, "FIX-8: gap 2000500 us -> nothing logged");

    ok = smoke_at(" SCENE 0 SETTLE\n");
    stall_us(2001000u);
    steps(1);
    CHECK(ok && running() && mock_log_has(" STALL 0 2001\n") && mock_log_count("STALL") == 1 && mock_log_count("GAP") == 0, "FIX-8: gap 2001000 us -> STALL 0 2001");

    ok = smoke_at(" SCENE 0 MEASURE_OPEN\n");
    steps(10);
    stall_us(10000900u);
    steps(1);
    ok = ok && running();
    run_to_end(200000);
    ps = log_pos(" STALL 0 10000\n");
    CHECK(ok && completed() && ps > log_pos(" SCENE 0 MEASURE_OPEN\n") && ps < log_pos(" SCENE 0 MEASURE_CLOSE\n"), "FIX-8: gap 10000900 us in a window -> STALL (inclusive)");

    ok = smoke_at(" SCENE 0 MEASURE_OPEN\n");
    steps(10);
    stall_us(10001000u);
    steps(1);
    CHECK(ok && refused_with(LB_D_THREAD_LOST, " REFUSE THREAD_LOST\n") && mock_log_has(" GAP 10001\n") && mock_log_count("STALL") == 0, "FIX-8: gap 10001000 us in a window -> GAP + THREAD_LOST");

    /* 10-11: V1-5b.VS retarget of the stream wait to ARRIVE (it starts the step after
     * SCENE 0 TELEPORT). The player is far from the target until moved back. */
    ok = smoke_at(" SCENE 0 TELEPORT\n");
    memcpy(tgt, M.coords, sizeof tgt);
    memcpy(M.coords, far0, sizeof far0);
    q0 = M.qpc - 2083u; /* the TELEPORT step */
    while (running() && M.qpc - q0 < 5000000u) {
        steps(1);
    }
    stall_us(3000000u);
    steps(1);
    while (running() && M.qpc - q0 < 15000000u) {
        steps(1);
    }
    ok = ok && running() && mock_log_has(" STALL 0 3000\n") && !mock_log_has(" READBACK 0 coords");
    memcpy(M.coords, tgt, sizeof tgt);
    ok = ok && run_until(" READBACK 0 coords", 4000);
    run_to_end(200000);
    CHECK(ok && mock_log_has(" READBACK 0 coords 1\n") && !mock_log_has(" READBACK 0 coords 0\n") && completed(), "FIX-8: 3 s stall in the arrive wait, coords near at 15 s -> READBACK coords 1");

    ok = smoke_at(" SCENE 0 TELEPORT\n");
    memcpy(M.coords, far0, sizeof far0);
    q0 = M.qpc - 2083u;
    ok = ok && run_until(" READBACK 0 coords", 300000) && M.qpc - q0 >= (uint64_t)LB_ARRIVE_CAP_MS * 1000u;
    run_to_end(200000);
    CHECK(ok && mock_log_has(" READBACK 0 coords 0\n") && mock_log_has(" SKIP 0 ANCHOR_UNREACHED\n") && !mock_log_has(" SCENE 0 MEASURE_OPEN\n") && mock_log_has(" READBACK 1 coords 1\n") && completed(),
          "FIX-8: arrive wait reaches LB_ARRIVE_CAP_MS -> READBACK coords 0, SKIP, continues");

    /* 12-16: host checks (SECFIX8-2, -3). "No native" counts plan natives; the smoke plan
     * creates no camera, so stop() -> teardown() issues none and M.calls must not move. */
    ok = smoke_at(" SCENE 0 STREAM\n");
    memcpy(M.coords, far0, sizeof far0);
    M.cap_id = LB_DN_FREEZE;
    steps(3);
    mock_name_remove(EVENT_W);
    /* V1-5b.VS (SECVS-4): stop() issues exactly the one unfreeze (checked below); MO-3
     * (SECMO3-7): and the one weather release (the smoke scene pins its weather). */
    c0 = M.calls + 2 + WORLD_RESTORE_CALLS; /* R23 find 3: the world restore */
    q0 = M.qpc;
    for (i = 0; i < 1000 && running(); i++) {
        steps(1);
    }
    CHECK(ok && refused_with(LB_PLAN_E_HOST_LOST, " REFUSE HOST_LOST\n") && M.calls == c0 && M.qpc - q0 <= 1000000u + 2083u && !mock_log_has(" READBACK 0 coords"),
          "FIX-8: event removed in STREAM -> HOST_LOST within 1 s, no native after");
    CHECK(unfroze_once(), "VS: ... and that one native is FREEZE(player, false)");

    ok = smoke_at(" SCENE 0 STREAM\n");
    memcpy(M.coords, far0, sizeof far0);
    M.cap_id = LB_DN_FREEZE;
    steps(3);
    mock_name_remove(EVENT_W);
    c0 = M.calls + 2 + WORLD_RESTORE_CALLS; /* V1-5b.VS (SECVS-4): the one unfreeze; MO-3 (SECMO3-7): the one weather release; R23 find 3: the world restore */
    stall_us(3000000u);
    steps(1);
    CHECK(ok && refused_with(LB_PLAN_E_HOST_LOST, " REFUSE HOST_LOST\n") && M.calls == c0 && mock_log_count("STALL") == 0, "FIX-8: event removed then 3 s stall -> HOST_LOST in the stall step, 0 natives");
    CHECK(unfroze_once(), "VS: ... except the one FREEZE(player, false) (stall step)");

    ok = smoke_at(" SCENE 0 SETTLE\n");
    M.cap_id = LB_DN_FREEZE;
    mock_name_remove(EVENT_W);
    c0 = M.calls + 2 + WORLD_RESTORE_CALLS; /* V1-5b.VS (SECVS-4): the one unfreeze; MO-3 (SECMO3-7): the one weather release; R23 find 3: the world restore */
    run_to_end(40000); /* v0.3: the smoke scene settles 5..10 s (its settle record) */
    CHECK(ok && refused_with(LB_PLAN_E_HOST_LOST, " REFUSE HOST_LOST\n") && M.calls == c0 && !mock_log_has("MEASURE_OPEN"), "FIX-8: event removed in SETTLE -> HOST_LOST before MEASURE_OPEN, no native after");
    CHECK(unfroze_once(), "VS: ... except the one FREEZE(player, false) (SETTLE)");

    ok = smoke_at(" SCENE 0 DONE\n");
    M.wall = plan_expiry();
    c0 = M.calls;
    run_to_end(10);
    CHECK(ok && refused_with(LB_PLAN_E_PLAN_EXPIRED, " REFUSE PLAN_EXPIRED\n") && M.calls == c0 && !mock_log_has(" SCENE 1 GATE\n"), "FIX-8: wall clock past expiry between scenes -> PLAN_EXPIRED at GATE, 0 calls");

    ok = smoke_at(" SCENE 0 STREAM\n");
    memcpy(M.coords, far0, sizeof far0);
    M.cap_id = LB_DN_FREEZE;
    steps(3);
    M.wall = plan_expiry();
    c0 = M.calls + 2 + WORLD_RESTORE_CALLS; /* V1-5b.VS (SECVS-4): the one unfreeze; MO-3 (SECMO3-7): the one weather release; R23 find 3: the world restore */
    stall_us(3000000u);
    steps(1);
    CHECK(ok && refused_with(LB_PLAN_E_PLAN_EXPIRED, " REFUSE PLAN_EXPIRED\n") && M.calls == c0 && mock_log_count("STALL") == 0, "FIX-8: wall clock past expiry then 3 s stall -> PLAN_EXPIRED in the stall step, 0 calls");
    CHECK(unfroze_once(), "VS: ... except the one FREEZE(player, false) (expiry)");

    /* 17: a stall in SETTLE restarts the settle time (SECFIX8-4a). */
    ok = smoke_at(" SCENE 0 SETTLE\n");
    q0 = M.qpc - 2083u;
    while (running() && M.qpc - q0 < 3000000u) { /* v0.3: inside the smoke scene's settle_min_s */
        steps(1);
    }
    stall_us(540000000ull);
    qs = M.qpc;
    steps(1);
    ok = ok && running() && mock_log_has(" STALL 0 540000\n") && !mock_log_has("MEASURE_OPEN");
    qo = 0;
    for (i = 0; i < 40000 && running() && !mock_log_has(" SCENE 0 MEASURE_OPEN\n"); i++) {
        qo = M.qpc;
        steps(1);
    }
    CHECK(ok && mock_log_has(" SCENE 0 MEASURE_OPEN\n") && qo - qs >= (uint64_t)SMOKE_SETTLE_MIN_MS * 1000u, "FIX-8: 9 min stall in SETTLE -> MEASURE_OPEN >= the scene's settle_min_s after the stall step");

    /* v0.3: the per-scene settle (the smoke scene's settle record: 5..10 s).
     * Streaming ready (HAS_COLLISION 1 on 3 polls) ends it at settle_min;
     * never ready, at settle_max; a stray miss after min restarts the hold. */
    {
        static const struct { uint64_t hc; uint64_t lo_ms, hi_ms; const char *what; } sc[] = {
            {1u, SMOKE_SETTLE_MIN_MS, SMOKE_SETTLE_MIN_MS + 1500u, "v0.3: streaming ready -> MEASURE_OPEN at settle_min_s"},
            {0u, SMOKE_SETTLE_MAX_MS, SMOKE_SETTLE_MAX_MS + 500u, "v0.3: never ready -> MEASURE_OPEN at settle_max_s"},
            {2u, SMOKE_SETTLE_MAX_MS, SMOKE_SETTLE_MAX_MS + 500u, "v0.3: HAS_COLLISION 2 is not ready (low 32 bits == 1 only)"},
        };
        uint32_t n;
        for (n = 0; n < sizeof sc / sizeof sc[0]; n++) {
            uint32_t h0;
            ok = smoke_at(" SCENE 0 SETTLE\n");
            M.has_collision = sc[n].hc;
            q0 = M.qpc;
            h0 = (uint32_t)mock_calls_of(LB_DN_HAS_COLLISION);
            qo = 0;
            for (i = 0; i < 40000 && running() && !mock_log_has(" SCENE 0 MEASURE_OPEN\n"); i++) {
                steps(1);
                qo = M.qpc;
            }
            CHECK(ok && mock_log_has(" SCENE 0 MEASURE_OPEN\n") && qo - q0 >= sc[n].lo_ms * 1000u && qo - q0 <= sc[n].hi_ms * 1000u && mock_calls_of(LB_DN_HAS_COLLISION) > h0, sc[n].what);
            M.has_collision = 1;
        }
        /* The settle poll checks the host before its native (FIX-8). */
        ok = smoke_at(" SCENE 0 SETTLE\n");
        M.has_collision = 0;
        steps(600);
        M.cap_id = LB_DN_FREEZE;
        mock_name_remove(EVENT_W);
        c0 = M.calls + 2 + WORLD_RESTORE_CALLS; /* R23 find 3: the world restore */
        run_to_end(40000);
        CHECK(ok && refused_with(LB_PLAN_E_HOST_LOST, " REFUSE HOST_LOST\n") && M.calls == c0 && !mock_log_has("MEASURE_OPEN"), "v0.3: event removed while the settle polls -> HOST_LOST before its HAS_COLLISION");
        M.has_collision = 1;
    }

    /* 18-19: budgets after a window stall (SECFIX8-7). */
    CHECK(rt_stall_case(0, 1),
          "FIX-8 + MO-4: rt-explosions + 5 s window stall -> 1 explosion in the burst step, the next refused (EFFECT_BUDGET_RT)");
    {
        /* MO-4 (SECMO4-2): E8 counts at_ms now, so the burst variant (8 explosions
         * due at 3,000 ms) is refused statically at arm, before any native. */
        static uint8_t bb[LB_PLAN_MAX_FILE];
        size_t bl = rt_variant(bb, 1);
        setup(bb, bl);
        steps(1);
        CHECK(lb_director_state() != LB_ST_RUN && M.calls == 0 && mock_log_has(" DORMANT EFFECT_BUDGET\n"), "MO-4: an at_ms burst over the E8 budget -> DORMANT EFFECT_BUDGET, 0 natives");
    }
    lb_rt_init(&g);
    ok = lb_rt_admit(&g, LB_BUDGET_SPAWN, 600000u, 1) == 0;
    CHECK(ok && lb_rt_admit(&g, LB_BUDGET_SPAWN, 602999u, 2) == LB_D_EFFECT_BUDGET_RT, "FIX-8: lb_rt_admit spawn 2999 ms after the last -> refused");

    /* 20-21: a whole smoke run with one STREAM stall and one window stall. */
    ok = smoke_at(" SCENE 0 STREAM\n");
    stall_us(3000000u);
    steps(1);
    ok = ok && running() && run_until(" SCENE 1 MEASURE_OPEN\n", 200000);
    steps(100);
    stall_us(3000000u);
    steps(1);
    ok = ok && running();
    run_to_end(200000);
    ps = log_pos(" STALL 1 3000\n");
    CHECK(ok && completed() && mock_log_count("TEARDOWN") == 2 && mock_log_count("STALL") == 2 && mock_log_has(" STALL 0 3000\n") && ps > log_pos(" SCENE 1 MEASURE_OPEN\n") &&
              ps < log_pos(" SCENE 1 MEASURE_CLOSE\n") && log_pos(" STALL 0 3000\n") < log_pos(" SCENE 0 MEASURE_OPEN\n"),
          "FIX-8: smoke run with a 3 s STREAM stall and a 3 s window stall -> END, both TEARDOWN 1");
    for (i = 0; i < 16; i++) {
        snprintf(hexn + 2 * i, 3, "%02x", f->b[48 + i]);
    }
    CHECK(!mock_log_has(hexn), "FIX-8: stall run log never holds the nonce");
    CHECK(!mock_log_has("1111.") && !mock_log_has("2222."), "FIX-8: stall run log never holds a coordinate");
    if (log_out) {
        char p[600];
        FILE *o;
        snprintf(p, sizeof p, "%s\\lbench-director.log", log_out);
        o = fopen(p, "wb");
        if (o) {
            fwrite(M.log, 1, M.log_len, o);
            fclose(o);
        }
    }
}

/* ---------------------------------------------------------------- V1-5b.1 */

/* Position of the n-th (0-based) call of `id` in the mock call sequence, or -1. */
static long seq_pos(uint64_t id, int nth)
{
    uint32_t i;
    for (i = 0; i < M.nseq; i++) {
        if (M.seq[i] == id && nth-- == 0) {
            return (long)i;
        }
    }
    return -1;
}

static uint32_t seq_count(uint64_t id)
{
    uint32_t i, n = 0;
    for (i = 0; i < M.nseq; i++) {
        n += M.seq[i] == id;
    }
    return n;
}

/* Cell c of record i of a fixture. */
static uint64_t fix_cell(const fixture *f, uint32_t i, uint32_t c)
{
    uint64_t v;
    memcpy(&v, f->b + LB_PLAN_HEADER_SIZE + (size_t)i * LB_PLAN_R + LB_PLAN_RECORD_PREFIX + (size_t)c * LB_PLAN_CELL_SIZE, 8);
    return v;
}

static int camera_bad_run(uint64_t cam)
{
    setup(fix("camera")->b, fix("camera")->len);
    M.camera = cam;
    steps(1);
    run_to_end(200000);
    return lb_director_last_code() == LB_D_ZERO_HANDLE && mock_log_has(" REFUSE ZERO_HANDLE\n") && seq_count(LB_DN_CAM_RENDER_OFF) == 0 && seq_count(LB_DN_CAM_DESTROY) == 0 &&
           seq_count(LB_NATIVES[LB_IDX_RENDER_CAMS].native_id) == 0 && seq_count(LB_NATIVES[LB_IDX_CAM_ACTIVE].native_id) == 0;
}

static void test_v15b1(void)
{
    const fixture *sm = fix("smoke"), *ca = fix("clear-area");
    const uint64_t tp = LB_NATIVES[LB_IDX_TELEPORT].native_id, hd = LB_NATIVES[LB_IDX_HEADING].native_id, clr = LB_NATIVES[LB_IDX_CLEAR_AREA].native_id;
    uint64_t m1 = 0xBF800000ull; /* f32 -1.0 */
    int ok, k;
    long p;
    uint64_t c0;

    /* The header (SECV15B1-14). */
    CHECK(LB_NATIVES[LB_IDX_TELEPORT].args[2].type == LB_ARG_V3_XY && LB_NATIVES[LB_IDX_TELEPORT].args[3].type == LB_ARG_V3_Z && LB_DNATIVES[LB_DNI_ENTITY_COORDS].nargs == 3,
          "V15B1: header teleport args[2..3] are V3_XY/V3_Z and entity_coords nargs == 3");

    /* Both player cells: kept at GATE and pushed by teleport and entity_coords. */
    setup(sm->b, sm->len);
    M.player = 7;
    M.player_hi = 0x0000123400005678ull;
    M.cap_id = tp;
    steps(1);
    run_to_end(200000);
    ok = lb_director_state() == LB_ST_DONE && M.cap_n == 9 && M.cap_args[0] == 7 && M.cap_args[1] == 0x0000123400005678ull;
    CHECK(ok, "V15B1: PLAYER_PED_ID keeps both cells");
    ok = M.cap_args[2] == fix_cell(sm, 0, 2) && M.cap_args[3] == fix_cell(sm, 0, 3) && (M.cap_args[2] >> 32) != 0 && M.cap_args[8] == m1;
    for (k = 4; k < 8; k++) {
        ok &= M.cap_args[k] == 0;
    }
    CHECK(ok && mock_log_has(" READBACK 0 coords 1\n"), "V15B1: teleport pushes player lo, hi, packed x|y, z, 4 flags, -1.0");
    p = seq_pos(tp, 0);
    CHECK(p >= 0 && (uint32_t)p + 1 < M.nseq && M.seq[p + 1] == hd && seq_pos(tp, 1) >= 0 && M.seq[seq_pos(tp, 1) + 1] == hd, "V15B1: heading issued right after teleport");
    setup(sm->b, sm->len);
    M.player = 9;
    M.player_hi = 3;
    M.cap_id = LB_DN_ENTITY_COORDS;
    steps(1);
    run_to_end(200000);
    CHECK(lb_director_state() == LB_ST_DONE && M.cap_n == 3 && M.cap_args[0] == 9 && M.cap_args[1] == 3 && M.cap_args[2] == 0, "V15B1: entity_coords pushes player lo, hi, 0");
    setup(sm->b, sm->len);
    M.player = 0;
    M.player_hi = 5;
    M.cap_id = hd;
    steps(1);
    run_to_end(200000);
    CHECK(lb_director_state() == LB_ST_DONE && !mock_log_has("ZERO_HANDLE") && M.cap_args[0] == 0 && M.cap_args[1] == 5, "V15B1: player lo 0 hi non-zero is a valid handle");
    setup(sm->b, sm->len);
    M.player = 11;
    M.player_hi = 0;
    steps(1);
    run_to_end(200000);
    CHECK(lb_director_state() == LB_ST_DONE && !mock_log_has("ZERO_HANDLE"), "V15B1: player lo non-zero hi 0 is a valid handle");

    /* The camera validity test (SECV15B1-6). */
    CHECK(camera_bad_run(0xFFFFFFFFFFFFFFFFull), "V15B1: camera -1 -> ZERO_HANDLE, 0 RENDER_SCRIPT_CAMS and 0 DESTROY_CAM in the whole run");
    CHECK(camera_bad_run(0), "V15B1: camera 0 -> ZERO_HANDLE, 0 RENDER_SCRIPT_CAMS and 0 DESTROY_CAM in the whole run");
    CHECK(camera_bad_run(0xFFFFFFFF80000000ull), "V15B1: camera INT32_MIN -> ZERO_HANDLE, 0 RENDER_SCRIPT_CAMS and 0 DESTROY_CAM in the whole run");
    setup(fix("camera")->b, fix("camera")->len);
    steps(1);
    run_to_end(200000);
    p = seq_pos(LB_NATIVES[LB_IDX_CAM_ACTIVE].native_id, 0);
    CHECK(lb_director_state() == LB_ST_DONE && seq_pos(LB_NATIVES[LB_IDX_CAM_CREATE].native_id, 0) + 1 == p && p + 1 == seq_pos(LB_NATIVES[LB_IDX_RENDER_CAMS].native_id, 0),
          "V15B1: cam_active issued between cam_create and render_cams");

    /* clear_area at STAGE, after the move and its readback, before the camera phase (D5). */
    setup(ca->b, ca->len);
    M.cap_id = clr;
    steps(1);
    run_to_end(200000);
    CHECK(lb_director_state() == LB_ST_DONE && M.cap_calls == 1 && seq_pos(clr, 0) > seq_pos(tp, 0) && seq_pos(clr, 0) > seq_pos(LB_DN_ENTITY_COORDS, 0) &&
              log_pos(" READBACK 0 coords 1\n") < (long)M.cap_log_len && log_pos(" SCENE 0 STAGE\n") < (long)M.cap_log_len && log_pos(" SCENE 0 CAMERA\n") >= (long)M.cap_log_len,
          "V15B1: clear_area issued at STAGE after the move");
    /* SECV15B1-7: a refusal before STAGE never calls CLEAR_AREA. */
    setup(ca->b, ca->len);
    steps(1);
    ok = run_until(" SCENE 0 STREAM\n", 200000) && running();
    mock_name_remove(EVENT_W);
    run_to_end(20000);
    CHECK(ok && refused_with(LB_PLAN_E_HOST_LOST, " REFUSE HOST_LOST\n") && seq_count(clr) == 0, "V15B1: event removed in STREAM -> HOST_LOST, CLEAR_AREA never called");
    setup(ca->b, ca->len);
    steps(1);
    ok = run_until(" SCENE 0 STREAM\n", 200000) && running();
    M.wall = plan_expiry();
    c0 = M.calls;
    run_to_end(20000);
    CHECK(ok && refused_with(LB_PLAN_E_PLAN_EXPIRED, " REFUSE PLAN_EXPIRED\n") && seq_count(clr) == 0 && !mock_log_has(" SCENE 0 CAMERA\n") && M.calls >= c0,
          "V15B1: expiry passed before STAGE -> PLAN_EXPIRED, CLEAR_AREA never called");

    /* The explosion tag is cell 2 (after the 2-cell v3), shake 0.0 (D3). */
    setup(fix("rt-explosions")->b, fix("rt-explosions")->len);
    M.cap_id = LB_NATIVES[LB_IDX_EXPLOSION].native_id;
    steps(1);
    run_to_end(400000);
    CHECK(M.cap_calls >= 1 && M.cap_n == 7 && M.cap_args[2] == fix_cell(fix("rt-explosions"), 1, 2) && M.cap_args[2] <= 14 && M.cap_args[0] == fix_cell(fix("rt-explosions"), 1, 0) && M.cap_args[6] == 0,
          "V15B1: explosion tag in cell 2");
}

static int code_of_name(const char *n);

/* SECV15B1-4: the v15b1-cases edge vectors, each plan's C decode code equal to the Rust code. */
static void test_v15b1_cases(const char *path)
{
    size_t len;
    char *t = read_all(path, &len), *line, *save = NULL;
    int total = 0, mismatch = 0;
    static uint8_t plan[LB_PLAN_MAX_FILE];
    if (!t) {
        printf("FAIL cannot read %s\n", path);
        FAILS++;
        return;
    }
    for (line = strtok_s(t, "\n", &save); line; line = strtok_s(NULL, "\n", &save)) {
        char *a = strchr(line, '\t'), *b = a ? strchr(a + 1, '\t') : NULL;
        lb_plan pl;
        size_t plen;
        int got, want;
        if (!b || strlen(a + 1) / 2 > sizeof plan) {
            printf("FAIL v15b1-cases: malformed line\n");
            FAILS++;
            continue;
        }
        *a = 0;
        *b = 0;
        plen = unhex(a + 1, strlen(a + 1), plan);
        got = lb_plan_decode(plan, plen, &pl);
        want = code_of_name(b + 1);
        total++;
        if (got != want || want < 0) {
            mismatch++;
            printf("v15b1 case %s: C %s, Rust %s\n", line, lb_code_name(got), b + 1);
        }
    }
    free(t);
    if (total >= 100 && mismatch == 0) {
        printf("CHECK v15b1-cases replay: %d vectors, exact codes\n", total);
    }
    CHECK(total >= 100 && mismatch == 0, "V15B1: C cell checker matches Rust on v3/rad/entity cases");
}

/* V1-8 (SECMO-3, MO-1a): the motion-cases vectors (lbench-plan/2 path records),
 * each plan's C decode code equal to the Rust code. */
static void test_motion_cases(const char *path)
{
    size_t len;
    char *t = read_all(path, &len), *line, *save = NULL;
    int total = 0, mismatch = 0, shape = 0;
    static uint8_t plan[LB_PLAN_MAX_FILE];
    if (!t) {
        printf("FAIL cannot read %s\n", path);
        FAILS++;
        return;
    }
    for (line = strtok_s(t, "\n", &save); line; line = strtok_s(NULL, "\n", &save)) {
        char *a = strchr(line, '\t'), *b = a ? strchr(a + 1, '\t') : NULL;
        lb_plan pl;
        size_t plen;
        int got, want;
        if (!b || strlen(a + 1) / 2 > sizeof plan) {
            printf("FAIL motion-cases: malformed line\n");
            FAILS++;
            continue;
        }
        *a = 0;
        *b = 0;
        plen = unhex(a + 1, strlen(a + 1), plan);
        got = lb_plan_decode(plan, plen, &pl);
        want = code_of_name(b + 1);
        total++;
        shape += want == LB_PLAN_E_PATH_SHAPE;
        if (got != want || want < 0) {
            mismatch++;
            printf("motion case %s: C %s, Rust %s\n", line, lb_code_name(got), b + 1);
        }
    }
    free(t);
    if (total >= 70 && mismatch == 0) {
        printf("CHECK motion-cases replay: %d vectors (%d PATH_SHAPE), exact codes\n", total, shape);
    }
    CHECK(total >= 70 && shape >= 20 && mismatch == 0, "MO-1a: C plan/2 decoder matches Rust on every motion-cases vector");
}

static int handler_pos(uint64_t id);
static void arm_detoured(const char *fx, uint64_t id);

/* V1-8 (SECMO-2, MO-1a/MO-1b): motion plans arm only through the call-set checks. */
static void test_motion_arm(void)
{
    static const uint64_t need[5] = {LB_DN_CAM_RENDERING, LB_DN_FINAL_CAM_COORD, LB_DN_FRAME_COUNT, LB_DN_FOCUS_SET, LB_DN_FOCUS_CLEAR};
    lb_plan p;
    uint64_t set;
    int k, ok = 1;
    for (k = 0; k < 5; k++) {
        setup(fix("motion")->b, fix("motion")->len);
        M.missing_id = need[k];
        steps(1);
        ok &= dormant_with("NATIVE_MISSING") && M.calls == 0;
    }
    CHECK(ok, "MO-1a: nativeExists false for IS_CAM_RENDERING / GET_FINAL_RENDERED_CAM_COORD / GET_FRAME_COUNT / SET_FOCUS_POS_AND_VEL / CLEAR_FOCUS -> NATIVE_MISSING, 0 natives");
    setup(fix("motion-pan")->b, fix("motion-pan")->len);
    M.missing_id = LB_DN_FOCUS_SET;
    steps(1);
    CHECK(running() && mock_log_count("ARMED") == 1 && M.calls == 0, "MO-1b: a pan without focus does not need SET_FOCUS_POS_AND_VEL and arms (no MO-1a gate), 0 natives");
    arm_detoured("motion", LB_DN_FOCUS_SET);
    CHECK(handler_pos(LB_DN_FOCUS_SET) >= 0 && dormant_with("FOREIGN_DETOUR") && M.calls == 0, "MO-1a: SET_FOCUS_POS_AND_VEL handler changed -> FOREIGN_DETOUR, 0 natives");
    setup(fix("motion-noprobe")->b, fix("motion-noprobe")->len);
    steps(1);
    CHECK(dormant_with("PROOF_TOO_LOW") && M.calls == 0, "MO-1a: probe=0 motion plan -> PROOF_TOO_LOW");
    setup(fix("motion")->b, fix("motion")->len);
    steps(1);
    CHECK(running() && mock_log_count("ARMED") == 1 && M.calls == 0, "MO-1b: a motion plan with every native present arms, 0 natives before the first step");
    /* The call-set bits: path -> readiness/readback; focus -> the pair; never the unruled two. */
    CHECK(lb_plan_decode(fix("motion")->b, fix("motion")->len, &p) == LB_PLAN_E_OK, "MO-1a: the motion fixture decodes");
    set = lb_call_set(&p);
    CHECK((set >> LB_DNI_CAM_RENDERING & 1u) && (set >> LB_DNI_FINAL_CAM_COORD & 1u) && (set >> LB_DNI_FRAME_COUNT & 1u) && (set >> LB_DNI_FOCUS_SET & 1u) && (set >> LB_DNI_FOCUS_CLEAR & 1u) && !(set >> LB_DNI_CAM_SET_ACTIVE & 1u) && !(set >> LB_DNI_CAM_EXISTS & 1u), "MO-1a: motion call set = path natives + focus pair, not cam_set_active / cam_exists");
    CHECK(lb_plan_decode(fix("smoke")->b, fix("smoke")->len, &p) == LB_PLAN_E_OK && !(lb_call_set(&p) >> LB_DNI_CAM_RENDERING & 1u) && !(lb_call_set(&p) >> LB_DNI_FINAL_CAM_COORD & 1u) && !(lb_call_set(&p) >> LB_DNI_FRAME_COUNT & 1u) &&
              !(lb_call_set(&p) >> LB_DNI_FOCUS_SET & 1u) && !(lb_call_set(&p) >> LB_DNI_FOCUS_CLEAR & 1u),
          "MO-1a: a plan without a path has no motion native in its call set");
}

/* ---------------------------------------------------------------- V1-8 MO-1b */

#define ID_COORD (LB_NATIVES[LB_IDX_CAM_COORD].native_id)
#define ID_ROT (LB_NATIVES[LB_IDX_CAM_ROT].native_id)
#define ID_FOV (LB_NATIVES[LB_IDX_CAM_FOV].native_id)

static float f_of(uint32_t b)
{
    float f;
    memcpy(&f, &b, 4);
    return f;
}

static uint32_t b_of(float f)
{
    uint32_t b;
    memcpy(&b, &f, 4);
    return b;
}

static float absf(float x) { return x < 0.0f ? -x : x; }

static lb_path *live_path(void) { return (lb_path *)lb_director_test_path_ptr(); }

/* Scene s's path of fixture fx (1 loaded, 0 none, < 0 error). */
static int fix_path(const char *fx, uint16_t s, lb_path *out)
{
    lb_plan p;
    if (lb_plan_decode(fix(fx)->b, fix(fx)->len, &p) != LB_PLAN_E_OK) {
        return -2;
    }
    return lb_path_load(&p, s, out);
}

/* The value of `key=` in the first log line containing `prefix`, or -1. */
static long long log_kv(const char *prefix, const char *key)
{
    const char *p = strstr(M.log, prefix), *e, *k;
    char want[40];
    if (p == NULL) {
        return -1;
    }
    e = strchr(p, '\n');
    snprintf(want, sizeof want, " %s=", key);
    k = strstr(p, want);
    if (k == NULL || (e != NULL && k > e)) {
        return -1;
    }
    return strtoll(k + strlen(want), NULL, 10);
}

/* SECMO-4: one CLEAR_FOCUS; with a camera: render off < destroy < clear < unfreeze.
 * RENDER_SCRIPT_CAMS is one id for the on (a plan record) and the off. */
static int focus_torn_down(int with_camera)
{
    uint64_t ro = mock_last_call_of(LB_DN_CAM_RENDER_OFF), de = mock_last_call_of(LB_DN_CAM_DESTROY), cl = mock_last_call_of(LB_DN_FOCUS_CLEAR), fr = mock_last_call_of(LB_DN_FREEZE);
    if (mock_calls_of(LB_DN_FOCUS_CLEAR) != 1 || fr <= cl) {
        return 0;
    }
    if (with_camera) {
        return mock_calls_of(LB_DN_CAM_RENDER_OFF) == 2 && mock_calls_of(LB_DN_CAM_DESTROY) == 1 && ro < de && de < cl;
    }
    return mock_calls_of(LB_DN_CAM_RENDER_OFF) == 1 && ro < cl && mock_calls_of(LB_DN_CAM_DESTROY) == 0;
}

/* The dolly-only fixture (motion-budget) run to `s` seconds into SETTLE; q0 = the SETTLE step's QPC. */
static int dolly_settle(uint32_t s, uint64_t *q0)
{
    setup(fix("motion-budget")->b, fix("motion-budget")->len);
    steps(1);
    if (!run_until(" SCENE 2 SETTLE\n", 400000) || !running()) {
        return 0;
    }
    *q0 = M.qpc - 2083u;
    steps((int)(s * 480u));
    return running() && mock_calls_of(LB_DN_FOCUS_SET) > 0;
}

/* Step until the run stops (<= max steps); 1 when no native of `ids` was
 * called on the stopping step. */
static int stop_step_pushes_none(const uint64_t *ids, int n, int max)
{
    int i, k;
    for (i = 0; i < max && running(); i++) {
        uint64_t c[8];
        for (k = 0; k < n; k++) {
            c[k] = mock_calls_of(ids[k]);
        }
        steps(1);
        if (!running()) {
            for (k = 0; k < n; k++) {
                if (mock_calls_of(ids[k]) != c[k]) {
                    return 0;
                }
            }
            return 1;
        }
    }
    return 0;
}

static uint64_t PUSH_IDS[4]; /* SET_CAM_COORD, SET_CAM_ROT, SET_CAM_FOV, SET_FOCUS_POS_AND_VEL */
static uint32_t G_TNOW_MS;

static void mut_nan_knot(lb_path *p)
{
    uint32_t j;
    for (j = 0; j < p->n; j++) {
        p->keys[j].knot = f_of(0x7fc00000u);
    }
}
static void mut_z_over(lb_path *p)
{
    uint32_t j;
    for (j = 0; j < p->n; j++) {
        p->keys[j].pos[2] = 6000.0f;
    }
}
static void mut_pitch_ulp(lb_path *p)
{
    uint32_t j;
    for (j = 0; j < p->n; j++) {
        p->keys[j].rot[0] = f_of(0x40c90fdcu); /* 2 pi + 1 ulp */
    }
}
/* A linear 3-key path: hold at key 0, then a jump 0.4 s ahead (dx). */
static void mut_jump(lb_path *p, float x2)
{
    lb_key k0 = p->keys[0];
    k0.knot = 0.0f;
    p->interp = LB_PATH_INTERP_LINEAR;
    p->n = 3;
    p->keys[0] = k0;
    p->keys[0].t_ms = 0;
    p->keys[1] = k0;
    p->keys[1].t_ms = G_TNOW_MS + 200u;
    p->keys[2] = k0;
    p->keys[2].t_ms = G_TNOW_MS + 400u;
    p->keys[2].pos[0] = x2;
}
static void mut_vel_inf(lb_path *p) { mut_jump(p, 3.0e38f); }
static void mut_vel_fast(lb_path *p) { mut_jump(p, p->keys[0].pos[0] + 9000.0f); }

/* SECMO-1: one mutation of the live path 5 s into the dolly's SETTLE (focus
 * set): REFUSE ARG_DOMAIN that step, no SET_CAM_* / SET_FOCUS on it, and a
 * teardown with CLEAR_FOCUS, render off, destroy and unfreeze exactly once. */
static int argdom_case(void (*mut)(lb_path *))
{
    uint64_t q0;
    int ok = dolly_settle(5, &q0);
    G_TNOW_MS = (uint32_t)((M.qpc - q0) / 1000u);
    mut(live_path());
    ok = ok && stop_step_pushes_none(PUSH_IDS, 4, 3);
    return ok && refused_with(LB_PLAN_E_ARG_DOMAIN, " REFUSE ARG_DOMAIN\n") && focus_torn_down(1) && mock_calls_of(LB_DN_FREEZE) == 2 && mock_log_has(" TEARDOWN 2 1\n");
}

/* SECMO-7: a pan run with IS_CAM_RENDERING decided per poll by pattern
 * (n entries, then `rest`); returns the polls when SETTLE was reached, 0 if
 * the scene was skipped. */
static uint32_t ready_polls(const uint64_t *pattern, uint32_t n, uint64_t rest)
{
    setup(fix("motion-pan")->b, fix("motion-pan")->len);
    steps(1);
    if (!run_until(" SCENE 1 CAMERA\n", 400000)) {
        return 0;
    }
    while (running() && !mock_log_has(" SCENE 1 SETTLE\n") && !mock_log_has(" SKIP 1 ")) {
        uint64_t k = mock_calls_of(LB_DN_CAM_RENDERING);
        M.cam_rendering = k < n ? pattern[k] : rest;
        steps(1);
    }
    return mock_log_has(" SCENE 1 SETTLE\n") ? (uint32_t)mock_calls_of(LB_DN_CAM_RENDERING) : 0u;
}

/* SECMO-8: the C evaluator against the Rust reference poses. */
static void test_mo1b_eval(const char *poses)
{
    lb_path pp[3];
    lb_pose o;
    size_t len;
    char *t, *line, *save = NULL;
    int n[3] = {0, 0, 0}, bad = 0, exact = 0, ok;
    float z;
    ok = fix_path("motion", 1, &pp[1]) == 1 && fix_path("motion", 2, &pp[2]) == 1 && fix_path("motion", 0, &pp[0]) == 0 && fix_path("motion", 3, &pp[0]) == 0;
    CHECK(ok && pp[1].interp == LB_PATH_INTERP_LINEAR && pp[1].focus == 0 && pp[2].interp == LB_PATH_INTERP_CENTRIPETAL && pp[2].focus == 1 && pp[1].n == 4 && pp[2].n == 5,
          "MO-1b: lb_path_load: pan linear (4 keys), dolly centripetal with focus (5 keys), static scenes have none");
    t = read_all(poses, &len);
    if (!t) {
        CHECK(0, "MO-1b: motion-poses readable");
        return;
    }
    for (line = strtok_s(t, "\n", &save); line; line = strtok_s(NULL, "\n", &save)) {
        int sc, ex, r, c;
        unsigned long long tu;
        unsigned int w[7];
        float dy;
        if (sscanf(line, "%d\t%llu\t%x %x %x %x %x %x %x\t%d", &sc, &tu, &w[0], &w[1], &w[2], &w[3], &w[4], &w[5], &w[6], &ex) != 10 || sc < 1 || sc > 2) {
            bad++;
            continue;
        }
        n[sc]++;
        r = lb_path_eval(&pp[sc], (uint64_t)tu, &o);
        if (r != LB_EVAL_OK || o.exhausted != ex) {
            bad++;
            continue;
        }
        for (c = 0; c < 3; c++) {
            bad += absf(o.pos[c] - f_of(w[c])) >= 1.0e-3f;
        }
        bad += absf(o.rot[0] - f_of(w[3])) >= 1.7453e-4f || absf(o.rot[1] - f_of(w[4])) >= 1.7453e-4f;
        dy = absf(o.rot[2] - f_of(w[5]));
        bad += dy >= 1.7453e-4f && absf(dy - f_of(LB_TWO_PI_BITS)) >= 1.7453e-4f;
        bad += absf(o.fov - f_of(w[6])) >= 0.01f;
        exact += b_of(o.pos[0]) == w[0] && b_of(o.pos[1]) == w[1] && b_of(o.pos[2]) == w[2] && b_of(o.rot[2]) == w[5] && b_of(o.fov) == w[6];
    }
    free(t);
    printf("CHECK motion-poses: pan %d, dolly %d samples, %d bit-exact, %d off\n", n[1], n[2], exact, bad);
    CHECK(n[1] >= 1000 && n[2] >= 1000 && bad == 0, "MO-1b (SECMO-8): C evaluator within 1 mm / 0.01 degree of the Rust reference over >= 1,000 times per path");
    /* Guarded divisors, non-finite results, the wrap and the shape. */
    {
        lb_path q = pp[2];
        q.keys[2].knot = q.keys[1].knot;
        CHECK(lb_path_eval(&q, (uint64_t)q.keys[1].t_ms * 1000u + 500000u, &o) == LB_EVAL_DIVISOR, "MO-1b (SECMO-8): equal knots -> divisor error, never a NaN pose");
        q = pp[2];
        q.keys[1].knot = f_of(0x7fc00000u);
        CHECK(lb_path_eval(&q, 1000000u, &o) == LB_EVAL_DIVISOR, "MO-1b (SECMO-8): NaN knot -> divisor error");
        q = pp[1];
        q.keys[1].pos[0] = f_of(0x7fc00000u);
        CHECK(lb_path_eval(&q, 1000000u, &o) == LB_EVAL_NONFINITE, "MO-1b: NaN key position -> non-finite error");
        q = pp[1];
        q.keys[2].t_ms = q.keys[1].t_ms;
        CHECK(lb_path_eval(&q, 1000000u, &o) == LB_EVAL_SHAPE, "MO-1b: equal key times -> shape error");
        CHECK(lb_wrap_yaw(f_of(0x7fc00000u), &z) == LB_EVAL_NONFINITE && lb_wrap_yaw(1.0e6f, &z) == LB_EVAL_WRAP, "MO-1b (SECMO-9): wrap refuses NaN and an unbounded yaw");
        CHECK(lb_wrap_yaw(f_of(LB_PI_BITS), &z) == LB_EVAL_OK && z == f_of(LB_PI_BITS) && lb_wrap_yaw(-f_of(LB_PI_BITS), &z) == LB_EVAL_OK && z > 0.0f, "MO-1b (SECMO-9): wrap into (-pi, pi]");
        CHECK(lb_path_eval(&pp[1], (uint64_t)pp[1].keys[3].t_ms * 1000u, &o) == LB_EVAL_OK && o.exhausted && o.pos[0] == pp[1].keys[3].pos[0] &&
                  lb_path_eval(&pp[1], (uint64_t)pp[1].keys[3].t_ms * 1000u - 1u, &o) == LB_EVAL_OK && !o.exhausted,
              "MO-1b (SECMO-10): at the last key the last pose is held (exhausted), 1 us before it is not");
    }
}

static void test_mo1b(const char *poses, const char *log_out)
{
    const fixture *mo = fix("motion"), *pan = fix("motion-pan");
    lb_path dolly;
    uint64_t q0, c0, c1, qs;
    long long v;
    int ok, k;
    PUSH_IDS[0] = ID_COORD;
    PUSH_IDS[1] = ID_ROT;
    PUSH_IDS[2] = ID_FOV;
    PUSH_IDS[3] = LB_DN_FOCUS_SET;

    test_mo1b_eval(poses);
    ok = fix_path("motion", 2, &dolly) == 1;

    /* The full motion run (and the analyzer's C-written motion log). */
    setup(mo->b, mo->len);
    steps(1);
    CHECK(running() && mock_log_count("ARMED") == 1, "MO-1b: the motion plan arms");
    run_to_end(1500000);
    ok = lb_director_state() == LB_ST_DONE && mock_log_count("END") == 1 && mock_log_count("REFUSE") == 0 && mock_log_count("SKIP") == 0 && mock_log_count("WINDOW") == 4 &&
         mock_log_count("MOTION") == 2 && mock_log_has(" MOTION 1 ticks=") && mock_log_has(" MOTION 2 ticks=");
    for (k = 0; k < 4; k++) {
        char want[32];
        snprintf(want, sizeof want, " TEARDOWN %d 1\n", k);
        ok &= mock_log_has(want);
    }
    CHECK(ok, "MO-1b: motion run: 4 windows, one MOTION line for each path scene, 4 complete teardowns, END");
    CHECK(mock_calls_of(LB_DN_FOCUS_CLEAR) == 1 && mock_calls_of(LB_DN_FOCUS_SET) > 50000u && mock_calls_of(LB_DN_CAM_RENDERING) == 2u * LB_READY_HOLD && mock_calls_of(LB_DN_CAM_SET_ACTIVE) == 4 &&
              mock_calls_of(LB_DN_CAM_EXISTS) == 0,
          "MO-1b: focus every tick of the dolly only, one CLEAR_FOCUS; 3 readiness polls per path scene; DOES_CAM_EXIST never called");
    CHECK(log_kv(" MOTION 1 ", "exhausted") == 0 && log_kv(" MOTION 2 ", "exhausted") == 0 && log_kv(" MOTION 1 ", "dev_max_dm") == 0 && log_kv(" MOTION 2 ", "off_ms") == 0 &&
              log_kv(" MOTION 2 ", "readbacks") >= 59 && log_kv(" MOTION 1 ", "ticks") == log_kv(" MOTION 1 ", "frames"),
          "MO-1b: MOTION counts: no exhaustion, no deviation, >= 59 readbacks, frames == ticks at one frame per tick");
    CHECK(log_kv(" WINDOW 1 ", "qpc_ms") >= 60000 && log_kv(" WINDOW 1 ", "qpc_ms") <= 60003 && log_kv(" WINDOW 2 ", "qpc_ms") <= 60003 && log_kv(" WINDOW 0 ", "qpc0_ms") > 0,
          "MO-1b (SECMO-5, -13): a path scene's window is LB_WINDOW_MS (key times never stretch it); WINDOW carries qpc0_ms");
    CHECK(!mock_log_has(".") && !mock_log_has("1000.") && !mock_log_has("-2000"), "MO-1b (SECMO-16): no float (no pose, no coordinate) in the log");
    if (log_out) {
        char p[600];
        FILE *o;
        snprintf(p, sizeof p, "%s\\lbench-director.log", log_out);
        o = fopen(p, "wb");
        if (o) {
            fwrite(M.log, 1, M.log_len, o);
            fclose(o);
        }
    }

    /* SECMO-5: path records never run as records: one pose per tick, the t = 0 pose at CAMERA. */
    setup(pan->b, pan->len);
    steps(1);
    ok = run_until(" SCENE 1 SETTLE\n", 400000) && running();
    c0 = mock_calls_of(ID_COORD);
    steps(1000);
    ok = ok && c0 == 1 && mock_calls_of(ID_COORD) == c0 + 1000 && mock_calls_of(ID_ROT) == c0 + 1000 && mock_calls_of(ID_FOV) == c0 + 1000;
    ok = ok && run_until(" SCENE 1 MEASURE_OPEN\n", 400000);
    c1 = mock_calls_of(ID_COORD);
    steps(2000);
    ok = ok && mock_calls_of(ID_COORD) == c1 + 2000 && mock_calls_of(ID_ROT) == mock_calls_of(ID_COORD);
    run_to_end(400000);
    CHECK(ok && lb_director_state() == LB_ST_DONE && mock_calls_of(LB_DN_FOCUS_SET) == 0 && mock_calls_of(LB_DN_FOCUS_CLEAR) == 0 && log_kv(" WINDOW 1 ", "qpc_ms") <= 60003,
          "MO-1b (SECMO-5): 1 pose at CAMERA, then exactly one SET_CAM_COORD/ROT/FOV per SETTLE and MEASURE tick (no record-driven pose); a pan without focus: 0 focus calls");

    /* Per-tick interpolation in the run: the pushed cells equal the evaluator at QPC time since SETTLE start. */
    setup(mo->b, mo->len);
    steps(1);
    ok = run_until(" SCENE 2 SETTLE\n", 800000);
    q0 = M.qpc - 2083u;
    steps(14000);
    M.trace_id = ID_COORD;
    M.trace_arg = 1;
    M.trace_n = 0;
    M.cap_id = LB_DN_FOCUS_SET;
    steps(64);
    {
        int same = 0, moved = 1;
        uint32_t i;
        for (i = 0; i < M.trace_n; i++) {
            lb_pose e;
            uint64_t want;
            if (lb_path_eval(&dolly, M.trace_qpc[i] - q0, &e) != LB_EVAL_OK) {
                break;
            }
            want = (uint64_t)b_of(e.pos[0]) | ((uint64_t)b_of(e.pos[1]) << 32);
            same += M.trace_val[i] == want;
            if (i > 0 && M.trace_val[i] == M.trace_val[i - 1]) {
                moved = 0;
            }
        }
        CHECK(ok && M.trace_n == 64 && same == 64 && moved, "MO-1b (M1): every tick pushes the evaluator's pose at QPC time since SETTLE start, and the camera moves every tick");
    }
    {
        lb_pose e, a;
        uint64_t t = (M.qpc - 2083u) - q0;
        lb_path_eval(&dolly, t, &e);
        lb_path_eval(&dolly, t + 500000u, &a);
        ok = M.cap_n == 4 && M.cap_args[0] == ((uint64_t)b_of(e.pos[0]) | ((uint64_t)b_of(e.pos[1]) << 32)) && M.cap_args[1] == b_of(e.pos[2]);
        ok = ok && M.cap_args[2] == ((uint64_t)b_of((a.pos[0] - e.pos[0]) * 2.0f) | ((uint64_t)b_of((a.pos[1] - e.pos[1]) * 2.0f) << 32)) && M.cap_args[3] == b_of((a.pos[2] - e.pos[2]) * 2.0f);
        CHECK(ok, "MO-1b (M2): SET_FOCUS_POS_AND_VEL(pose, (pose(t + 0.5 s) - pose(t)) x 2) each tick");
    }

    /* SECMO-7: the readiness gate. */
    setup(pan->b, pan->len);
    M.cam_rendering = 0;
    M.trace_id = LB_DN_FREEZE;
    M.trace_arg = 2;
    steps(1);
    ok = run_until(" SCENE 1 CAMERA\n", 400000);
    q0 = M.qpc - 2083u;
    ok = ok && run_until(" SKIP 1", 400000);
    qs = M.qpc - 2083u;
    run_to_end(400000);
    CHECK(ok && lb_director_state() == LB_ST_DONE && mock_log_count("SKIP") == 1 && mock_log_has(" SKIP 1 CAMERA_NOT_RENDERING\n") && qs - q0 >= (uint64_t)LB_READY_CAP_MS * 1000u &&
              qs - q0 < (uint64_t)LB_READY_CAP_MS * 1000u + 1100000u && mock_calls_of(LB_DN_CAM_RENDERING) == LB_READY_CAP_MS / 1000u,
          "MO-1b (SECMO-7): never rendering -> exactly one SKIP CAMERA_NOT_RENDERING at 10 s (10 polls)");
    CHECK(log_pos(" SCENE 1 CAMERA\n") < log_pos(" SKIP 1 CAMERA_NOT_RENDERING\n") && log_pos(" SKIP 1 CAMERA_NOT_RENDERING\n") < log_pos(" SCENE 1 TEARDOWN\n") && !mock_log_has(" SCENE 1 SETTLE\n") &&
              !mock_log_has(" SCENE 1 MEASURE_OPEN\n") && mock_log_has(" TEARDOWN 1 1\n") && mock_log_count("WINDOW") == 0,
          "MO-1b (SECMO-7): the camera SKIP comes after CAMERA, before TEARDOWN; no SETTLE, no window");
    CHECK(mock_calls_of(LB_DN_CAM_RENDER_OFF) == 2 && mock_calls_of(LB_DN_CAM_DESTROY) == 1 && mock_calls_of(LB_DN_FOCUS_SET) == 0 && mock_calls_of(LB_DN_FOCUS_CLEAR) == 0 && M.trace_n == 2 &&
              M.trace_val[1] == 0 && mock_calls_of(ID_COORD) == 1,
          "MO-1b (SECMO-7): skip teardown: render off, destroy, unfreeze; 0 focus calls; only the t = 0 pose");
    setup(mo->b, mo->len);
    M.cam_rendering = 0;
    steps(1);
    run_to_end(1500000);
    CHECK(lb_director_state() == LB_ST_DONE && mock_log_count("SKIP") == 2 && mock_log_count("WINDOW") == 2 && mock_calls_of(LB_DN_FOCUS_SET) == 0 && mock_calls_of(LB_DN_FOCUS_CLEAR) == 0,
          "MO-1b (SECMO-4/-7): readiness-skip scenes issue 0 SET_FOCUS and 0 CLEAR_FOCUS; the static scenes are measured");
    {
        static const uint64_t never[3] = {2, 0xFFFFFFFFull, 0};
        static const uint64_t p5[5] = {1, 0, 1, 1, 1}, p6[6] = {1, 1, 0, 1, 1, 1};
        int i;
        for (i = 0; i < 3; i++) {
            CHECK(ready_polls(NULL, 0, never[i]) == 0 && mock_log_has(" SKIP 1 CAMERA_NOT_RENDERING\n"), "MO-1b (SECMO-7): IS_CAM_RENDERING 2 / 0xFFFFFFFF / 0 is false -> SKIP");
        }
        CHECK(ready_polls(NULL, 0, 0x100000001ull) == LB_READY_HOLD, "MO-1b (SECMO-7): low 32 bits == 1 is true -> SETTLE after 3 polls");
        CHECK(ready_polls(p5, 5, 0) == 5, "MO-1b (SECMO-7): true, false, true, true, true passes at poll 5");
        CHECK(ready_polls(p6, 6, 0) == 6, "MO-1b (SECMO-7): a false on poll 3 resets the hold -> poll 6");
    }

    /* SECMO-6: host checks at each 1 Hz poll in READY, SETTLE and MEASURE. */
    setup(pan->b, pan->len);
    steps(1);
    ok = run_until(" SCENE 1 SETTLE\n", 400000);
    c0 = M.event_calls;
    q0 = M.qpc;
    ok = ok && run_until(" SCENE 1 MEASURE_OPEN\n", 400000);
    c1 = M.event_calls - c0;
    qs = (M.qpc - q0) / 1000000u;
    CHECK(ok && c1 <= qs + 1u && c1 + 1u >= qs, "MO-1b (SECMO-6): event_exists once per 1 Hz poll in SETTLE (count <= polls + 1)");
    steps(4800);
    mock_name_remove(EVENT_W);
    q0 = M.qpc;
    ok = stop_step_pushes_none(PUSH_IDS, 4, 2000);
    CHECK(ok && refused_with(LB_PLAN_E_HOST_LOST, " REFUSE HOST_LOST\n") && M.qpc - q0 <= 1000000u + 2083u && mock_calls_of(LB_DN_CAM_DESTROY) == 1,
          "MO-1b (SECMO-6): event removed mid-MEASURE -> HOST_LOST within 1 poll, no pose pushed on that step");
    ok = dolly_settle(30, &q0);
    mock_name_remove(EVENT_W);
    q0 = M.qpc;
    ok = ok && stop_step_pushes_none(PUSH_IDS, 4, 2000);
    CHECK(ok && refused_with(LB_PLAN_E_HOST_LOST, " REFUSE HOST_LOST\n") && M.qpc - q0 <= 1000000u + 2083u && focus_torn_down(1),
          "MO-1b (SECMO-6/-4): event removed mid-SETTLE -> HOST_LOST within 1 poll, 0 camera/focus natives on that step, one CLEAR_FOCUS");
    ok = dolly_settle(1, &q0) && run_until(" SCENE 2 MEASURE_OPEN\n", 400000);
    steps(200);
    M.wall = plan_expiry();
    q0 = M.qpc;
    ok = ok && stop_step_pushes_none(PUSH_IDS, 4, 2000);
    CHECK(ok && refused_with(LB_PLAN_E_PLAN_EXPIRED, " REFUSE PLAN_EXPIRED\n") && M.qpc - q0 <= 1000000u + 2083u && focus_torn_down(1),
          "MO-1b (SECMO-6/-4): expiry passed mid-MEASURE -> PLAN_EXPIRED within 1 poll, no push on that step, one CLEAR_FOCUS");
    setup(fix("motion-budget")->b, fix("motion-budget")->len);
    steps(1);
    ok = run_until(" SCENE 2 CAMERA\n", 400000);
    steps(500);
    mock_name_remove(EVENT_W);
    run_to_end(2000);
    CHECK(ok && refused_with(LB_PLAN_E_HOST_LOST, " REFUSE HOST_LOST\n") && mock_calls_of(LB_DN_FOCUS_SET) == 0 && mock_calls_of(LB_DN_FOCUS_CLEAR) == 0 && mock_calls_of(LB_DN_CAM_DESTROY) == 1,
          "MO-1b (SECMO-6/-4): event removed in READY -> HOST_LOST at the poll; a stop before the first SET_FOCUS issues 0 CLEAR_FOCUS");

    /* SECMO-4: every other stop path after the first SET_FOCUS clears the focus once. */
    ok = dolly_settle(2, &q0) && run_until(" SCENE 2 MEASURE_OPEN\n", 400000);
    steps(200);
    M.qpc += 10001000u;
    steps(1);
    CHECK(ok && refused_with(LB_D_THREAD_LOST, " REFUSE THREAD_LOST\n") && focus_torn_down(1), "MO-1b (SECMO-4): THREAD_LOST in a window -> one CLEAR_FOCUS, render off < destroy < clear < unfreeze");
    setup(fix("motion-budget")->b, fix("motion-budget")->len);
    steps(1);
    run_to_end(400000);
    CHECK(refused_with(LB_D_EFFECT_BUDGET_RT, " REFUSE EFFECT_BUDGET_RT\n") && mock_calls_of(LB_DN_FOCUS_SET) > 0 && focus_torn_down(1) && mock_log_has(" TEARDOWN 2 1\n"),
          "MO-1b (SECMO-4): EFFECT_BUDGET_RT after the first SET_FOCUS -> one CLEAR_FOCUS");
    ok = dolly_settle(3, &q0);
    lb_director_test_forget_camera();
    ok = ok && stop_step_pushes_none(PUSH_IDS, 4, 3);
    CHECK(ok && refused_with(LB_D_ZERO_HANDLE, " REFUSE ZERO_HANDLE\n") && focus_torn_down(0) && mock_calls_of(LB_DN_FREEZE) == 2,
          "MO-1b (SECMO-4): camera lost after SET_FOCUS -> ZERO_HANDLE, no pose, CLEAR_FOCUS once without the camera, unfreeze once");
    ok = dolly_settle(3, &q0);
    c0 = M.calls;
    lb_director_test_call(LB_DNI_CAM_EXISTS);
    CHECK(ok && refused_with(LB_D_INTERNAL, " REFUSE INTERNAL\n") && mock_calls_of(LB_DN_CAM_EXISTS) == 0 && focus_torn_down(1) && M.calls == c0 + 5u + WORLD_RESTORE_CALLS,
          "MO-1b (SECMO-17/-4): a call outside the armed set -> REFUSE INTERNAL, 0 hook calls for it; teardown (4 natives + MO-3's weather release) with one CLEAR_FOCUS");
    ok = dolly_settle(3, &q0);
    c0 = mock_calls_of(LB_DN_FRAME_COUNT);
    lb_director_test_call(LB_DNI_FRAME_COUNT);
    CHECK(ok && running() && mock_calls_of(LB_DN_FRAME_COUNT) == c0 + 1u, "MO-1b (SECMO-17): a call inside the armed set runs");
    setup(fix("smoke")->b, fix("smoke")->len);
    steps(1);
    ok = run_until(" SCENE 0 SETTLE\n", 400000);
    lb_director_test_call(LB_DNI_CAM_RENDERING);
    CHECK(ok && refused_with(LB_D_INTERNAL, " REFUSE INTERNAL\n") && mock_calls_of(LB_DN_CAM_RENDERING) == 0, "MO-1b (SECMO-17): IS_CAM_RENDERING is outside a plan without a path -> INTERNAL, never called");
    /* A second teardown (TEARDOWN, then a stop at the next GATE) adds 0 natives. */
    setup(mo->b, mo->len);
    steps(1);
    ok = run_until(" TEARDOWN 2 1\n", 1500000) && running();
    mock_name_remove(EVENT_W);
    c0 = M.calls;
    steps(1);
    CHECK(ok && refused_with(LB_PLAN_E_HOST_LOST, " REFUSE HOST_LOST\n") && M.calls == c0 && mock_calls_of(LB_DN_FOCUS_CLEAR) == 1, "MO-1b (SECMO-4): a stop at the next GATE after a teardown adds 0 natives (no second CLEAR_FOCUS)");

    /* SECMO-1: computed cells out of their domains. */
    CHECK(argdom_case(mut_nan_knot), "MO-1b (SECMO-1/-8): NaN knots -> REFUSE ARG_DOMAIN, nothing pushed that tick, teardown once");
    CHECK(argdom_case(mut_z_over), "MO-1b (SECMO-1): pose z beyond the world bound -> REFUSE ARG_DOMAIN, nothing pushed that tick, teardown once");
    CHECK(argdom_case(mut_pitch_ulp), "MO-1b (SECMO-1): pitch 2 pi + 1 ulp -> REFUSE ARG_DOMAIN, nothing pushed that tick, teardown once");
    CHECK(argdom_case(mut_vel_inf), "MO-1b (SECMO-1): an infinite focus velocity -> REFUSE ARG_DOMAIN, nothing pushed that tick, teardown once");
    CHECK(argdom_case(mut_vel_fast), "MO-1b (SECMO-1): a focus velocity outside the vel domain (finite) -> REFUSE ARG_DOMAIN, nothing pushed that tick");

    /* SECMO-9: a 400 degree pan pushes a wrapped, continuous yaw, never ARG_DOMAIN. */
    setup(pan->b, pan->len);
    steps(1);
    ok = run_until(" SCENE 1 SETTLE\n", 400000);
    {
        static const float deg[4] = {10.0f, 140.0f, 270.0f, 410.0f};
        lb_path *lp = live_path();
        float prev = 0.0f, total = 0.0f, pi = f_of(LB_PI_BITS), two = f_of(LB_TWO_PI_BITS);
        int first = 1, cont = 1, inr = 1;
        for (k = 0; k < 4; k++) {
            lp->keys[k].rot[2] = deg[k] * (pi / 180.0f);
        }
        M.cap_id = ID_ROT;
        while (running() && !mock_log_has(" SCENE 1 MEASURE_CLOSE\n")) {
            float y, d;
            steps(1);
            if (!running()) {
                break;
            }
            y = f_of((uint32_t)M.cap_args[2]);
            inr &= y > -pi && y <= pi;
            if (!first) {
                d = y - prev;
                if (d > pi) {
                    d -= two;
                } else if (d < -pi) {
                    d += two;
                }
                cont &= absf(d) < 0.01f;
                total += d;
            }
            first = 0;
            prev = y;
        }
        run_to_end(400000);
        CHECK(ok && lb_director_state() == LB_ST_DONE && !mock_log_has("ARG_DOMAIN") && inr && cont && total > 2.0f * pi,
              "MO-1b (SECMO-9): a 400 degree pan: no ARG_DOMAIN, pushed yaw in (-pi, pi], continuous modulo 2 pi, more than one turn");
    }

    /* SECMO-10: a SETTLE stall restarts the motion with the settle; the window sees f(settle). */
    ok = dolly_settle(30, &q0);
    stall_us(5000000u);
    qs = M.qpc;
    M.cap_id = ID_COORD;
    steps(1);
    ok = ok && mock_log_has(" STALL 2 5000\n") && run_until(" SCENE 2 MEASURE_OPEN\n", 400000);
    {
        lb_pose e;
        uint64_t t = (M.qpc - 2083u) - qs;
        ok = ok && t >= (uint64_t)LB_SETTLE_MS * 1000u && t < (uint64_t)LB_SETTLE_MS * 1000u + 2083u && lb_path_eval(&dolly, t, &e) == LB_EVAL_OK;
        ok = ok && M.cap_args[1] == ((uint64_t)b_of(e.pos[0]) | ((uint64_t)b_of(e.pos[1]) << 32)) && M.cap_args[2] == b_of(e.pos[2]);
        CHECK(ok, "MO-1b (SECMO-10): a stall 30 s into SETTLE restarts the motion: the pose at MEASURE_OPEN is f(settle_ms)");
    }
    setup(pan->b, pan->len);
    steps(1);
    ok = run_until(" SCENE 1 SETTLE\n", 400000);
    {
        lb_path *lp = live_path();
        lp->n = 2;
        lp->keys[1] = lp->keys[0];
        lp->keys[1].t_ms = 90000u;
    }
    run_to_end(400000);
    CHECK(ok && lb_director_state() == LB_ST_DONE && log_kv(" MOTION 1 ", "exhausted") == 1, "MO-1b (SECMO-10): a path shorter than settle + window holds its last pose and logs exhausted=1");

    /* Deviation readback and tick coverage (counts only). */
    setup(pan->b, pan->len);
    M.cam_off[0] = 3.0f;
    steps(1);
    run_to_end(400000);
    v = log_kv(" MOTION 1 ", "off_ms");
    CHECK(lb_director_state() == LB_ST_DONE && log_kv(" MOTION 1 ", "dev_max_dm") == 30 && v >= 57000 && log_kv(" MOTION 1 ", "readbacks") >= 59, "MO-1b: rendered camera 3 m off -> dev_max_dm=30, off_ms ~ the window");
    setup(pan->b, pan->len);
    M.cam_off[1] = 1.5f;
    steps(1);
    run_to_end(400000);
    CHECK(log_kv(" MOTION 1 ", "dev_max_dm") == 15 && log_kv(" MOTION 1 ", "off_ms") == 0, "MO-1b: 1.5 m off is within the 2 m tolerance -> off_ms=0");
    setup(pan->b, pan->len);
    M.cam_off[2] = f_of(0x7fc00000u);
    M.frame_step = 2;
    steps(1);
    run_to_end(400000);
    v = log_kv(" MOTION 1 ", "ticks");
    CHECK(log_kv(" MOTION 1 ", "dev_max_dm") == LB_DEV_CAP_DM && log_kv(" MOTION 1 ", "off_ms") >= 57000 && v > 0 && log_kv(" MOTION 1 ", "frames") >= 2 * v - 2 && log_kv(" MOTION 1 ", "frames") <= 2 * v + 2,
          "MO-1b: a NaN readback is off-path at the cap; frames counts GET_FRAME_COUNT (2 per tick -> 2 x ticks)");
}

/* ---------------------------------------------------------------- A5 */

static const char *proof_text(uint8_t p) { return p == LB_PROOF_IN_GAME ? "in_game" : (p == LB_PROOF_TABLE_ONLY ? "table_only" : "disputed"); }

/* One arg's canonical text. V1-5b.1 (SECV15B1-10): a 2-cell arg is a
 * pair of entries (ENTITY_LO + ENTITY_HI, V3_XY + V3_Z) with the same a;
 * a lone half, a wrong order or a mismatched a gives "?" (the canon then
 * differs). Returns the entries used (1 or 2). */
static uint32_t arg_text(char *o, size_t cap, const lb_arg_t *a, uint32_t left)
{
    int pair = left >= 2 && a[1].a == a[0].a;
    switch (a->type) {
    case LB_ARG_ENTITY_LO:
        if (pair && a[1].type == LB_ARG_ENTITY_HI && a->a >= 0 && (uint32_t)a->a < LB_HANDLE_COUNT && LB_HANDLE_CELLS[a->a] == 2) {
            snprintf(o, cap, "entity %s", LB_HANDLES[a->a]);
            return 2;
        }
        snprintf(o, cap, "?");
        return 1;
    case LB_ARG_V3_XY:
        if (pair && a[1].type == LB_ARG_V3_Z && a->a >= 0 && (uint32_t)a->a < LB_V3_DOMAIN_COUNT) {
            snprintf(o, cap, "v3 %s", LB_V3_DOMAINS[a->a].name);
            return 2;
        }
        snprintf(o, cap, "?");
        return 1;
    case LB_ARG_RAD: snprintf(o, cap, "rad"); return 1;
    case LB_ARG_HANDLE:
        if (a->a >= 0 && (uint32_t)a->a < LB_HANDLE_COUNT && LB_HANDLE_CELLS[a->a] == 1) {
            snprintf(o, cap, "handle %s", LB_HANDLES[a->a]);
        } else {
            snprintf(o, cap, "?");
        }
        return 1;
    default: break;
    }
    switch (a->type) {
    case LB_ARG_I32: snprintf(o, cap, "i32 %d %d", a->a, a->b); break;
    case LB_ARG_F32: snprintf(o, cap, "f32 %d %d", a->a, a->b); break;
    case LB_ARG_BOOL: snprintf(o, cap, "bool"); break;
    case LB_ARG_ENUM: snprintf(o, cap, "enum %s", LB_LISTS[a->a].name); break;
    case LB_ARG_MODEL: snprintf(o, cap, "model %s", LB_LISTS[a->a].name); break;
    case LB_ARG_BUFFER: snprintf(o, cap, "buffer %s", LB_BUFFERS[a->a].name); break;
    default: snprintf(o, cap, "?"); break;
    }
    return 1;
}

static void shape_text(char *o, size_t cap, const lb_arg_t *args, uint32_t n)
{
    uint32_t k = 0;
    o[0] = 0;
    while (k < n) {
        char a[80];
        uint32_t used = arg_text(a, sizeof a, &args[k], n - k);
        if (k) {
            strncat(o, ",", cap - strlen(o) - 1);
        }
        strncat(o, a, cap - strlen(o) - 1);
        k += used;
    }
}

static void ret_text(char *o, size_t cap, uint8_t ret, uint16_t kind)
{
    switch (ret) {
    case LB_RET_NONE: snprintf(o, cap, "none"); break;
    case LB_RET_I32: snprintf(o, cap, "i32"); break;
    case LB_RET_BOOL: snprintf(o, cap, "bool"); break;
    case LB_RET_V3: snprintf(o, cap, "v3"); break;
    case LB_RET_HANDLE: snprintf(o, cap, "handle %s", kind < LB_HANDLE_COUNT ? LB_HANDLES[kind] : "?"); break;
    case LB_RET_ENTITY: snprintf(o, cap, "entity %s", kind < LB_HANDLE_COUNT ? LB_HANDLES[kind] : "?"); break;
    case LB_RET_HASH: snprintf(o, cap, "hash"); break; /* MO-3 */
    default: snprintf(o, cap, "?"); break;
    }
}

/* A5 (SECV14-2): the compiled-in C tables, including [[director_native]]
 * and the list keys, re-serialise to LB_MANIFEST_CANON, and its SHA-256 is
 * the Rust table's (LB_MANIFEST_SHA256, also bound into every plan). */
static void test_a5_canon(void)
{
    static char s[16384];
    char line[512], shape[400];
    size_t n = 0;
    uint32_t i, v;
    uint8_t d[32];
    s[0] = 0;
#define EMIT()                                                     \
    do {                                                           \
        size_t l_ = strlen(line);                                  \
        if (n + l_ < sizeof s) {                                   \
            memcpy(s + n, line, l_);                               \
            n += l_;                                               \
        }                                                          \
    } while (0)
    for (i = 0; i < LB_NATIVE_COUNT; i++) {
        const lb_native_t *e = &LB_NATIVES[i];
        char ret[64];
        shape_text(shape, sizeof shape, e->args, e->nargs);
        ret_text(ret, sizeof ret, e->ret, e->ret_kind);
        snprintf(line, sizeof line, "%u\t%016llx\t%s\t%s\t%s\t%s\n", e->index, (unsigned long long)e->native_id, e->action, proof_text(e->proof), shape, ret);
        EMIT();
    }
    for (i = 0; i < LB_BUFFER_COUNT; i++) {
        snprintf(line, sizeof line, "buf\t%s\t%u\t%s\n", LB_BUFFERS[i].name, LB_BUFFERS[i].size_bytes, proof_text(LB_BUFFERS[i].proof));
        EMIT();
    }
    /* V1-5b.1 (SECV15B1-10): handle cells, v3 domain bounds, the rad bound. */
    for (i = 0; i < LB_HANDLE_COUNT; i++) {
        snprintf(line, sizeof line, "hnd\t%s\t%u\n", LB_HANDLES[i], (unsigned)LB_HANDLE_CELLS[i]);
        EMIT();
    }
    for (i = 0; i < LB_V3_DOMAIN_COUNT; i++) {
        const lb_v3dom_t *vd = &LB_V3_DOMAINS[i];
        snprintf(line, sizeof line, "v3\t%u\t%s\t%08x\t%08x\t%08x\t%08x\t%08x\t%08x\n", i, vd->name, vd->lo[0], vd->hi[0], vd->lo[1], vd->hi[1], vd->lo[2], vd->hi[2]);
        EMIT();
    }
    snprintf(line, sizeof line, "rad\t%08x\t%08x\n", LB_RAD_BOUND_BITS | 0x80000000u, LB_RAD_BOUND_BITS);
    EMIT();
    for (i = 0; i < LB_LIST_COUNT; i++) {
        for (v = 0; v < LB_LISTS[i].count; v++) {
            snprintf(line, sizeof line, "key\t%s\t%s\t%016llx\t%s\n", LB_LISTS[i].name, LB_LISTS[i].values[v], (unsigned long long)LB_LISTS[i].keys[v], proof_text(LB_LISTS[i].key_proofs[v]));
            EMIT();
        }
    }
    for (i = 0; i < LB_DNATIVE_COUNT; i++) {
        const lb_dnative_t *e = &LB_DNATIVES[i];
        char ret[64];
        shape_text(shape, sizeof shape, e->args, e->nargs);
        ret_text(ret, sizeof ret, e->ret, e->ret_kind);
        snprintf(line, sizeof line, "dn\t%u\t%016llx\t%s\t%s\t%s\t%s\n", e->index, (unsigned long long)e->native_id, e->action, proof_text(e->proof), shape, ret);
        EMIT();
    }
    CHECK(n == sizeof LB_MANIFEST_CANON && memcmp(s, LB_MANIFEST_CANON, n) == 0, "A5: C tables re-serialise to LB_MANIFEST_CANON");
    lb_sha256((const uint8_t *)s, n, d);
    CHECK(memcmp(d, LB_MANIFEST_SHA256, 32) == 0, "A5: SHA-256 of the re-serialised table == LB_MANIFEST_SHA256");
}

/* ---------------------------------------------------------------- parity */

static int code_of_name(const char *n)
{
    int c;
    for (c = 0; c < 200; c++) {
        if (strcmp(lb_code_name(c), n) == 0 && (c == 0 || strcmp(n, "INTERNAL") != 0)) {
            return c;
        }
    }
    return -1;
}

static void test_corpus(const char *dir)
{
    static const char classes[4] = {'a', 'b', 'c', 'd'};
    int k;
    long total = 0, mismatch = 0;
    for (k = 0; k < 4; k++) {
        char p[600];
        size_t len, o = 20;
        uint32_t count, i;
        char *b;
        snprintf(p, sizeof p, "%s\\corpus-%c.lbcorpus", dir, classes[k]);
        b = read_all(p, &len);
        if (!b || len < 20 || memcmp(b, "LBCORPUS", 8) != 0) {
            printf("FAIL corpus %s unreadable\n", p);
            FAILS++;
            free(b);
            continue;
        }
        memcpy(&count, b + 16, 4);
        for (i = 0; i < count && o + 8 <= len; i++) {
            uint32_t n;
            uint16_t want;
            lb_plan pl;
            int got;
            memcpy(&n, b + o, 4);
            memcpy(&want, b + o + 4, 2);
            if (o + 8 + n > len) {
                break;
            }
            got = lb_plan_decode((const uint8_t *)b + o + 8, n, &pl);
            total++;
            if (got != want) {
                mismatch++;
                if (mismatch < 5) {
                    printf("corpus %c #%u: C %d, Rust %u\n", classes[k], i, got, want);
                }
            }
            o += 8 + n;
        }
        CHECK(i == count && o == len, "corpus container fully read");
        free(b);
    }
    printf("corpus parity: %ld inputs, %ld mismatches\n", total, mismatch);
    CHECK(total >= 40000 && mismatch == 0, "C decoder == Rust decoder on every corpus input (exact code)");
}

/* Percent-decoded env value into wide chars (each byte one unit). */
static long env_cell(const char *s, wchar_t *out, size_t cap)
{
    size_t i = 0, n = 0;
    if (strcmp(s, "absent") == 0) {
        return -1;
    }
    while (s[i] && n + 1 < cap) {
        if (s[i] == '%' && s[i + 1] && s[i + 2]) {
            out[n++] = (wchar_t)((hexval(s[i + 1]) << 4) | hexval(s[i + 2]));
            i += 3;
        } else {
            out[n++] = (wchar_t)(unsigned char)s[i++];
        }
    }
    out[n] = 0;
    return (long)n;
}

static void test_env_cases(const char *path)
{
    size_t len;
    char *t = read_all(path, &len), *line, *save = NULL;
    int total = 0, mismatch = 0;
    static uint8_t plan[LB_PLAN_MAX_FILE];
    if (!t) {
        printf("FAIL cannot read %s\n", path);
        FAILS++;
        return;
    }
    for (line = strtok_s(t, "\n", &save); line; line = strtok_s(NULL, "\n", &save)) {
        char *f[9];
        int k = 0;
        char *p = line, *q;
        wchar_t sha[300], nonce[300];
        uint8_t mh[32];
        lb_plan pl;
        lb_env e;
        int got, want;
        size_t plen;
        if (line[0] == '#') {
            continue;
        }
        while (k < 9) {
            f[k++] = p;
            q = strchr(p, '\t');
            if (!q) {
                break;
            }
            *q = 0;
            p = q + 1;
        }
        if (k != 9) {
            continue;
        }
        plen = unhex(f[1], strlen(f[1]), plan);
        unhex(f[7], strlen(f[7]), mh);
        if (lb_plan_decode(plan, plen, &pl) != LB_PLAN_E_OK) {
            printf("FAIL env case %s does not decode\n", f[0]);
            FAILS++;
            continue;
        }
        e.sha256_text = sha;
        e.sha256_len = env_cell(f[2], sha, 300);
        e.nonce_text = nonce;
        e.nonce_len = env_cell(f[3], nonce, 300);
        e.event_exists = f[4][0] == '1';
        e.now_ms = _strtoui64(f[5], NULL, 10);
        e.build_ts = _strtoui64(f[6], NULL, 10);
        e.manifest_hash = mh;
        got = lb_check_env(&pl, &e);
        want = code_of_name(f[8]);
        total++;
        if (got != want) {
            mismatch++;
            printf("env case %s: C %s, Rust %s\n", f[0], lb_code_name(got), f[8]);
        }
    }
    printf("env-cases parity: %d cases, %d mismatches\n", total, mismatch);
    CHECK(total >= 40 && mismatch == 0, "C env checks == Rust check_env_raw on every env case (exact code)");
}

/* ---------------------------------------------------------------- MO-3 */

static uint64_t DENS_IDS[6];

static void dens_ids(void)
{
    DENS_IDS[0] = LB_NATIVES[LB_IDX_DENSITY_PEDS].native_id;
    DENS_IDS[1] = LB_NATIVES[LB_IDX_DENSITY_VEHICLES].native_id;
    DENS_IDS[2] = LB_NATIVES[LB_IDX_DENSITY_RANDOM_VEHICLES].native_id;
    DENS_IDS[3] = LB_NATIVES[LB_IDX_DENSITY_PARKED].native_id;
    DENS_IDS[4] = LB_NATIVES[LB_IDX_DENSITY_SCENARIO].native_id;
    DENS_IDS[5] = LB_NATIVES[LB_IDX_DENSITY_AMBIENT_PEDS].native_id;
}

static uint64_t dens_calls(void)
{
    uint64_t n = 0;
    int k;
    for (k = 0; k < 6; k++) {
        n += mock_calls_of(DENS_IDS[k]);
    }
    return n;
}

/* A world fixture armed and stepped until `text` is in the log. */
static int world_at(const char *fx, const char *text)
{
    setup(fix(fx)->b, fix(fx)->len);
    steps(1);
    return running() && run_until(text, 400000) && running();
}

/* Copy fixture `fx` with the first clock record set to hh:mm (CRC fixed). */
static size_t clock_variant(uint8_t *b, const char *fx, uint32_t hh, uint32_t mm)
{
    const fixture *f = fix(fx);
    uint32_t n = 0, i, c = 0xFFFFFFFFu;
    size_t k;
    int j;
    memcpy(b, f->b, f->len);
    memcpy(&n, b + 16, 4);
    for (i = 0; i < n; i++) {
        uint8_t *r = b + LB_PLAN_HEADER_SIZE + (size_t)i * LB_PLAN_R;
        uint16_t idx;
        memcpy(&idx, r, 2);
        if (idx == LB_IDX_CLOCK) {
            uint64_t h = hh, m = mm;
            memcpy(r + LB_PLAN_RECORD_PREFIX, &h, 8);
            memcpy(r + LB_PLAN_RECORD_PREFIX + LB_PLAN_CELL_SIZE, &m, 8);
            break;
        }
    }
    for (k = 0; k < f->len; k++) {
        uint8_t x = (k >= 20 && k < 24) ? 0 : b[k];
        c ^= x;
        for (j = 0; j < 8; j++) {
            c = (c & 1u) ? (0xEDB88320u ^ (c >> 1)) : (c >> 1);
        }
    }
    c = ~c;
    memcpy(b + 20, &c, 4);
    return f->len;
}

/* The window-open clock verdict of a one-scene world run with the mock clock
 * at hh:mm (-1: echo the last set). */
static int open_clock_verdict(const uint8_t *b, size_t len, int32_t hh, int32_t mm, const char *want)
{
    char line[64];
    long po, pm;
    setup(b, len);
    steps(1);
    if (!running() || !run_until(" SCENE 0 SETTLE\n", 400000)) {
        return 0;
    }
    M.clock_hours = hh;
    M.clock_minutes = mm;
    run_until(" SCENE 0 MEASURE_OPEN\n", 400000);
    snprintf(line, sizeof line, " READBACK 0 clock %s\n", want);
    po = log_pos(" SCENE 0 MEASURE_OPEN\n");
    pm = -1;
    {
        size_t n = strlen(line), i;
        for (i = 0; i + n <= M.log_len; i++) {
            if (memcmp(M.log + i, line, n) == 0) {
                pm = (long)i; /* the last match */
            }
        }
    }
    return po > 0 && pm > 0 && pm < po && po - pm < 80;
}

static int log_has_float(void)
{
    size_t i;
    for (i = 1; i + 1 < M.log_len; i++) {
        if (M.log[i] == '.' && M.log[i - 1] >= '0' && M.log[i - 1] <= '9' && M.log[i + 1] >= '0' && M.log[i + 1] <= '9') {
            return 1;
        }
    }
    return 0;
}

/* FIX2 (N4 verifier, SECMO4-1/-2/-6): fx-scene stepped until its first
 * explosion has been issued; 1 iff it was, the run still going. */
static int fx_after_first_explosion(void)
{
    const uint64_t ex_id = LB_NATIVES[LB_IDX_EXPLOSION].native_id;
    setup(fix("fx-scene")->b, fix("fx-scene")->len);
    steps(1);
    while (running() && mock_calls_of(ex_id) < 1) {
        steps(1);
    }
    return running() && mock_calls_of(ex_id) == 1 && mock_calls_of(LB_DN_FIRE_STOP) == 0;
}

/* FIX2: every stop path after the first fx native stops every fx position once,
 * after the explosion; a second teardown adds none; a 10 s window stall still
 * gives <= 1 explosion per step >= 3,000 ms apart; the fx log has no float. */
static void test_mo4_stop_paths(void)
{
    const uint64_t ex_id = LB_NATIVES[LB_IDX_EXPLOSION].native_id;
    uint64_t c0;
    uint32_t i;
    int ok;
    /* PLAN_EXPIRED: the wall clock passes the expiry after the first explosion. */
    ok = fx_after_first_explosion();
    M.wall = plan_expiry();
    run_to_end(200000);
    CHECK(ok && refused_with(LB_PLAN_E_PLAN_EXPIRED, " REFUSE PLAN_EXPIRED\n") && mock_calls_of(LB_DN_FIRE_STOP) == 4 && mock_calls_of(LB_DN_FIRE_COUNT) == 4 &&
              mock_last_call_of(LB_DN_FIRE_STOP) > mock_last_call_of(ex_id) && mock_log_has(" FIRES 0 stops=4 ") && mock_log_count("FIRES") == 1,
          "MO-4 (SECMO4-1): PLAN_EXPIRED after the first explosion -> one fire_stop per fx position, after it");
    /* ... a second teardown trigger (host event gone, more steps) adds 0 fire_stop. */
    c0 = mock_calls_of(LB_DN_FIRE_STOP);
    mock_name_remove(EVENT_W);
    for (i = 0; i < 2000; i++) {
        steps(1);
    }
    CHECK(c0 == 4 && mock_calls_of(LB_DN_FIRE_STOP) == 4 && mock_calls_of(LB_DN_FIRE_COUNT) == 4 && mock_log_count("FIRES") == 1 && mock_log_count("TEARDOWN") == 1,
          "MO-4 (SECMO4-1): a second teardown trigger after the stop adds 0 fire_stop");
    /* THREAD_LOST: an 10,001 ms gap in the window after the first explosion. */
    ok = fx_after_first_explosion();
    M.qpc += 10001000u;
    steps(1);
    run_to_end(200000);
    CHECK(ok && refused_with(LB_D_THREAD_LOST, " REFUSE THREAD_LOST\n") && mock_calls_of(LB_DN_FIRE_STOP) == 4 && mock_calls_of(LB_DN_FIRE_COUNT) == 4 &&
              mock_last_call_of(LB_DN_FIRE_STOP) > mock_last_call_of(ex_id) && mock_log_has(" FIRES 0 stops=4 ") && mock_log_count("FIRES") == 1,
          "MO-4 (SECMO4-1): THREAD_LOST after the first explosion -> one fire_stop per fx position, after it");
    /* EFFECT_BUDGET_RT: rt-explosions with a 5 s window stall refuses the 2nd explosion. */
    ok = rt_stall_case(0, 1);
    CHECK(ok && refused_with(LB_D_EFFECT_BUDGET_RT, " REFUSE EFFECT_BUDGET_RT\n") && mock_calls_of(ex_id) == 1 && mock_calls_of(LB_DN_FIRE_STOP) >= 1 &&
              mock_calls_of(LB_DN_FIRE_STOP) == mock_calls_of(LB_DN_FIRE_COUNT) && mock_last_call_of(LB_DN_FIRE_STOP) > mock_last_call_of(ex_id) && mock_log_count("FIRES") == 1,
          "MO-4 (SECMO4-1): EFFECT_BUDGET_RT after the first explosion -> fire_stop issued, after it");
    /* SECMO4-2: a tolerated 10,000 ms window stall, then <= 1 explosion per step, >= 3,000 ms apart. */
    ok = fx_after_first_explosion();
    M.trace_id = ex_id;
    M.trace_arg = 0;
    M.trace_n = 0;
    stall_us(10000000u);
    steps(1);
    run_to_end(2000000);
    ok = ok && mock_log_has(" STALL 0 10000\n") && M.trace_n >= 1 && mock_calls_of(ex_id) == 1u + M.trace_n;
    for (i = 1; i < M.trace_n && i < 64u; i++) {
        ok &= M.trace_qpc[i] != M.trace_qpc[i - 1] && M.trace_qpc[i] - M.trace_qpc[i - 1] >= 3000000u;
    }
    CHECK(ok && mock_calls_of(LB_DN_FIRE_STOP) == 4 && (lb_director_state() == LB_ST_DONE || refused_with(LB_D_EFFECT_BUDGET_RT, " REFUSE EFFECT_BUDGET_RT\n")),
          "MO-4 (SECMO4-2): 10 s window stall -> <= 1 explosion per step, >= 3,000 ms apart, every fx position stopped");
    /* SECMO4-6: the full fx run's log carries no float text. */
    setup(fix("fx")->b, fix("fx")->len);
    steps(1);
    run_to_end(2000000);
    CHECK(lb_director_last_code() == 0 && mock_log_has(" FIRES 2 stops=4 left=0\n") && !log_has_float(), "MO-4 (SECMO4-6): the fx log has no float text");
}

/* MO-4 (SECMO4-1, -2, -4, -6, -7). */
static void test_mo4(void)
{
    const uint64_t ex_id = LB_NATIVES[LB_IDX_EXPLOSION].native_id, fire_id = LB_NATIVES[LB_IDX_FIRE].native_id;
    long first_ex, last_stop;
    lb_rt_guard g;
    int i, ok;
    /* the fx plan arms under the fx step; probe 0 and fx outside the last scene refuse. */
    setup(fix("fx-noprobe")->b, fix("fx-noprobe")->len);
    steps(1);
    CHECK(dormant_with("PROOF_TOO_LOW") && M.calls == 0, "MO-4: a probe=0 fx plan -> PROOF_TOO_LOW");
    setup(fix("fx-not-last")->b, fix("fx-not-last")->len);
    steps(1);
    CHECK(dormant_with("FX_SCENE") && M.calls == 0, "MO-4 (SECMO4-4): an explosion outside the last scene -> FX_SCENE, 0 natives");
    /* the full plan: 8 explosions and 1 fire in the last scene's window; one stop and one
     * count per distinct fx position (4) in its teardown only, after the camera natives,
     * before the weather release and the unfreeze; FIRES line carries counts only. */
    setup(fix("fx")->b, fix("fx")->len);
    steps(1);
    CHECK(lb_director_state() == LB_ST_RUN, "MO-4: the fx plan arms");
    run_to_end(2000000);
    /* M.seq is capped; order by the mock's per-id last-call stamps (all 4 stops
     * are consecutive in the final teardown: calls_of == 4 over the whole run). */
    first_ex = (long)mock_last_call_of(ex_id);
    last_stop = (long)mock_last_call_of(LB_DN_FIRE_STOP);
    CHECK(lb_director_last_code() == 0 && mock_calls_of(ex_id) == 8 && mock_calls_of(fire_id) == 1, "MO-4: 8 explosions and 1 fire issued");
    CHECK(mock_calls_of(LB_DN_FIRE_STOP) == 4 && mock_calls_of(LB_DN_FIRE_COUNT) == 4 && last_stop > first_ex, "MO-4 (SECMO4-1): one stop + count per distinct fx position, after the last explosion only");
    CHECK(last_stop > (long)mock_last_call_of(LB_DN_CAM_DESTROY) && last_stop < (long)mock_last_call_of(LB_DN_WEATHER_CLEAR_PERSIST) && last_stop < (long)mock_last_call_of(LB_DN_FREEZE),
          "MO-4 (SECMO4-7): teardown order render off/destroy -> fire_stop -> weather release -> unfreeze");
    CHECK(mock_log_has(" FIRES 2 stops=4 left=0\n") && mock_log_has(" TEARDOWN 2 1\n") && !mock_log_has(" FIRES 0 ") && !mock_log_has(" FIRES 1 "), "MO-4: one FIRES line, fx scene only");
    /* a fire left after the stops is counted. */
    setup(fix("fx-scene")->b, fix("fx-scene")->len);
    M.fires_left = 2;
    steps(1);
    run_to_end(2000000);
    CHECK(mock_log_has(" FIRES 0 stops=4 left=8\n"), "MO-4: fires left after the stops are counted");
    /* every stop path after the first fx native: the host closes the event mid-window. */
    setup(fix("fx-scene")->b, fix("fx-scene")->len);
    steps(1);
    while (lb_director_state() == LB_ST_RUN && mock_calls_of(ex_id) < 2) {
        steps(1);
    }
    mock_name_remove(EVENT_W);
    run_to_end(200000);
    CHECK(lb_director_last_code() == LB_PLAN_E_HOST_LOST && mock_calls_of(LB_DN_FIRE_STOP) == 4 && mock_log_has(" FIRES 0 stops=4 "), "MO-4 (SECMO4-1): HOST_LOST mid-window still stops every fx position");
    /* a stop before any fx native: none. */
    setup(fix("fx-scene")->b, fix("fx-scene")->len);
    steps(1);
    while (lb_director_state() == LB_ST_RUN && !mock_log_has(" SCENE 0 SETTLE\n")) {
        steps(1);
    }
    mock_name_remove(EVENT_W);
    run_to_end(200000);
    CHECK(mock_calls_of(ex_id) == 0 && mock_calls_of(LB_DN_FIRE_STOP) == 0 && !mock_log_has(" FIRES "), "MO-4: no fire_stop before the first fx native");
    /* SECMO4-7: no pre-window phase filter admits a budgeted (fx/spawn) native. */
    ok = 1;
    for (i = 0; i < (int)LB_NATIVE_COUNT; i++) {
        if (LB_NATIVES[i].budget != LB_BUDGET_NONE && lb_director_test_phase_admits((uint16_t)i)) {
            ok = 0;
        }
    }
    CHECK(ok && !lb_director_test_phase_admits(LB_IDX_EXPLOSION) && !lb_director_test_phase_admits(LB_IDX_FIRE), "MO-4 (SECMO4-7): explosion/fire in no pre-window phase filter (never f_pin)");
    /* SECMO4-2 run time: <= 1 explosion per step, >= 3000 ms apart, <= 24 since arming. */
    lb_rt_init(&g);
    CHECK(lb_rt_admit(&g, LB_BUDGET_EXPLOSION, 1000, 1) == 0 && lb_rt_admit(&g, LB_BUDGET_EXPLOSION, 4000, 1) == LB_D_EFFECT_BUDGET_RT, "MO-4: a 2nd explosion in one step refused");
    CHECK(lb_rt_admit(&g, LB_BUDGET_EXPLOSION, 1000u + LB_RT_EXPLOSION_GAP_MS - 1u, 2) == LB_D_EFFECT_BUDGET_RT && lb_rt_admit(&g, LB_BUDGET_EXPLOSION, 1000u + LB_RT_EXPLOSION_GAP_MS, 3) == 0, "MO-4: gap-1 ms after refused, gap ms admitted (R23: 1,500 ms)");
    lb_rt_init(&g);
    ok = 1;
    for (i = 0; (uint32_t)i < LB_BUDGET_MAX_EXPLOSIONS_PER_PLAN; i++) {
        ok &= lb_rt_admit(&g, LB_BUDGET_EXPLOSION, (uint32_t)i * 10000u, (uint32_t)i) == 0;
        if (i % 4 == 3) {
            lb_rt_teardown_complete(&g);
        }
    }
    CHECK(ok && lb_rt_admit(&g, LB_BUDGET_EXPLOSION, 900000u, 99) == LB_D_EFFECT_BUDGET_RT, "MO-4, D6: the 49th explosion since arming refused (teardowns reset nothing)");
    test_mo4_stop_paths();
}

/* ------------------------------------------------- R20 S3a vehicle spawn */

/* R20 S3a: fixture `name` stepped until the vehicle came back from the spawn
 * (the run still going, no vehicle native yet); 1 iff so. */
static int spawn_after_vehicle(const char *name)
{
    setup(fix(name)->b, fix(name)->len);
    steps(1);
    while (running() && M.spawn_calls < 1) {
        steps(1);
    }
    return running() && M.spawn_calls == 1 && M.veh_exists && mock_calls_of(LB_DN_VEH_EXISTS) == 0 && mock_calls_of(LB_DN_VEH_DELETE) == 0 && mock_calls_of(LB_DN_VEH_MISSION) == 0;
}

/* SECST-3: exactly one delete sequence, after the spawn: (R23 find 2: exists,
 * mission entity first at the teardown's start,) exists, DELETE_VEHICLE
 * (aligned buffer with the vehicle's cells), exists; no retry. */
static int one_delete_after_spawn(void)
{
    return mock_calls_of(LB_DN_VEH_DELETE) == 1 && mock_calls_of(LB_DN_VEH_MISSION) == 1 && mock_calls_of(LB_DN_VEH_EXISTS) == 3 && mock_calls_of(LB_DN_VEH_DELETE_ENTITY) == 0 &&
           mock_last_call_of(LB_DN_VEH_MISSION) > M.spawn_at && mock_last_call_of(LB_DN_VEH_MISSION) < mock_last_call_of(LB_DN_VEH_DELETE) && !M.veh_exists && M.del_bad == 0 &&
           M.mission_args[0] == M.veh_cells[0] && M.mission_args[1] == M.veh_cells[1] && M.mission_args[2] == 1u && M.mission_args[3] == 1u;
}

static int no_vehicle_native(void)
{
    return mock_calls_of(LB_DN_VEH_EXISTS) == 0 && mock_calls_of(LB_DN_VEH_MISSION) == 0 && mock_calls_of(LB_DN_VEH_DELETE) == 0 && mock_calls_of(LB_DN_VEH_DELETE_ENTITY) == 0;
}

/* R20 S3a (SECST-1, -2, -3, -10, -11): the spawn, its gate, its pose, its
 * teardown order and the full run. */
static void test_s3a_spawn_run(void)
{
    const uint64_t req_model = LB_NATIVES[LB_IDX_SPAWN_VEHICLE].native_id;
    uint32_t b;
    long stage, spawn, camera;
    setup(fix("spawn-veh")->b, fix("spawn-veh")->len);
    steps(1);
    CHECK(running() && mock_log_count("ARMED") == 1 && M.calls == 0, "S3a: the spawn-a plan arms (probe on, caps.spawn 1)");
    run_to_end(2000000);
    CHECK(lb_director_state() == LB_ST_DONE && lb_director_last_code() == 0 && mock_log_has(" TEARDOWN 2 1\n") && mock_log_has(" END\n") && mock_log_count("SKIP") == 0, "S3a: the spawn-a run completes");
    CHECK(M.spawn_calls == 1 && M.spawn_key == LB_KEY_VEHICLES_SEDAN_A && mock_calls_of(req_model) == 0, "S3a (SECST-1): one spawn_vehicle call with the proven key; the REQUEST_MODEL carrier never issued");
    memcpy(&b, &M.spawn_pos[0], 4);
    CHECK(b == 0x447fa000u && M.spawn_pos[0] == 1022.5f && M.spawn_pos[1] == -2020.75f && M.spawn_pos[2] == 45.25f, "S3a (SECST-10): the pose is the record's v3 (FAKE car-p1)");
    CHECK(M.spawn_hd > 4.71f && M.spawn_hd < 4.72f, "S3a (SECST-10): the heading is the record's rad cell");
    CHECK(M.gate_n == 1 && M.gate_at == M.spawn_at && strstr(M.hook_log, "lbench-director: SPAWN_GATE 2\n") != NULL, "S3a (SECST-11): one SPAWN_GATE 2 marker, right before the call (no native between)");
    CHECK(mock_log_count("SCENE") > 0 && mock_log_has(" SCENE 2 SPAWN\n") && !mock_log_has(" SCENE 0 SPAWN\n") && !mock_log_has(" SCENE 1 SPAWN\n"), "S3a: one SCENE 2 SPAWN line, last scene only");
    stage = log_pos(" SCENE 2 STAGE\n");
    spawn = log_pos(" SCENE 2 SPAWN\n");
    camera = log_pos(" SCENE 2 CAMERA\n");
    CHECK(stage >= 0 && stage < spawn && spawn < camera && spawn > log_pos(" SCENE 2 TELEPORT\n"), "S3a: SPAWN after TELEPORT and STAGE, before CAMERA");
    CHECK(M.spawn_at > mock_last_call_of(LB_NATIVES[LB_IDX_CLEAR_AREA].native_id), "S3a: the spawn after the scene's CLEAR_AREA");
    CHECK(one_delete_after_spawn(), "S3a (SECST-3): window end -> exactly one delete sequence, after the spawn");
    CHECK(mock_last_call_of(LB_DN_VEH_DELETE) > mock_last_call_of(LB_DN_CAM_DESTROY) && mock_last_call_of(LB_DN_VEH_DELETE) < mock_last_call_of(LB_DN_WEATHER_CLEAR_PERSIST) &&
              mock_last_call_of(LB_DN_VEH_DELETE) < mock_last_call_of(LB_DN_FREEZE),
          "S3a (SECST-3): teardown order camera -> delete -> world releases -> unfreeze");
    CHECK(!(M.veh_cells[0] == M.player && M.veh_cells[1] == M.player_hi) && !log_has_float() && !strstr(M.log, "spawnVehicle"), "S3a: never the player; no float and no hook text in the Director log");
}

/* G2: three spawn records (frames 0, 720, 1440): the first at STAGE, the
 * other two in SETTLE once the 3 s game-time gap passed, all before
 * MEASURE_OPEN; three SPAWN_GATE markers, one SCENE SPAWN line; the run ends
 * clean with the teardown's delete sequence after every spawn. */
static int count_sub(const char *hay, const char *needle)
{
    int n = 0;
    const char *p = hay;
    while ((p = strstr(p, needle)) != NULL) {
        n++;
        p++;
    }
    return n;
}

static void test_g2_three_spawns(void)
{
    long open;
    setup(fix("spawn-veh-three")->b, fix("spawn-veh-three")->len);
    steps(1);
    CHECK(running() && mock_log_count("ARMED") == 1, "G2: the three-spawn plan arms");
    run_to_end(4000000);
    open = log_pos(" SCENE 2 MEASURE_OPEN\n");
    CHECK(lb_director_state() == LB_ST_DONE && lb_director_last_code() == 0 && mock_log_has(" TEARDOWN 2 1\n") && mock_log_has(" END\n") && mock_log_count("SKIP") == 0, "G2: the three-spawn run completes");
    CHECK(M.spawn_calls == 3 && M.gate_n == 3 && count_sub(M.log, " SCENE 2 SPAWN\n") == 1, "G2: three spawn calls, three gates, one SCENE SPAWN line");
    CHECK(open > 0 && M.spawn_at < mock_last_call_of(LB_DN_VEH_MISSION), "G2: every spawn before the teardown's mission mark");
    CHECK(mock_calls_of(LB_DN_VEH_DELETE) >= 1 && !M.veh_exists && M.del_bad == 0, "G2: the delete sequence ran, nothing left");
}

/* R20 S3a (SECST-3): every stop path after the spawn gives exactly one delete
 * sequence after it, a second teardown trigger adds none, a stop before the
 * spawn gives none. */
static void test_s3a_stop_paths(void)
{
    uint64_t d0;
    uint32_t i;
    int ok;
    /* HOST_LOST in SETTLE after the spawn; then more steps without the event. */
    ok = spawn_after_vehicle("spawn-veh-scene");
    mock_name_remove(EVENT_W);
    run_to_end(200000);
    CHECK(ok && refused_with(LB_PLAN_E_HOST_LOST, " REFUSE HOST_LOST\n") && one_delete_after_spawn() && mock_log_has(" TEARDOWN 0 1\n"), "S3a (SECST-3): HOST_LOST after the spawn -> one delete sequence, after it");
    d0 = mock_calls_of(LB_DN_VEH_DELETE) + mock_calls_of(LB_DN_VEH_EXISTS) + mock_calls_of(LB_DN_VEH_MISSION);
    for (i = 0; i < 2000; i++) {
        steps(1);
    }
    CHECK(mock_calls_of(LB_DN_VEH_DELETE) + mock_calls_of(LB_DN_VEH_EXISTS) + mock_calls_of(LB_DN_VEH_MISSION) == d0 && mock_log_count("TEARDOWN") == 1, "S3a (SECST-3): a second teardown trigger adds 0 vehicle natives");
    /* PLAN_EXPIRED (the sterile scene's 1 Hz host poll). */
    ok = spawn_after_vehicle("spawn-veh-scene");
    M.wall = plan_expiry();
    run_to_end(200000);
    CHECK(ok && refused_with(LB_PLAN_E_PLAN_EXPIRED, " REFUSE PLAN_EXPIRED\n") && one_delete_after_spawn(), "S3a (SECST-3): PLAN_EXPIRED after the spawn -> one delete sequence");
    /* THREAD_LOST: a 10,001 ms gap inside the window. */
    ok = spawn_after_vehicle("spawn-veh-scene") && run_until(" SCENE 0 MEASURE_OPEN\n", 200000) && running();
    M.qpc += 10001000u;
    steps(1);
    run_to_end(200000);
    CHECK(ok && refused_with(LB_D_THREAD_LOST, " REFUSE THREAD_LOST\n") && one_delete_after_spawn(), "S3a (SECST-3): THREAD_LOST after the spawn -> one delete sequence");
    /* EFFECT_BUDGET_RT: two explosions due in one window step (test fixture). */
    ok = spawn_after_vehicle("spawn-veh-budget");
    run_to_end(2000000);
    CHECK(ok && refused_with(LB_D_EFFECT_BUDGET_RT, " REFUSE EFFECT_BUDGET_RT\n") && one_delete_after_spawn() && mock_calls_of(LB_DN_FIRE_STOP) >= 1, "S3a (SECST-3): EFFECT_BUDGET_RT after the spawn -> one delete sequence");
    /* SKIP after the spawn: a camera that never renders (test fixture with a path). */
    setup(fix("spawn-veh-path")->b, fix("spawn-veh-path")->len);
    M.cam_rendering = 0;
    steps(1);
    run_to_end(2000000);
    CHECK(M.spawn_calls == 1 && mock_log_has(" SKIP 0 CAMERA_NOT_RENDERING\n") && one_delete_after_spawn() && mock_log_has(" END\n") && lb_director_state() == LB_ST_DONE, "S3a (SECST-3): SKIP after the spawn -> one delete sequence, then END");
    /* A stop before the spawn: no spawn call, no vehicle native. */
    setup(fix("spawn-veh-scene")->b, fix("spawn-veh-scene")->len);
    steps(1);
    ok = run_until(" SCENE 0 GATE\n", 200000) && running();
    mock_name_remove(EVENT_W);
    run_to_end(200000);
    CHECK(ok && refused_with(LB_PLAN_E_HOST_LOST, " REFUSE HOST_LOST\n") && M.spawn_calls == 0 && M.gate_n == 0 && no_vehicle_native(), "S3a: a stop before the spawn -> no spawn, no vehicle native");
    /* The host's event gone while the spawn blocked: HOST_LOST after the call, the vehicle deleted. */
    setup(fix("spawn-veh-scene")->b, fix("spawn-veh-scene")->len);
    M.spawn_drop_event = 1;
    steps(1);
    run_to_end(200000);
    CHECK(refused_with(LB_PLAN_E_HOST_LOST, " REFUSE HOST_LOST\n") && M.spawn_calls == 1 && one_delete_after_spawn(), "S3a (SECST-2): HOST_LOST across the blocking call -> refused after it, vehicle deleted");
    /* F1: the same for both stops, and no camera native may follow the call. */
    setup(fix("spawn-veh-scene")->b, fix("spawn-veh-scene")->len);
    M.spawn_drop_event = 1;
    steps(1);
    run_to_end(200000);
    CHECK(refused_with(LB_PLAN_E_HOST_LOST, " REFUSE HOST_LOST\n") && M.spawn_calls == 1 && one_delete_after_spawn() && mock_calls_of(LB_NATIVES[LB_IDX_CAM_CREATE].native_id) == 0 && !mock_log_has(" SCENE 0 CAMERA\n") && mock_log_count("TEARDOWN") == 1,
          "S3a F1: HOST_LOST during the blocking spawn -> REFUSE before any camera native, one delete sequence");
    setup(fix("spawn-veh-scene")->b, fix("spawn-veh-scene")->len);
    M.spawn_set_wall = plan_expiry();
    steps(1);
    run_to_end(200000);
    CHECK(refused_with(LB_PLAN_E_PLAN_EXPIRED, " REFUSE PLAN_EXPIRED\n") && M.spawn_calls == 1 && one_delete_after_spawn() && mock_calls_of(LB_NATIVES[LB_IDX_CAM_CREATE].native_id) == 0 && !mock_log_has(" SCENE 0 CAMERA\n") && mock_log_count("TEARDOWN") == 1,
          "S3a F1: PLAN_EXPIRED during the blocking spawn -> REFUSE before any camera native, one delete sequence");
    /* A 5 s block is one STALL line, not a lost thread; the run completes. */
    setup(fix("spawn-veh-scene")->b, fix("spawn-veh-scene")->len);
    M.spawn_block_us = 5000000u;
    steps(1);
    run_to_end(2000000);
    CHECK(lb_director_state() == LB_ST_DONE && mock_log_has(" STALL 0 5000\n") && mock_log_count("STALL") == 1 && one_delete_after_spawn() && mock_log_has(" TEARDOWN 0 1\n"), "S3a (SECST-2): the blocking spawn is one STALL line; the run completes");
}

/* R20 S3a (SECST-2, -3, -10): SPAWN_UNRESOLVED, the distance band, leftovers. */
static void test_s3a_unresolved_and_leftover(void)
{
    int ok;
    /* The hook reports failure: SKIP SPAWN_UNRESOLVED -> teardown -> END; no vehicle native. */
    setup(fix("spawn-veh")->b, fix("spawn-veh")->len);
    M.spawn_rc = LB_E_FAULT;
    steps(1);
    run_to_end(2000000);
    CHECK(lb_director_state() == LB_ST_DONE && mock_log_has(" SKIP 2 SPAWN_UNRESOLVED\n") && mock_log_has(" TEARDOWN 2 1\n") && mock_log_has(" END\n") && M.gate_n == 1 && no_vehicle_native() &&
              !mock_log_has(" SCENE 2 CAMERA\n") && log_pos(" SKIP 2 SPAWN_UNRESOLVED\n") > log_pos(" SCENE 2 SPAWN\n") && log_pos(" END\n") > log_pos(" TEARDOWN 2 1\n"),
          "S3a (SECST-2): a failed spawn -> SKIP SPAWN_UNRESOLVED -> teardown -> END, no delete");
    /* The hook hands back the player's cells: never kept, never deleted. */
    setup(fix("spawn-veh-scene")->b, fix("spawn-veh-scene")->len);
    M.spawn_out[0] = M.player;
    M.spawn_out[1] = M.player_hi;
    steps(1);
    run_to_end(2000000);
    CHECK(mock_log_has(" SKIP 0 SPAWN_UNRESOLVED\n") && no_vehicle_native() && mock_log_has(" END\n"), "S3a: the player's cells from the spawn -> SPAWN_UNRESOLVED, never deleted");
    /* The player moved out of the band before the spawn: no call, no gate. */
    setup(fix("spawn-veh-scene")->b, fix("spawn-veh-scene")->len);
    steps(1);
    ok = run_until(" SCENE 0 STAGE\n", 200000) && running();
    M.coords[0] += 50.0f;
    run_to_end(2000000);
    CHECK(ok && mock_log_has(" SKIP 0 SPAWN_UNRESOLVED\n") && M.spawn_calls == 0 && M.gate_n == 0 && no_vehicle_native(), "S3a (SECST-10): player over 30 m from the spawn point -> SPAWN_UNRESOLVED, no call");
    setup(fix("spawn-veh-scene")->b, fix("spawn-veh-scene")->len);
    steps(1);
    ok = run_until(" SCENE 0 STAGE\n", 200000) && running();
    M.coords[0] += 9.0f; /* 3 m from the spawn point */
    run_to_end(2000000);
    CHECK(ok && mock_log_has(" SKIP 0 SPAWN_UNRESOLVED\n") && M.spawn_calls == 0 && no_vehicle_native(), "S3a (SECST-10): player under 6 m from the spawn point -> SPAWN_UNRESOLVED, no call");
    setup(fix("spawn-veh-scene")->b, fix("spawn-veh-scene")->len);
    steps(1);
    ok = run_until(" SCENE 0 STAGE\n", 200000) && running();
    {
        uint32_t nan = 0x7FC00000u;
        memcpy(&M.coords[1], &nan, 4);
    }
    run_to_end(2000000);
    CHECK(ok && mock_log_has(" SKIP 0 SPAWN_UNRESOLVED\n") && M.spawn_calls == 0, "S3a (SECST-10): a NaN player position -> SPAWN_UNRESOLVED, no call");
    /* Leftover: the vehicle survives both deletes -> SKIP VEHICLE_LEFTOVER, TEARDOWN 0, END. */
    setup(fix("spawn-veh-scene")->b, fix("spawn-veh-scene")->len);
    M.veh_sticky = 2;
    steps(1);
    run_to_end(2000000);
    CHECK(lb_director_state() == LB_ST_DONE && mock_log_has(" SKIP 0 VEHICLE_LEFTOVER\n") && mock_log_has(" TEARDOWN 0 0\n") && mock_log_has(" END\n") &&
              log_pos(" SKIP 0 VEHICLE_LEFTOVER\n") < log_pos(" TEARDOWN 0 0\n") && log_pos(" SKIP 0 VEHICLE_LEFTOVER\n") > log_pos(" SCENE 0 TEARDOWN\n") &&
              mock_calls_of(LB_DN_VEH_DELETE) == 1 && mock_calls_of(LB_DN_VEH_DELETE_ENTITY) == 1 && mock_calls_of(LB_DN_VEH_EXISTS) == 63 && M.del_bad == 0 &&
              mock_log_count("STALL") == 0 && mock_log_count("GAP") == 0,
          "S3a (SECST-3): a vehicle left after both deletes (each waited 30 steps: 1 mission-first + 2 + 2 * 30 DOES_ENTITY_EXIST) -> VEHICLE_LEFTOVER, TEARDOWN 0, END");
    /* F2: DOES_ENTITY_EXIST fails (native error): fail closed -> VEHICLE_LEFTOVER. */
    setup(fix("spawn-veh-scene")->b, fix("spawn-veh-scene")->len);
    M.veh_exists_fail = 1;
    steps(1);
    run_to_end(2000000);
    CHECK(mock_log_has(" SKIP 0 VEHICLE_LEFTOVER\n") && mock_log_has(" TEARDOWN 0 0\n") && mock_log_has(" END\n"), "S3a F2: a failing DOES_ENTITY_EXIST -> VEHICLE_LEFTOVER, TEARDOWN 0, END");
    /* R20 S3a fix (2026-12-13 run: SKIP 2 VEHICLE_LEFTOVER): the game's
     * DELETE_VEHICLE only queues the delete, so the vehicle is still there at
     * the same-step DOES_ENTITY_EXIST and gone a frame later. The old sequence
     * read that as a leftover (and issued DELETE_ENTITY on a queued vehicle);
     * now the confirmation waits: TEARDOWN 1, no fallback, no leftover. */
    {
        static const uint32_t defer[3] = {1, 5, 29};
        uint32_t k;
        for (k = 0; k < 3; k++) {
            setup(fix("spawn-veh-scene")->b, fix("spawn-veh-scene")->len);
            M.veh_defer = defer[k];
            steps(1);
            run_to_end(2000000);
            CHECK(lb_director_state() == LB_ST_DONE && mock_log_has(" TEARDOWN 0 1\n") && !mock_log_has("VEHICLE_LEFTOVER") && mock_log_has(" END\n") && !M.veh_exists && M.veh_queued && M.del_bad == 0 &&
                      mock_calls_of(LB_DN_VEH_DELETE) == 1 && mock_calls_of(LB_DN_VEH_DELETE_ENTITY) == 0 && mock_calls_of(LB_DN_VEH_MISSION) == 1 &&
                      log_pos(" SCENE 0 TEARDOWN\n") < log_pos(" TEARDOWN 0 1\n") && log_pos(" TEARDOWN 0 1\n") < log_pos(" SCENE 0 DONE\n") &&
                      mock_last_call_of(LB_DN_FREEZE) > mock_last_call_of(LB_DN_VEH_EXISTS) && mock_log_count("STALL") == 0 && mock_log_count("GAP") == 0 && mock_log_count("REFUSE") == 0,
                  "S3a fix (SECST-3): a queued DELETE_VEHICLE (gone 1, 5, 29 frames later) -> no fallback, no leftover, TEARDOWN 1; the unfreeze after the confirmation");
        }
    }
    /* DELETE_VEHICLE without effect, the fallback queued: gone 3 frames after it. */
    setup(fix("spawn-veh-scene")->b, fix("spawn-veh-scene")->len);
    M.veh_sticky = 1;
    M.veh_defer = 3;
    steps(1);
    run_to_end(2000000);
    CHECK(mock_log_has(" TEARDOWN 0 1\n") && !mock_log_has("VEHICLE_LEFTOVER") && mock_calls_of(LB_DN_VEH_DELETE) == 1 && mock_calls_of(LB_DN_VEH_DELETE_ENTITY) == 1 && !M.veh_exists && M.del_bad == 0 &&
              mock_last_call_of(LB_DN_VEH_DELETE_ENTITY) > mock_last_call_of(LB_DN_VEH_DELETE) + 29u,
          "S3a fix (SECST-3): DELETE_ENTITY only after the DELETE_VEHICLE wait; its queued delete confirmed -> TEARDOWN 1");
    /* A stop while the queued delete is awaited: one REFUSE, the wait, then DORMANT, no leftover. */
    ok = spawn_after_vehicle("spawn-veh-scene");
    M.veh_defer = 4;
    mock_name_remove(EVENT_W);
    {
        run_to_end(200000);
        CHECK(ok && refused_with(LB_PLAN_E_HOST_LOST, " REFUSE HOST_LOST\n") && !mock_log_has("VEHICLE_LEFTOVER") && mock_log_count("TEARDOWN") == 1 &&
                  log_pos(" REFUSE HOST_LOST\n") < log_pos(" TEARDOWN 0 ") && !M.veh_exists && mock_calls_of(LB_DN_VEH_DELETE_ENTITY) == 0,
              "S3a fix (SECST-3): a stop during the queued delete: REFUSE once, the wait, the teardown result, DORMANT; no leftover");
    }
    /* The retry: DELETE_ENTITY removes what DELETE_VEHICLE left. */
    setup(fix("spawn-veh-scene")->b, fix("spawn-veh-scene")->len);
    M.veh_sticky = 1;
    steps(1);
    run_to_end(2000000);
    CHECK(mock_log_has(" TEARDOWN 0 1\n") && !mock_log_has("VEHICLE_LEFTOVER") && mock_calls_of(LB_DN_VEH_DELETE_ENTITY) == 1 && !M.veh_exists && M.del_bad == 0, "S3a (SECST-3): DELETE_ENTITY retry removes the vehicle -> TEARDOWN 1");
    /* Leftover on a stop path: REFUSE, then the leftover before TEARDOWN 0. */
    ok = spawn_after_vehicle("spawn-veh-scene");
    M.veh_sticky = 2;
    mock_name_remove(EVENT_W);
    run_to_end(200000);
    CHECK(ok && refused_with(LB_PLAN_E_HOST_LOST, " REFUSE HOST_LOST\n") && mock_log_has(" SKIP 0 VEHICLE_LEFTOVER\n") && mock_log_has(" TEARDOWN 0 0\n"), "S3a (SECST-3): leftover on a stop path -> VEHICLE_LEFTOVER, TEARDOWN 0");
}


/* Step until the delete sequence has started (the DELETE_VEHICLE call is
 * made); 1 iff the run is still going then (the wait begins on the next
 * step). */
static int run_to_delete_start(const char *name, uint32_t sticky, uint32_t defer)
{
    setup(fix(name)->b, fix(name)->len);
    M.veh_sticky = sticky;
    M.veh_defer = defer;
    steps(1);
    while (running() && mock_calls_of(LB_DN_VEH_DELETE) < 1) {
        steps(1);
    }
    return running() && mock_calls_of(LB_DN_VEH_DELETE) == 1 && M.veh_exists;
}

/* R20 S3a (SECST-3) test gaps from the verifier: the native count during the
 * delete wait, one REFUSE when a second stop arrives while the wait is
 * pending, and prev_step_us refreshed on the wait's steps. */
static void test_s3a_delete_wait_gaps(void)
{
    uint64_t before, ent0, exists0;
    uint32_t n, ent_step = 0, bad = 0;
    int ok, i;
    /* Native count: DELETE_VEHICLE without effect; every wait step is one DOES_ENTITY_EXIST,
     * the 30th (the fallback) is that one plus the one DELETE_ENTITY; nothing else. */
    ok = run_to_delete_start("spawn-veh-scene", 1, 0);
    exists0 = mock_calls_of(LB_DN_VEH_EXISTS);
    ent0 = mock_calls_of(LB_DN_VEH_DELETE_ENTITY);
    for (n = 1; ok && n <= 31u && mock_calls_of(LB_DN_VEH_DELETE_ENTITY) == ent0; n++) {
        before = M.calls;
        steps(1);
        if (mock_calls_of(LB_DN_VEH_DELETE_ENTITY) != ent0) {
            ent_step = n;
            bad += (M.calls - before != 2u);
        } else {
            bad += (M.calls - before != 1u);
        }
    }
    CHECK(ok && bad == 0 && ent_step == 30u && mock_calls_of(LB_DN_VEH_EXISTS) - exists0 == 30u && running(),
          "S3a (SECST-3): delete wait: one native per step, plus the one DELETE_ENTITY at the fallback (step 30), nothing else");
    run_to_end(2000000);
    CHECK(lb_director_state() == LB_ST_DONE && mock_log_has(" TEARDOWN 0 1\n") && mock_calls_of(LB_DN_VEH_DELETE) == 1 && mock_calls_of(LB_DN_VEH_DELETE_ENTITY) == 1 && mock_log_count("REFUSE") == 0,
          "S3a (SECST-3): the fallback's delete confirmed -> TEARDOWN 1, END");

    /* One REFUSE: a stop (HOST_LOST) with the delete wait pending, then a call outside the armed set
     * (which asks for a second stop, INTERNAL) while it still waits: still one REFUSE, the first code. */
    ok = spawn_after_vehicle("spawn-veh-scene");
    M.veh_defer = 20;
    mock_name_remove(EVENT_W);
    for (i = 0; i < 100000 && lb_director_state() == LB_ST_RUN && !mock_log_has(" REFUSE HOST_LOST\n"); i++) {
        steps(1);
    }
    steps(2);
    CHECK(ok && running() && mock_log_count("REFUSE") == 1 && mock_log_count("TEARDOWN") == 0, "S3a (SECST-3): a stop with the delete wait pending: REFUSE written, still waiting");
    lb_director_test_call(LB_DNI_CAM_EXISTS);
    steps(1);
    CHECK(running() && mock_log_count("REFUSE") == 1 && mock_calls_of(LB_DN_CAM_EXISTS) == 0, "S3a (SECST-3): an out-of-set call while the wait is pending adds no second REFUSE");
    run_to_end(200000);
    CHECK(refused_with(LB_PLAN_E_HOST_LOST, " REFUSE HOST_LOST\n") && !mock_log_has("REFUSE INTERNAL") && mock_log_count("TEARDOWN") == 1 && !mock_log_has("VEHICLE_LEFTOVER") && !M.veh_exists,
          "S3a (SECST-3): exactly one REFUSE (the first code), the wait ends, DORMANT, vehicle gone");

    /* prev_step_us: the wait's steps refresh it. A slow step clock (25 s per step: 30 + up to 30 steps
     * of waiting is far past the 600 s limit between steps outside a window) must give no GAP and no STALL; the run completes (two earlier scenes, spawn last). */
    ok = run_to_delete_start("spawn-veh", 1, 3);
    for (i = 0; ok && i < 200 && running(); i++) {
        steps(1);
        stall_us(25000000u);
    }
    CHECK(ok && lb_director_state() == LB_ST_DONE && mock_log_has(" TEARDOWN 2 1\n") && mock_log_has(" END\n") && mock_log_count("GAP") == 0 && mock_log_count("STALL") == 0 && mock_log_count("REFUSE") == 0 &&
              mock_calls_of(LB_DN_VEH_DELETE_ENTITY) == 1,
          "S3a (SECST-3): 25 s per step through a 60-step delete wait -> no GAP, no STALL, no REFUSE, TEARDOWN 1, END");
}

/* R20 S3a (SECST-1, -10): arming rules. */
static void test_s3a_arm(void)
{
    static const uint64_t raw[4] = {0xB5D931480F975EE7ull, 0x84FAC91ED5FE7B56ull, 0xE964952958DEF7B3ull, 0x369B62E9F091CA37ull};
    uint32_t i, k;
    int ok = 1;
    setup(fix("spawn-veh")->b, fix("spawn-veh")->len);
    M.no_spawn_cap = 1;
    steps(1);
    CHECK(dormant_with("SPAWN_DISABLED") && M.calls == 0 && M.spawn_calls == 0, "S3a (SECST-1): caps.spawn = 0 -> DORMANT SPAWN_DISABLED, 0 natives");
    setup(fix("spawn-veh")->b, fix("spawn-veh")->len);
    lb_director_bind(&MOCK_HOOK_OLD, &MOCK_OS);
    steps(1);
    CHECK(dormant_with("SPAWN_DISABLED") && M.calls == 0 && M.spawn_calls == 0, "S3a (SECST-1): a minor-0 hook table -> DORMANT SPAWN_DISABLED");
    setup(fix("smoke")->b, fix("smoke")->len);
    M.no_spawn_cap = 1;
    steps(1);
    CHECK(running(), "S3a: a plan without a spawn arms with caps.spawn = 0");
    setup(fix("spawn-veh-not-last")->b, fix("spawn-veh-not-last")->len);
    steps(1);
    CHECK(dormant_with("SPAWN_SCENE") && M.calls == 0, "S3a (SECST-10): a vehicle spawn outside the last scene -> SPAWN_SCENE, 0 natives");
    setup(fix("spawn-veh-four")->b, fix("spawn-veh-four")->len);
    steps(1);
    CHECK(dormant_with("SPAWN_SCENE") && M.calls == 0, "G2: four vehicle spawns -> SPAWN_SCENE (at most 3 without a seat)");
    setup(fix("spawn-veh-noprobe")->b, fix("spawn-veh-noprobe")->len);
    steps(1);
    CHECK(dormant_with("PROOF_TOO_LOW") && M.calls == 0, "S3a: a probe=0 spawn plan -> PROOF_TOO_LOW");
    setup(fix("spawn")->b, fix("spawn")->len);
    steps(1);
    CHECK(dormant_with("SPAWN_DISABLED") && M.calls == 0, "S3a: a ped spawn stays SPAWN_DISABLED");
    /* SECST-1 deny test: no raw VI_CREATE_* id in either generated table. */
    for (k = 0; k < 4; k++) {
        for (i = 0; i < LB_NATIVE_COUNT; i++) {
            ok &= LB_NATIVES[i].native_id != raw[k];
        }
        for (i = 0; i < LB_DNATIVE_COUNT; i++) {
            ok &= LB_DNATIVES[i].native_id != raw[k];
        }
    }
    CHECK(ok && LB_PLAN_K < 14u, "S3a (SECST-1): no VI_CREATE_* id in the native tables; K < 14");
    /* The vehicle natives in the call set of a spawn plan only. */
    {
        lb_plan p;
        uint64_t set, veh = (1ull << LB_DNI_VEH_MISSION) | (1ull << LB_DNI_VEH_EXISTS) | (1ull << LB_DNI_VEH_DELETE) | (1ull << LB_DNI_VEH_DELETE_ENTITY);
        set = lb_plan_decode(fix("spawn-veh")->b, fix("spawn-veh")->len, &p) == LB_PLAN_E_OK ? lb_call_set(&p) : 0;
        CHECK((set & veh) == veh, "S3a (SECST-3): a spawn plan's call set has the four vehicle natives");
        set = lb_plan_decode(fix("fx")->b, fix("fx")->len, &p) == LB_PLAN_E_OK ? lb_call_set(&p) : veh;
        CHECK((set & veh) == 0, "S3a: a plan without a spawn has none");
    }
}

static void test_s3a(void)
{
    test_s3a_arm();
    test_s3a_spawn_run();
    test_g2_three_spawns();
    test_s3a_stop_paths();
    test_s3a_delete_wait_gaps();
    test_s3a_unresolved_and_leftover();
}

/* ------------------------------------------------- R21 S4a vehicle seat */

/* R21 S4a: fixture `name` stepped until the seat is confirmed (the camera
 * phase entered after the seat); 1 iff so. */
static int seat_confirmed(const char *name)
{
    setup(fix(name)->b, fix(name)->len);
    steps(1);
    return running() && run_until(" CAMERA\n", 2000000) && running() && M.seated;
}

/* SECDR-3: the unseat (CLEAR_PED_TASKS_IMMEDIATELY) came before every
 * vehicle delete native, and exactly one delete sequence ran. */
static int one_delete_seq(void)
{
    return mock_calls_of(LB_DN_VEH_DELETE) == 1 && mock_calls_of(LB_DN_VEH_MISSION) == 1 && mock_calls_of(LB_DN_VEH_DELETE_ENTITY) == 0 && mock_last_call_of(LB_DN_VEH_MISSION) > M.spawn_at &&
           mock_last_call_of(LB_DN_VEH_MISSION) < mock_last_call_of(LB_DN_VEH_DELETE) && mock_last_call_of(LB_DN_VEH_EXISTS) > mock_last_call_of(LB_DN_VEH_DELETE) && !M.veh_exists && M.del_bad == 0 &&
           M.mission_args[0] == M.veh_cells[0] && M.mission_args[1] == M.veh_cells[1];
}

static int unseat_then_delete(void)
{
    uint64_t u = mock_last_call_of(LB_DN_UNSEAT);
    /* R23 find 2: the mission entity first, the unseat, then the delete. */
    return u != 0 && one_delete_seq() && mock_last_call_of(LB_DN_VEH_MISSION) < u && u < mock_last_call_of(LB_DN_VEH_DELETE) && !M.seated;
}

static int no_delete_native(void)
{
    /* R23 find 2: the mission entity mark comes first and is no delete. */
    return mock_calls_of(LB_DN_VEH_DELETE) == 0 && mock_calls_of(LB_DN_VEH_DELETE_ENTITY) == 0 && mock_calls_of(LB_DN_VEH_MISSION) <= 1;
}

/* R21 S4a (SECDR-3..-6, -9, -11): the seat run end to end. */
static void test_s4a_seat_run(const char *log_out)
{
    long spawn, seat, camera, td, del;
    setup(fix("seat-veh")->b, fix("seat-veh")->len);
    M.wanted_max_read = 3;
    steps(1);
    CHECK(running() && mock_log_count("ARMED") == 1 && M.calls == 0, "S4a: the seat-a plan arms (probe on)");
    run_to_end(4000000);
    CHECK(lb_director_state() == LB_ST_DONE && lb_director_last_code() == 0 && mock_log_has(" TEARDOWN 2 1\n") && mock_log_has(" END\n") && mock_log_count("SKIP") == 0 && mock_log_count("REFUSE") == 0,
          "S4a: the seat-a run completes (TEARDOWN 2 1, END, no skip)");
    spawn = log_pos(" SCENE 2 SPAWN\n");
    seat = log_pos(" SCENE 2 SEAT\n");
    camera = log_pos(" SCENE 2 CAMERA\n");
    CHECK(spawn >= 0 && spawn < seat && seat < camera && !strstr(M.log + seat + 14, " SEAT\n"), "S4a (SECDR-6): SCENE 2 SEAT once, after SPAWN, before CAMERA");
    CHECK(mock_calls_of(LB_DN_VEH_SEAT) == 1 && M.seat_args[0] == 7u && M.seat_args[1] == 0u && M.seat_args[2] == M.veh_cells[0] && M.seat_args[3] == M.veh_cells[1] && M.seat_args[4] == 0xFFFFFFFFull,
          "S4a (SECDR-4): one SET_PED_INTO_VEHICLE(player, vehicle, -1), compiled-in args");
    CHECK(M.seat_qpc >= M.spawn_qpc + 2000000u, "S4a (SECDR-6): the seat at least 2 s after the spawn returned");
    CHECK(mock_log_has(" DRIVE 2 0\n") && log_pos(" DRIVE 2 0\n") > log_pos(" WINDOW 2 ") && log_pos(" DRIVE 2 0\n") < log_pos(" SCENE 2 TEARDOWN\n"), "S4a (SECDR-11): DRIVE 2 0 after WINDOW, before the teardown");
    CHECK(unseat_then_delete() && mock_calls_of(LB_DN_UNSEAT) == 1, "S4a (SECDR-3): one unseat, then exactly one delete sequence");
    td = log_pos(" SCENE 2 TEARDOWN\n");
    del = log_pos(" TEARDOWN 2 1\n");
    CHECK(td >= 0 && del > td, "S4a: the teardown result after the unseat wait and the delete wait");
    CHECK(M.wanted_sets >= 4 && M.wanted_vals[M.wanted_sets - 1] == 3u && M.wanted_vals[M.wanted_sets - 2] == 0u && mock_calls_of(LB_DN_WANTED_GET_MAX) == 3,
          "S4a (SECDR-9, SECST-6): GET_MAX_WANTED_LEVEL before each scene's cap; the read value restored at each teardown");
    CHECK(!log_has_float(), "S4a: no float in the Director log");
    if (log_out) {
        char p[512];
        FILE *f;
        snprintf(p, sizeof p, "%s\\lbench-director.log", log_out);
        f = fopen(p, "wb");
        if (f) {
            fwrite(M.log, 1, M.log_len, f);
            fclose(f);
        }
    }
    /* SECDR-5: the scene alone: FREEZE(player, 1) at GATE, FREEZE(player, 0) right before the seat, no second unfreeze. */
    setup(fix("seat-veh-scene")->b, fix("seat-veh-scene")->len);
    M.trace_id = LB_DN_FREEZE;
    M.trace_arg = 2;
    steps(1);
    run_to_end(4000000);
    CHECK(lb_director_state() == LB_ST_DONE && mock_log_has(" TEARDOWN 0 1\n") && M.trace_n == 2 && M.trace_val[0] == 1u && M.trace_val[1] == 0u && mock_last_call_of(LB_DN_FREEZE) < mock_last_call_of(LB_DN_VEH_SEAT),
          "S4a (SECDR-5): FREEZE(player, 0) before SET_PED_INTO_VEHICLE and no second unfreeze in the teardown");
}

/* R21 S4a (SECDR-2, -3, -6, -10, -13): failures. */
static void test_s4a_failures(void)
{
    int ok;
    /* SECDR-6: the seat never confirms -> SEAT_FAILED, no re-seat; the flag was set, so the teardown unseats, then deletes. */
    setup(fix("seat-veh-scene")->b, fix("seat-veh-scene")->len);
    M.seat_takes = 0;
    steps(1);
    run_to_end(4000000);
    CHECK(lb_director_state() == LB_ST_DONE && mock_log_has(" SKIP 0 SEAT_FAILED\n") && mock_calls_of(LB_DN_VEH_SEAT) == 1 && mock_calls_of(LB_DN_LEAVE) == 1 && one_delete_seq() && mock_log_has(" END\n") &&
              !mock_log_has(" CAMERA\n") && !mock_log_has(" DRIVE ") && log_pos(" SKIP 0 SEAT_FAILED\n") < log_pos(" SCENE 0 TEARDOWN\n"),
          "S4a (SECDR-6): the seat never confirms -> SKIP SEAT_FAILED, one seat call, unseat then delete, END");
    /* SECDR-6: the on-foot precondition fails -> SEAT_FAILED with no seat call; the vehicle is deleted. */
    setup(fix("seat-veh-scene")->b, fix("seat-veh-scene")->len);
    M.foot_never = 1;
    steps(1);
    run_to_end(4000000);
    CHECK(mock_log_has(" SKIP 0 SEAT_FAILED\n") && mock_calls_of(LB_DN_VEH_SEAT) == 0 && mock_calls_of(LB_DN_UNSEAT) == 0 && one_delete_seq(), "S4a (SECDR-6): player not on foot -> SEAT_FAILED, no seat, no unseat, the vehicle deleted");
    /* SECDR-6: the 2 s age gate: no seat call within 2 s of the spawn. */
    setup(fix("seat-veh-scene")->b, fix("seat-veh-scene")->len);
    steps(1);
    ok = run_until(" SCENE 0 SEAT\n", 2000000);
    while (running() && M.qpc < M.spawn_qpc + 1990000u) {
        steps(1);
    }
    CHECK(ok && mock_calls_of(LB_DN_VEH_SEAT) == 0 && mock_calls_of(LB_DN_ON_FOOT) == 0, "S4a (SECDR-6): no seat and no seat precondition within 2 s of the spawn");
    /* SECDR-3, R23 find 1: the unseat and the fallback never take -> the unseat, the fallback at steps 2..12 (6 more
     * unseats), then UNSEAT_FAILED, VEHICLE_LEFTOVER, TEARDOWN 0 0, END; zero deletes. */
    setup(fix("seat-veh-scene")->b, fix("seat-veh-scene")->len);
    M.unseat_takes = 0;
    steps(1);
    run_to_end(4000000);
    CHECK(lb_director_state() == LB_ST_DONE && mock_log_has(" SKIP 0 UNSEAT_FAILED\n") && mock_log_has(" SKIP 0 VEHICLE_LEFTOVER\n") && mock_log_has(" TEARDOWN 0 0\n") && mock_log_has(" END\n") && no_delete_native() &&
              mock_calls_of(LB_DN_UNSEAT) == 1u + LB_UNSEAT_FALLBACK_LAST / LB_UNSEAT_FALLBACK_EVERY && M.place_n == LB_UNSEAT_FALLBACK_LAST / LB_UNSEAT_FALLBACK_EVERY &&
              mock_calls_of(LB_DN_PED_COLLISION) == M.place_n && mock_calls_of(LB_DN_PED_HEADING) >= M.place_n &&
              log_pos(" SKIP 0 UNSEAT_FAILED\n") < log_pos(" SKIP 0 VEHICLE_LEFTOVER\n") && log_pos(" SKIP 0 VEHICLE_LEFTOVER\n") < log_pos(" TEARDOWN 0 0\n") &&
              mock_calls_of(LB_DN_PED_IN_ANY) <= 150u,
          "S4a (SECDR-3, -13), R23 find 1: never out -> 6 fallbacks, UNSEAT_FAILED, leftover, TEARDOWN 0 0, END, zero deletes, bounded wait");
    /* R23 find 1: the unseat does not take but the fallback's placement does -> out, one delete sequence;
     * the placement is +0.05 z above the player's reading and 2.5 m off it in x/y. */
    setup(fix("seat-veh-scene")->b, fix("seat-veh-scene")->len);
    M.unseat_takes = 0;
    M.place_takes = 1;
    steps(1);
    run_to_end(4000000);
    {
        float px = f_of((uint32_t)M.place_args[2]), py = f_of((uint32_t)(M.place_args[2] >> 32)), pz = f_of((uint32_t)M.place_args[3]);
        float dx = px - (float)M.coords[0], dy = py - (float)M.coords[1], dz = pz - (float)M.coords[2];
        CHECK(lb_director_state() == LB_ST_DONE && !mock_log_has("UNSEAT_FAILED") && one_delete_seq() && M.place_n == 1u && !M.seated &&
                  dz > 0.04f && dz < 0.06f && dx * dx + dy * dy > 6.0f && dx * dx + dy * dy < 6.5f && M.place_args[4] == 0 && M.place_args[7] == 0,
              "R23 find 1: the fallback placement takes -> out confirmed, one delete; +0.05 z, 2.5 m to the side");
    }
    /* R23 find 2: another ped in seat 0 at the teardown -> the seat scan refuses the delete: a leftover. */
    setup(fix("seat-veh-scene")->b, fix("seat-veh-scene")->len);
    M.other_ped = 0x51;
    steps(1);
    run_to_end(4000000);
    CHECK(lb_director_state() == LB_ST_DONE && no_delete_native() && mock_log_has(" SKIP 0 VEHICLE_LEFTOVER\n") && !mock_log_has("UNSEAT_FAILED") && mock_calls_of(LB_DN_SEAT_PED) >= 4u,
          "R23 find 2: a non-player occupant -> no delete, VEHICLE_LEFTOVER (the Director deletes no ped)");
    /* SECDR-2: every native reads zero after the seat (faults) -> no delete, UNSEAT_FAILED. */
    ok = seat_confirmed("seat-veh-scene") && run_until(" MEASURE_OPEN\n", 4000000);
    M.all_zero = 1;
    run_to_end(4000000);
    CHECK(ok && lb_director_state() == LB_ST_DONE && mock_log_has(" SKIP 0 UNSEAT_FAILED\n") && no_delete_native() && mock_log_has(" TEARDOWN 0 0\n") && mock_log_has(" END\n") && !mock_log_has(" DRIVE 0 0\n"),
          "S4a (SECDR-2): all-zero readbacks after the seat -> no delete, UNSEAT_FAILED, the DRIVE line flags the window");
    /* SECDR-10: the player changes during the window and the new one is on foot: no native on the old handle, delete. */
    ok = seat_confirmed("seat-veh-scene") && run_until(" MEASURE_OPEN\n", 4000000);
    M.player += 100;
    M.seated = 0;
    run_to_end(4000000);
    CHECK(ok && lb_director_state() == LB_ST_DONE && mock_calls_of(LB_DN_UNSEAT) == 0 && one_delete_seq() && mock_log_has(" DRIVE 0 9\n"),
          "S4a (SECDR-10): a changed player on foot -> no unseat on the old handle, DRIVE DEATH|SEAT, the vehicle deleted");
    /* SECDR-10: the changed player is not on foot: no delete. */
    ok = seat_confirmed("seat-veh-scene") && run_until(" MEASURE_OPEN\n", 4000000);
    M.player += 100;
    M.foot_never = 1;
    run_to_end(4000000);
    CHECK(ok && mock_calls_of(LB_DN_UNSEAT) == 0 && no_delete_native() && mock_log_has(" SKIP 0 UNSEAT_FAILED\n") && mock_log_has(" END\n"), "S4a (SECDR-10): a changed player not on foot -> no unseat, no delete, UNSEAT_FAILED");
    /* SECDR-2: the 1 Hz seat checks: out of the vehicle mid-window -> DRIVE_SEAT (8); wanted level > 0 -> DRIVE_WANTED (16). */
    ok = seat_confirmed("seat-veh-scene") && run_until(" MEASURE_OPEN\n", 4000000);
    M.wanted_level = 1;
    run_to_end(4000000);
    CHECK(ok && mock_log_has(" DRIVE 0 16\n") && unseat_then_delete(), "S4a (SECST-6): a wanted level in the window -> DRIVE 0 16");
}

/* R21 S4a (SECDR-3): every stop path after the seat unseats before any delete. */
static void test_s4a_stop_paths(void)
{
    int ok;
    ok = seat_confirmed("seat-veh-scene");
    mock_name_remove(EVENT_W);
    run_to_end(400000);
    CHECK(ok && refused_with(LB_PLAN_E_HOST_LOST, " REFUSE HOST_LOST\n") && unseat_then_delete() && mock_log_has(" TEARDOWN 0 1\n"), "S4a (SECDR-3): HOST_LOST after the seat -> unseat, then one delete sequence");
    ok = seat_confirmed("seat-veh-scene");
    M.wall = plan_expiry();
    run_to_end(400000);
    CHECK(ok && refused_with(LB_PLAN_E_PLAN_EXPIRED, " REFUSE PLAN_EXPIRED\n") && unseat_then_delete(), "S4a (SECDR-3): PLAN_EXPIRED after the seat -> unseat, then delete");
    ok = seat_confirmed("seat-veh-scene") && run_until(" SCENE 0 MEASURE_OPEN\n", 400000) && running();
    M.qpc += 10001000u;
    steps(1);
    run_to_end(400000);
    CHECK(ok && refused_with(LB_D_THREAD_LOST, " REFUSE THREAD_LOST\n") && unseat_then_delete(), "S4a (SECDR-3): THREAD_LOST in the window after the seat -> unseat, then delete");
    /* A stop while the seat confirm is awaited (the flag set, not confirmed yet). */
    setup(fix("seat-veh-scene")->b, fix("seat-veh-scene")->len);
    M.seat_takes = 0;
    steps(1);
    while (running() && mock_calls_of(LB_DN_VEH_SEAT) == 0) {
        steps(1);
    }
    M.seated = 1; /* the seat took in the game but the readback has not confirmed it yet */
    M.seat_takes = 1;
    mock_name_remove(EVENT_W);
    steps(1);
    run_to_end(400000);
    CHECK(lb_director_state() == LB_ST_DORMANT && unseat_then_delete(), "S4a (SECDR-3): a stop during the seat confirm -> unseat, then delete");
    /* A call-set mutation: the unseat native missing from the hook -> NATIVE_MISSING, 0 natives. */
    setup(fix("seat-veh")->b, fix("seat-veh")->len);
    M.missing_id = LB_DN_UNSEAT;
    steps(1);
    CHECK(dormant_with("NATIVE_MISSING") && M.calls == 0, "S4a (SECDR-4): the unseat native missing -> DORMANT NATIVE_MISSING, 0 natives");
    {
        lb_plan p;
        uint64_t set, seat = (1ull << LB_DNI_VEH_SEAT) | (1ull << LB_DNI_VEH_IN) | (1ull << LB_DNI_ON_FOOT) | (1ull << LB_DNI_UNSEAT) | (1ull << LB_DNI_PED_IN_ANY) |
                            (1ull << LB_DNI_PED_COLLISION) | (1ull << LB_DNI_PED_PLACE) | (1ull << LB_DNI_PED_HEADING);
        uint64_t wanted = (1ull << LB_DNI_WANTED_GET_MAX) | (1ull << LB_DNI_WANTED_RESTORE) | (1ull << LB_DNI_WANTED_LEVEL);
        set = lb_plan_decode(fix("seat-veh")->b, fix("seat-veh")->len, &p) == LB_PLAN_E_OK ? lb_call_set(&p) : 0;
        CHECK((set & seat) == seat && (set & wanted) == wanted, "S4a (SECDR-4, -9): a seat plan's call set has the seat set and the wanted set");
        set = lb_plan_decode(fix("spawn-veh")->b, fix("spawn-veh")->len, &p) == LB_PLAN_E_OK ? lb_call_set(&p) : seat;
        CHECK((set & (seat | wanted)) == 0 && (set & (1ull << LB_DNI_SEAT_PED)) != 0, "S4a: a spawn plan without a seat has neither; R23: it has the seat scan");
    }
}

static void test_s4a(const char *log_out)
{
    test_s4a_seat_run(log_out);
    test_s4a_failures();
    test_s4a_stop_paths();
}

/* ------------------------------------------------- R21 S4b/S5/S6 drive */

static void write_log(const char *dir)
{
    if (dir) {
        char p[512];
        FILE *f;
        snprintf(p, sizeof p, "%s\\lbench-director.log", dir);
        f = fopen(p, "wb");
        if (f) {
            fwrite(M.log, 1, M.log_len, f);
            fclose(f);
        }
    }
}

/* SECDR-7: the teardown stop: forward speed 0, the vehicle frozen, then the
 * unseat, then exactly one delete sequence. */
static int stop_unseat_delete(void)
{
    return M.stop_n == 1 && M.veh_freeze_n >= 1 && mock_last_call_of(LB_DN_VEH_STOP) < mock_last_call_of(LB_DN_UNSEAT) && unseat_then_delete() && mock_calls_of(LB_DN_UNSEAT) == 1;
}

static float bits_f(uint32_t b)
{
    float f;
    memcpy(&f, &b, 4);
    return f;
}

/* R21 S4b (SECDR-7, -8; SECST-4, -5, -7): the drive run end to end. */
static void test_s4b_drive_run(const char *log_out)
{
    uint32_t i, n;
    int ok = 1;
    setup(fix("drive-veh")->b, fix("drive-veh")->len);
    M.wanted_max_read = 2;
    steps(1);
    CHECK(running() && mock_log_count("ARMED") == 1 && M.calls == 0, "S4b: the drive-syn plan arms (probe on)");
    run_to_end(4000000);
    CHECK(lb_director_state() == LB_ST_DONE && lb_director_last_code() == 0 && mock_log_has(" TEARDOWN 2 1\n") && mock_log_has(" END\n") && mock_log_count("SKIP") == 0 && mock_log_count("REFUSE") == 0,
          "S4b: the drive-syn run completes (TEARDOWN 2 1, END, no skip)");
    CHECK(mock_log_has(" DRIVE 2 0\n") && mock_log_has(" ROUTE 2 0 0\n") && mock_log_has(" ROUTE 2 1 7\n") && mock_log_count("ROUTE") == 2 && log_pos(" ROUTE 2 0 0\n") < log_pos(" TEARDOWN 2 1\n"),
          "S4b: DRIVE 2 0; ROUTE 2 0 0 (driven) and ROUTE 2 1 7 (fallback untried) before the teardown result");
    CHECK(M.vel_n >= 400u && M.fwd_n == M.vel_n && M.hd_n <= M.vel_n && M.hd_n * LB_DRIVE_HD_REFRESH >= M.vel_n,
          "S4b/H1 (SECDR-8): one forward-speed write per batch (about 5 Hz over settle and window), a heading write only when needed (at least 1 Hz), no velocity write");
    CHECK(stop_unseat_delete(), "S4b (SECDR-7): forward speed 0, vehicle frozen, then the unseat, then one delete sequence");
    CHECK(!log_has_float(), "S4b: no float in the Director log");
    write_log(log_out);
    /* SECDR-8, H1: forward-speed writes at least 200 ms apart, within (0, 20] m/s
     * while driving, slewed (no jump over the accel/decel limits: no twerk). */
    setup(fix("drive-veh-scene")->b, fix("drive-veh-scene")->len);
    M.trace_id = LB_DN_VEH_STOP;
    M.trace_arg = 2;
    steps(1);
    run_to_end(4000000);
    n = M.trace_n;
    ok = n == 64;
    for (i = 0; i < n; i++) {
        float v = bits_f((uint32_t)M.trace_val[i]), d = i == 0 ? v : v - bits_f((uint32_t)M.trace_val[i - 1]);
        ok &= v > 0.0f && v <= 20.0f && (M.trace_val[i] >> 32) == 0u;
        ok &= d <= LB_DRIVE_ACCEL + 0.0001f && d >= -LB_DRIVE_DECEL - 0.0001f;
        ok &= i == 0 || M.trace_qpc[i] - M.trace_qpc[i - 1] >= 200000u;
    }
    CHECK(ok && bits_f((uint32_t)M.trace_val[0]) <= LB_DRIVE_ACCEL + 0.0001f,
          "H1 (SECDR-8, SECST-5): forward speed from a standing start, >= 200 ms apart, within (0, 20] m/s, changes within +1/-2 m/s per write");
    /* H1: nothing vertical: no SET_ENTITY_VELOCITY while driving, the mock car stays on the road. */
    setup(fix("drive-veh-scene")->b, fix("drive-veh-scene")->len);
    steps(1);
    run_to_end(4000000);
    CHECK(mock_calls_of(LB_DN_VEH_VELOCITY) == 0 && M.veh_vel[2] == 0.0f && M.fwd_n > 0u, "H1: no velocity write (never a vertical push) in a drive run");
    /* SECDR-8, H1: heading change at most LB_DRIVE_TURN_RAD per write (entries 1.. are the vehicle's),
     * and the turn rate is smooth: no left-right flip-flop of large steps (the twerk). */
    setup(fix("drive-veh-scene")->b, fix("drive-veh-scene")->len);
    M.trace_id = LB_DN_VEH_HEADING;
    M.trace_arg = 2;
    steps(1);
    run_to_end(4000000);
    ok = M.trace_n == 64;
    {
        float prev = 0.0f;
        uint32_t flips = 0;
        for (i = 2; i < M.trace_n; i++) {
            float d = bits_f((uint32_t)M.trace_val[i]) - bits_f((uint32_t)M.trace_val[i - 1]);
            if (d > 3.14159265f) {
                d -= 6.2831853f;
            }
            if (d < -3.14159265f) {
                d += 6.2831853f;
            }
            ok &= d <= LB_DRIVE_TURN_RAD + 0.0001f && d >= -LB_DRIVE_TURN_RAD - 0.0001f;
            flips += (d > 0.05f && prev < -0.05f) || (d < -0.05f && prev > 0.05f);
            prev = d;
        }
        CHECK(ok && flips == 0u, "H1 (SECDR-8): the vehicle heading changes at most 0.15 rad per write, never flip-flopping");
    }
    /* The loop was driven: the vehicle stays near the route (mock physics). */
    CHECK(M.veh_pos[0] > 1000.0f && M.veh_pos[0] < 1120.0f && M.veh_pos[1] > -2040.0f && M.veh_pos[1] < -1940.0f, "S4b: the vehicle followed the loop route");
}

/* R21 S4b: stalls, stuck, fallback, jump, faults, stop paths. */
static void test_s4b_failures(void)
{
    uint64_t t0;
    uint32_t w0;
    int ok;
    /* SECDR-8: a 3 s stall in SETTLE: the controller restarts, no burst of writes. */
    ok = seat_confirmed("drive-veh-scene") && run_until(" SETTLE\n", 400000);
    steps(2000);
    w0 = M.vel_n;
    M.qpc += 3000000u;
    steps(1);
    t0 = M.qpc;
    while (running() && M.qpc < t0 + 199000u) {
        steps(1);
    }
    CHECK(ok && mock_log_count("STALL") == 1 && M.vel_n == w0, "S4b (SECDR-8): after a stall no write for 200 ms (no catch-up)");
    run_to_end(4000000);
    CHECK(lb_director_state() == LB_ST_DONE && mock_log_has(" DRIVE 0 0\n"), "S4b: the run after the stall completes clean");
    /* SECST-7: stuck for the first 20 s -> candidate 0 STUCK, the fallback driven, the window clean. */
    setup(fix("drive-veh-scene")->b, fix("drive-veh-scene")->len);
    M.veh_stuck = 1;
    steps(1);
    while (running() && M.spawn_calls == 0) {
        steps(1);
    }
    M.veh_stuck_until = M.spawn_qpc + 20000000u;
    run_to_end(4000000);
    CHECK(lb_director_state() == LB_ST_DONE && mock_log_has(" ROUTE 0 0 1\n") && mock_log_has(" ROUTE 0 1 0\n") && mock_log_has(" DRIVE 0 0\n") && mock_log_count("SKIP") == 0 && log_pos(" ROUTE 0 0 1\n") < log_pos(" MEASURE_OPEN\n") &&
              stop_unseat_delete(),
          "S4b (SECST-7): stuck in the warm drive -> ROUTE 0 0 1, the fallback route driven (ROUTE 0 1 0), the window clean");
    /* Stuck for good: both candidates blocked before the window -> SKIP ROUTE_BLOCKED, stop, unseat, delete, END. */
    setup(fix("drive-veh-scene")->b, fix("drive-veh-scene")->len);
    M.veh_stuck = 1;
    steps(1);
    run_to_end(4000000);
    CHECK(lb_director_state() == LB_ST_DONE && mock_log_has(" ROUTE 0 0 1\n") && mock_log_has(" ROUTE 0 1 1\n") && mock_log_has(" SKIP 0 ROUTE_BLOCKED\n") && !mock_log_has(" MEASURE_OPEN\n") && mock_log_has(" END\n") &&
              stop_unseat_delete() && log_pos(" SKIP 0 ROUTE_BLOCKED\n") < log_pos(" SCENE 0 TEARDOWN\n"),
          "S4b: every route blocked before the window -> SKIP ROUTE_BLOCKED, stop, unseat, delete, END");
    /* H2: stuck for good inside the window -> both candidates blocked, the window closed early (no SKIP,
     * excluded by its DRIVE bits), stop, unseat, delete; the player invincible from the seat to the teardown. */
    setup(fix("drive-veh-scene")->b, fix("drive-veh-scene")->len);
    M.trace_id = LB_DN_PLAYER_INVINCIBLE;
    M.trace_arg = 2;
    steps(1);
    ok = run_until(" MEASURE_OPEN\n", 4000000);
    t0 = M.qpc;
    M.veh_stuck = 1;
    M.veh_stuck_until = 0;
    run_to_end(4000000);
    CHECK(ok && lb_director_state() == LB_ST_DONE && mock_log_has(" ROUTE 0 0 1\n") && mock_log_has(" ROUTE 0 1 1\n") && mock_log_count("SKIP") == 0 &&
              mock_log_count("WINDOW") == 1 && log_pos(" MEASURE_OPEN\n") < log_pos(" ROUTE 0 0 1\n") && log_pos(" ROUTE 0 1 1\n") < log_pos(" MEASURE_CLOSE\n") &&
              log_pos(" MEASURE_CLOSE\n") < log_pos(" SCENE 0 TEARDOWN\n") && mock_log_has(" WINDOW 0 ") && stop_unseat_delete() && mock_log_has(" END\n"),
          "H2: stuck in the window -> both routes blocked, the window closed early, no SKIP, stop, unseat, delete, END");
    CHECK(mock_calls_of(LB_DN_PLAYER_INVINCIBLE) == 2 && M.trace_n == 2 && M.trace_val[0] == 1u && M.trace_val[1] == 0u && M.trace_qpc[0] < t0,
          "H2: SET_ENTITY_INVINCIBLE(player, 1) at the seat, (player, 0) once at the teardown");
    M.trace_id = 0;
    /* SECST-6: a wanted level in the warm drive -> WANTED on each candidate, then ROUTE_BLOCKED. */
    setup(fix("drive-veh-scene")->b, fix("drive-veh-scene")->len);
    M.wanted_level = 1;
    steps(1);
    run_to_end(4000000);
    CHECK(mock_log_has(" ROUTE 0 0 3\n") && mock_log_has(" ROUTE 0 1 3\n") && mock_log_has(" SKIP 0 ROUTE_BLOCKED\n") && stop_unseat_delete(), "S4b (SECST-6): a wanted level -> ROUTE ... 3 on each candidate, ROUTE_BLOCKED");
    /* SECDR-2: a forced move (jump) in the window: writes end, the window excluded; the stop cannot confirm -> no unseat, leftover, END. */
    ok = seat_confirmed("drive-veh-scene") && run_until(" MEASURE_OPEN\n", 4000000);
    steps(2000);
    M.veh_pos[0] += 500.0f;
    w0 = M.vel_n;
    run_to_end(4000000);
    CHECK(ok && mock_log_has(" ROUTE 0 0 2\n") && mock_log_has(" DRIVE 0 4\n") && M.vel_n <= w0 + 1u && mock_log_has(" SKIP 0 UNSEAT_FAILED\n") && mock_log_has(" SKIP 0 VEHICLE_LEFTOVER\n") && no_delete_native() &&
              mock_calls_of(LB_DN_UNSEAT) == 0 && mock_log_has(" END\n") && !mock_log_has("ROUTE_BLOCKED"),
          "S4b (SECDR-2, -7): a jump in the window -> ROUTE 0 0 2, DRIVE ROUTE bit, no unseat, no delete, leftover, END");
    /* SECDR-2/-7: every native reads zero in the warm drive: writes end; the stop never confirms -> no unseat, no delete. */
    ok = seat_confirmed("drive-veh-scene") && run_until(" SETTLE\n", 400000);
    steps(500);
    w0 = M.vel_n;
    M.all_zero = 1;
    run_to_end(4000000);
    CHECK(ok && M.vel_n == w0 && mock_calls_of(LB_DN_UNSEAT) == 0 && no_delete_native() && mock_log_has(" SKIP 0 UNSEAT_FAILED\n") && mock_log_has(" TEARDOWN 0 0\n") && mock_log_has(" END\n") && mock_log_has(" ROUTE 0 0 5\n"),
          "S4b (SECDR-2, -7): all-zero readbacks -> no write, no unseat, no delete; ROUTE 0 0 5, UNSEAT_FAILED, END");
    /* SECDR-7: a stop path in the window: stop, freeze, unseat, delete. */
    ok = seat_confirmed("drive-veh-scene") && run_until(" MEASURE_OPEN\n", 4000000);
    mock_name_remove(EVENT_W);
    run_to_end(400000);
    CHECK(ok && refused_with(LB_PLAN_E_HOST_LOST, " REFUSE HOST_LOST\n") && stop_unseat_delete() && mock_log_has(" ROUTE 0 0 0\n"), "S4b (SECDR-7): HOST_LOST in the window -> stop, freeze, unseat, one delete sequence");
    /* SECDR-2: the player leaves the vehicle in the window: writes end, DRIVE SEAT bit. */
    ok = seat_confirmed("drive-veh-scene") && run_until(" MEASURE_OPEN\n", 4000000);
    M.seated = 0;
    w0 = M.vel_n;
    run_to_end(4000000);
    CHECK(ok && M.vel_n == w0 && mock_log_has(" ROUTE 0 0 5\n") && (mock_log_has(" DRIVE 0 8\n")), "S4b (SECST-4): out of the vehicle in the window -> no more writes, DRIVE 0 8");
    /* A call-set mutation: the velocity native missing -> NATIVE_MISSING. */
    setup(fix("drive-veh")->b, fix("drive-veh")->len);
    M.missing_id = LB_DN_VEH_STOP;
    steps(1);
    CHECK(dormant_with("NATIVE_MISSING") && M.calls == 0, "S4b (SECDR-7): the stop native missing -> DORMANT NATIVE_MISSING");
    {
        lb_plan p;
        uint64_t set, drive = (1ull << LB_DNI_VEH_COORDS) | (1ull << LB_DNI_VEH_VELOCITY) | (1ull << LB_DNI_VEH_HEADING) | (1ull << LB_DNI_VEH_STOP) | (1ull << LB_DNI_VEH_FREEZE);
        set = lb_plan_decode(fix("drive-veh")->b, fix("drive-veh")->len, &p) == LB_PLAN_E_OK ? lb_call_set(&p) : 0;
        CHECK((set & drive) == drive, "S4b: a drive plan's call set has the drive set");
        set = lb_plan_decode(fix("seat-veh")->b, fix("seat-veh")->len, &p) == LB_PLAN_E_OK ? lb_call_set(&p) : drive;
        CHECK((set & drive) == 0, "S4b: a seat plan without route points has none");
    }
}

/* R21 S6: the route probe drives every candidate once and records each. */
static void test_s6_probe(const char *log_out)
{
    setup(fix("probe-veh-scene")->b, fix("probe-veh-scene")->len);
    steps(1);
    run_to_end(4000000);
    CHECK(lb_director_state() == LB_ST_DONE && mock_log_has(" ROUTE 0 0 0\n") && mock_log_has(" ROUTE 0 1 0\n") && log_pos(" ROUTE 0 0 0\n") < log_pos(" ROUTE 0 1 0\n") && mock_log_count("ROUTE") == 2 &&
              mock_log_has(" DRIVE 0 0\n") && stop_unseat_delete(),
          "S6: both probe routes reached (ROUTE 0 0 0, ROUTE 0 1 0), the window clean, stop/unseat/delete");
    CHECK(M.veh_vel[0] == 0.0f && M.veh_vel[1] == 0.0f, "S6: after the last route one zero velocity, then no writes");
    write_log(log_out);
    /* The first route blocked (stuck for 15 s): ROUTE 0 0 1, the second still probed. */
    setup(fix("probe-veh-scene")->b, fix("probe-veh-scene")->len);
    M.veh_stuck = 1;
    steps(1);
    while (running() && M.spawn_calls == 0) {
        steps(1);
    }
    M.veh_stuck_until = M.spawn_qpc + 15000000u;
    run_to_end(4000000);
    CHECK(mock_log_has(" ROUTE 0 0 1\n") && mock_log_has(" ROUTE 0 1 0\n") && mock_log_count("SKIP") == 0, "S6: a blocked route (ROUTE 0 0 1), the fallback still probed (ROUTE 0 1 0)");
}

/* D6 (run-6 review): the normal exit and the on-a-grade drive. */
static void test_d6_leave_and_grade(void)
{
    uint64_t hd_flat, vel_flat;
    /* The leave takes: out by TASK_LEAVE_ANY_VEHICLE (player, 0, 0), no unseat, no fallback placement, one delete. */
    setup(fix("drive-veh")->b, fix("drive-veh")->len);
    M.wanted_max_read = 2;
    steps(1);
    M.leave_takes = 1;
    run_to_end(4000000);
    CHECK(lb_director_state() == LB_ST_DONE && mock_log_has(" TEARDOWN 2 1\n") && mock_log_has(" END\n") && mock_calls_of(LB_DN_LEAVE) == 1 &&
              mock_calls_of(LB_DN_UNSEAT) == 0 && M.place_n == 0 && one_delete_seq() && mock_last_call_of(LB_DN_VEH_STOP) < mock_last_call_of(LB_DN_LEAVE),
          "D6: the stopped car, then the normal exit (one TASK_LEAVE_ANY_VEHICLE), no CLEAR_PED_TASKS_IMMEDIATELY, no placement, one delete");
    /* The leave never takes: one leave, then after the wait the unseat as before, one delete. */
    setup(fix("drive-veh")->b, fix("drive-veh")->len);
    M.wanted_max_read = 2;
    steps(1);
    run_to_end(4000000);
    CHECK(lb_director_state() == LB_ST_DONE && mock_log_has(" TEARDOWN 2 1\n") && mock_calls_of(LB_DN_LEAVE) == 1 && stop_unseat_delete() &&
              mock_last_call_of(LB_DN_LEAVE) < mock_last_call_of(LB_DN_UNSEAT),
          "D6: the leave does not take -> the unseat after the wait, then one delete");
    hd_flat = M.hd_n;
    vel_flat = M.vel_n;
    /* On a grade: far fewer heading writes (no refresh, a real turn only, at most every LB_DRIVE_SLOPE_HD_EVERY batches). */
    setup(fix("drive-veh")->b, fix("drive-veh")->len);
    M.wanted_max_read = 2;
    steps(1);
    M.leave_takes = 1;
    M.veh_grade = 0.2f;
    run_to_end(4000000);
    CHECK(lb_director_state() == LB_ST_DONE && mock_log_has(" TEARDOWN 2 1\n") && M.vel_n >= 100u && M.hd_n * LB_DRIVE_SLOPE_HD_EVERY <= M.vel_n + 2u * LB_DRIVE_SLOPE_HD_EVERY &&
              M.hd_n * vel_flat < hd_flat * M.vel_n,
          "D6: on a grade the heading writes drop (at most one per LB_DRIVE_SLOPE_HD_EVERY batches, fewer than flat) and the run completes");
    M.veh_grade = 0.0f;
    M.leave_takes = 0;
}

/* F7: QPC from the seat call to SCENE 0 CAMERA of a seat-veh-scene run (the
 * test's fall set up by mode: 0 none, 1 forever, 2 until 1.2 s after the
 * seat, 3 forever but the ground native ends it); -1 when it never came. */
static int64_t f7_seat_to_camera(int mode)
{
    setup(fix("seat-veh-scene")->b, fix("seat-veh-scene")->len);
    steps(1);
    if (mode != 0) {
        M.veh_fall = 5.0f;
        M.veh_fall_until = ~0ull;
        M.ground_takes = mode == 3;
    }
    while (running() && mock_calls_of(LB_DN_VEH_SEAT) == 0) {
        steps(1);
    }
    if (mode == 2) {
        M.veh_fall_until = M.seat_qpc + 1200000u;
    }
    if (!run_until(" SCENE 0 CAMERA\n", 4000000)) {
        return -1;
    }
    return (int64_t)(M.qpc - M.seat_qpc);
}

/* F7 (recording review: seated vehicles airborne at spawn): the ground
 * placement once after the confirmed seat, then the settle hold before the
 * camera and the window (z speed < 0.2 m/s for 0.5 s, at most 3 s). */
static void test_f7_vehicle_settle(void)
{
    int64_t d;
    int ok;
    /* At rest: one SET_VEHICLE_ON_GROUND_PROPERLY(vehicle, 0, 0, 0) after the seat, the camera 0.5 s later. */
    d = f7_seat_to_camera(0);
    CHECK(d >= 500000 && d < 700000 && M.ground_n == 1 && mock_calls_of(LB_DN_VEH_GROUND) == 1 && M.ground_args[0] == M.veh_cells[0] && M.ground_args[1] == M.veh_cells[1] &&
              M.ground_args[2] == 0u && M.ground_args[3] == 0u && M.ground_args[4] == 0u && M.ground_qpc > M.seat_qpc,
          "F7: one ground placement (vehicle, 0, 0, 0) after the seat, the camera after a 0.5 s still hold");
    run_to_end(4000000);
    CHECK(lb_director_state() == LB_ST_DONE && mock_log_has(" TEARDOWN 0 1\n") && mock_log_count("SKIP") == 0 && mock_calls_of(LB_DN_VEH_GROUND) == 1 && unseat_then_delete(),
          "F7: the settled run completes (TEARDOWN 0 1, no skip, one ground call, unseat then delete)");
    /* Falling for 1.2 s after the seat: the camera only once z is still for 0.5 s. */
    d = f7_seat_to_camera(2);
    CHECK(d >= 1700000 && d < 1950000, "F7: a vehicle still falling holds the camera until 0.5 s after it lands");
    run_to_end(4000000);
    CHECK(lb_director_state() == LB_ST_DONE && mock_log_has(" TEARDOWN 0 1\n") && mock_log_has(" MEASURE_OPEN\n"), "F7: after the hold the window runs");
    /* Never settles: the 3 s cap, then the scene goes on as before. */
    d = f7_seat_to_camera(1);
    CHECK(d >= 3000000 && d < 3100000, "F7: a vehicle that never settles: the camera at the 3 s cap");
    run_to_end(4000000);
    CHECK(lb_director_state() == LB_ST_DONE && mock_log_has(" TEARDOWN 0 1\n") && mock_log_count("SKIP") == 0, "F7: after the cap the run completes");
    /* The ground native takes: the fall ends at once, the camera after 0.5 s. */
    d = f7_seat_to_camera(3);
    CHECK(d >= 500000 && d < 700000 && M.ground_n == 1, "F7: the ground placement ends the fall, the camera after 0.5 s");
    /* HOST_LOST during the hold: no camera, the player unseated, the vehicle deleted. */
    setup(fix("seat-veh-scene")->b, fix("seat-veh-scene")->len);
    steps(1);
    M.veh_fall = 5.0f;
    M.veh_fall_until = ~0ull;
    while (running() && mock_calls_of(LB_DN_VEH_GROUND) == 0) {
        steps(1);
    }
    ok = running() && mock_calls_of(LB_DN_VEH_GROUND) == 1;
    mock_name_remove(EVENT_W);
    run_to_end(4000000);
    CHECK(ok && refused_with(LB_PLAN_E_HOST_LOST, " REFUSE HOST_LOST\n") && !mock_log_has(" CAMERA\n") && unseat_then_delete(), "F7: HOST_LOST in the hold -> REFUSE, no camera, unseat then delete");
    /* Every pose reads zero in the hold: the hold restarts each sample, the cap still ends it. */
    setup(fix("seat-veh-scene")->b, fix("seat-veh-scene")->len);
    steps(1);
    while (running() && mock_calls_of(LB_DN_VEH_GROUND) == 0) {
        steps(1);
    }
    M.veh_pos[0] = M.veh_pos[1] = M.veh_pos[2] = 0.0f;
    ok = run_until(" SCENE 0 CAMERA\n", 4000000);
    CHECK(ok && M.qpc - M.seat_qpc >= 3000000u && M.qpc - M.seat_qpc < 3100000u, "F7: a zero pose never counts as still; the camera at the 3 s cap");
    /* The call set: a seat plan has the ground native; a plan without a seat record has not. */
    {
        lb_plan p;
        uint64_t set, g = 1ull << LB_DNI_VEH_GROUND;
        set = lb_plan_decode(fix("seat-veh-scene")->b, fix("seat-veh-scene")->len, &p) == LB_PLAN_E_OK ? lb_call_set(&p) : 0;
        CHECK((set & g) == g, "F7: a seat plan's call set has veh_ground");
        set = lb_plan_decode(fix("smoke")->b, fix("smoke")->len, &p) == LB_PLAN_E_OK ? lb_call_set(&p) : g;
        CHECK((set & g) == 0, "F7: a plan without a seat record has no veh_ground");
    }
    /* The ground native missing from the game: the seat plan never arms. */
    setup(fix("seat-veh-scene")->b, fix("seat-veh-scene")->len);
    M.missing_id = LB_DN_VEH_GROUND;
    steps(1);
    CHECK(dormant_with("NATIVE_MISSING") && M.calls == 0, "F7: veh_ground missing -> DORMANT NATIVE_MISSING");
}

static void test_s4b(const char *log_out, const char *probe_out)
{
    test_s4b_drive_run(log_out);
    test_d6_leave_and_grade();
    test_f7_vehicle_settle();
    test_s4b_failures();
    test_s6_probe(probe_out);
}

/* ------------------------------------------------- N13 shoulder camera */

static uint64_t n13_bits(float f)
{
    uint32_t b;
    memcpy(&b, &f, 4);
    return b;
}

/* N13: the combat scene with the over-the-shoulder camera: the attach goes out
 * once at STAGE after CREATE_CAMERA with (camera, player lo, player hi, the
 * offset 0.8 right / 3.5 behind / 1.2 up, relative); the look-at once; the
 * weapon equip once in the window with (player lo, player hi, the pistol key,
 * equip true); the run completes. The attach before cam_create is refused
 * pre-arm (HANDLE_ORDER, the fixture loop). */
static void test_n13_shoulder(void)
{
    const uint64_t att = LB_NATIVES[LB_IDX_CAM_ATTACH].native_id, pt = LB_NATIVES[LB_IDX_CAM_POINT].native_id;
    const uint64_t wp = LB_NATIVES[LB_IDX_WEAPON].native_id, mk = LB_NATIVES[LB_IDX_CAM_CREATE].native_id;
    const uint64_t walk = LB_NATIVES[LB_IDX_WALK].native_id;
    uint64_t want_att[6], want_wp[4];
    uint32_t k;
    int ok = 1;
    for (k = 0; k < 6u; k++) {
        setup(fix("combat-cam")->b, fix("combat-cam")->len);
        want_att[0] = M.camera;
        want_att[1] = M.player;
        want_att[2] = M.player_hi;
        want_att[3] = n13_bits(0.8f) | (n13_bits(-3.5f) << 32);
        want_att[4] = n13_bits(1.2f);
        want_att[5] = 1u;
        M.trace_id = att;
        M.trace_arg = k;
        steps(1);
        run_to_end(4000000);
        ok &= lb_director_state() == LB_ST_DONE && lb_director_last_code() == 0 && M.trace_n == 1 && M.trace_val[0] == want_att[k];
    }
    CHECK(ok && mock_calls_of(att) == 1 && mock_calls_of(pt) == 1 && mock_calls_of(wp) == 1, "N13: the shoulder scene completes; one attach (camera, player, offset, relative), one look-at, one weapon equip");
    CHECK(mock_last_call_of(mk) < mock_last_call_of(att) && mock_last_call_of(att) < mock_last_call_of(walk) && mock_last_call_of(att) < mock_last_call_of(wp),
          "N13: the attach after CREATE_CAMERA at STAGE, before the window's walk and weapon");
    ok = 1;
    for (k = 0; k < 4u; k++) {
        setup(fix("combat-cam")->b, fix("combat-cam")->len);
        want_wp[0] = M.player;
        want_wp[1] = M.player_hi;
        want_wp[2] = 0x9B877501u;
        want_wp[3] = 1u;
        M.trace_id = wp;
        M.trace_arg = k;
        steps(1);
        run_to_end(4000000);
        ok &= lb_director_state() == LB_ST_DONE && lb_director_last_code() == 0 && M.trace_n == 1 && M.trace_val[0] == want_wp[k];
    }
    CHECK(ok, "N13: the weapon equip names the player and the pistol key, equip now");
}

/* ------------------------------------------------- G1/G3 combat scene */

/* G1/G3: the combat scene (a gunfire and a walk record): the walk undoes the
 * Director's freeze first; the bullet goes out with a zero owner and damage 0
 * while the player is off its line, and is skipped (no stop) while on it; an
 * explosion near the player is skipped, not FX_NEAR; one COMBAT line. */
static void test_g_combat(void)
{
    const uint64_t gun = LB_NATIVES[LB_IDX_GUNFIRE].native_id, walk = LB_NATIVES[LB_IDX_WALK].native_id;
    int ok;
    setup(fix("combat-scene")->b, fix("combat-scene")->len);
    M.trace_id = gun;
    M.trace_arg = 7;
    steps(1);
    run_to_end(4000000);
    CHECK(lb_director_state() == LB_ST_DONE && lb_director_last_code() == 0 && mock_calls_of(gun) == 1 && mock_calls_of(walk) == 1 && M.trace_n == 1 && M.trace_val[0] == 0u,
          "G1: the combat scene completes; one bullet with a zero owner cell, one walk leg");
    CHECK(mock_last_call_of(LB_DN_FREEZE) < mock_last_call_of(walk) && mock_log_has(" COMBAT 0 shots=1 shot_skips=0 "), "G3: the unfreeze before the walk; the COMBAT line counts the shot");
    /* The player on the bullet line before it is due: skipped, no stop. */
    {
        lb_plan p;
        lb_record r;
        uint32_t i;
        float a[3] = {0, 0, 0};
        if (lb_plan_decode(fix("combat-scene")->b, fix("combat-scene")->len, &p) == LB_PLAN_E_OK) {
            for (i = 0; i < p.count; i++) {
                lb_plan_record(&p, i, &r);
                if (r.index == LB_IDX_GUNFIRE) {
                    uint32_t b[3];
                    b[0] = (uint32_t)r.cells[2];
                    b[1] = (uint32_t)(r.cells[2] >> 32);
                    b[2] = (uint32_t)r.cells[3];
                    memcpy(&a[0], &b[0], 4);
                    memcpy(&a[1], &b[1], 4);
                    memcpy(&a[2], &b[2], 4);
                }
            }
        }
        setup(fix("combat-scene")->b, fix("combat-scene")->len);
        steps(1);
        ok = run_until(" MEASURE_OPEN\n", 4000000);
        M.coords_follow_teleport = 0;
        M.coords[0] = a[0] + 2.0f;
        M.coords[1] = a[1];
        M.coords[2] = a[2];
        run_to_end(4000000);
        CHECK(ok && lb_director_state() == LB_ST_DONE && lb_director_last_code() == 0 && mock_calls_of(gun) == 0 && mock_log_has(" COMBAT 0 shots=0 shot_skips=1 "), "G1: the player within 3 m of the bullet line -> the shot is skipped, the run goes on");
    }
    /* The player at an explosion point: every blast skipped, never FX_NEAR. */
    {
        lb_plan p;
        lb_record r;
        uint32_t i;
        float q[3] = {0, 0, 0};
        int found = 0;
        if (lb_plan_decode(fix("combat-scene")->b, fix("combat-scene")->len, &p) == LB_PLAN_E_OK) {
            for (i = 0; i < p.count && !found; i++) {
                lb_plan_record(&p, i, &r);
                if (r.budget == LB_BUDGET_EXPLOSION) {
                    uint32_t b[3];
                    b[0] = (uint32_t)r.cells[0];
                    b[1] = (uint32_t)(r.cells[0] >> 32);
                    b[2] = (uint32_t)r.cells[1];
                    memcpy(&q[0], &b[0], 4);
                    memcpy(&q[1], &b[1], 4);
                    memcpy(&q[2], &b[2], 4);
                    found = 1;
                }
            }
        }
        setup(fix("combat-scene")->b, fix("combat-scene")->len);
        steps(1);
        ok = run_until(" MEASURE_OPEN\n", 4000000);
        M.coords_follow_teleport = 0;
        M.coords[0] = q[0];
        M.coords[1] = q[1];
        M.coords[2] = q[2];
        run_to_end(4000000);
        CHECK(ok && found && lb_director_state() == LB_ST_DONE && !mock_log_has("FX_NEAR") && mock_log_has(" COMBAT 0 ") && strstr(M.log, " blast_skips=0 ") == NULL, "G1/G3: the player at a blast point -> the blasts are skipped, no FX_NEAR");
    }
}

/* ------------------------------------------------- R26 S8 crowd readback */

/* A crowd-count run (the populated world scene with the carrier): the mock's
 * item sets report crowd_peds / crowd_vehs; `mut` changes the mock first. */
static int crowd_run(const char *fx, void (*mut)(void))
{
    setup(fix(fx)->b, fix(fx)->len);
    M.crowd_peds = 3;
    M.crowd_vehs = 2;
    if (mut != NULL) {
        mut();
    }
    steps(1);
    run_to_end(4000000);
    return lb_director_state() == LB_ST_DONE && lb_director_last_code() == 0 && mock_log_count("REFUSE") == 0;
}

static void cm_cap(void) { M.crowd_peds = LB_CROWD_MAX + 1; }
static void cm_max(void) { M.crowd_peds = LB_CROWD_MAX; M.crowd_vehs = 0; }
static void cm_neg(void) { M.crowd_vehs = -1; }
static void cm_zero_set(void) { M.crowd_handle_set = 1; M.crowd_handle = 0; }
static void cm_neg_set(void) { M.crowd_handle_set = 1; M.crowd_handle = -7; }
static void cm_noret(void) { M.crowd_noret = 1; M.crowd_peds = 7; }

/* Every created set destroyed (none live at the end), only valid args seen. */
static int crowd_sets_clean(void) { return M.crowd_new == M.crowd_free && M.crowd_live == 0 && M.crowd_bad_arg == 0 && M.crowd_same_step == 0; }

static void test_crowd(void)
{
    long long n;
    uint32_t i;
    int ok, alt = 1;
    ok = crowd_run("crowd-count", NULL);
    n = log_kv(" CROWD 0 ", "samples");
    for (i = 0; i < M.crowd_near_n && i < sizeof M.crowd_types; i++) {
        alt &= M.crowd_types[i] == (i % 2u == 0u ? 1u : 2u);
    }
    CHECK(ok && mock_log_has(" CROWD 0 peds=3/3/3 vehicles=2/2/2 samples=") && n >= 5 && log_kv(" CROWD 0 ", "bad") == 0 && mock_log_count("CROWD") == 1 && log_pos(" WINDOW 0 ") < log_pos(" CROWD 0 "),
          "R26 S8: a crowd scene logs one CROWD line after WINDOW: min/median/max peds and vehicles, the samples, no bad one");
    CHECK(crowd_sets_clean() && n > 0 && M.crowd_new >= 2u * (uint32_t)n && M.crowd_new <= 2u * (uint32_t)n + 1u && alt,
          "R26 S8: every item set is destroyed in the step that made it; peds then vehicles, never in one step; 50 m around the player");
    CHECK(mock_calls_of(LB_DN_CROWD_SET_NEW) == M.crowd_new && mock_calls_of(LB_NATIVES[LB_IDX_CROWD].native_id) == M.crowd_near_n, "R26 S8: the carrier is never issued (every near call is a count)");
    /* The size cap: one over LB_CROWD_MAX drops the sample; exactly the cap is kept. */
    ok = crowd_run("crowd-count", cm_cap);
    CHECK(ok && mock_log_has(" CROWD 0 peds=0/0/0 vehicles=0/0/0 samples=0 bad=") && log_kv(" CROWD 0 ", "bad") > 0 && crowd_sets_clean() && M.crowd_new == M.crowd_near_n && M.crowd_new > 0,
          "R26 S8: a size over LB_CROWD_MAX drops the sample (no vehicles count after it); every set still destroyed");
    ok = crowd_run("crowd-count", cm_max);
    CHECK(ok && mock_log_has(" CROWD 0 peds=1024/1024/1024 vehicles=0/0/0 ") && log_kv(" CROWD 0 ", "bad") == 0 && crowd_sets_clean(), "R26 S8: a size of exactly LB_CROWD_MAX is kept");
    ok = crowd_run("crowd-count", cm_neg);
    CHECK(ok && mock_log_has(" CROWD 0 peds=0/0/0 vehicles=0/0/0 samples=0 bad=") && log_kv(" CROWD 0 ", "bad") > 0 && crowd_sets_clean(), "R26 S8: a negative size drops the sample; every set destroyed");
    /* A set handle <= 0: no fill, no size, no destroy (nothing was made). */
    ok = crowd_run("crowd-count", cm_zero_set);
    CHECK(ok && mock_calls_of(LB_DN_CROWD_SET_NEW) > 0 && mock_calls_of(LB_DN_CROWD_NEAR) == 0 && mock_calls_of(LB_DN_CROWD_SIZE) == 0 && mock_calls_of(LB_DN_CROWD_SET_FREE) == 0 && mock_log_has(" CROWD 0 peds=0/0/0 vehicles=0/0/0 samples=0 bad="),
          "R26 S8: a zero set handle is no count and nothing to destroy");
    ok = crowd_run("crowd-count", cm_neg_set);
    CHECK(ok && mock_calls_of(LB_DN_CROWD_NEAR) == 0 && mock_calls_of(LB_DN_CROWD_SET_FREE) == 0 && log_kv(" CROWD 0 ", "samples") == 0, "R26 S8: a negative set handle is no count and nothing to destroy");
    /* The size's return cell is zeroed by the Director (the hook leaves it untouched). */
    ok = crowd_run("crowd-count", cm_noret);
    CHECK(ok && mock_log_has(" CROWD 0 peds=0/0/0 vehicles=0/0/0 ") && !mock_log_has("peds=107") && crowd_sets_clean(), "R26 S8: the size readback starts from a zeroed cell (never the fill call's return)");
    /* The player outside the world domain: the cells fail their shape, no set is made. */
    setup(fix("crowd-count")->b, fix("crowd-count")->len);
    steps(1);
    ok = run_until(" MEASURE_OPEN\n", 4000000);
    M.coords_follow_teleport = 0;
    M.coords[0] = 1.0e7f;
    run_to_end(4000000);
    CHECK(ok && M.crowd_new == 0 && log_kv(" CROWD 0 ", "samples") == 0 && log_kv(" CROWD 0 ", "bad") > 0, "R26 S8: a position outside the world domain is no count (no set created)");
    /* A scene without the carrier: no crowd native, no CROWD line. */
    ok = crowd_run("world-crowd", NULL);
    CHECK(ok && mock_calls_of(LB_DN_CROWD_SET_NEW) == 0 && mock_calls_of(LB_DN_CROWD_NEAR) == 0 && mock_log_count("CROWD") == 0, "R26 S8: no crowd count without the carrier");
    /* Pre-arm: two carriers in a scene, or a timed one -> DORMANT INTERNAL, no native. */
    setup(fix("crowd-two")->b, fix("crowd-two")->len);
    steps(1);
    CHECK(dormant_with("INTERNAL") && M.calls == 0, "R26 S8: two crowd carriers in one scene -> INTERNAL");
    setup(fix("crowd-timed")->b, fix("crowd-timed")->len);
    steps(1);
    CHECK(dormant_with("INTERNAL") && M.calls == 0, "R26 S8: a timed crowd carrier -> INTERNAL");
    /* The drive scene (vs-drive compiles the carrier): counted while seated, every set destroyed. */
    ok = crowd_run("drive-veh-scene", NULL);
    CHECK(mock_log_has(" CROWD 0 peds=3/3/3 vehicles=2/2/2 ") && crowd_sets_clean(), "R26 S8: the vs-drive scene logs its CROWD line");
    (void)ok;
}

/* ------------------------------------------------- R21 S7 close explosions */

/* R21 S7: an explosion is issued only while the player is >= 25 m from its
 * point; closer (or a zero / non-finite reading): no explosion, REFUSE FX_NEAR,
 * the teardown runs (fire stop only if an fx native went out before). */
static void test_s7_fx_near(void)
{
    lb_plan p;
    lb_record r;
    uint32_t i;
    int found = 0, ok;
    const uint64_t ex = LB_NATIVES[LB_IDX_EXPLOSION].native_id;
    float q[3] = {0, 0, 0};
    if (lb_plan_decode(fix("fx-scene")->b, fix("fx-scene")->len, &p) == LB_PLAN_E_OK) {
        for (i = 0; i < p.count && !found; i++) {
            lb_plan_record(&p, i, &r);
            if (r.budget == LB_BUDGET_EXPLOSION) {
                uint32_t b[3];
                b[0] = (uint32_t)r.cells[0];
                b[1] = (uint32_t)(r.cells[0] >> 32);
                b[2] = (uint32_t)r.cells[1];
                memcpy(&q[0], &b[0], 4);
                memcpy(&q[1], &b[1], 4);
                memcpy(&q[2], &b[2], 4);
                found = 1;
            }
        }
    }
    /* The default fx scene runs: every explosion >= 25 m from the frozen player. */
    setup(fix("fx-scene")->b, fix("fx-scene")->len);
    M.trace_id = LB_DN_PLAYER_INVINCIBLE;
    M.trace_arg = 2;
    M.ex_watch = ex;
    steps(1);
    run_to_end(4000000);
    CHECK(found && lb_director_state() == LB_ST_DONE && mock_calls_of(ex) >= 1 && !mock_log_has("FX_NEAR"), "S7: the fx scene issues its explosions with the player at the carrier");
    /* R23 combat: the player invincible before the first fx native, restored once at the teardown, before the unfreeze. */
    CHECK(mock_calls_of(LB_DN_PLAYER_INVINCIBLE) == 2 && M.trace_n == 2 && M.trace_val[0] == 1u && M.trace_val[1] == 0u && M.trace_qpc[0] <= M.ex_first_qpc &&
              mock_last_call_of(LB_DN_PLAYER_INVINCIBLE) > mock_last_call_of(LB_DN_FIRE_STOP) && mock_last_call_of(LB_DN_PLAYER_INVINCIBLE) < mock_last_call_of(LB_DN_FREEZE),
          "R23 combat: SET_ENTITY_INVINCIBLE(player, 1) by the first explosion, (player, 0) once at the teardown after the fire stop, before the unfreeze");
    /* The player 10 m from the first point before it is due: no explosion, FX_NEAR. */
    setup(fix("fx-scene")->b, fix("fx-scene")->len);
    steps(1);
    ok = run_until(" MEASURE_OPEN\n", 4000000);
    M.coords_follow_teleport = 0;
    M.coords[0] = q[0] + 10.0f;
    M.coords[1] = q[1];
    M.coords[2] = q[2];
    run_to_end(4000000);
    CHECK(ok && refused_with(LB_D_FX_NEAR, " REFUSE FX_NEAR\n") && mock_calls_of(ex) == 0 && mock_log_count("TEARDOWN") == 1, "S7: the player within 25 m of a due explosion -> REFUSE FX_NEAR, 0 explosions, teardown");
    /* A zero player reading (a fault) also refuses. */
    setup(fix("fx-scene")->b, fix("fx-scene")->len);
    steps(1);
    ok = run_until(" MEASURE_OPEN\n", 4000000);
    M.coords_follow_teleport = 0;
    M.coords[0] = M.coords[1] = M.coords[2] = 0.0f;
    run_to_end(4000000);
    CHECK(ok && refused_with(LB_D_FX_NEAR, " REFUSE FX_NEAR\n") && mock_calls_of(ex) == 0, "S7: a zero player position -> FX_NEAR, no explosion");
    /* After the first explosion the player moves near the next point: the fire stop still runs. */
    setup(fix("fx-scene")->b, fix("fx-scene")->len);
    steps(1);
    ok = run_until(" MEASURE_OPEN\n", 4000000);
    while (running() && mock_calls_of(ex) == 0) {
        steps(1);
    }
    M.coords_follow_teleport = 0;
    M.coords[0] = q[0];
    M.coords[1] = q[1];
    M.coords[2] = q[2];
    run_to_end(4000000);
    CHECK(ok && refused_with(LB_D_FX_NEAR, " REFUSE FX_NEAR\n") && mock_calls_of(ex) == 1 && mock_calls_of(LB_DN_FIRE_STOP) >= 1, "S7: FX_NEAR after an explosion -> no more explosions, the fire stop in the teardown");
}

/* ------------------------------------------------- R21 player guard */

/* One world-sterile run with `set` applied once the window is open; the
 * PLAYER line text it should end with. */
static int guard_case(int which, const char *want)
{
    int ok;
    setup(fix("world-sterile")->b, fix("world-sterile")->len);
    steps(1);
    ok = run_until(" MEASURE_OPEN\n", 4000000);
    steps(1000); /* 2 s into the window: the open sample and one 1 Hz sample */
    switch (which) {
    case 1:
        M.player_dead = 1;
        break;
    case 2:
        M.player_health = 0;
        break;
    case 3:
        M.player_water = 1;
        break;
    case 4:
        M.coords_follow_teleport = 0;
        M.coords[2] -= 25.0f;
        break;
    case 5:
        M.player += 100;
        break;
    case 6:
        M.coords_follow_teleport = 0;
        M.coords[2] -= 15.0f;
        break;
    default:
        break;
    }
    run_to_end(4000000);
    return ok && lb_director_state() == LB_ST_DONE && mock_log_has(want) && mock_log_count("PLAYER") == 1;
}

static void test_guard(void)
{
    CHECK(guard_case(0, " PLAYER 0 0 z0=") && M.guard_calls >= 6, "guard: a clean window -> PLAYER 0 0 (checks at the open and at 1 Hz)");
    CHECK(log_pos(" WINDOW 0 ") < log_pos(" PLAYER 0 0 z0=") && log_pos(" PLAYER 0 0 z0=") < log_pos(" SCENE 0 TEARDOWN\n"), "guard: PLAYER after WINDOW, before the teardown");
    CHECK(guard_case(1, " PLAYER 0 1 z0="), "guard: IS_ENTITY_DEAD == 1 -> PLAYER_DEAD (1)");
    CHECK(guard_case(2, " PLAYER 0 2 z0="), "guard: health 0 -> PLAYER_HEALTH0 (2)");
    CHECK(guard_case(3, " PLAYER 0 4 z0="), "guard: in water -> PLAYER_WATER (4)");
    CHECK(guard_case(4, " PLAYER 0 8 z0="), "guard: a 25 m drop below the window-open z -> PLAYER_FALL (8)");
    CHECK(guard_case(5, " PLAYER 0 1 z0="), "guard: a changed player (death, respawn) -> PLAYER_DEAD, no native on the old handle");
    CHECK(guard_case(6, " PLAYER 0 0 z0="), "guard: a 15 m drop is under the 20 m fall bound");
    CHECK(mock_log_has(" drop=150\n"), "guard: the largest single-step drop (15 m = 150 dm) is logged");
    /* A plan without a teleport has no guard natives in its call set and no PLAYER line. */
    {
        lb_plan p;
        uint64_t set, g = (1ull << LB_DNI_PLAYER_DEAD) | (1ull << LB_DNI_PLAYER_HEALTH) | (1ull << LB_DNI_PLAYER_WATER);
        set = lb_plan_decode(fix("no-teleport")->b, fix("no-teleport")->len, &p) == LB_PLAN_E_OK ? lb_call_set(&p) : g;
        CHECK((set & g) == 0, "guard: no teleport -> no guard natives");
        set = lb_plan_decode(fix("world-sterile")->b, fix("world-sterile")->len, &p) == LB_PLAN_E_OK ? lb_call_set(&p) : 0;
        CHECK((set & g) == g, "guard: a teleport adds the three guard readbacks");
    }
}

static void test_mo3(const char *log_out)
{
    static uint8_t b[LB_PLAN_MAX_FILE];
    const uint64_t cap_id = LB_NATIVES[LB_IDX_DENSITY_CAP].native_id;
    uint64_t new_ids[9];
    uint64_t c0, c1, c2, k0, w0, s0;
    uint32_t n, i;
    int ok, k, same;
    long pt, pc, pclr;
    size_t len;
    dens_ids();
    new_ids[0] = LB_NATIVES[LB_IDX_DENSITY_RANDOM_VEHICLES].native_id;
    new_ids[1] = LB_NATIVES[LB_IDX_DENSITY_PARKED].native_id;
    new_ids[2] = LB_NATIVES[LB_IDX_DENSITY_SCENARIO].native_id;
    new_ids[3] = LB_NATIVES[LB_IDX_DENSITY_AMBIENT_PEDS].native_id;
    new_ids[4] = LB_NATIVES[LB_IDX_DENSITY_CAP].native_id;
    new_ids[5] = LB_DN_CLOCK_MINUTES;
    new_ids[6] = LB_DN_WEATHER_NEXT;
    new_ids[7] = LB_DN_WEATHER_CLEAR_PERSIST;
    new_ids[8] = LB_DN_DENSITY_CAP_RESTORE;

    /* SECMO3-1: nativeExists false for any new native -> DORMANT NATIVE_MISSING, 0 natives. */
    for (i = 0; i < 9; i++) {
        setup(fix("world")->b, fix("world")->len);
        M.missing_id = new_ids[i];
        steps(1);
        CHECK(dormant_with("NATIVE_MISSING") && M.calls == 0, "MO-3 (SECMO3-1): a new MO-3 native missing -> DORMANT NATIVE_MISSING");
    }
    setup(fix("world-noprobe")->b, fix("world-noprobe")->len);
    steps(1);
    CHECK(dormant_with("PROOF_TOO_LOW") && M.calls == 0, "MO-3 (SECMO3-1): a probe=0 sterile plan -> PROOF_TOO_LOW");

    /* SECMO3-4: a sterile static scene issues the six multipliers on every tick
     * from the end of STAGE through MEASURE_CLOSE (READY/SETTLE/MEASURE), and 0
     * after; SECMO3-5: SET_CLOCK_TIME / SET_WEATHER_TYPE exactly twice, never in
     * the window; the window-open readback right before MEASURE_OPEN. */
    ok = world_at("world-sterile", " SCENE 0 SETTLE\n");
    c0 = mock_calls_of(DENS_IDS[0]);
    same = 1;
    for (k = 1; k < 6; k++) {
        same &= mock_calls_of(DENS_IDS[k]) == c0;
    }
    CHECK(ok && c0 == 1 && same, "MO-3 (SECMO3-4): the first multipliers in the STAGE step, all six once");
    n = 0;
    while (running() && !mock_log_has(" SCENE 0 MEASURE_OPEN\n")) {
        steps(1);
        n++;
    }
    k0 = mock_calls_of(LB_NATIVES[LB_IDX_CLOCK].native_id);
    w0 = mock_calls_of(LB_NATIVES[LB_IDX_WEATHER].native_id);
    c1 = mock_calls_of(DENS_IDS[0]);
    CHECK(c1 - c0 == n && n > 28000u, "MO-3 (SECMO3-4): one ped multiplier per SETTLE tick");
    n = 0;
    while (running() && !mock_log_has(" SCENE 0 MEASURE_CLOSE\n")) {
        steps(1);
        n++;
    }
    c2 = mock_calls_of(DENS_IDS[0]);
    same = 1;
    for (k = 1; k < 6; k++) {
        same &= mock_calls_of(DENS_IDS[k]) == c2;
    }
    CHECK(c2 - c1 == n && same && n > 28000u, "MO-3 (SECMO3-4): all six multipliers on every MEASURE tick");
    CHECK(mock_calls_of(LB_NATIVES[LB_IDX_CLOCK].native_id) == k0 && mock_calls_of(LB_NATIVES[LB_IDX_WEATHER].native_id) == w0 && k0 == 2 && w0 == 2,
          "MO-3 (SECMO3-5): SET_CLOCK_TIME and SET_WEATHER_TYPE twice (PIN, SETTLE start), 0 in the window");
    s0 = dens_calls();
    run_to_end(400000);
    CHECK(lb_director_state() == LB_ST_DONE && dens_calls() == s0 && mock_log_has(" TEARDOWN 0 1\n"), "MO-3 (SECMO3-4): 0 multipliers after MEASURE_CLOSE (teardown)");
    CHECK(mock_log_has(" DENSITY 0 ticks=") && mock_log_has(" missed=0\n") && mock_log_count("DENSITY") == 1, "MO-3 (SECMO3-8): one DENSITY line, no missed frame");
    pt = log_pos(" SCENE 0 MEASURE_OPEN\n");
    CHECK(mock_log_count("READBACK") == 5 && pt > 0 && log_pos(" READBACK 0 weather 1\n") > 0 && mock_log_has(" READBACK 0 clock 1\n") && !mock_log_has("clock 0") && !mock_log_has("weather 0"),
          "MO-3 (SECMO3-8): clock and weather read back at PIN and at window open (and coords at ARRIVE), all 1");
    CHECK(mock_calls_of(LB_DN_WEATHER_CLEAR_PERSIST) == 1 && mock_last_call_of(LB_DN_WEATHER_CLEAR_PERSIST) > mock_last_call_of(LB_DN_CAM_DESTROY) &&
              mock_last_call_of(LB_DN_WEATHER_CLEAR_PERSIST) < mock_last_call_of(LB_DN_FREEZE) && mock_calls_of(cap_id) == 0,
          "MO-3 (SECMO3-7): CLEAR_WEATHER_TYPE_PERSIST once, after the camera teardown, before the unfreeze; no cap natives");
    CHECK(mock_calls_of(LB_DN_WEATHER_OVERRIDE_CLEAR) == 1 && mock_calls_of(LB_DN_WEATHER_UNFREEZE) == 1 && mock_calls_of(LB_DN_WIND_RESET) == 1 &&
              mock_calls_of(LB_DN_TIME_SCALE_RESET) == 1 && mock_calls_of(LB_DN_CLOCK_UNPAUSE) == 1 &&
              mock_last_call_of(LB_DN_WEATHER_OVERRIDE_CLEAR) > mock_last_call_of(LB_DN_CAM_DESTROY) &&
              mock_last_call_of(LB_DN_WEATHER_OVERRIDE_CLEAR) < mock_last_call_of(LB_DN_WEATHER_CLEAR_PERSIST) &&
              mock_last_call_of(LB_DN_WEATHER_CLEAR_PERSIST) < mock_last_call_of(LB_DN_WEATHER_UNFREEZE) &&
              mock_last_call_of(LB_DN_WEATHER_UNFREEZE) < mock_last_call_of(LB_DN_WIND_RESET) && mock_last_call_of(LB_DN_WIND_RESET) < mock_last_call_of(LB_DN_TIME_SCALE_RESET) &&
              mock_last_call_of(LB_DN_TIME_SCALE_RESET) < mock_last_call_of(LB_DN_CLOCK_UNPAUSE) && mock_last_call_of(LB_DN_CLOCK_UNPAUSE) < mock_last_call_of(LB_DN_FREEZE),
          "R23 find 3: the world restore once at the teardown (override, persist, unfreeze, wind, time scale, clock), before the player unfreeze");
    pclr = seq_pos(LB_NATIVES[LB_IDX_CLEAR_AREA].native_id, 0);
    CHECK(seq_count(LB_NATIVES[LB_IDX_CLEAR_AREA].native_id) == 1 && pclr > seq_pos(LB_NATIVES[LB_IDX_TELEPORT].native_id, 0) && pclr < seq_pos(DENS_IDS[0], 0) &&
              seq_pos(LB_DN_PLAYER_PED_ID, 1) > pclr && seq_pos(LB_DN_PLAYER_PED_ID, 1) < seq_pos(DENS_IDS[0], 0),
          "MO-3 (SECMO3-6 / -3 disposition): CLEAR_AREA once at STAGE, after the teleport, then PLAYER_PED_ID again, then the multipliers");
    CHECK(!log_has_float() && !mock_log_has("1010.") && !mock_log_has("2020."), "MO-3 (SECMO3-16): the world log has no float text and no coordinate");
    if (log_out) {
        char p[600];
        FILE *o;
        snprintf(p, sizeof p, "%s\\lbench-director.log", log_out);
        o = fopen(p, "wb");
        if (o) {
            fwrite(M.log, 1, M.log_len, o);
            fclose(o);
        }
    }

    /* SECMO3-6 / -7 / -9: the populated 3.0 scene: the cap once at STAGE (after the
     * teleport, never at PIN: the f_pin allow-list mutation fails here), the
     * multipliers at 3.0, the cap restored to 1.0 once at teardown, after the
     * camera teardown and before the unfreeze. */
    setup(fix("world-crowd")->b, fix("world-crowd")->len);
    M.trace_id = cap_id;
    M.trace_arg = 0;
    steps(1);
    run_to_end(400000);
    pc = seq_pos(cap_id, 0);
    CHECK(lb_director_state() == LB_ST_DONE && M.trace_n == 2 && M.trace_val[0] == b_of(3.0f) && M.trace_val[1] == b_of(1.0f) && pc > seq_pos(LB_NATIVES[LB_IDX_TELEPORT].native_id, 0) &&
              pc < seq_pos(DENS_IDS[0], 0) && mock_log_has(" TEARDOWN 0 1\n"),
          "MO-3 (SECMO3-6/-9): the cap 3.0 once at STAGE after the teleport, restored to 1.0 once");
    CHECK(mock_last_call_of(cap_id) > mock_last_call_of(LB_DN_WEATHER_CLEAR_PERSIST) && mock_last_call_of(cap_id) < mock_last_call_of(LB_DN_FREEZE) &&
              mock_last_call_of(LB_DN_WEATHER_CLEAR_PERSIST) > mock_last_call_of(LB_DN_CAM_DESTROY),
          "MO-3 (SECMO3-7): teardown order camera -> weather release -> cap restore -> unfreeze");
    CHECK(mock_calls_of(DENS_IDS[2]) == 0 && mock_calls_of(DENS_IDS[0]) == mock_calls_of(DENS_IDS[1]) && mock_calls_of(DENS_IDS[0]) > 50000u,
          "MO-3: a populated scene pins peds and vehicles every tick, not the reduction-only four");

    /* SECMO3-7: every stop path after the set releases once; before the set, none;
     * a multi-scene run releases once per scene (no double release). */
    ok = world_at("world-crowd", " SCENE 0 MEASURE_OPEN\n");
    steps(200);
    M.qpc += 10001000u;
    steps(1);
    CHECK(ok && refused_with(LB_D_THREAD_LOST, " REFUSE THREAD_LOST\n") && mock_calls_of(LB_DN_WEATHER_CLEAR_PERSIST) == 1 && mock_calls_of(cap_id) == 2 &&
              mock_log_has(" TEARDOWN 0 1\n"),
          "MO-3 (SECMO3-7): THREAD_LOST in a window -> one weather release, one cap restore");
    ok = world_at("world-crowd", " SCENE 0 STREAM\n");
    mock_name_remove(EVENT_W);
    run_to_end(2000);
    CHECK(ok && refused_with(LB_PLAN_E_HOST_LOST, " REFUSE HOST_LOST\n") && mock_calls_of(LB_DN_WEATHER_CLEAR_PERSIST) == 1 && mock_calls_of(cap_id) == 0,
          "MO-3 (SECMO3-7): HOST_LOST after PIN, before STAGE -> the weather release only (the cap was never set)");
    setup(fix("world-crowd")->b, fix("world-crowd")->len);
    steps(1);
    run_until(" GO\n", 400000);
    mock_name_remove(EVENT_W);
    run_to_end(2000);
    CHECK(refused_with(LB_PLAN_E_HOST_LOST, " REFUSE HOST_LOST\n") && mock_calls_of(LB_DN_WEATHER_CLEAR_PERSIST) == 0 && mock_calls_of(cap_id) == 0 && mock_calls_of(LB_DN_FREEZE) == 0,
          "MO-3 (SECMO3-7): a stop before PIN -> 0 releases");
    ok = world_at("world-crowd", " SCENE 0 SETTLE\n");
    M.wall = plan_expiry();
    run_to_end(2000);
    CHECK(ok && refused_with(LB_PLAN_E_PLAN_EXPIRED, " REFUSE PLAN_EXPIRED\n") && mock_calls_of(LB_DN_WEATHER_CLEAR_PERSIST) == 1 && mock_calls_of(cap_id) == 2,
          "MO-3 (SECMO3-7): PLAN_EXPIRED in SETTLE -> one weather release, one cap restore");
    setup(fix("world")->b, fix("world")->len);
    steps(1);
    run_to_end(800000);
    CHECK(lb_director_state() == LB_ST_DONE && mock_calls_of(LB_DN_WEATHER_CLEAR_PERSIST) == 4 && mock_calls_of(cap_id) == 2 && mock_log_count("DENSITY") == 2 && mock_log_count("TEARDOWN") == 4 &&
              !mock_log_has(" TEARDOWN 1 0\n"),
          "MO-3 (SECMO3-7): a four-scene world run releases the weather once per scene and the cap once");

    /* SECMO3-4 / SECMO-6: the event removed mid-SETTLE on a static sterile scene ->
     * HOST_LOST within one poll; the detecting step and every later step issue 0
     * multipliers. */
    ok = world_at("world-sterile", " SCENE 0 SETTLE\n");
    steps(100);
    mock_name_remove(EVENT_W);
    n = 0;
    s0 = dens_calls();
    while (running() && n < 2000u) {
        s0 = dens_calls();
        steps(1);
        n++;
    }
    c0 = dens_calls();
    steps(100);
    CHECK(ok && refused_with(LB_PLAN_E_HOST_LOST, " REFUSE HOST_LOST\n") && n <= 482u && c0 == s0 && dens_calls() == c0 && mock_calls_of(LB_DN_WEATHER_CLEAR_PERSIST) == 1,
          "MO-3 (SECMO3-4): event removed mid-SETTLE -> HOST_LOST within 1 poll, 0 multipliers in and after that step");

    /* SECMO3-5: a forced settle stall: still exactly 2 clock / weather sets (no
     * re-assert on the restart) and one CLEAR_AREA. */
    ok = world_at("world-sterile", " SCENE 0 SETTLE\n");
    steps(500);
    stall_us(5000000u);
    steps(1);
    run_to_end(400000);
    CHECK(ok && lb_director_state() == LB_ST_DONE && mock_log_has(" STALL 0 5000\n") && mock_calls_of(LB_NATIVES[LB_IDX_CLOCK].native_id) == 2 && mock_calls_of(LB_NATIVES[LB_IDX_WEATHER].native_id) == 2 &&
              mock_calls_of(LB_NATIVES[LB_IDX_CLEAR_AREA].native_id) == 1,
          "MO-3 (SECMO3-5): a settle stall restarts the settle, no third clock/weather set, one CLEAR_AREA");

    /* SECMO3-6: a one-shot record no phase names (a density record made every 0)
     * is never issued; the first window step stops the run with INTERNAL. */
    setup(fix("world-oneshot")->b, fix("world-oneshot")->len);
    steps(1);
    run_to_end(400000);
    CHECK(refused_with(LB_D_INTERNAL, " REFUSE INTERNAL\n") && mock_calls_of(DENS_IDS[3]) == 0 && mock_log_has(" SCENE 0 MEASURE_OPEN\n") && !mock_log_has(" SCENE 0 MEASURE_CLOSE\n") &&
              mock_calls_of(LB_DN_WEATHER_CLEAR_PERSIST) == 1,
          "MO-3 (SECMO3-6): a missed one-shot -> REFUSE INTERNAL at the first window step, never issued");

    /* SECMO3-3 disposition: a different player after CLEAR_AREA -> ZERO_HANDLE,
     * no multiplier, no FREEZE on either handle at teardown. */
    ok = world_at("world-sterile", " SCENE 0 TELEPORT\n");
    M.player = 8;
    run_to_end(400000);
    CHECK(ok && refused_with(LB_D_ZERO_HANDLE, " REFUSE ZERO_HANDLE\n") && mock_calls_of(LB_DN_FREEZE) == 1 && dens_calls() == 0 && mock_calls_of(LB_NATIVES[LB_IDX_CLEAR_AREA].native_id) == 1,
          "MO-3 (SECMO3-3): player changed after CLEAR_AREA -> REFUSE ZERO_HANDLE, only the first FREEZE, no unfreeze of a stale handle");

    /* SECMO3-14: a set that applies from the next step: the PIN readback (at the
     * next 1 Hz poll) still reads clock 1. */
    setup(fix("world-sterile")->b, fix("world-sterile")->len);
    M.clock_stale = 1;
    steps(1);
    run_until(" SCENE 0 SETTLE\n", 400000);
    CHECK(mock_log_has(" READBACK 0 clock 1\n") && !mock_log_has("clock 0") && log_pos(" READBACK 0 clock 1\n") > log_pos(" SCENE 0 STREAM\n"),
          "MO-3 (SECMO3-14): the PIN readback at the next poll reads the new clock");

    /* SECMO3-8 / -11 / -12: window-open readbacks: a wrong weather, a wrong hour,
     * drift within / over tolerance, the 23:5x wrap. */
    setup(fix("world-sterile")->b, fix("world-sterile")->len);
    steps(1);
    run_until(" SCENE 0 SETTLE\n", 400000);
    M.weather_next = 0x12345678u;
    run_until(" SCENE 0 MEASURE_OPEN\n", 400000);
    CHECK(mock_log_has(" READBACK 0 weather 0\n") && log_pos(" READBACK 0 weather 0\n") < log_pos(" SCENE 0 MEASURE_OPEN\n"), "MO-3 (SECMO3-11): a wrong weather at window open -> READBACK weather 0 before MEASURE_OPEN");
    CHECK(open_clock_verdict(fix("world-sterile")->b, fix("world-sterile")->len, 3, -1, "0"), "MO-3 (SECMO3-12): a wrong hour at window open -> clock 0");
    CHECK(open_clock_verdict(fix("world-sterile")->b, fix("world-sterile")->len, 12, 20, "1"), "MO-3 (SECMO3-12): 20 game minutes after 60 s -> within tolerance, clock 1");
    CHECK(open_clock_verdict(fix("world-sterile")->b, fix("world-sterile")->len, 12, 40, "0"), "MO-3 (SECMO3-12): 40 game minutes after 60 s -> over tolerance, clock 0");
    CHECK(open_clock_verdict(fix("world-sterile")->b, fix("world-sterile")->len, 11, 59, "1"), "MO-3 (SECMO3-12): one minute behind -> within the slack, clock 1");
    len = clock_variant(b, "world-sterile", 23, 59);
    CHECK(open_clock_verdict(b, len, 0, 10, "1"), "MO-3 (SECMO3-12): 23:59 -> 00:10 wraps within tolerance, clock 1");
    CHECK(open_clock_verdict(b, len, 1, 30, "0"), "MO-3 (SECMO3-12): 23:59 -> 01:30 over tolerance, clock 0");
}

/* ---------------------------------------------------------------- V1-5b.VS */

/* SECVS-1: lb_call_set of every fixture equals the Rust call set ("# callset" lines). */
static void test_vs_callset_parity(const char *path)
{
    size_t len;
    char *t = read_all(path, &len), *line, *save = NULL;
    int n = 0, bad = 0, i;
    if (!t) {
        CHECK(0, "VS: fixtures readable for the call-set parity");
        return;
    }
    for (line = strtok_s(t, "\r\n", &save); line; line = strtok_s(NULL, "\r\n", &save)) {
        char name[40];
        unsigned long long want;
        lb_plan p;
        if (sscanf(line, "# callset\t%39[^\t]\t%llx", name, &want) != 2) {
            continue;
        }
        for (i = 0; i < NFIX && strcmp(FIX[i].name, name) != 0; i++) {
        }
        if (i == NFIX || lb_plan_decode(FIX[i].b, FIX[i].len, &p) != LB_PLAN_E_OK || lb_call_set(&p) != (uint64_t)want) {
            printf("FAIL call set of %s\n", name);
            bad++;
        }
        n++;
    }
    free(t);
    /* S-GENERIC v2: the version-3 header refusal fixtures do not decode and carry no call set. */
    {
        int nd = 0;
        lb_plan q;
        for (i = 0; i < NFIX; i++) {
            nd += lb_plan_decode(FIX[i].b, FIX[i].len, &q) == LB_PLAN_E_OK;
        }
        CHECK(n == nd && nd >= NFIX - 10 && n >= 13 && bad == 0, "VS: C lb_call_set == Rust director_call_set for every fixture");
    }
}

/* Position of id in the mock image's deduplicated handler list. */
static int handler_pos(uint64_t id)
{
    uint64_t ids[128]; /* R23: 64 -> 128 (more Director natives; as mock_image_build) */
    int n = 0, k, seen;
    uint32_t i;
    for (i = 0; i < LB_NATIVE_COUNT + LB_DNATIVE_COUNT; i++) {
        uint64_t x = i < LB_NATIVE_COUNT ? LB_NATIVES[i].native_id : LB_DNATIVES[i - LB_NATIVE_COUNT].native_id;
        seen = 0;
        for (k = 0; k < n; k++) {
            seen |= ids[k] == x;
        }
        if (!seen && n < (int)(sizeof ids / sizeof ids[0])) {
            ids[n++] = x;
        }
    }
    for (k = 0; k < n; k++) {
        if (ids[k] == id) {
            return k;
        }
    }
    return -1;
}

/* A fixture armed with handler `id` changed in the mapped image. */
static void arm_detoured(const char *fx, uint64_t id)
{
    static uint8_t map3[PE_MAP_CAP];
    int k = handler_pos(id);
    setup(fix(fx)->b, fix(fx)->len);
    memcpy(map3, M.image_mapped, PE_MAP_CAP);
    if (k >= 0) {
        map3[0x1000 + (size_t)k * 0x40 + 0x11] ^= 0x01;
    }
    M.image_mapped = map3;
    steps(1);
}

/* Steps of 1.5 s (no STALL) until the run stops or `max_s` seconds pass. */
static void coarse(uint32_t max_s)
{
    uint64_t q0 = M.qpc;
    while (running() && M.qpc - q0 < (uint64_t)max_s * 1000000u) {
        M.qpc += 1500000u - 2083u;
        steps(1);
    }
}

/* ARRIVE with HAS_COLLISION decided per poll by `good(poll)`; returns the
 * number of HAS_COLLISION polls at READBACK 0 coords 1 (0: none). */
static uint32_t arrive_polls(int (*good)(uint32_t poll), int nan_poll)
{
    float nan;
    uint32_t bits = 0x7fc00000u, prev;
    float tgt[3];
    memcpy(&nan, &bits, 4);
    setup(fix("smoke")->b, fix("smoke")->len);
    M.calls_by_id_id = LB_DN_HAS_COLLISION;
    steps(1);
    if (!run_until(" SCENE 0 TELEPORT\n", 200000)) {
        return 0;
    }
    memcpy(tgt, M.coords, sizeof tgt);
    while (running() && !mock_log_has(" READBACK 0 coords")) {
        prev = (uint32_t)M.calls_by_id;
        M.has_collision = good(prev + 1) ? 1u : 0u;
        if ((int)prev + 1 == nan_poll) {
            M.coords[0] = nan;
        } else {
            memcpy(M.coords, tgt, sizeof tgt);
        }
        steps(1);
    }
    return mock_log_has(" READBACK 0 coords 1\n") ? (uint32_t)M.calls_by_id : 0u;
}
static int g_all(uint32_t p) { (void)p; return 1; }
static int g_miss3(uint32_t p) { return p != 3; }

static void test_vs(const char *fixtures)
{
    const fixture *sm = fix("smoke");
    const uint64_t tp = LB_NATIVES[LB_IDX_TELEPORT].native_id;
    uint64_t c0, q0, qa;
    uint32_t r0;
    int ok;
    long p;

    test_vs_callset_parity(fixtures);

    /* SECVS-3: the go wait. No go event: no native, no GO, no SCENE. */
    setup(sm->b, sm->len);
    mock_name_remove(GO_W);
    steps(1);
    steps(4800);
    CHECK(running() && M.calls == 0 && mock_log_count("GO") == 0 && !mock_log_has(" SCENE "), "VS: before the go event: no native, no GO, no SCENE");
    mock_name_add(GO_W);
    q0 = M.qpc;
    ok = run_until(" SCENE 0 GATE\n", 2000) && M.qpc - q0 <= 1000000u + 2083u;
    p = log_pos(" GO\n");
    CHECK(ok && p > log_pos(" ARMED ") && p < log_pos(" SCENE 0 GATE\n") && M.nseq > 0 && M.seq[0] == LB_DN_PLAYER_PED_ID, "VS: go event -> one GO within 1 s, before SCENE 0 GATE; the first native is at GATE");
    run_to_end(300000);
    CHECK(completed() && mock_log_count("GO") == 1, "VS: GO exactly once per run");
    /* 15 min since ARMED -> TIMEOUT, 0 natives (and still waiting at 899 s). */
    setup(sm->b, sm->len);
    mock_name_remove(GO_W);
    steps(1);
    qa = M.qpc;
    coarse(898);
    ok = running();
    coarse(10);
    CHECK(ok && refused_with(LB_D_TIMEOUT, " REFUSE TIMEOUT\n") && M.calls == 0 && M.qpc - qa >= (uint64_t)LB_GO_TIMEOUT_MS * 1000u && M.qpc - qa < (uint64_t)LB_GO_TIMEOUT_MS * 1000u + 3000000u && mock_log_count("GO") == 0,
          "VS: no go event for 15 min -> REFUSE TIMEOUT, 0 natives");
    /* Order at each poll: arm event, then expiry, then go. */
    setup(sm->b, sm->len);
    steps(1);
    mock_name_remove(EVENT_W);
    steps(2);
    CHECK(refused_with(LB_PLAN_E_HOST_LOST, " REFUSE HOST_LOST\n") && M.calls == 0 && mock_log_count("GO") == 0, "VS: arm event gone in the go wait (go present) -> HOST_LOST, 0 natives");
    setup(sm->b, sm->len);
    steps(1);
    M.wall = plan_expiry();
    steps(2);
    CHECK(refused_with(LB_PLAN_E_PLAN_EXPIRED, " REFUSE PLAN_EXPIRED\n") && M.calls == 0 && mock_log_count("GO") == 0, "VS: expiry in the go wait (go present) -> PLAN_EXPIRED, 0 natives");
    setup(sm->b, sm->len);
    mock_name_remove(GO_W);
    steps(1);
    coarse(30);
    mock_name_remove(EVENT_W);
    coarse(3);
    CHECK(refused_with(LB_PLAN_E_HOST_LOST, " REFUSE HOST_LOST\n") && M.calls == 0, "VS: arm event gone while waiting for go -> HOST_LOST, 0 natives");

    /* SECVS-1: the three natives are in the call set of a teleport plan. */
    {
        const uint64_t ids[3] = {LB_DN_FREEZE, LB_DN_REQUEST_COLLISION, LB_DN_HAS_COLLISION};
        int k;
        for (k = 0; k < 3; k++) {
            setup(sm->b, sm->len);
            M.missing_id = ids[k];
            steps(1);
            CHECK(dormant_with("NATIVE_MISSING") && M.calls == 0, "VS: nativeExists false for FREEZE / REQUEST_COLLISION / HAS_COLLISION -> NATIVE_MISSING, 0 natives");
            setup(fix("no-teleport")->b, fix("no-teleport")->len);
            M.missing_id = ids[k];
            steps(1);
            CHECK(running() && mock_log_count("ARMED") == 1, "VS: ... but a plan without teleport does not need them");
        }
    }
    arm_detoured("smoke", LB_DN_REQUEST_COLLISION);
    CHECK(handler_pos(LB_DN_REQUEST_COLLISION) >= 0 && dormant_with("FOREIGN_DETOUR") && M.calls == 0, "VS: REQUEST_COLLISION handler changed -> FOREIGN_DETOUR, 0 natives");
    arm_detoured("no-teleport", LB_DN_REQUEST_COLLISION);
    CHECK(running() && mock_log_count("ARMED") == 1, "VS: ... not scanned for a plan without teleport");
    setup(fix("smoke-noprobe")->b, fix("smoke-noprobe")->len);
    steps(1);
    CHECK(dormant_with("PROOF_TOO_LOW") && M.calls == 0, "VS: probe=0 teleport plan -> PROOF_TOO_LOW");
    /* SECVS-13 / BUILD-DECISION-1: two teleports in one scene never arm. */
    setup(fix("two-teleports")->b, fix("two-teleports")->len);
    steps(1);
    CHECK(dormant_with("INTERNAL") && M.calls == 0, "VS: two teleports in a scene -> DORMANT INTERNAL, 0 natives");

    /* SECVS-4/-5/-13: the order of one scene, the freeze pair, request args. */
    setup(sm->b, sm->len);
    M.trace_id = LB_DN_FREEZE;
    M.trace_arg = 2;
    M.cap_id = LB_DN_REQUEST_COLLISION;
    steps(1);
    ok = run_until(" SCENE 0 TELEPORT\n", 200000);
    ok = ok && M.cap_n == 2 && M.cap_args[0] == fix_cell(sm, 0, 2) && M.cap_args[1] == fix_cell(sm, 0, 3);
    CHECK(ok, "VS: REQUEST_COLLISION pushes the teleport's 2 target cells verbatim");
    r0 = M.cap_calls;
    CHECK(r0 >= LB_PRESTREAM_MS * 1000u / 2083u && M.trace_n == 1 && M.trace_val[0] == 1, "VS: >= 2 s of PRESTREAM requests, after FREEZE(player, true)");
    run_to_end(300000);
    p = seq_pos(tp, 0);
    CHECK(completed() && seq_pos(LB_DN_FREEZE, 0) >= 0 && seq_pos(LB_DN_FREEZE, 0) < seq_pos(LB_DN_REQUEST_COLLISION, 0) && seq_pos(LB_DN_REQUEST_COLLISION, 0) < p &&
              p < seq_pos(LB_DN_HAS_COLLISION, 0) && seq_pos(LB_DN_FREEZE, 0) > seq_pos(LB_DN_PLAYER_PED_ID, 0),
          "VS: PLAYER_PED_ID < FREEZE < REQUEST_COLLISION < TELEPORT < HAS_COLLISION");
    CHECK(M.trace_n == 4 && M.trace_val[0] == 1 && M.trace_val[1] == 0 && M.trace_val[2] == 1 && M.trace_val[3] == 0 && seq_count(LB_DN_FREEZE) == 4,
          "VS: two scenes -> FREEZE true/false twice, the unfreeze in each teardown");
    CHECK(log_pos(" SCENE 0 STREAM\n") < log_pos(" SCENE 0 TELEPORT\n") && log_pos(" SCENE 0 TELEPORT\n") < log_pos(" READBACK 0 coords 1\n") &&
              log_pos(" READBACK 0 coords 1\n") < log_pos(" SCENE 0 STAGE\n") && mock_log_count("SKIP") == 0 && mock_log_count("WINDOW") == 2,
          "VS: log order STREAM, TELEPORT, READBACK coords 1, STAGE; no SKIP");
    /* REQUEST_COLLISION count <= PRESTREAM + ARRIVE steps, none after the readback. */
    setup(sm->b, sm->len);
    M.calls_by_id_id = LB_DN_REQUEST_COLLISION;
    steps(1);
    ok = run_until(" SCENE 0 STREAM\n", 200000);
    {
        uint32_t n = 0;
        while (running() && !mock_log_has(" READBACK 0 coords")) {
            steps(1);
            n++;
        }
        c0 = M.calls_by_id;
        ok = ok && c0 <= n && c0 + 1 >= n && run_until(" SCENE 1 STREAM\n", 200000) && M.calls_by_id == c0;
    }
    CHECK(ok, "VS: one REQUEST_COLLISION per PRESTREAM/ARRIVE step, none after ARRIVE succeeds");

    /* ARRIVE: held 3 consecutive polls; any miss or NaN resets. */
    CHECK(arrive_polls(g_all, 0) == LB_ARRIVE_HOLD, "VS: ARRIVE succeeds on the 3rd consecutive good poll");
    CHECK(arrive_polls(g_miss3, 0) == 6, "VS: a false HAS_COLLISION on poll 3 resets the hold -> arrive at poll 6");
    CHECK(arrive_polls(g_all, 2) == 5, "VS: a NaN position on poll 2 resets the hold -> arrive at poll 5");
    {
        const uint64_t notone[3] = {0, 2, 0x100000000ull};
        int k;
        for (k = 0; k < 3; k++) {
            setup(sm->b, sm->len);
            M.has_collision = notone[k];
            steps(1);
            ok = run_until(" READBACK 0 coords", 300000);
            CHECK(ok && mock_log_has(" READBACK 0 coords 0\n") && mock_log_has(" SKIP 0 ANCHOR_UNREACHED\n"), "VS: HAS_COLLISION 0 / 2 / 1<<32 (near) -> never arrives, SKIP");
        }
        setup(sm->b, sm->len);
        M.has_collision = 0xFFFFFFFF00000001ull;
        steps(1);
        CHECK(run_until(" READBACK 0 coords", 300000) && mock_log_has(" READBACK 0 coords 1\n"), "VS: HAS_COLLISION low 32 bits == 1 -> loaded");
    }

    /* SKIP: after TELEPORT, before TEARDOWN, no window; unfreeze; next scene runs. */
    setup(sm->b, sm->len);
    M.trace_id = LB_DN_FREEZE;
    M.trace_arg = 2;
    steps(1);
    ok = run_until(" SCENE 0 TELEPORT\n", 200000);
    M.has_collision = 0;
    q0 = M.qpc;
    ok = ok && run_until(" SKIP 0", 300000) && M.qpc - q0 >= (uint64_t)LB_ARRIVE_CAP_MS * 1000u && M.qpc - q0 < (uint64_t)LB_ARRIVE_CAP_MS * 1000u + 1100000u;
    M.has_collision = 1;
    run_to_end(300000);
    p = log_pos(" SKIP 0 ANCHOR_UNREACHED\n");
    CHECK(ok && completed() && mock_log_count("SKIP") == 1 && p > log_pos(" SCENE 0 TELEPORT\n") && p > log_pos(" READBACK 0 coords 0\n") && p < log_pos(" SCENE 0 TEARDOWN\n") &&
              !mock_log_has(" SCENE 0 MEASURE_OPEN\n") && !mock_log_has(" SCENE 0 STAGE\n") && mock_log_count("WINDOW") == 1 && mock_log_has(" WINDOW 1 "),
          "VS: ARRIVE cap -> READBACK coords 0, SKIP 0 ANCHOR_UNREACHED, TEARDOWN; scene 1 measured");
    CHECK(M.trace_n == 4 && M.trace_val[1] == 0 && M.trace_val[3] == 0 && log_pos(" SCENE 1 GATE\n") > log_pos(" TEARDOWN 0 1\n"), "VS: the skipped scene is unfrozen in its teardown");

    /* SECVS-4/-5: stop paths after FREEZE unfreeze once; before it, none. */
    setup(sm->b, sm->len);
    steps(1);
    ok = run_until(" SCENE 0 TELEPORT\n", 200000);
    steps(10);
    M.cap_id = LB_DN_FREEZE;
    M.calls_by_id_id = LB_DN_REQUEST_COLLISION;
    mock_name_remove(EVENT_W);
    c0 = M.calls;
    steps(1);
    CHECK(ok && refused_with(LB_PLAN_E_HOST_LOST, " REFUSE HOST_LOST\n") && M.calls == c0 + 2 + WORLD_RESTORE_CALLS && unfroze_once() && M.calls_by_id == 0 && mock_calls_of(LB_DN_WEATHER_CLEAR_PERSIST) == 1,
          "VS: event removed in ARRIVE -> HOST_LOST that step, only FREEZE(false) (and MO-3's one weather release)");
    steps(100);
    CHECK(M.calls == c0 + 2 + WORLD_RESTORE_CALLS, "VS: ... and nothing after");
    setup(sm->b, sm->len);
    steps(1);
    ok = run_until(" SCENE 0 TELEPORT\n", 200000);
    M.cap_id = LB_DN_FREEZE;
    M.wall = plan_expiry();
    q0 = M.qpc;
    run_to_end(1000);
    CHECK(ok && refused_with(LB_PLAN_E_PLAN_EXPIRED, " REFUSE PLAN_EXPIRED\n") && M.qpc - q0 <= 1000000u + 2083u && unfroze_once() && !mock_log_has(" READBACK 0 coords"), "VS: expiry in ARRIVE -> PLAN_EXPIRED at the next 1 Hz poll, unfrozen once");
    setup(sm->b, sm->len);
    steps(1);
    ok = run_until(" SCENE 0 STREAM\n", 200000);
    M.cap_id = LB_DN_FREEZE;
    M.wall = plan_expiry();
    run_to_end(1000);
    CHECK(ok && refused_with(LB_PLAN_E_PLAN_EXPIRED, " REFUSE PLAN_EXPIRED\n") && unfroze_once() && seq_count(tp) == 0, "VS: expiry in PRESTREAM -> PLAN_EXPIRED, unfrozen once, no teleport");
    setup(sm->b, sm->len);
    M.player = 0;
    M.player_hi = 0;
    steps(1);
    run_to_end(1000);
    CHECK(lb_director_last_code() == LB_D_ZERO_HANDLE && seq_count(LB_DN_FREEZE) == 0, "VS: refusal before FREEZE -> 0 FREEZE");
    setup(fix("camera")->b, fix("camera")->len);
    M.camera = 0;
    M.trace_id = LB_DN_FREEZE;
    M.trace_arg = 2;
    steps(1);
    run_to_end(300000);
    CHECK(lb_director_last_code() == LB_D_ZERO_HANDLE && M.trace_n == 2 && M.trace_val[0] == 1 && M.trace_val[1] == 0 && mock_log_has(" TEARDOWN 0 1\n"), "VS: camera refusal after FREEZE -> exactly one FREEZE(false)");
    setup(sm->b, sm->len);
    steps(1);
    ok = run_until(" SCENE 0 MEASURE_OPEN\n", 300000);
    M.cap_id = LB_DN_FREEZE;
    steps(10);
    M.qpc += 10001000u;
    steps(1);
    CHECK(ok && refused_with(LB_D_THREAD_LOST, " REFUSE THREAD_LOST\n") && unfroze_once(), "VS: THREAD_LOST in a window -> unfrozen once");

    /* SECVS-13: no teleport -> no FREEZE, PRESTREAM or ARRIVE natives. */
    setup(fix("no-teleport")->b, fix("no-teleport")->len);
    steps(1);
    run_to_end(300000);
    CHECK(completed() && seq_count(LB_DN_FREEZE) == 0 && seq_count(LB_DN_REQUEST_COLLISION) == 0 && seq_count(LB_DN_HAS_COLLISION) == 0 && !mock_log_has(" READBACK 0 coords"),
          "VS: plan without teleport -> 0 FREEZE / REQUEST_COLLISION / HAS_COLLISION");
}

/* SECV15B1-11 (C twin of Rust v15b1_record_proof_binds_by_cell): plan.c is
 * compiled once more in this translation unit over a synthetic one-native
 * table whose args are v3 world (V3_XY, V3_Z) then enum list 0, with list 0
 * key 0 in_game and key 1 disputed. Its externals are renamed (syn_*) so they
 * do not clash with the real plan.c; the real tables above are untouched.
 * Everything below this point sees the synthetic LB_NATIVES/LB_LISTS. */
static const uint64_t SYN_KEYS[2] = {0x36a83d84ull, 0x30fdaf5cull};
static const uint8_t SYN_KEY_PROOFS[2] = {LB_PROOF_IN_GAME, LB_PROOF_DISPUTED};
static const char *const SYN_VALUES[2] = {"k-in-game", "k-disputed"};
static const lb_list_t SYN_LISTS[LB_LIST_COUNT] = {{"syn", 0, 2, SYN_VALUES, SYN_KEYS, SYN_KEY_PROOFS}};
/* FIX2 (N4 verifier, SECMO4-1): native 1 is a synthetic "fire" action (no
 * args), and the synthetic plan.c reads a mutable copy of the real
 * Director-internal table, so a test can mark FIRE_STOP disputed. */
static const lb_native_t SYN_NATIVES[3] = {
    {0, 0x15882a4ec477d569ull, LB_PROOF_IN_GAME, LB_BUDGET_NONE, 4, {{LB_ARG_V3_XY, 0, 0}, {LB_ARG_V3_Z, 0, 0}, {LB_ARG_ENUM, 0, 0}, {LB_ARG_I32, 0, 0}, {0, 0, 0}, {0, 0, 0}, {0, 0, 0}, {0, 0, 0}, {0, 0, 0}}, LB_RET_NONE, 0, "syn_v3_enum"},
    {1, 0xfbafc777947c9e81ull, LB_PROOF_IN_GAME, LB_BUDGET_FIRE, 0, {{0, 0, 0}, {0, 0, 0}, {0, 0, 0}, {0, 0, 0}, {0, 0, 0}, {0, 0, 0}, {0, 0, 0}, {0, 0, 0}, {0, 0, 0}}, LB_RET_NONE, 0, "fire"},
    /* R20 S3a: native 2 is a synthetic "spawn_vehicle" (no args), so a test can
     * mark a vehicle delete native disputed. */
    {2, 0x9db903cf05d701c5ull, LB_PROOF_IN_GAME, LB_BUDGET_SPAWN, 0, {{0, 0, 0}, {0, 0, 0}, {0, 0, 0}, {0, 0, 0}, {0, 0, 0}, {0, 0, 0}, {0, 0, 0}, {0, 0, 0}, {0, 0, 0}}, LB_RET_NONE, 0, "spawn_vehicle"},
};
static lb_dnative_t SYN_DNATIVES[LB_DNATIVE_COUNT];
static void syn_dnatives_reset(void) { memcpy(SYN_DNATIVES, LB_DNATIVES, sizeof SYN_DNATIVES); }
#undef LB_NATIVE_COUNT
#define LB_NATIVE_COUNT 3u
#define LB_NATIVES SYN_NATIVES
#define LB_LISTS SYN_LISTS
#define LB_DNATIVES SYN_DNATIVES
#define lb_code_name syn_lb_code_name
#define lb_plan_decode syn_lb_plan_decode
#define lb_plan_record syn_lb_plan_record
#define lb_check_cell syn_lb_check_cell
#define lb_parse_env_hex syn_lb_parse_env_hex
#define lb_check_env syn_lb_check_env
#define lb_budget_ok syn_lb_budget_ok
#define lb_plan_policy syn_lb_plan_policy
#define lb_call_set syn_lb_call_set
#define lb_rt_init syn_lb_rt_init
#define lb_rt_admit syn_lb_rt_admit
#define lb_rt_teardown_complete syn_lb_rt_teardown_complete
#define lb_path_header syn_lb_path_header
#define lb_settle_fields syn_lb_settle_fields
#define lb_stem_shape_ok syn_lb_stem_shape_ok
const char *lb_code_name(int code);
int lb_plan_decode(const uint8_t *b, size_t len, lb_plan *out);
void lb_plan_record(const lb_plan *p, uint32_t i, lb_record *r);
int lb_check_cell(const lb_arg_t *a, uint64_t cell);
int lb_parse_env_hex(const wchar_t *s, long len, uint8_t *out, size_t n);
int lb_check_env(const lb_plan *p, const lb_env *e);
int lb_budget_ok(const lb_plan *p);
int lb_plan_policy(const lb_plan *p);
uint64_t lb_call_set(const lb_plan *p);
void lb_rt_init(lb_rt_guard *g);
int lb_rt_admit(lb_rt_guard *g, uint8_t budget, uint32_t now_ms, uint32_t step_id);
void lb_rt_teardown_complete(lb_rt_guard *g);
int lb_path_header(uint64_t cell, uint8_t *interp, uint8_t *focus, uint16_t *count);
int lb_settle_fields(uint64_t cell, uint8_t *min_s, uint8_t *max_s);
int lb_stem_shape_ok(const char *s, size_t n);
#include "../plan.c"

static void syn_hexw(const uint8_t *b, size_t n, wchar_t *out)
{
    static const char hx[] = "0123456789abcdef";
    size_t i;
    for (i = 0; i < n; i++) {
        out[2 * i] = (wchar_t)hx[b[i] >> 4];
        out[2 * i + 1] = (wchar_t)hx[b[i] & 15];
    }
    out[2 * n] = 0;
}

/* One synthetic record (z = 0.0 in cell 1, enum key in cell 2) through the
 * synthetic record_proof and lb_check_env with an environment that passes
 * E1-E7. */
static void syn_proof_case(uint64_t key, uint8_t *proof, int *env_code)
{
    static uint8_t bytes[LB_PLAN_HEADER_SIZE + LB_PLAN_R];
    static const uint8_t mh[32] = {0};
    uint8_t digest[32];
    wchar_t sha[65], nonce[33];
    uint64_t cells[3];
    lb_plan p;
    lb_env e;
    lb_record r;
    uint32_t k, j;
    syn_dnatives_reset();
    memset(bytes, 0, sizeof bytes);
    cells[0] = (uint64_t)0x42c80000u | ((uint64_t)0x43480000u << 32); /* x 100.0, y 200.0 */
    cells[1] = 0; /* z 0.0: the cell an arg-index binding would read as the enum */
    cells[2] = key;
    for (k = 0; k < 3; k++) {
        for (j = 0; j < 8; j++) {
            bytes[LB_PLAN_HEADER_SIZE + LB_PLAN_RECORD_PREFIX + k * LB_PLAN_CELL_SIZE + j] = (uint8_t)(cells[k] >> (8 * j));
        }
    }
    memset(&p, 0, sizeof p);
    p.bytes = bytes;
    p.len = sizeof bytes;
    p.header_size = LB_PLAN_HEADER_SIZE;
    p.offline_asserted = 1;
    p.probe_enabled = 0;
    p.game_build_ts = 7;
    p.issued_at_ms = 100000;
    p.expiry_ms = 900000;
    for (j = 0; j < 16; j++) {
        p.nonce[j] = (uint8_t)(j + 1);
    }
    p.count = 1;
    syn_lb_plan_record(&p, 0, &r);
    *proof = record_proof(&r);
    lb_sha256(bytes, sizeof bytes, digest);
    syn_hexw(digest, 32, sha);
    syn_hexw(p.nonce, 16, nonce);
    memset(&e, 0, sizeof e);
    e.sha256_text = sha;
    e.sha256_len = 64;
    e.nonce_text = nonce;
    e.nonce_len = 32;
    e.event_exists = 1;
    e.now_ms = 200000;
    e.build_ts = 7;
    e.manifest_hash = mh;
    *env_code = syn_lb_check_env(&p, &e);
}

/* FIX2 (N4 verifier, SECMO4-1): the synthetic policy of a one-record plan
 * (native `index`, scene 0, probe on) with FIRE_STOP's proof set to `proof`. */
static int syn_fx_policy(uint16_t index, uint8_t proof, uint64_t *set)
{
    static uint8_t bytes[LB_PLAN_HEADER_SIZE + LB_PLAN_R];
    lb_plan p;
    memset(bytes, 0, sizeof bytes);
    bytes[LB_PLAN_HEADER_SIZE] = (uint8_t)index;
    bytes[LB_PLAN_HEADER_SIZE + 2] = (uint8_t)SYN_NATIVES[index].budget;
    memset(&p, 0, sizeof p);
    p.bytes = bytes;
    p.len = sizeof bytes;
    p.header_size = LB_PLAN_HEADER_SIZE;
    p.count = 1;
    p.probe_enabled = 1;
    syn_dnatives_reset();
    SYN_DNATIVES[LB_DNI_FIRE_STOP].proof = proof;
    *set = syn_lb_call_set(&p);
    return syn_lb_plan_policy(&p);
}

static void test_mo4_disputed_fire_stop(void)
{
    uint64_t set = 0;
    int code;
    code = syn_fx_policy(1, LB_DNATIVES[LB_DNI_FIRE_STOP].proof, &set);
    CHECK(code == LB_D_OK && (set >> LB_DNI_FIRE_STOP & 1u) && (set >> LB_DNI_FIRE_COUNT & 1u), "MO-4 (SECMO4-1): a fire record implies FIRE_STOP + FIRE_COUNT; real proofs pass (probe on)");
    code = syn_fx_policy(1, LB_PROOF_DISPUTED, &set);
    CHECK(code == LB_PLAN_E_PROOF_TOO_LOW, "MO-4 (SECMO4-1): a disputed FIRE_STOP refuses a fire plan PROOF_TOO_LOW");
    code = syn_fx_policy(0, LB_PROOF_DISPUTED, &set);
    CHECK(code == LB_D_OK && !(set >> LB_DNI_FIRE_STOP & 1u), "MO-4: a disputed FIRE_STOP does not touch a plan without fx");
    syn_dnatives_reset();
}

/* R20 S3a (SECST-3): the synthetic policy of a one-record spawn plan (native 2,
 * "spawn_vehicle", scene 0, probe on) with the vehicle native `dni` at `proof`. */
static int syn_spawn_policy(uint32_t dni, uint8_t proof, uint64_t *set)
{
    static uint8_t bytes[LB_PLAN_HEADER_SIZE + LB_PLAN_R];
    lb_plan p;
    memset(bytes, 0, sizeof bytes);
    bytes[LB_PLAN_HEADER_SIZE] = 2;
    bytes[LB_PLAN_HEADER_SIZE + 2] = (uint8_t)SYN_NATIVES[2].budget;
    memset(&p, 0, sizeof p);
    p.bytes = bytes;
    p.len = sizeof bytes;
    p.header_size = LB_PLAN_HEADER_SIZE;
    p.count = 1;
    p.probe_enabled = 1;
    syn_dnatives_reset();
    SYN_DNATIVES[dni].proof = proof;
    *set = syn_lb_call_set(&p);
    return syn_lb_plan_policy(&p);
}

static void test_s3a_disputed_delete(void)
{
    static const uint32_t dn[4] = {LB_DNI_VEH_MISSION, LB_DNI_VEH_EXISTS, LB_DNI_VEH_DELETE, LB_DNI_VEH_DELETE_ENTITY};
    uint64_t set = 0;
    uint32_t k;
    int code;
    code = syn_spawn_policy(LB_DNI_VEH_DELETE, LB_DNATIVES[LB_DNI_VEH_DELETE].proof, &set);
    CHECK(code == LB_D_OK && (set >> LB_DNI_VEH_DELETE & 1u) && (set >> LB_DNI_VEH_DELETE_ENTITY & 1u) && (set >> LB_DNI_VEH_EXISTS & 1u) && (set >> LB_DNI_VEH_MISSION & 1u),
          "S3a (SECST-3): a spawn record implies the four vehicle natives; real proofs pass (probe on)");
    for (k = 0; k < 4; k++) {
        code = syn_spawn_policy(dn[k], LB_PROOF_DISPUTED, &set);
        CHECK(code == LB_PLAN_E_PROOF_TOO_LOW, "S3a (SECST-3): a disputed vehicle delete/readback native refuses a spawn plan PROOF_TOO_LOW");
    }
    code = syn_fx_policy(0, LB_PROOF_DISPUTED, &set);
    CHECK(code == LB_D_OK && !(set >> LB_DNI_VEH_DELETE & 1u), "S3a: no vehicle native in a plan without a spawn");
    syn_dnatives_reset();
}

static void test_v15b1_synthetic_proof(void)
{
    uint8_t proof;
    int code;
    syn_proof_case(1, &proof, &code);
    CHECK(proof == LB_PROOF_DISPUTED && code == LB_PLAN_E_PROOF_TOO_LOW, "V15B1: synthetic v3 then disputed-key enum -> record_proof disputed, check_env PROOF_TOO_LOW (key read from its cell, not the arg index)");
    syn_proof_case(0, &proof, &code);
    CHECK(proof == LB_PROOF_IN_GAME && code == LB_PLAN_E_OK, "V15B1: synthetic control in_game key -> record_proof in_game, check_env OK");
}

/* ------------------------------------------------- OL1 one launch */

/* OL1 (ONE LAUNCH): the seated drive scene (scene 0) then a spawn scene with
 * two spawns (scene 1, the highest). The drive's teardown (stop, unseat,
 * delete) runs before scene 1; scene 1 starts with SCENE 1 RESET right after
 * its GATE, spawns its own two vehicles (counted from zero again), and each
 * vehicle gets its delete sequence. The policy refusals of the other chain
 * fixtures are checked by test_fixtures (expected SPAWN_SCENE). */
static void test_ol1_chain(const char *log_out)
{
    long td0, reset, gate1, pin1, open1, del_last;
    const char *g;
    setup(fix("chain-drive-combat")->b, fix("chain-drive-combat")->len);
    M.wanted_max_read = 2;
    steps(1);
    CHECK(running() && mock_log_count("ARMED") == 1 && M.calls == 0, "OL1: the drive-then-spawn chain arms (probe on)");
    run_to_end(8000000);
    CHECK(lb_director_state() == LB_ST_DONE && lb_director_last_code() == 0 && mock_log_has(" TEARDOWN 0 1\n") && mock_log_has(" TEARDOWN 1 1\n") && mock_log_has(" END\n") && mock_log_count("SKIP") == 0 && mock_log_count("REFUSE") == 0,
          "OL1: the chain completes (TEARDOWN 0 1, TEARDOWN 1 1, END, no skip, no refusal)");
    td0 = log_pos(" TEARDOWN 0 1\n");
    gate1 = log_pos(" SCENE 1 GATE\n");
    reset = log_pos(" SCENE 1 RESET\n");
    pin1 = log_pos(" SCENE 1 PIN\n");
    open1 = log_pos(" SCENE 1 MEASURE_OPEN\n");
    CHECK(td0 >= 0 && td0 < gate1 && gate1 < reset && reset < pin1 && pin1 < open1 && count_sub(M.log, " RESET\n") == 1, "OL1: SCENE 1 RESET once, after the drive's clean teardown, right after GATE 1, before PIN and the window");
    CHECK(!mock_log_has(" SCENE 0 RESET\n"), "OL1: no RESET before the first scene");
    CHECK(M.spawn_calls == 3 && M.gate_n == 3 && count_sub(M.log, " SCENE 0 SPAWN\n") == 1 && count_sub(M.log, " SCENE 1 SPAWN\n") == 1, "OL1: one spawn in the drive scene, two in scene 1 (each scene counts its own vehicles)");
    g = strstr(M.hook_log, "lbench-director: SPAWN_GATE 0\n");
    CHECK(g != NULL && strstr(g, "lbench-director: SPAWN_GATE 1\n") != NULL && count_sub(M.hook_log, "SPAWN_GATE 0\n") == 1 && count_sub(M.hook_log, "SPAWN_GATE 1\n") == 2, "OL1: one SPAWN_GATE 0, then two SPAWN_GATE 1");
    CHECK(mock_calls_of(LB_DN_VEH_SEAT) == 1 && mock_calls_of(LB_DN_UNSEAT) == 1 && M.stop_n == 1 && !M.seated, "OL1: one seat, one stop, one unseat (the drive scene only)");
    del_last = (long)mock_last_call_of(LB_DN_VEH_DELETE);
    /* The mock tracks the newest vehicle only (an older one reads as gone, no delete native). */
    CHECK(mock_calls_of(LB_DN_VEH_DELETE) == 2 && mock_calls_of(LB_DN_VEH_MISSION) == 2 && mock_calls_of(LB_DN_VEH_DELETE_ENTITY) == 0 && !M.veh_exists && M.del_bad == 0 && (uint64_t)del_last > M.spawn_at,
          "OL1: the drive's vehicle deleted in its own teardown, scene 1's vehicles in scene 1's, none left");
    CHECK(mock_last_call_of(LB_DN_UNSEAT) > mock_last_call_of(LB_DN_VEH_SEAT) && mock_last_call_of(LB_DN_UNSEAT) < M.spawn_at, "OL1: the drive's unseat before scene 1's spawns");
    CHECK(!log_has_float(), "OL1: no float in the Director log");
    write_log(log_out);
    if (log_out) {
        char p[512];
        FILE *f;
        snprintf(p, sizeof p, "%s\\ViceHook.log", log_out);
        f = fopen(p, "wb");
        if (f) {
            fputs("ViceHook 0.6.0 loaded\n", f);
            fwrite(M.hook_log, 1, M.hook_log_len, f);
            fclose(f);
        }
    }
    /* A HOST_LOST stop in the drive scene still tears it down once and never reaches scene 1. */
    setup(fix("chain-drive-combat")->b, fix("chain-drive-combat")->len);
    steps(1);
    if (run_until(" SCENE 0 MEASURE_OPEN\n", 4000000) && running()) {
        mock_name_remove(EVENT_W);
    }
    run_to_end(8000000);
    CHECK(lb_director_state() == LB_ST_DORMANT && mock_log_has(" REFUSE HOST_LOST\n") && !mock_log_has(" SCENE 1 GATE\n") && mock_calls_of(LB_DN_UNSEAT) == 1 && M.spawn_calls == 1 && !M.veh_exists,
          "OL1: HOST_LOST in the drive scene: stop, unseat, delete; scene 1 never starts");
}

/* ------------------------------------------------- OL2 several drives */

/* OL2 (every launcher test in one launch): k seated drive scenes (scenes 0..k-1)
 * then a spawn scene with two spawns (scene k, the highest), the chain-drive-
 * drive-combat (k = 2) and chain-seat-four (k = 4) fixtures. Every drive gets the
 * teardown OL1's single drive gets (stop, unseat, delete, wanted restore) before
 * the next scene, which starts with SCENE <s> RESET right after its GATE; each
 * scene counts its own vehicles. 1 when every check held. */
/* OL2: one check of ol2_chain_run; a miss prints its line (diagnostics). */
static int ol2_ok(int cond, int line)
{
    if (!cond) {
        printf("OL2 detail: check at line %d missed\n", line);
    }
    return cond != 0;
}

static int ol2_chain_run(const char *name, int k, const char *log_out)
{
    int s, ok = 1;
    char a[64], b[64], c[64], d[64];
    setup(fix(name)->b, fix(name)->len);
    M.wanted_max_read = 2;
    steps(1);
    ok &= ol2_ok(running() && mock_log_count("ARMED") == 1 && M.calls == 0, __LINE__);
    run_to_end(16000000);
    ok &= ol2_ok(lb_director_state() == LB_ST_DONE && lb_director_last_code() == 0 && mock_log_has(" END\n") && mock_log_count("SKIP") == 0 && mock_log_count("REFUSE") == 0, __LINE__);
    for (s = 0; s <= k; s++) {
        snprintf(a, sizeof a, " TEARDOWN %d 1\n", s);
        snprintf(b, sizeof b, " SCENE %d SPAWN\n", s);
        snprintf(c, sizeof c, "lbench-director: SPAWN_GATE %d\n", s);
        ok &= ol2_ok(mock_log_has(a) && count_sub(M.log, b) == 1 && count_sub(M.hook_log, c) == (s < k ? 1 : 2), __LINE__);
    }
    for (s = 1; s <= k; s++) {
        long td, gate, reset, pin, open;
        snprintf(a, sizeof a, " TEARDOWN %d 1\n", s - 1);
        snprintf(b, sizeof b, " SCENE %d GATE\n", s);
        snprintf(c, sizeof c, " SCENE %d RESET\n", s);
        snprintf(d, sizeof d, " SCENE %d PIN\n", s);
        td = log_pos(a);
        gate = log_pos(b);
        reset = log_pos(c);
        pin = log_pos(d);
        snprintf(d, sizeof d, " SCENE %d MEASURE_OPEN\n", s);
        open = log_pos(d);
        ok &= ol2_ok(td >= 0 && td < gate && gate < reset && reset < pin && pin < open && count_sub(M.log, c) == 1, __LINE__);
    }
    ok &= ol2_ok(!mock_log_has(" SCENE 0 RESET\n") && count_sub(M.log, " RESET\n") == k, __LINE__);
    /* Each drive seated, stopped and unseated once; the player out at the end. */
    ok &= ol2_ok(mock_calls_of(LB_DN_VEH_SEAT) == (uint64_t)k && mock_calls_of(LB_DN_UNSEAT) == (uint64_t)k && M.stop_n == (uint32_t)k && !M.seated, __LINE__);
    ok &= ol2_ok(count_sub(M.log, " SEAT\n") == k, __LINE__);
    /* The wanted cap read and restored once per scene with a wanted record
     * (every drive and the spawn scene; the read is in the call set of a plan
     * with a seat). */
    /* SET_MAX_WANTED_LEVEL is both the plan's set and the restore native: one
     * set and one restore per such scene. */
    ok &= ol2_ok(mock_calls_of(LB_DN_WANTED_GET_MAX) == (uint64_t)(k + 1) && mock_calls_of(LB_DN_WANTED_RESTORE) == (uint64_t)(2 * (k + 1)), __LINE__);
    /* The mock tracks the newest vehicle only (an older one reads as gone): one
     * delete per drive scene, one for the last scene; none left, none bad. */
    ok &= ol2_ok(M.spawn_calls == (uint32_t)(k + 2) && mock_calls_of(LB_DN_VEH_DELETE) == (uint64_t)(k + 1) && mock_calls_of(LB_DN_VEH_MISSION) == (uint64_t)(k + 1) && !M.veh_exists && M.del_bad == 0, __LINE__);
    ok &= ol2_ok(mock_last_call_of(LB_DN_UNSEAT) < M.spawn_at && !log_has_float(), __LINE__);
    write_log(log_out);
    if (log_out) {
        char p[512];
        FILE *f;
        snprintf(p, sizeof p, "%s\\ViceHook.log", log_out);
        f = fopen(p, "wb");
        if (f) {
            fputs("ViceHook 0.6.0 loaded\n", f);
            fwrite(M.hook_log, 1, M.hook_log_len, f);
            fclose(f);
        }
    }
    return ok;
}

static void test_ol2_drives(const char *log_out)
{
    CHECK(ol2_chain_run("chain-drive-drive-combat", 2, log_out), "OL2: two drives then the spawn scene: each drive's own teardown, SCENE 1 RESET and SCENE 2 RESET once each after the clean teardown before them, one seat/stop/unseat/delete per drive, no leftover");
    CHECK(ol2_chain_run("chain-seat-four", 4, NULL), "OL2: four drives (LB_PLAN_MAX_SEATS) then the spawn scene: four resets, four seats, stops, unseats and deletes, no leftover");
    /* A HOST_LOST stop in the second drive tears it down once (stop, unseat,
     * delete) and never reaches scene 2. */
    setup(fix("chain-drive-drive-combat")->b, fix("chain-drive-drive-combat")->len);
    steps(1);
    if (run_until(" SCENE 1 MEASURE_OPEN\n", 8000000) && running()) {
        mock_name_remove(EVENT_W);
    }
    run_to_end(8000000);
    CHECK(lb_director_state() == LB_ST_DORMANT && mock_log_has(" REFUSE HOST_LOST\n") && mock_log_has(" SCENE 1 RESET\n") && !mock_log_has(" SCENE 2 GATE\n") && mock_calls_of(LB_DN_UNSEAT) == 2 && M.stop_n == 2 && M.spawn_calls == 2 && !M.veh_exists && !M.seated,
          "OL2: HOST_LOST in the second drive: stop, unseat, delete; scene 2 never starts");
    /* The run-time seat cap: with LB_PLAN_MAX_SEATS seats already counted after
     * the first drive, the second drive's seat is refused (INTERNAL) before any
     * seat native, and its vehicle is deleted in the stop's teardown. */
    setup(fix("chain-drive-drive-combat")->b, fix("chain-drive-drive-combat")->len);
    steps(1);
    lb_director_test_set_seats(LB_PLAN_MAX_SEATS - 1u);
    run_to_end(8000000);
    CHECK(lb_director_state() == LB_ST_DORMANT && mock_log_has(" REFUSE INTERNAL\n") && mock_log_has(" SCENE 1 SPAWN\n") && count_sub(M.log, " SEAT\n") == 1 && mock_calls_of(LB_DN_VEH_SEAT) == 1 && mock_calls_of(LB_DN_UNSEAT) == 1 && !M.veh_exists && !M.seated && !mock_log_has(" SCENE 2 GATE\n"),
          "OL2: a seat over LB_PLAN_MAX_SEATS at run time -> INTERNAL, no seat native, the scene's vehicle deleted, no later scene");
}

/* ---------------------------------------------------------------- 0.1.1 clamp_ms */

/* 1 when the `prefix` WINDOW line ends in " qpc0_ms=<u> clamp_ms=<u>\n". */
static int window_ends_with_clamp(const char *prefix)
{
    const char *p = strstr(M.log, prefix), *e, *q, *c;
    if (p == NULL || (e = strchr(p, '\n')) == NULL) {
        return 0;
    }
    q = strstr(p, " qpc0_ms=");
    c = strstr(p, " clamp_ms=");
    if (q == NULL || c == NULL || q > c || c > e) {
        return 0;
    }
    for (c += 10; c < e; c++) {
        if (*c < '0' || *c > '9') {
            return 0;
        }
    }
    return 1;
}

/* A smoke run with the given step gaps (us) right after 10 steps of scene 0's
 * window, run to the end; 1 when it completed. */
static int clamp_run(const uint64_t *gaps, int n)
{
    int i, ok = smoke_at(" SCENE 0 MEASURE_OPEN\n");
    steps(10);
    for (i = 0; i < n; i++) {
        stall_us(gaps[i]);
        steps(1);
    }
    ok = ok && running();
    run_to_end(400000);
    return ok && completed();
}

static void test_clamp(void)
{
    const uint64_t cap = LB_FRAME_CAP_US, max = (uint64_t)LB_CLAMP_MAX_MS * 1000u;
    uint64_t c = 0, six[6] = {435000u, 435000u, 435000u, 435000u, 435000u, 435000u}, edge[3] = {66667u, 66668u, 67665u};
    uint64_t gap = 2083u;
    int i;
    /* The accumulation edges (one clamp_add each; window open at 1 s). */
    CHECK(lb_director_test_clamp(1000000u, 0, 1000000u, 1000000u + cap) == 0, "clamp: a gap at the cap adds nothing");
    CHECK(lb_director_test_clamp(1000000u, 0, 1000000u, 1000000u + cap + 1u) == 1, "clamp: a gap 1 us over the cap adds 1 us");
    CHECK(lb_director_test_clamp(1000000u, 0, 1000000u, 1000000u + gap) == 0, "clamp: a short frame adds nothing");
    CHECK(lb_director_test_clamp(1000000u, 7u, 1000000u, 1000000u) == 7u && lb_director_test_clamp(1000000u, 7u, 1000000u, 999999u) == 7u, "clamp: no time or a backwards QPC adds nothing");
    CHECK(lb_director_test_clamp(1000000u, 0, 600000u, 1000000u + 100000u) == 100000u - cap, "clamp: the first gap counts from MEASURE_OPEN, not the step before it");
    CHECK(lb_director_test_clamp(1000000u, 0, 0, 1000000u + cap) == 0, "clamp: a long gap that is mostly before MEASURE_OPEN adds nothing");
    CHECK(lb_director_test_clamp(1000000u, 0, 1000000u, 1000000u + (uint64_t)LB_LOST_WINDOW_MS * 1000u) == (uint64_t)LB_LOST_WINDOW_MS * 1000u - cap, "clamp: the longest in-window gap adds its excess");
    /* Many long frames: exact below the saturation, then saturated (never wraps). */
    for (i = 0; i < 1000; i++) {
        c = lb_director_test_clamp(1000000u, c, 1000000u, 1000000u + 435000u);
    }
    CHECK(c == 1000u * (435000u - cap), "clamp: 1000 frames of 435 ms add 1000 x 368333 us");
    for (i = 0; i < 1000; i++) {
        c = lb_director_test_clamp(1000000u, c, 1000000u, 1000000u + 435000u);
    }
    CHECK(c == max, "clamp: 2000 frames of 435 ms saturate at LB_CLAMP_MAX_MS");
    CHECK(lb_director_test_clamp(1000000u, max, 1000000u, 1000000u + 435000u) == max && lb_director_test_clamp(1000000u, max - 10u, 1000000u, 1000000u + 435000u) == max,
          "clamp: at or just under the saturation it stays at LB_CLAMP_MAX_MS");
    CHECK(lb_director_test_clamp(1000000u, 0, 1000000u, UINT64_MAX) == max, "clamp: an absurd gap saturates (no overflow)");
    /* Full runs (mock steps are 2083 us; the mock game timer follows QPC). */
    CHECK(clamp_run(NULL, 0) && log_kv(" WINDOW 0 ", "clamp_ms") == 0 && log_kv(" WINDOW 1 ", "clamp_ms") == 0, "clamp: short frames only -> clamp_ms=0 in both windows");
    CHECK(window_ends_with_clamp(" WINDOW 0 ") && window_ends_with_clamp(" WINDOW 1 "), "clamp: WINDOW ends in qpc0_ms then clamp_ms");
    CHECK(clamp_run(six, 6) && log_kv(" WINDOW 0 ", "clamp_ms") == (long long)(6u * (435000u - cap) / 1000u) && log_kv(" WINDOW 1 ", "clamp_ms") == 0,
          "clamp: six 435 ms frames in window 0 -> clamp_ms=2209, window 1 untouched");
    CHECK(log_kv(" WINDOW 0 ", "clamp_ms") < log_kv(" WINDOW 0 ", "qpc_ms") && log_kv(" WINDOW 0 ", "qpc_ms") >= 60000, "clamp: clamp_ms stays under the window's qpc_ms");
    CHECK(clamp_run(edge, 3) && log_kv(" WINDOW 0 ", "clamp_ms") == 0, "clamp: gaps of 66667, 66668 and 67665 us -> 999 us in all, clamp_ms=0 (rounded down)");
}

int main(int argc, char **argv)
{
    if (argc < 7) {
        printf("usage: director_tests <fixtures.txt> <env-cases> <corpus dir> <v15b1-cases> <motion-cases> <motion-poses> [<log out dir> [<stall log out dir> [<motion log out dir> [<world log out dir>]]]]\n");
        return 2;
    }
    load_fixtures(argv[1]);
    CHECK(NFIX >= 9, "fixtures loaded");
    test_sha256();
    test_a5_canon();
    test_fixtures();
    test_no_plan();
    test_env_and_identity();
    test_structure();
    test_smoke_run(argc > 7 ? argv[7] : NULL);
    test_handles_and_host();
    test_single_arm();
    test_rt_guard();
    test_images();
    test_fix6_select();
    test_fix6_match();
    test_family_stem();
    test_log_cap();
    test_fix8(argc > 8 ? argv[8] : NULL);
    test_clamp();
    test_v15b1();
    test_vs(argv[1]);
    test_v15b1_synthetic_proof();
    test_mo4_disputed_fire_stop();
    test_v15b1_cases(argv[4]);
    test_motion_cases(argv[5]);
    test_motion_arm();
    test_mo1b(argv[6], argc > 9 ? argv[9] : NULL);
    test_mo3(argc > 10 ? argv[10] : NULL);
    test_mo4();
    test_s3a();
    test_s3a_disputed_delete();
    test_s4a(argc > 11 ? argv[11] : NULL);
    test_s4b(argc > 12 ? argv[12] : NULL, argc > 13 ? argv[13] : NULL);
    test_s7_fx_near();
    test_g_combat();
    test_n13_shoulder();
    test_crowd();
    test_guard();
    test_ol1_chain(argc > 14 ? argv[14] : NULL);
    test_ol2_drives(argc > 15 ? argv[15] : NULL);
    test_env_cases(argv[2]);
    test_corpus(argv[3]);
    printf("director tests: %d pass, %d fail\n", PASSES, FAILS);
    return FAILS == 0 ? 0 : 1;
}
