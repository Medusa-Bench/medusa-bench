/* SPDX-License-Identifier: MIT */
/* lb_os on Win32 (kernel32 only; every import is in imports.allow). */
#include <windows.h>
#include "lb_os.h"
#include "image.h"

#define IMAGE_FILE_CAP (1024ull * 1024ull * 1024ull)

/* The Director log and the image file are the only file handles kept
 * between calls; no named-object handle is ever stored (V4-2). */
static HANDLE LOG_FILE = INVALID_HANDLE_VALUE;
static HANDLE IMAGE_FILE = INVALID_HANDLE_VALUE;

static int named(HANDLE h)
{
    if (h == NULL) {
        return LB_OBJ_ERROR;
    }
    /* The handle is deliberately never closed (process-lifetime). */
    return GetLastError() == ERROR_ALREADY_EXISTS ? LB_OBJ_EXISTS : LB_OBJ_CREATED;
}

static int os_mutex_create(const wchar_t *name) { return named(CreateMutexW(NULL, FALSE, name)); }
static int os_marker_create(const wchar_t *name) { return named(CreateEventW(NULL, TRUE, FALSE, name)); }

static int os_event_exists(const wchar_t *name)
{
    HANDLE h = OpenEventW(SYNCHRONIZE, FALSE, name);
    if (h == NULL) {
        return 0;
    }
    CloseHandle(h);
    return 1;
}

static size_t wlen(const wchar_t *s)
{
    size_t n = 0;
    while (s[n]) {
        n++;
    }
    return n;
}

static wchar_t lower(wchar_t c) { return (c >= L'A' && c <= L'Z') ? (wchar_t)(c - L'A' + L'a') : c; }

static HANDLE open_read(const wchar_t *path)
{
    return CreateFileW(path, GENERIC_READ, FILE_SHARE_READ, NULL, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT, NULL);
}

static int plain_file(HANDLE h)
{
    BY_HANDLE_FILE_INFORMATION fi;
    if (!GetFileInformationByHandle(h, &fi)) {
        return 0;
    }
    return (fi.dwFileAttributes & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY)) == 0 && fi.nNumberOfLinks == 1;
}

/* S-RUN rule 3: the handle's final path equals the requested path (ASCII case-insensitive; a
 * leading \\?\ stripped), so no junction or link on the way moved the file; the requested path is
 * <root>\mods\<leaf>, so equal also means under the root (as image_open checks). */
static int final_is(HANDLE h, const wchar_t *path)
{
    wchar_t fin[800];
    const wchar_t *fp = fin;
    size_t i;
    DWORD n = GetFinalPathNameByHandleW(h, fin, 800, 0);
    if (n == 0 || n >= 800) {
        return 0;
    }
    fin[n] = 0;
    if (n >= 4 && fin[0] == L'\\' && fin[1] == L'\\' && fin[2] == L'?' && fin[3] == L'\\') {
        fp = fin + 4;
    }
    for (i = 0; path[i] != 0; i++) {
        if (fp[i] == 0 || lower(fp[i]) != lower(path[i])) {
            return 0;
        }
    }
    return fp[i] == 0;
}

static int os_read_file(const wchar_t *path, uint8_t *buf, size_t cap, size_t *len)
{
    HANDLE h = open_read(path);
    LARGE_INTEGER sz;
    size_t got = 0;
    if (h == INVALID_HANDLE_VALUE) {
        DWORD e = GetLastError();
        return (e == ERROR_FILE_NOT_FOUND || e == ERROR_PATH_NOT_FOUND) ? LB_READ_MISSING : LB_READ_ERROR;
    }
    if (!plain_file(h) || !final_is(h, path) || !GetFileSizeEx(h, &sz) || sz.QuadPart < 0) {
        CloseHandle(h);
        return LB_READ_ERROR;
    }
    if ((uint64_t)sz.QuadPart > cap) {
        CloseHandle(h);
        return LB_READ_TOO_LARGE;
    }
    while (got < (size_t)sz.QuadPart) {
        DWORD n = 0;
        if (!ReadFile(h, buf + got, (DWORD)((size_t)sz.QuadPart - got), &n, NULL) || n == 0) {
            break;
        }
        got += n;
    }
    CloseHandle(h);
    if (got != (size_t)sz.QuadPart) {
        return LB_READ_SHORT;
    }
    *len = got;
    return LB_READ_OK;
}

