/* SPDX-License-Identifier: MIT */
/* The Director's OS surface (one table): production in os_win.c, mocks in
 * tests/. Every call the Director makes outside the hook table goes
 * through here, so the A2 mock tests count and inject them. */
#ifndef LB_OS_H
#define LB_OS_H

#include <stddef.h>
#include <stdint.h>

/* Named-object results. */
#define LB_OBJ_CREATED 0
#define LB_OBJ_EXISTS 1
#define LB_OBJ_ERROR (-1)

/* Read results. */
#define LB_READ_OK 0
#define LB_READ_MISSING (-1)
#define LB_READ_TOO_LARGE (-2)
#define LB_READ_SHORT (-3)
#define LB_READ_ERROR (-4)

typedef struct lb_os {
    /* CreateMutexW(NULL, FALSE, name): EXISTS when GetLastError() is
     * ERROR_ALREADY_EXISTS. The handle is never closed. */
    int (*mutex_create)(const wchar_t *name);
    /* CreateEventW(NULL, TRUE, FALSE, name): the consumed-arm marker; never closed. */
    int (*marker_create)(const wchar_t *name);
    /* OpenEventW(SYNCHRONIZE, FALSE, name) then CloseHandle: 1 exists, 0 not. */
    int (*event_exists)(const wchar_t *name);
    /* The package root, without a trailing '\': lb_root_decide on GetModuleFileNameW(NULL) and the
     * loaded-module names. 0 none (dormant), LB_ROOT_BIN or LB_ROOT_RUNNER. */
    int (*package_root)(wchar_t *out, size_t cap);
    /* Read a whole file once into buf (<= cap bytes); exact-length read. A plain file only, and its
     * final path must equal `path` (S-RUN rule 3), else LB_READ_ERROR. */
    int (*read_file)(const wchar_t *path, uint8_t *buf, size_t cap, size_t *len);
    /* Create the log CREATE_NEW: 0 ok, LB_OBJ_EXISTS, LB_OBJ_ERROR (also when the created file's
     * final path is not `path`: the handle is closed and nothing is written). */
    int (*log_create)(const wchar_t *path);
    /* Append bytes to the created log (one WriteFile). */
    int (*log_write)(const char *bytes, size_t len);
    /* GetEnvironmentVariableW: the value's length (may exceed cap: oversize), -1 absent. */
    long (*env_get)(const wchar_t *name, wchar_t *buf, size_t cap);
    /* GetSystemTimePreciseAsFileTime as unix ms (E4 at arm; FIX-8: again at each
     * scene gate and after a stall, for the plan expiry only). */
    uint64_t (*wall_ms)(void);
    /* QueryPerformanceCounter in microseconds. */
    uint64_t (*qpc_us)(void);
    /* FIX-6: the loaded modules of this process. module_snapshot: one K32EnumProcessModules
     * into a fixed table (LB_MODS_CAP); returns the module count, or -1 on any failure (call
     * failed, nothing listed, a partial byte count, or more modules than the table holds).
     * The stored count is reset to 0 on entry and stays 0 on every failure. */
    int (*module_snapshot)(void);
    /* module_path: GetModuleFileNameW of snapshot entry i into path (cap characters); *len is
     * the returned character count and *base the module handle (its mapped base). Returns 0,
     * or -1 if there is no snapshot, i >= the count, the call failed or the name was truncated. */
    int (*module_path)(uint32_t i, wchar_t *path, size_t cap, size_t *len, const uint8_t **base);
    /* Open the image read-only (no reparse follow; must be a regular file whose final path is
     * under root), positioned reads, close. size: the file size. */
    int (*image_open)(const wchar_t *root, const wchar_t *name, uint64_t *size);
    int (*image_read)(uint64_t off, uint8_t *buf, uint32_t len);
    void (*image_close)(void);
    /* GetModuleHandleW(name): the mapped image base (NULL if not loaded). */
    const uint8_t *(*module_base)(const wchar_t *name);
} lb_os;

/* S-RUN rule 1: the package-root decision (pure; in os_win.c; tested with path vectors).
 *   exe      the exe's full path (GetModuleFileNameW(NULL), not truncated).
 *   nmods    the loaded-module count, or < 0 when the list could not be read.
 *   name_at  module i's full path into buf (cap characters, NUL-terminated); returns its length,
 *            or -1 when it cannot be read or was truncated.
 * Order: (1) the bin rule, unchanged and first: <root>\bin\<exe> gives <root>. (2) The runner
 * rule: <root>\<exe> gives <root> only if exactly one loaded module is named ViceHook.dll (ASCII
 * case-insensitive; '\' or '/' ends the folder part) and its path equals <root>\mods\ViceHook.dll
 * (ASCII case-insensitive). Any unreadable or truncated module name, or a measured length other
 * than the reported one, refuses the runner rule. In both layouts the root must pass the image
 * root form (lb_root_form: X:\..., no UNC, no \\?\, no '.'/'..'/empty component). Returns
 * LB_ROOT_BIN or LB_ROOT_RUNNER with the root in out, or LB_ROOT_NONE (out = ""). */
#define LB_ROOT_NONE 0
#define LB_ROOT_BIN 1
#define LB_ROOT_RUNNER 2
#define LB_MOD_PATH_CAP 520u
typedef int (*lb_mod_name_fn)(void *ctx, uint32_t i, wchar_t *buf, size_t cap);
int lb_root_decide(const wchar_t *exe, int nmods, lb_mod_name_fn name_at, void *ctx, wchar_t *out, size_t cap);

#endif
