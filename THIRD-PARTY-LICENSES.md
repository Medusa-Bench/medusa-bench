# Third-party licences

<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

Medusa Bench itself is GPL-3.0-or-later (SPDX headers in each source file and `Cargo.toml`). This file
lists the third-party material it uses or refers to. It was written from the local `Cargo.lock`, the
licence fields of the crate sources in the local cargo registry and the licence files of the checked-out
ViceHook and PresentMon sources. Nothing was downloaded to make those parts; the VIrage and VISE licence texts
were compared with their repositories on GitHub. Regenerate the crate table whenever `Cargo.lock` changes.

Not legal advice. The licence texts of the projects below are the authority, not this summary.

## 1. Tools bundled in the release zip

The release zip's `app\bundle\` folder holds three pinned files, each checked against its exact size and
SHA-256 (see `DEPENDENCIES.md`). Their licence texts are in the zip's `app\licenses\` folder, unchanged
from upstream. `tools\release\make-release.ps1` refuses to build a zip without them.

### ViceHook 0.6.0 (`bundle\ViceHook.dll`): MIT, with CC BY 4.0 data and MinHook (BSD-2-Clause)

- Code: MIT, Copyright (c) 2026 Ethan Aldrich. Licence: `licenses\ViceHook-LICENSE.txt`.
- Its native name table (`data/natives-*.json` and the generated `natives.h`) comes from the GTA VI
  NativeDB of ScriptHook VI (commit `505c54a`, `nativedb/db/1794606036/native_table_full.json`,
  https://github.com/modpapi/scripthook-vi), licensed CC BY 4.0
  (https://creativecommons.org/licenses/by/4.0/). Licence text: `licenses\NativeDB-CC-BY-4.0.txt`.
- It links MinHook v1.3.3 by Tsuda Kageyu, Copyright (C) 2009-2017 Tsuda Kageyu, BSD 2-Clause, which
  includes the Hacker Disassembler Engine, Copyright (c) 2008-2009 Vyacheslav Patkov.
  Licence: `licenses\MinHook-LICENSE.txt`.

### Director (`bundle\lbench-director.asi`): MIT

This project's own in-game plugin, built from `director\`. Licence: `licenses\Director-LICENSE.txt`
(the same text as `director\LICENSE`). Its native tables are covered in section 2.

### PresentMon 2.6.1 (`bundle\PresentMon-2.6.1-x64.exe`): MIT

- Copyright (C) 2017-2024 Intel Corporation. Licence: `licenses\PresentMon-LICENSE.txt`.
- `licenses\PresentMon-THIRD_PARTY.txt` lists the notices PresentMon carries for its own dependencies
  (AMD ADL interface, NVAPI, CEF and others). They apply to the PresentMon binary, not to Medusa Bench.
- The exe is shipped unmodified, with Intel's signature.

## 2. Material this project contains

### Native names and ids (CC BY 4.0)

`manifest\*.toml` native ids and names, and the native tables in `director\`, are derived from the same
GTA VI NativeDB of ScriptHook VI (commit `505c54a`, https://github.com/modpapi/scripthook-vi,
`nativedb/db/1794606036/native_table_full.json`), licensed CC BY 4.0. Changes made: ids and names were
selected, renamed into Medusa Bench's own identifiers and combined with its own proof levels and argument
rules. No code from ScriptHook VI is used. The licence grants nothing over the game or any
material or trademark of its owners.

### Director (MIT)

`director\` is MIT, see `director\LICENSE`.

### Scene packs (CC BY 4.0)

`packs\*\pack.toml`, `anchors.toml` and `paths\*.toml` are CC BY 4.0, attribution "Medusa Bench (formerly Leonida Bench) scene
packs" (see each pack's `license` file), except for the positions below, which come from other projects and
keep their own licence.

### Positions in the scene packs (MIT, CC BY 4.0)

Most packs hold positions taken or worked out from the projects below. Changes made: positions were selected,
resampled, moved, raised, smoothed and re-aimed, and speeds and camera angles are Medusa Bench's own. No code of
these projects is in the packs. Each pack's `license` file names the sources it uses.

Releases 0.1.0 to 0.1.6 lacked these notices: they did not hold the VIrage and VISE copyright and permission
notices, and the `license` file of several packs wrongly said that no third-party data was used. Corrected in
0.1.7.

- **VIrage** (https://github.com/VIrage-bench/VIrage, commit `0b8baa49` of 2026-12-09): MIT, Copyright (c) 2026
  The VIrage Team. The recorded drive `tracks/zones/fast-drive.toml` is the source of every road route and flight
  path; two still or slow camera spots come from other files in `tracks/zones/`. Licence:
  `licenses\VIrage-LICENSE.txt`. VIrage changed its licence to GPL-3.0-or-later on 2026-12-15; the data here was
  taken from the earlier commit, whose `LICENSE` file is MIT.
  Shipped packs: `v02`, `v02-drive`, `v02-drive-fast`, `v02-drive-city`, `v02-night-flight`,
  `v02-night-highway-drive`, `v02-night-city-drive`, `v02-sky-day-core`, `v02-sky-night-core`.
- **VISE** (https://github.com/letilav0/VISE, commit `e7894d45` of 2026-12-10): MIT, Copyright (c) 2026 letilav0.
  Its point table `plugins/vise-menu/src/world_poi_catalog.hpp` is the source of the vista anchor `base-01-r1`
  and of the point the explosions and combat anchors are placed around. VISE took the table from
  https://github.com/shyncf-source/gta6-runtime-hashes, which has no licence file and says that credit is welcome
  but not required. Licence: `licenses\VISE-LICENSE.txt`.
  Its source and notes were also used for small parts of the program: in the Director plugin the fallback that gets
  the player out of a vehicle, the empty-seat and vehicle clean-up checks and the weather and crowd restore; in the
  detector the names and places of the runtimes it looks for. The source comments name the VISE file for each.
  Shipped packs: all except `v02-drive-fast`, `v02-drive-city` and `v02-night-city-drive`.
- **GTA VI Landmarks Data** (https://map.gtadb.org): CC BY 4.0
  (https://creativecommons.org/licenses/by/4.0/), Copyright (C) 2025-2026 GTADB.ORG and contributors, read from the
  copy in Kerosene (https://github.com/ACDevkit/Kerosene). The anchor `city-01-r2` was chosen by a density search
  over these positions and the VISE table; no position was copied. Licence text: `packs\LICENSE`.
  Shipped packs: `v02-sky-day-core`, `v02-sky-night-core`.

In the source tree the two MIT texts are in `tools\release\notices\`. Packs that are only in the source tree
(`packs\` folders that `packs\ship-list.txt` does not name, and `packs\test\`) use the same sources.

### Logo

The logo under `brand\` is the project author's own work and is not covered by the licences above; it is not
part of the release files unless the author says so.

## 3. Rust crates

Every crate comes from crates.io and is pinned in `Cargo.lock`. Where a crate offers a choice (OR), Medusa Bench
uses it under the first MIT or Apache-2.0 option, both compatible with GPL-3.0-or-later. The licence texts
are in each crate's source package (`LICENSE-MIT`, `LICENSE-APACHE` and similar); the release zip carries a
copy of them for every crate linked into the exes in `licenses\crates\<name>-<version>\` (one folder per
crate, collected by `tools\release\collect-crate-licenses.ps1`). Crates marked with *
are compiled only for non-Windows targets and are not part of a Windows build.

| Crate | Version | Licence |
|---|---|---|
| adler2 | 2.0.1 | 0BSD OR MIT OR Apache-2.0 |
| aho-corasick | 1.1.5 | Unlicense OR MIT |
| anstream | 1.0.1 | MIT OR Apache-2.0 |
| anstyle | 1.0.15 | MIT OR Apache-2.0 |
| anstyle-parse | 1.0.1 | MIT OR Apache-2.0 |
| anstyle-query | 1.1.6 | MIT OR Apache-2.0 |
| anstyle-wincon | 3.0.12 | MIT OR Apache-2.0 |
| bitflags | 2.13.2 | MIT OR Apache-2.0 |
| block-buffer | 0.12.2 | MIT OR Apache-2.0 |
| cfg-if | 1.0.5 | MIT OR Apache-2.0 |
| clap | 4.6.10 | MIT OR Apache-2.0 |
| clap_builder | 4.6.10 | MIT OR Apache-2.0 |
| clap_derive | 4.6.9 | MIT OR Apache-2.0 |
| clap_lex | 1.1.2 | MIT OR Apache-2.0 |
| colorchoice | 1.0.6 | MIT OR Apache-2.0 |
| const-oid | 0.10.3 | Apache-2.0 OR MIT |
| cpufeatures | 0.3.2 | MIT OR Apache-2.0 |
| crypto-common | 0.2.2 | MIT OR Apache-2.0 |
| digest | 0.11.3 | MIT OR Apache-2.0 |
| errno* | 0.3.15 | MIT OR Apache-2.0 |
| fastrand | 2.5.0 | Apache-2.0 OR MIT |
| getrandom | 0.4.4 | MIT OR Apache-2.0 |
| heck | 0.5.0 | MIT OR Apache-2.0 |
| hybrid-array | 0.4.16 | MIT OR Apache-2.0 |
| is_terminal_polyfill | 1.70.2 | MIT OR Apache-2.0 |
| itoa | 1.0.19 | MIT OR Apache-2.0 |
| libc* | 0.2.191 | MIT OR Apache-2.0 |
| linux-raw-sys* | 0.12.1 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT |
| memchr | 2.8.4 | Unlicense OR MIT |
| miniz_oxide | 0.9.1 | MIT OR Zlib OR Apache-2.0 |
| once_cell | 1.21.4 | MIT OR Apache-2.0 |
| once_cell_polyfill | 1.70.2 | MIT OR Apache-2.0 |
| proc-macro2 | 1.0.107 | MIT OR Apache-2.0 |
| quote | 1.0.47 | MIT OR Apache-2.0 |
| r-efi* | 7.2.0 | MIT OR Apache-2.0 OR LGPL-2.1-or-later |
| regex | 1.13.2 | MIT OR Apache-2.0 |
| regex-automata | 0.4.19 | MIT OR Apache-2.0 |
| regex-syntax | 0.8.12 | MIT OR Apache-2.0 |
| rustix* | 1.1.6 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT |
| serde | 1.0.230 | MIT OR Apache-2.0 |
| serde_core | 1.0.230 | MIT OR Apache-2.0 |
| serde_derive | 1.0.230 | MIT OR Apache-2.0 |
| serde_json | 1.0.157 | MIT OR Apache-2.0 |
| serde_spanned | 1.1.3 | MIT OR Apache-2.0 |
| sha2 | 0.11.3 | MIT OR Apache-2.0 |
| strsim | 0.11.1 | MIT |
| syn | 2.0.119 | MIT OR Apache-2.0 |
| syn | 3.0.10 | MIT OR Apache-2.0 |
| tempfile | 3.27.0 | MIT OR Apache-2.0 |
| toml | 1.2.3+spec-1.1.0 | MIT OR Apache-2.0 |
| toml_datetime | 1.1.3+spec-1.1.0 | MIT OR Apache-2.0 |
| toml_parser | 1.1.7+spec-1.1.0 | MIT OR Apache-2.0 |
| typenum | 1.20.1 | MIT OR Apache-2.0 |
| unicode-ident | 1.0.27 | (MIT OR Apache-2.0) AND Unicode-3.0 |
| utf8parse | 0.2.2 | Apache-2.0 OR MIT |
| windows | 0.101.0 | MIT OR Apache-2.0 |
| windows-collections | 0.101.0 | MIT OR Apache-2.0 |
| windows-core | 0.101.0 | MIT OR Apache-2.0 |
| windows-future | 0.101.0 | MIT OR Apache-2.0 |
| windows-implement | 0.101.0 | MIT OR Apache-2.0 |
| windows-interface | 0.101.0 | MIT OR Apache-2.0 |
| windows-link | 0.101.0 | MIT OR Apache-2.0 |
| windows-link | 0.2.1 | MIT OR Apache-2.0 |
| windows-numerics | 0.101.0 | MIT OR Apache-2.0 |
| windows-reference | 0.101.0 | MIT OR Apache-2.0 |
| windows-result | 0.101.0 | MIT OR Apache-2.0 |
| windows-strings | 0.101.0 | MIT OR Apache-2.0 |
| windows-sys | 0.61.2 | MIT OR Apache-2.0 |
| windows-threading | 0.101.0 | MIT OR Apache-2.0 |
| windows-time | 0.101.0 | MIT OR Apache-2.0 |
| winnow | 1.0.5 | MIT |
| zmij | 1.0.23 | MIT |

`r-efi` also offers LGPL-2.1-or-later as a choice; it is not used (and is not compiled on Windows).
`unicode-ident` includes data under Unicode-3.0 (`LICENSE-UNICODE` in its source package): permission is
granted to use and redistribute it provided the copyright and permission notice is kept.

Workspace crates (`mbench-*`) are this project's own code, GPL-3.0-or-later.