static int os_log_create(const wchar_t *path)
{
    HANDLE h = CreateFileW(path, FILE_APPEND_DATA, FILE_SHARE_READ, NULL, CREATE_NEW, FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT, NULL);
    if (h == INVALID_HANDLE_VALUE) {
        return GetLastError() == ERROR_FILE_EXISTS ? LB_OBJ_EXISTS : LB_OBJ_ERROR;
    }
    if (!final_is(h, path)) {
        CloseHandle(h);
        return LB_OBJ_ERROR;
    }
    LOG_FILE = h;
    return 0;
}

static int os_log_write(const char *bytes, size_t len)
{
    DWORD n = 0;
    if (LOG_FILE == INVALID_HANDLE_VALUE || len > 0xFFFFFFFFu) {
        return -1;
    }
    return (WriteFile(LOG_FILE, bytes, (DWORD)len, &n, NULL) && n == len) ? 0 : -1;
}

static long os_env_get(const wchar_t *name, wchar_t *buf, size_t cap)
{
    DWORD n;
    n = GetEnvironmentVariableW(name, buf, (DWORD)cap);
    if (n == 0) {
        return GetLastError() == ERROR_ENVVAR_NOT_FOUND ? -1 : 0;
    }
    return (long)n; /* >= cap: the needed size (oversize) */
}

static uint64_t os_wall_ms(void)
{
    /* 1601-01-01 to 1970-01-01 in 100 ns units. */
    const uint64_t epoch = (uint64_t)116444736u * 1000000000u;
    FILETIME ft;
    uint64_t t;
    GetSystemTimePreciseAsFileTime(&ft);
    t = ((uint64_t)ft.dwHighDateTime << 32) | ft.dwLowDateTime;
    return t < epoch ? 0 : (t - epoch) / 10000u;
}

static uint64_t os_qpc_us(void)
{
    LARGE_INTEGER c, f;
    QueryPerformanceCounter(&c);
    QueryPerformanceFrequency(&f);
    if (f.QuadPart <= 0) {
        return 0;
    }
    return (uint64_t)(c.QuadPart / f.QuadPart) * 1000000u + (uint64_t)(c.QuadPart % f.QuadPart) * 1000000u / (uint64_t)f.QuadPart;
}

static int join(wchar_t *dst, size_t cap, const wchar_t *a, const wchar_t *b)
{
    size_t na = wlen(a), nb = wlen(b), i;
    if (na + nb + 1 > cap) {
        return 0;
    }
    for (i = 0; i < na; i++) {
        dst[i] = a[i];
    }
    for (i = 0; i < nb; i++) {
        dst[na + i] = b[i];
    }
    dst[na + nb] = 0;
    return 1;
}

/* FIX-6: the loaded-module snapshot (FIX6-D1: kernel32 only; one local prototype). */
#define LB_MODS_CAP 4096
WINBASEAPI BOOL WINAPI K32EnumProcessModules(HANDLE, HMODULE *, DWORD, LPDWORD);
static HMODULE MODS[LB_MODS_CAP];
static uint32_t MODS_N;

static int os_module_snapshot(void)
{
    DWORD needed = 0;
    /* SECFIX6-5: the count is 0 on entry and stays 0 on every failure. */
    MODS_N = 0;
    if (!K32EnumProcessModules(GetCurrentProcess(), MODS, (DWORD)sizeof MODS, &needed)) {
        return -1;
    }
    /* FIX6-D3: more modules than the table holds is a failure, never a partial list. */
    if (needed == 0 || needed % sizeof(HMODULE) != 0 || needed > sizeof MODS) {
        return -1;
    }
    MODS_N = (uint32_t)(needed / sizeof(HMODULE));
    return (int)MODS_N;
}

