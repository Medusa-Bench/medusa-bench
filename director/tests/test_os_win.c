/* SPDX-License-Identifier: MIT */
/* The real Win32 lb_os (os_win.c) on a tree that tools/director/test.cmd
 * prepares under the build root (test code only):
 *
 *   <t>\one\cache\images\larp-image-a.dll          a regular file (image_open)
 *   <t>\jn\cache\images  -> junction to <t>\outside\images (holds larp-image-a.dll)
 *   <t>\outside\images\larp-image-a.dll
 *   <t>\dirimg\cache\images\larp-image-a.dll\       a folder, not a file
 *
 * FIX-6 (module selection; G = img_stub_g.dll, O = img_stub_o.dll, two
 * stubs whose /Brepro TimeDateStamps differ; each case has its own root
 * and leaf names because loaded modules stay loaded):
 *   <t>\L1\cache\images\larp-image-000000000000000{1,2,4,5}.dll = O, ...3.dll = G
 *   <t>\L0\cache\images\larp-image-00000000000000b{1,2,3}.dll = O
 *   <t>\L2\cache\images\larp-image-00000000000000c{1,2}.dll = G
 *   <t>\Lout\cache\images\ (empty); <t>\outside\images\larp-image-00000000000000d1.dll = G
 *   <t>\Lout2\cache\images\larp-image-00000000000000e1.dll = G (selected with root <t>\Lout)
 *   <t>\Lname\cache\images\larp-image-zz.dll = G
 *   <t>\Ljn\cache\images -> junction to <t>\jnout\images (larp-image-00000000000000f1.dll = G)
 *   <t>\Ldup\cache\images\larp-image-00000000000000d2.dll = G, and the same leaf (G) under
 *   <t>\dupout\cache\images\
 *
 *   director_os_tests.exe <t>
 */
#include <windows.h>
#include <stdio.h>
#include <string.h>
#include <wchar.h>
#include "../lb_os.h"
#include "../image.h"

extern const lb_os LB_OS_WIN;
static int FAILS, PASSES;

#define CHECK(c, what)                                                 \
    do {                                                               \
        if (c) {                                                       \
            PASSES++;                                                  \
        } else {                                                       \
            FAILS++;                                                   \
            printf("FAIL %s:%d %s\n", __FILE__, __LINE__, (what));     \
        }                                                              \
    } while (0)

static void path(wchar_t *out, const wchar_t *t, const wchar_t *sub)
{
    swprintf(out, 600, L"%ls\\%ls", t, sub);
}

static int mem_rd(void *ctx, uint64_t off, uint8_t *buf, uint32_t len)
{
    memcpy(buf, (const uint8_t *)ctx + off, len);
    return 0;
}

/* Load <t>\<sub> by full path (test code only). */
static HMODULE load(const wchar_t *t, const wchar_t *sub)
{
    wchar_t p[600];
    path(p, t, sub);
    return LoadLibraryW(p);
}

static int stamp_of(HMODULE h, uint32_t *ts)
{
    lb_img im;
    uint16_t machine = 0;
    memset(&im, 0, sizeof im);
    im.mapped = 1;
    im.size = 4096;
    im.read = mem_rd;
    im.ctx = (void *)h;
    return h != NULL && lb_img_stamp(&im, &machine, ts) == 0 && machine == 0x8664;
}

static int sel(const lb_os *os, const wchar_t *t, const wchar_t *sub, uint32_t ts, wchar_t *leaf, const uint8_t **base)
{
    wchar_t root[600];
    path(root, t, sub);
    *base = NULL;
    leaf[0] = 0;
    return lb_image_select(os, root, ts, mem_rd, leaf, 64, base);
}

