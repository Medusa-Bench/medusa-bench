# Licence notices shipped in the release zip

<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

`tools\release\make-release.ps1` copies these files into the zip's `app\licenses\` folder, beside
`director\LICENSE` (as `licenses\Director-LICENSE.txt`). It refuses to build the zip if a file is
missing or does not hold its expected copyright line.

Each file is the upstream text, unchanged except that line endings are LF and MinHook's byte-order
mark is dropped. Do not edit them by hand; when a pinned component changes, copy the new upstream file.

| File | Component | Copied from |
|---|---|---|
| `ViceHook-LICENSE.txt` | ViceHook 0.6.0 (MIT) | `LICENSE` of the ViceHook source the pinned `ViceHook.dll` was built from (commit `61ea9b70`) |
| `NativeDB-CC-BY-4.0.txt` | NativeDB data in ViceHook and the Director (CC BY 4.0) | `data/LICENSE-nativedb` of the same ViceHook source |
| `MinHook-LICENSE.txt` | MinHook 1.3.3, linked into ViceHook (BSD-2-Clause) | `LICENSE.txt` of the MinHook source used for that build (commit `9fbd0874`) |
| `PresentMon-LICENSE.txt` | PresentMon 2.6.1 (MIT) | `LICENSE.txt` of a PresentMon source checkout (commit `02aa098`, newer than the 2.6.1 tag) |
| `PresentMon-THIRD_PARTY.txt` | Notices PresentMon ships for its own dependencies | `THIRD_PARTY.txt` of the same checkout |
| `VIrage-LICENSE.txt` | Scene pack positions from VIrage (MIT) | `LICENSE` of https://github.com/VIrage-bench/VIrage at commit `0b8baa49`, the commit the positions were taken from. Later commits are GPL-3.0-or-later: do not update this file from them |
| `VISE-LICENSE.txt` | Scene pack positions from VISE (MIT) | `LICENSE` of https://github.com/letilav0/VISE at commit `e7894d45` |

ViceHook's `NOTICE.md` is not copied because it links to a runtime's download page. The attribution
it carries for the NativeDB data is repeated in `THIRD-PARTY-LICENSES.md`, which the zip also ships.