static int os_module_path(uint32_t i, wchar_t *path, size_t cap, size_t *len, const uint8_t **base)
{
    DWORD n;
    if (MODS_N == 0 || i >= MODS_N || path == NULL || len == NULL || base == NULL || cap == 0 || cap > 0x7FFFFFFFu) {
        return -1;
    }
    n = GetModuleFileNameW(MODS[i], path, (DWORD)cap);
    if (n == 0 || n >= cap) {
        return -1;
    }
    path[n] = 0;
    *len = n;
    *base = (const uint8_t *)MODS[i];
    return 0;
}

/* S-RUN rule 1 (pure): see lb_os.h. */
static const wchar_t VH_NAME[] = L"vicehook.dll"; /* lower case; 12 characters */
static const wchar_t VH_TAIL[] = L"\\mods\\vicehook.dll"; /* lower case; 18 characters */
#define VH_NAME_LEN 12u
#define VH_TAIL_LEN 18u

static int ieq_lower(const wchar_t *s, const wchar_t *low, size_t n)
{
    size_t i;
    for (i = 0; i < n; i++) {
        if (s[i] == 0 || lower(s[i]) != low[i]) {
            return 0;
        }
    }
    return 1;
}

int lb_root_decide(const wchar_t *exe, int nmods, lb_mod_name_fn name_at, void *ctx, wchar_t *out, size_t cap)
{
    wchar_t mp[LB_MOD_PATH_CAP];
    size_t n = 0, i, cut = 0, last = 0, seps = 0, rl;
    int k, named = 0, placed = 0;
    if (exe == NULL || out == NULL || cap == 0) {
        return LB_ROOT_NONE;
    }
    out[0] = 0;
    while (n < cap && n < LB_MOD_PATH_CAP && exe[n] != 0) {
        n++;
    }
    if (n == 0 || n >= cap || n >= LB_MOD_PATH_CAP) {
        return LB_ROOT_NONE;
    }
    for (i = n; i > 0; i--) {
        if (exe[i - 1] == L'\\') {
            seps++;
            if (seps == 1) {
                last = i - 1;
            }
            if (seps == 2) {
                cut = i - 1;
                break;
            }
        }
    }
    if (seps == 0) {
        return LB_ROOT_NONE;
    }
    /* (1) The bin rule, unchanged: <root>\bin\larp.exe, the component before the exe must be "bin". */
    if (seps == 2 && n - cut >= 5 && lower(exe[cut + 1]) == L'b' && lower(exe[cut + 2]) == L'i' && lower(exe[cut + 3]) == L'n' && exe[cut + 4] == L'\\') {
        for (i = 0; i < cut; i++) {
            out[i] = exe[i];
        }
        out[cut] = 0;
        if (cut == 0 || lb_root_form(out) != cut) {
            out[0] = 0;
            return LB_ROOT_NONE;
        }
        return LB_ROOT_BIN;
    }
    /* (2) The runner rule: root = the exe's folder, anchored by the one loaded ViceHook.dll. */
    rl = last;
    for (i = 0; i < rl; i++) {
        out[i] = exe[i];
    }
    out[rl] = 0;
    if (rl == 0 || lb_root_form(out) != rl || nmods <= 0 || name_at == NULL) {
        out[0] = 0;
        return LB_ROOT_NONE;
    }
    for (k = 0; k < nmods; k++) {
        size_t m = 0, base = 0;
        int len = name_at(ctx, (uint32_t)k, mp, LB_MOD_PATH_CAP);
        /* Any unreadable or truncated name could hide a second ViceHook.dll. */
        if (len < 0 || (size_t)len >= LB_MOD_PATH_CAP) {
            out[0] = 0;
            return LB_ROOT_NONE;
        }
        while (m < LB_MOD_PATH_CAP && mp[m] != 0) {
            m++;
        }
        if (m != (size_t)len) {
            out[0] = 0;
            return LB_ROOT_NONE;
        }
        for (i = 0; i < m; i++) {
            if (mp[i] == L'\\' || mp[i] == L'/') {
                base = i + 1;
            }
        }
        if (m - base != VH_NAME_LEN || !ieq_lower(mp + base, VH_NAME, VH_NAME_LEN)) {
            continue;
        }
        named++;
        if (m == rl + VH_TAIL_LEN) {
            int same = 1;
            for (i = 0; i < rl; i++) {
                if (lower(mp[i]) != lower(out[i])) {
                    same = 0;
                    break;
                }
            }
            if (same && ieq_lower(mp + rl, VH_TAIL, VH_TAIL_LEN)) {
                placed++;
            }
        }
    }
    if (named != 1 || placed != 1) {
        out[0] = 0;
        return LB_ROOT_NONE;
    }
    return LB_ROOT_RUNNER;
}