static void test_fix6(const lb_os *os, const wchar_t *t)
{
    wchar_t leaf[64], root[600], mp[600];
    const uint8_t *eb = NULL;
    size_t ml = 0;
    uint64_t size = 0;
    uint32_t gts = 0, ots = 0, i;
    HMODULE l1[5], hin, hout, hj;
    int n, ok, found;
    /* SECFIX6-5: run first. */
    CHECK(os->module_path(0, mp, 600, &ml, &eb) == -1, "Lstate: module_path before any snapshot -> -1");
    l1[0] = load(t, L"L1\\cache\\images\\larp-image-0000000000000001.dll");
    l1[1] = load(t, L"L1\\cache\\images\\larp-image-0000000000000002.dll");
    l1[2] = load(t, L"L1\\cache\\images\\larp-image-0000000000000003.dll");
    l1[3] = load(t, L"L1\\cache\\images\\larp-image-0000000000000004.dll");
    l1[4] = load(t, L"L1\\cache\\images\\larp-image-0000000000000005.dll");
    ok = stamp_of(l1[2], &gts) && stamp_of(l1[0], &ots);
    CHECK(ok && gts != ots && l1[1] && l1[3] && l1[4], "stubs loaded; game and other stub stamps differ");
    if (!ok || gts == ots) {
        return;
    }
    n = sel(os, t, L"L1", gts, leaf, &eb);
    path(root, t, L"L1");
    CHECK(n == 1 && wcscmp(leaf, L"larp-image-0000000000000003.dll") == 0 && eb == (const uint8_t *)l1[2] && os->image_open(root, leaf, &size) == 0 &&
              os->module_base(leaf) == eb,
          "L1: five loaded, one is the game");
    os->image_close();
    load(t, L"L0\\cache\\images\\larp-image-00000000000000b1.dll");
    load(t, L"L0\\cache\\images\\larp-image-00000000000000b2.dll");
    load(t, L"L0\\cache\\images\\larp-image-00000000000000b3.dll");
    CHECK(sel(os, t, L"L0", gts, leaf, &eb) == 0, "L0: none loaded -> 0");
    load(t, L"L2\\cache\\images\\larp-image-00000000000000c1.dll");
    load(t, L"L2\\cache\\images\\larp-image-00000000000000c2.dll");
    CHECK(sel(os, t, L"L2", gts, leaf, &eb) == 2, "L2: two loaded -> 2");
    CHECK(load(t, L"outside\\images\\larp-image-00000000000000d1.dll") != NULL && sel(os, t, L"Lout", gts, leaf, &eb) == 0, "Lout: loaded outside the root -> 0");
    CHECK(load(t, L"Lout2\\cache\\images\\larp-image-00000000000000e1.dll") != NULL && sel(os, t, L"Lout", gts, leaf, &eb) == 0, "Lout2: sibling-prefix root -> 0");
    CHECK(load(t, L"Lname\\cache\\images\\larp-image-zz.dll") != NULL && sel(os, t, L"Lname", gts, leaf, &eb) == 0, "Lname: wrong name loaded -> 0");
    hj = load(t, L"Ljn\\cache\\images\\larp-image-00000000000000f1.dll");
    n = sel(os, t, L"Ljn", gts, leaf, &eb);
    path(root, t, L"Ljn");
    ok = hj != NULL && (n == 0 || (n == 1 && os->image_open(root, leaf, &size) != 0));
    os->image_close();
    CHECK(ok, "Ljn: loaded through a junction: no match, or match and open refused");
    /* SECFIX6-8: the outside copy first, so GetModuleHandleW(leaf) may name it. */
    hout = load(t, L"dupout\\cache\\images\\larp-image-00000000000000d2.dll");
    hin = load(t, L"Ldup\\cache\\images\\larp-image-00000000000000d2.dll");
    n = sel(os, t, L"Ldup", gts, leaf, &eb);
    {
        const uint8_t *mb = os->module_base(L"larp-image-00000000000000d2.dll");
        /* FIX6-D2 in image_check refuses unless mb == eb (the inside module). */
        CHECK(hout != NULL && hin != NULL && hin != hout && n == 1 && eb == (const uint8_t *)hin && eb != (const uint8_t *)hout &&
                  (mb == (const uint8_t *)hin || (mb == (const uint8_t *)hout && mb != eb)),
              "Ldup: same leaf inside and outside the root: the inside base, never the outside one");
    }
    n = os->module_snapshot();
    found = 0;
    for (i = 0; n > 0 && i < (uint32_t)n; i++) {
        if (os->module_path(i, mp, 600, &ml, &eb) == 0 && ml == wcslen(mp) && wcsstr(mp, L"\\L1\\cache\\images\\larp-image-0000000000000003.dll") != NULL &&
            eb == (const uint8_t *)l1[2]) {
            found = 1;
        }
    }
    CHECK(n >= 2 && found && os->module_path((uint32_t)n, mp, 600, &ml, &eb) == -1, "snapshot counts this exe");
}

/* S-RUN rule 1/2: lb_root_decide on path vectors. A NULL entry is an unreadable name; an entry
 * starting with '|' reports one more character than it holds (a hidden NUL). */
typedef struct {
    const wchar_t *const *v;
} vec;

static int vec_at(void *ctx, uint32_t i, wchar_t *buf, size_t cap)
{
    const vec *x = (const vec *)ctx;
    const wchar_t *s = x->v[i];
    size_t n;
    if (s == NULL) {
        return -1;
    }
    if (s[0] == L'|') {
        n = wcslen(s + 1);
        if (n + 1 >= cap) {
            return -1;
        }
        wcscpy(buf, s + 1);
        return (int)(n + 1);
    }
    n = wcslen(s);
    if (n >= cap) {
        return -1;
    }
    wcscpy(buf, s);
    return (int)n;
}

