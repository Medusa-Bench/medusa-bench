/* SPDX-License-Identifier: MIT */
/* ASan liveness canary (test code only): one heap read past the end. The
 * harness requires this program to FAIL, which proves the sanitizer in the
 * x86 ASan build is active before its zero-report result is trusted. */
#include <stdio.h>
#include <stdlib.h>

int main(int argc, char **argv)
{
    volatile char *p = (volatile char *)malloc(16);
    int i = 16 + (argc > 99 ? 1 : 0);
    (void)argv;
    if (p == NULL) {
        return 0;
    }
    printf("%d\n", p[i]);
    free((void *)p);
    return 0;
}
