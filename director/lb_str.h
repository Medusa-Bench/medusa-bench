/* SPDX-License-Identifier: MIT */
/* The few string helpers the Director needs, so the DLL links no UCRT
 * (BUILD-DECISION: the static UCRT startup imports the dynamic-loader
 * lookups that SECV14-4 bans by name). memcpy/memset/memcmp come
 * from the static vcruntime. */
#ifndef LB_STR_H
#define LB_STR_H

#include <stddef.h>

static __inline size_t lb_strlen(const char *s)
{
    size_t n = 0;
    while (s[n]) {
        n++;
    }
    return n;
}

static __inline int lb_strneq(const char *a, const char *b, size_t n)
{
    size_t i;
    for (i = 0; i < n; i++) {
        if (a[i] != b[i]) {
            return 0;
        }
        if (a[i] == 0) {
            return 1;
        }
    }
    return 1;
}

static __inline int lb_streq(const char *a, const char *b)
{
    size_t i = 0;
    while (a[i] && a[i] == b[i]) {
        i++;
    }
    return a[i] == b[i];
}

#endif
