# Third-party licences

<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

Medusa Bench itself is GPL-3.0-or-later (SPDX headers in each source file and `Cargo.toml`). This file
lists the third-party material it uses or refers to. It was written from the local `Cargo.lock`, the
licence fields of the crate sources in the local cargo registry and the licence files of the checked-out
ViceHook and PresentMon sources. Nothing was downloaded to make it. Regenerate the crate table whenever
`Cargo.lock` changes.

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
rules. No code from ScriptHook VI is used. The licence grants nothing over the game or any Rockstar Games
or Take-Two material or trademark.

### Director (MIT)

`director\` is MIT, see `director\LICENSE`.

### Scene packs (CC BY 4.0)

`packs\*\pack.toml`, `anchors.toml` and `paths\*.toml` are CC BY 4.0, attribution "Medusa Bench (formerly Leonida Bench) scene
packs" (see each pack's `license` file).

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
