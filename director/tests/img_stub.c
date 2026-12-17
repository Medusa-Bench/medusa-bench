/* SPDX-License-Identifier: MIT */
/* FIX-6 os test stub (test code only): a minimal DLL with no imports and no
 * entry point. test.cmd builds it twice, /DLB_STUB_ID=1 (img_stub_g.dll, the
 * "game") and =2 (img_stub_o.dll, "other"), under /Brepro, so the two
 * TimeDateStamps are content hashes and differ. */
#ifndef LB_STUB_ID
#error LB_STUB_ID
#endif

__declspec(dllexport) int lb_img_stub_id(void) { return LB_STUB_ID * 7919; }