/* The gatherer: the exe path and this process's module names (snapshot), then the pure decision. */
static int mod_name_at(void *ctx, uint32_t i, wchar_t *buf, size_t cap)
{
    size_t len = 0;
    const uint8_t *b = NULL;
    (void)ctx;
    if (os_module_path(i, buf, cap, &len, &b) != 0 || len >= cap) {
        return -1;
    }
    return (int)len;
}

static int os_package_root(wchar_t *out, size_t cap)
{
    wchar_t exe[LB_MOD_PATH_CAP];
    DWORD n = GetModuleFileNameW(NULL, exe, LB_MOD_PATH_CAP);
    if (n == 0 || n >= LB_MOD_PATH_CAP) {
        return LB_ROOT_NONE;
    }
    exe[n] = 0;
    return lb_root_decide(exe, os_module_snapshot(), mod_name_at, NULL, out, cap);
}

static int os_image_open(const wchar_t *root, const wchar_t *name, uint64_t *size)
{
    wchar_t dir[520], path[800], fin[800];
    LARGE_INTEGER sz;
    DWORD n;
    size_t rl, i;
    const wchar_t *fp = fin;
    HANDLE h;
    if (!join(dir, 520, root, L"\\cache\\images\\") || !join(path, 800, dir, name)) {
        return -1;
    }
    h = open_read(path);
    if (h == INVALID_HANDLE_VALUE) {
        return -1;
    }
    n = GetFinalPathNameByHandleW(h, fin, 800, 0);
    if (!plain_file(h) || n == 0 || n >= 800 || !GetFileSizeEx(h, &sz) || sz.QuadPart <= 0 || (uint64_t)sz.QuadPart > IMAGE_FILE_CAP) {
        CloseHandle(h);
        return -1;
    }
    if (n >= 4 && fin[0] == L'\\' && fin[1] == L'\\' && fin[2] == L'?' && fin[3] == L'\\') {
        fp = fin + 4;
    }
    /* The final path must lie under <root>\ (ASCII case-insensitive). */
    rl = wlen(root);
    for (i = 0; i < rl; i++) {
        if (fp[i] == 0 || lower(fp[i]) != lower(root[i])) {
            CloseHandle(h);
            return -1;
        }
    }
    if (fp[rl] != L'\\') {
        CloseHandle(h);
        return -1;
    }
    IMAGE_FILE = h;
    *size = (uint64_t)sz.QuadPart;
    return 0;
}

static int os_image_read(uint64_t off, uint8_t *buf, uint32_t len)
{
    OVERLAPPED ov;
    DWORD n = 0;
    if (IMAGE_FILE == INVALID_HANDLE_VALUE) {
        return -1;
    }
    ZeroMemory(&ov, sizeof ov);
    ov.Offset = (DWORD)off;
    ov.OffsetHigh = (DWORD)(off >> 32);
    if (!ReadFile(IMAGE_FILE, buf, len, &n, &ov) || n != len) {
        return -1;
    }
    return 0;
}

static void os_image_close(void)
{
    if (IMAGE_FILE != INVALID_HANDLE_VALUE) {
        CloseHandle(IMAGE_FILE);
        IMAGE_FILE = INVALID_HANDLE_VALUE;
    }
}

static const uint8_t *os_module_base(const wchar_t *name) { return (const uint8_t *)GetModuleHandleW(name); }

const lb_os LB_OS_WIN = {
    os_mutex_create, os_marker_create, os_event_exists, os_package_root, os_read_file, os_log_create, os_log_write, os_env_get,
    os_wall_ms, os_qpc_us, os_module_snapshot, os_module_path, os_image_open, os_image_read, os_image_close, os_module_base,
};