static int rd(const wchar_t *exe, const wchar_t *const *mods, int n, wchar_t *out)
{
    vec x;
    x.v = mods;
    return lb_root_decide(exe, n, vec_at, &x, out, 400);
}

static void test_root_decide(void)
{
    wchar_t out[400];
    int r;
    static const wchar_t *const none[] = {L"C:\\Windows\\System32\\ntdll.dll"};
    static const wchar_t *const vk[] = {L"D:\\Games\\VODKA\\vodka.exe", L"C:\\Windows\\System32\\ntdll.dll", L"d:\\games\\vodka\\MODS\\vicehook.DLL",
                                        L"C:\\Users\\u\\AppData\\Local\\Temp\\ViceHook\\1-1\\lbench-director.asi"};
    static const wchar_t *const vkbin[] = {L"C:\\G\\bin\\mods\\ViceHook.dll"};
    static const wchar_t *const croot[] = {L"C:\\mods\\ViceHook.dll"};
    static const wchar_t *const unc[] = {L"\\\\srv\\share\\VODKA\\mods\\ViceHook.dll"};
    static const wchar_t *const dev[] = {L"\\\\?\\D:\\Games\\VODKA\\mods\\ViceHook.dll"};
    static const wchar_t *const other[] = {L"D:\\Games\\Other\\mods\\ViceHook.dll"};
    static const wchar_t *const beside[] = {L"D:\\Games\\VODKA\\ViceHook.dll"};
    static const wchar_t *const sib[] = {L"D:\\Games\\VODKA2\\mods\\ViceHook.dll"};
    static const wchar_t *const two[] = {L"D:\\Games\\VODKA\\mods\\ViceHook.dll", L"C:\\Temp\\ViceHook.dll"};
    static const wchar_t *const twoslash[] = {L"D:\\Games\\VODKA\\mods\\ViceHook.dll", L"C:\\Temp/vicehook.dll"};
    static const wchar_t *const unread[] = {L"D:\\Games\\VODKA\\mods\\ViceHook.dll", NULL};
    static const wchar_t *const hidden[] = {L"|D:\\Games\\VODKA\\mods\\ViceHook.dll"};
    static const wchar_t *const good[] = {L"D:\\Games\\VODKA\\mods\\ViceHook.dll"};
    static const wchar_t *const tail[] = {L"D:\\Games\\VODKA\\mods\\ViceHook.dll.bak", L"D:\\Games\\VODKA\\mods\\xViceHook.dll", L"D:\\Games\\VODKA\\mods\\ViceHook.dll"};
    /* bin: unchanged and first; the module list is not consulted (even an unreadable one). */
    r = rd(L"C:\\G\\Larp\\bin\\larp.exe", none, -1, out);
    CHECK(r == LB_ROOT_BIN && wcscmp(out, L"C:\\G\\Larp") == 0, "root: bin layout -> <root>");
    r = rd(L"C:\\G\\BIN\\larp.exe", none, 1, out);
    CHECK(r == LB_ROOT_BIN && wcscmp(out, L"C:\\G") == 0, "root: bin (upper case) layout");
    r = rd(L"C:\\G\\bin\\runner.exe", vkbin, 1, out);
    CHECK(r == LB_ROOT_BIN && wcscmp(out, L"C:\\G") == 0, "root: bin rule is tried before the runner rule");
    /* runner */
    r = rd(L"D:\\Games\\VODKA\\vodka.exe", vk, 4, out);
    CHECK(r == LB_ROOT_RUNNER && wcscmp(out, L"D:\\Games\\VODKA") == 0, "root: runner layout, ViceHook.dll in <root>\\mods (case-insensitive)");
    r = rd(L"D:\\Games\\VODKA\\vodka.exe", good, 1, out);
    CHECK(r == LB_ROOT_RUNNER && wcscmp(out, L"D:\\Games\\VODKA") == 0, "root: runner layout, minimal list");
    r = rd(L"D:\\Games\\VODKA\\vodka.exe", tail, 3, out);
    CHECK(r == LB_ROOT_RUNNER, "root: names that only contain ViceHook.dll do not count");
    r = rd(L"D:\\Games\\VODKA\\vodka.exe", none, 1, out);
    CHECK(r == LB_ROOT_NONE && out[0] == 0, "root: runner without ViceHook.dll refused");
    r = rd(L"D:\\Games\\VODKA\\vodka.exe", good, -1, out);
    CHECK(r == LB_ROOT_NONE, "root: runner with an unreadable module list refused");
    r = rd(L"D:\\Games\\VODKA\\vodka.exe", good, 0, out);
    CHECK(r == LB_ROOT_NONE, "root: runner with an empty module list refused");
    /* drive-root exe */
    r = rd(L"C:\\runner.exe", croot, 1, out);
    CHECK(r == LB_ROOT_NONE && out[0] == 0, "root: drive-root runner exe refused");
    r = rd(L"C:\\bin\\larp.exe", croot, 1, out);
    CHECK(r == LB_ROOT_NONE, "root: drive-root bin layout refused");
    r = rd(L"\\bin\\larp.exe", croot, 1, out);
    CHECK(r == LB_ROOT_NONE, "root: rooted path without a drive refused");
    r = rd(L"runner.exe", croot, 1, out);
    CHECK(r == LB_ROOT_NONE, "root: bare exe name refused");
    /* UNC and \\?\ */
    r = rd(L"\\\\srv\\share\\VODKA\\vodka.exe", unc, 1, out);
    CHECK(r == LB_ROOT_NONE, "root: UNC runner refused");
    r = rd(L"\\\\srv\\share\\bin\\larp.exe", unc, 1, out);
    CHECK(r == LB_ROOT_NONE, "root: UNC bin layout refused");
    r = rd(L"\\\\?\\D:\\Games\\VODKA\\vodka.exe", dev, 1, out);
    CHECK(r == LB_ROOT_NONE, "root: \\\\?\\ runner refused");
    r = rd(L"\\\\?\\D:\\Games\\Larp\\bin\\larp.exe", dev, 1, out);
    CHECK(r == LB_ROOT_NONE, "root: \\\\?\\ bin layout refused");
    r = rd(L"D:\\Games\\VODKA\\vodka.exe", dev, 1, out);
    CHECK(r == LB_ROOT_NONE, "root: ViceHook.dll named in \\\\?\\ form does not anchor");
    r = rd(L"D:\\Games\\.\\VODKA\\vodka.exe", good, 1, out);
    CHECK(r == LB_ROOT_NONE, "root: a '.' component refused");
    /* ViceHook in another folder */
    r = rd(L"D:\\Games\\VODKA\\vodka.exe", other, 1, out);
    CHECK(r == LB_ROOT_NONE, "root: ViceHook.dll in another folder refused");
    r = rd(L"D:\\Games\\VODKA\\vodka.exe", beside, 1, out);
    CHECK(r == LB_ROOT_NONE, "root: ViceHook.dll beside the exe (not in mods) refused");
    r = rd(L"D:\\Games\\VODKA\\vodka.exe", sib, 1, out);
    CHECK(r == LB_ROOT_NONE, "root: ViceHook.dll in a sibling-prefix folder refused");
    /* two ViceHook modules */
    r = rd(L"D:\\Games\\VODKA\\vodka.exe", two, 2, out);
    CHECK(r == LB_ROOT_NONE, "root: two ViceHook.dll modules refused");
    r = rd(L"D:\\Games\\VODKA\\vodka.exe", twoslash, 2, out);
    CHECK(r == LB_ROOT_NONE, "root: a second ViceHook.dll after '/' refused");
    /* unreadable, truncated or hidden-NUL names */
    r = rd(L"D:\\Games\\VODKA\\vodka.exe", unread, 2, out);
    CHECK(r == LB_ROOT_NONE, "root: an unreadable module name refuses the runner rule");
    r = rd(L"D:\\Games\\VODKA\\vodka.exe", hidden, 1, out);
    CHECK(r == LB_ROOT_NONE, "root: a reported length that differs from the measured one refused");
    CHECK(lb_root_decide(L"D:\\Games\\VODKA\\vodka.exe", 1, NULL, NULL, out, 400) == LB_ROOT_NONE, "root: no name source refused");
    CHECK(lb_root_decide(L"D:\\Games\\VODKA\\vodka.exe", 1, vec_at, NULL, out, 8) == LB_ROOT_NONE, "root: exe longer than the output refused");
}

