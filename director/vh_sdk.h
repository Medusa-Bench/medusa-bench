/* SPDX-License-Identifier: MIT */
/* The ViceHook 0.6.0 exports the Director uses (SECV14-4), declared here in
 * C. tools/director/scan-src.ps1 checks that every VH_API line below equals,
 * after whitespace normalisation, its line in sdk\inc\main.h of the ViceHook
 * tree at the commit pinned in DEPENDENCIES.md, and that the names equal
 * director/vicehook.def. Never add an export here without the same reviewed
 * edit to vicehook.def and imports.allow. */
#ifndef LB_VH_SDK_H
#define LB_VH_SDK_H

#include <windows.h>
#include <stdint.h>

#define VH_API __declspec(dllimport)

/* sdk/inc/types.h at the pin, in C: an entity is two cells, a Vector3 four
 * floats (x, y, z, an ignored fourth lane), both 16 bytes, packed. */
#pragma pack(push, 1)
typedef struct {
    uint64_t a, b;
} Vehicle;
typedef struct {
    float x, y, z, _w;
} Vector3;
#pragma pack(pop)
typedef char lb_vh_vehicle_size[(sizeof(Vehicle) == 16) ? 1 : -1];
typedef char lb_vh_vector3_size[(sizeof(Vector3) == 16) ? 1 : -1];

VH_API void scriptRegister(HMODULE module, void (*main)());
VH_API void scriptUnregister(HMODULE module);
VH_API void scriptWait(DWORD ms);
VH_API void nativeInit(uint64_t id);
VH_API void nativePush64(uint64_t cell);
VH_API uint64_t* nativeCall();
VH_API BOOL nativeExists(uint64_t id);
VH_API uint32_t getGameVersion();
VH_API uint32_t getHookVersion();
VH_API void logLine(const char* utf8);
/* R20 S3a (SECST-1): the one spawn export the Director uses (a reviewed edit
 * of this file, vicehook.def and imports.allow). spawnPed, spawnObject and
 * giveWeapon stay out. */
VH_API BOOL spawnVehicle(uint64_t modelKey, Vector3 pos, float heading, Vehicle* out);

#endif