int wmain(int argc, wchar_t **argv)
{
    const lb_os *os = &LB_OS_WIN;
    wchar_t root[600], name[300], p[600], mname[96], ename[96];
    uint64_t size = 0;
    uint8_t buf[64];
    size_t len = 0;
    int r;
    if (argc != 2) {
        printf("usage: director_os_tests <tree>\n");
        return 2;
    }
    test_fix6(os, argv[1]);
    test_root_decide();
    /* image_open on a regular file under the root (FIX-6: the name is set directly). */
    path(root, argv[1], L"one");
    wcscpy(name, L"larp-image-a.dll");
    CHECK(os->image_open(root, name, &size) == 0 && size == 4, "a regular file under the root opens");
    CHECK(os->image_read(0, buf, 4) == 0 && memcmp(buf, "MZok", 4) == 0, "positioned read");
    CHECK(os->image_read(2, buf, 4) != 0, "read past the end refused");
    os->image_close();
    /* A junction on the path: the final path leaves the root -> refused. */
    path(root, argv[1], L"jn");
    wcscpy(name, L"larp-image-a.dll");
    CHECK(os->image_open(root, name, &size) != 0, "image behind a junction refused (final path outside the root)");
    os->image_close();
    /* A folder with the image name is refused. */
    path(root, argv[1], L"dirimg");
    CHECK(os->image_open(root, name, &size) != 0, "a folder named like the image is refused by image_open");
    os->image_close();
    /* The plan reader: plain files only, size cap. */
    path(p, argv[1], L"one\\cache\\images\\larp-image-a.dll");
    CHECK(os->read_file(p, buf, sizeof buf, &len) == LB_READ_OK && len == 4, "plan reader reads a plain file");
    CHECK(os->read_file(p, buf, 3, &len) == LB_READ_TOO_LARGE, "plan reader size cap");
    path(p, argv[1], L"missing.lbplan");
    CHECK(os->read_file(p, buf, sizeof buf, &len) == LB_READ_MISSING, "missing plan");
    path(p, argv[1], L"jn\\cache\\images");
    CHECK(os->read_file(p, buf, sizeof buf, &len) == LB_READ_ERROR, "a junction is not a plan file");
    /* S-RUN rule 3: a plain file reached through a junction on the way is refused (final path differs). */
    path(p, argv[1], L"jn\\cache\\images\\larp-image-a.dll");
    CHECK(os->read_file(p, buf, sizeof buf, &len) == LB_READ_ERROR, "plan reader refuses a file behind a junction");
    /* Log: CREATE_NEW. */
    path(p, argv[1], L"log\\lbench-director.log");
    CHECK(os->log_create(p) == 0, "log created");
    CHECK(os->log_write("x\n", 2) == 0, "log append");
    CHECK(os->log_create(p) == LB_OBJ_EXISTS, "second create of the log -> exists (LOG_EXISTS)");
    /* S-RUN rule 3: a log created through a junction is refused (its final path is outside). */
    path(p, argv[1], L"jn\\cache\\images\\lbench-director.log");
    CHECK(os->log_create(p) == LB_OBJ_ERROR, "log behind a junction refused");
    /* Named objects: ERROR_ALREADY_EXISTS semantics, handles kept. */
    swprintf(mname, 96, L"Local\\lbench-director-test-%lu", GetCurrentProcessId());
    swprintf(ename, 96, L"Local\\lbench-armed-test-%lu", GetCurrentProcessId());
    CHECK(os->mutex_create(mname) == LB_OBJ_CREATED, "first mutex create");
    CHECK(os->mutex_create(mname) == LB_OBJ_EXISTS, "second instance sees ERROR_ALREADY_EXISTS");
    CHECK(os->event_exists(ename) == 0, "marker absent");
    CHECK(os->marker_create(ename) == LB_OBJ_CREATED, "marker created");
    CHECK(os->event_exists(ename) == 1, "marker visible to OpenEventW");
    CHECK(os->marker_create(ename) == LB_OBJ_EXISTS, "second arm -> ALREADY_ARMED");
    /* Environment: absent, value, oversize. */
    {
        wchar_t v[8];
        SetEnvironmentVariableW(L"LBENCH_OS_TEST", NULL);
        CHECK(os->env_get(L"LBENCH_OS_TEST", v, 8) == -1, "absent env");
        SetEnvironmentVariableW(L"LBENCH_OS_TEST", L"abc");
        CHECK(os->env_get(L"LBENCH_OS_TEST", v, 8) == 3 && wcscmp(v, L"abc") == 0, "env value");
        SetEnvironmentVariableW(L"LBENCH_OS_TEST", L"0123456789");
        CHECK(os->env_get(L"LBENCH_OS_TEST", v, 8) >= 8, "oversize env reports its size");
    }
    /* package_root: this exe is not in a bin folder of a package. */
    r = os->package_root(p, 600);
    CHECK(r == LB_ROOT_NONE, "no package root: not in a bin folder and no ViceHook.dll in mods beside this exe");
    printf("director os tests: %d pass, %d fail\n", PASSES, FAILS);
    return FAILS == 0 ? 0 : 1;
}
