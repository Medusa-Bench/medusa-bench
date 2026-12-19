# Dependencies

<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

mbench is GPL-3.0-or-later. Every dependency comes from crates.io (SR10; `Cargo.lock` is committed and
builds/tests use `--locked`). No git or path dependencies besides the workspace crates. All licences below
are MIT, Apache-2.0, Unlicense or Unicode-3.0 (or a choice including one of them), all GPL-3-compatible
(Apache-2.0 is compatible with GPL-3.0). No dependency crate does network access, and `mbench.exe` makes
none. The separate helper binary `mbench-fetch.exe` (P5b, RB12) downloads only the pinned PresentMon
asset and the update manifest and zip, and, only on the explicit `mbench-fetch upload` command after the
person approves it in the browser, sends the chosen result files to `https://medusabench.com` (fixed
host and paths, no redirects on POST), all through Windows WinHTTP: `winhttp.dll` is loaded at run time from System32 only
(`LoadLibraryExW(LOAD_LIBRARY_SEARCH_SYSTEM32)` + `GetProcAddress`) and is not a static import of
either binary.

## Direct dependencies and why

| Crate | Used by | Why |
|---|---|---|
| clap (derive) | lbench, mbench-logs, mbench-report, mbench-lab | CLI parsing |
| serde (derive), serde_json | all (mbench-lab: `lbench-labplan/1`) | typed JSON output (`lbench-detect/1`, `lbench-windows/1`, `lbench-run/1`, `lbench-share/1`). mbench-report enables serde_json's `float_roundtrip` feature (no new crate, no `Cargo.lock` change) so an imported `run.json` parses to the exact numbers it was written from. |
| sha2 | mbench-detect, mbench-report, mbench-presentmon, mbench-vicehook | streamed SHA-256 of pinned files; the CSP `style-src` hash of report.html's inline style |
| regex | mbench-core, mbench-detect, mbench-logs | linear-time matching (SR7) |
| windows | mbench-detect, mbench-lab (`GetDiskFreeSpaceExW`, read-only free-space query, from the already-listed `Win32_Storage_FileSystem` feature; no new crate), lbench (`mbench-detect/src/out.rs` and `guard.rs` use `MoveFileExW` and `GetFinalPathNameByHandleW` from the already-listed `Win32_Storage_FileSystem` feature; no feature was added) | Win32 + DXGI COM types (SetDefaultDllDirectories, LoadLibraryExW(System32), DXGI, registry, token SID). The `windows` crate is used instead of `windows-sys` because DXGI is COM: `windows-sys` has no interface types, and hand-written vtables would be riskier. |
| miniz_oxide (`default-features = false`, `with-alloc`) | mbench-report | raw DEFLATE for the `LB1.` share code (S3). Pure Rust, no `unsafe` in its public paths, no build script, no network. Decoding uses the low-level `inflate::core::decompress` with a fixed output buffer of cap + 1 bytes (64 KiB cap), so a deflate bomb stops at the cap, and the stream must consume the whole input. Chosen over `flate2` because flate2 adds a backend layer and C-backend features that are not needed. Licence MIT OR Zlib OR Apache-2.0. |
| tempfile (dev / test kit only) | mbench-testkit | temp dirs for fake trees |
| windows (S5a features) | mbench-presentmon (new features `Win32_Security_WinTrust`, `Win32_Security_Cryptography`, `Win32_System_ProcessStatus`; plus the already-listed `Win32_Security`, `Win32_Security_Authorization`, `Win32_Storage_FileSystem`, `Win32_System_LibraryLoader`, `Win32_System_Threading`), mbench-testkit (`Win32_Storage_FileSystem`, `GetShortPathNameW` for the 8.3 test) | No new crate, no new `Cargo.lock` package. The WinTrust and Cryptography features are used for struct layouts only: `wintrust.dll` and `crypt32.dll` are loaded at run time with `LoadLibraryExW(LOAD_LIBRARY_SEARCH_SYSTEM32)` + `GetProcAddress` and are never static imports (A#11 test bans them, with `tdh.dll`). Static imports added: `GetSecurityInfo`, `ConvertSidToStringSidW`, `GetAce`, `GetAclInformation`, `MapGenericMask`, `GetSecurityDescriptorOwner` / `Dacl` (advapi32, a KnownDLL); `GetFinalPathNameByHandleW`, `SetFilePointerEx`, `K32EnumProcessModules`, `K32GetModuleBaseNameW` (kernel32). |
| windows (S5b features) | mbench-presentmon (new features `Win32_System_Console` (`SetConsoleCtrlHandler`), `Win32_System_Diagnostics_Etw` (`ControlTraceW`, `QueryAllTracesW`, only in `etw.rs`), `Win32_System_JobObjects`, `Win32_System_Pipes` (`CreatePipe`), `Win32_System_SystemInformation` (`GetSystemDirectoryW`, `GetSystemWindowsDirectoryW`); a `testkit` cargo feature with no dependencies, never enabled by a normal dependency) | No new crate, no new `Cargo.lock` package (the lock gains only a `serde_json` dev-dependency edge of mbench-presentmon). All new static imports are kernel32 or advapi32 (KnownDLLs): `CreateProcessW`, `InitializeProcThreadAttributeList`, `UpdateProcThreadAttribute`, `DeleteProcThreadAttributeList`, `CreateJobObjectW`, `SetInformationJobObject`, `AssignProcessToJobObject`, `TerminateJobObject`, `QueryFullProcessImageNameW`, `ResumeThread`, `TerminateProcess`, `GetExitCodeProcess`, `SetHandleInformation`, `CreatePipe`, `SetConsoleCtrlHandler`, `GetSystemDirectoryW`, `GetSystemWindowsDirectoryW` (kernel32); `ControlTraceW`, `QueryAllTracesW` (advapi32). S5b step 5 (`pm capture`, `capture.rs`) adds only `OpenProcess` (kernel32) from the already-listed `Win32_System_Threading` feature. |
| windows (S5c features) | mbench-presentmon (new feature `Win32_System_Performance`, for `QueryPerformanceFrequency` (kernel32) when `pm capture` converts `TimeInQPC`, R1-1); mbench-testkit-helpers, test-only (`Win32_Graphics_Direct3D`, `Win32_Graphics_Direct3D11`, `Win32_Graphics_Dxgi`, `Win32_Graphics_Dxgi_Common`, `Win32_UI_WindowsAndMessaging`, `Win32_System_LibraryLoader` for the R5-3 `present-probe` frame source; the helpers crate is never a dependency of mbench.exe) | No new crate, no new `Cargo.lock` package. S5c also makes `mbench-core`, `regex`, `serde` and `serde_json` normal dependencies of mbench-presentmon (R5-1); all were already in `Cargo.lock` through mbench-core, so the lock gains only dependency edges. S5c step 3 adds the workspace edge mbench-report → mbench-presentmon (for `fg_evidence`, §8); again no new package. `cargo tree -e normal -p mbench-presentmon` does not list mbench-report (R1-3, gate `r1_3_presentmon_does_not_depend_on_report`). |
| windows (P5b) | mbench, `mbench-fetch` binary only | No new feature, no new crate, no new `Cargo.lock` package. The network code is confined to `crates/mbench/src/bin/mbench_fetch.rs` and uses only the already-listed `Win32_System_LibraryLoader` feature: `winhttp.dll` (a Windows system DLL) is loaded at run time with `LoadLibraryExW(LOAD_LIBRARY_SEARCH_SYSTEM32)` + `GetProcAddress` and its entry points (`WinHttpOpen`, `WinHttpConnect`, `WinHttpOpenRequest`, `WinHttpSendRequest`, `WinHttpReceiveResponse`, `WinHttpQueryHeaders`, `WinHttpQueryOption`, `WinHttpReadData`, `WinHttpSetOption`, `WinHttpSetTimeouts`, `WinHttpCloseHandle`) are called through typed function pointers, with the module handle kept alive. Neither `mbench.exe` nor `mbench-fetch.exe` statically imports `winhttp.dll`, `wininet.dll` or `ws2_32.dll` (gates `a11_import_table_allowlist` and the fetch import-table test), and it makes no other network calls. |

No PE crate: the VERSIONINFO / import reader is a small hand parser (`mbench-detect/src/pe.rs`), bounds-checked,
no mmap (SR7). Indirect crates are what the crates above pull in (`adler2`, the Adler-32 checksum, comes from
`miniz_oxide`; licence 0BSD OR MIT OR Apache-2.0); `windows-*` sub-crates, `windows-link`
and `windows-sys` come from `windows` / `tempfile`. `libc`, `rustix`, `linux-raw-sys`, `r-efi`, `errno`
are listed in `Cargo.lock` for other targets and are not compiled on Windows.

S6a adds the workspace crate `mbench-vicehook` (normal dependencies: mbench-core, mbench-detect,
mbench-presentmon, serde, serde_json, sha2; dev: mbench-lab, mbench-testkit). No new crate and no new
`Cargo.lock` package: the lock gains the member and the lbench -> mbench-vicehook edge only (gate
`s6_9_4_lock_package_set_unchanged`). It uses no `windows` feature and adds no static import to mbench.exe.

V1-0 adds the internal workspace crate `mbench-runtime` (normal dependencies: serde, serde_json; no build
script). It holds the compiled-in runtime profile `larp` (`profiles/larp.json`, embedded with `include_str!`;
never read from disk at run time) and is a normal dependency of mbench-logs, mbench-lab, mbench-detect,
mbench-report and mbench-vicehook. No new crates.io crate: the lock gains the path member `mbench-runtime 0.1.0`
(no `source` line) and its dependency edges only (gate `s6_9_4_lock_package_set_unchanged`, G1).
V1-P: `lbench` (the binary crate) gains `mbench-runtime` as a dev-dependency only, so its CLI arm-gate test
(`crates/mbench/tests/vh.rs`) can read the embedded test-copy pins it checks against; the lock gains that one
dependency edge of `lbench`, no package.

V1-1 adds the internal workspace crate `mbench-sweep` (normal dependencies: mbench-core, mbench-detect,
mbench-logs, mbench-runtime, mbench-stats, getrandom `=0.4.4` without features, serde, serde_json, sha2,
windows; dev: mbench-testkit; no build script). It is the T0 sweep runner behind `mbench sweep`. No new
crates.io crate and no new `windows` package: the lock gains the path member `mbench-sweep 0.1.0` (no
`source` line) and its dependency edges only (gate `s6_9_4_lock_package_set_unchanged`, named V1-1 edit of
`LOCK_MEMBERS`). Its `windows` features (Security, Storage_FileSystem, Diagnostics_ToolHelp, JobObjects,
SystemInformation, Threading, IO) add only kernel32/advapi32 imports (KnownDLLs). Its `testkit` feature
(the arm-gate test seam) is never enabled in the normal graph of lbench (gate A10c).

N6 adds the internal workspace crate `mbench-ui` (library plus the `lbench-launcher` Win32 binary; normal
dependencies: mbench-detect, mbench-runtime, mbench-score, mbench-sweep, mbench-vicehook, windows; dev:
mbench-testkit; no build script). It is the launcher window and progress overlay. No new crates.io crate and
no new `windows` package: the lock gains the path member `mbench-ui 0.1.0` (no `source` line) and its edges
only (gate `s6_9_4_lock_package_set_unchanged`, named N6 edit of `LOCK_MEMBERS`). Its `windows` features
(Foundation, Graphics_Gdi, Diagnostics_ToolHelp, JobObjects, LibraryLoader, SystemInformation, Threading,
UI_WindowsAndMessaging) add only kernel32, user32 and gdi32 imports (KnownDLLs). It enables no
Diagnostics_Debug, System_Memory or Networking feature (gates in `crates/mbench-ui/tests/gates.rs`). Its one
process-creation file is `crates/mbench-ui/src/spawn.rs` (gate `s5_14b_process_creation_only_in_spawn`).

## Import-table exceptions (SR1, A#11)

The import-table test allows KnownDLLs (read from this PC's registry), ntdll, kernel32, kernelbase,
`api-ms-win-*` and `ext-ms-*`. Anything else must be justified here, one line each:

- import: bcryptprimitives.dll: imported by Rust std (`ProcessPrng`, seeds HashMap keys). It is not a
  KnownDLL, but the system loads it into every process before the exe's imports are resolved, so a planted copy
  is never used: the A#12 canary test plants a loadable `bcryptprimitives.dll` beside mbench.exe and in the
  CWD and proves it is never loaded.

`mbench-fetch.exe` (P5b) is a separate helper binary, not `mbench.exe`: it loads `winhttp.dll` (the
Windows WinHTTP client, for the pinned PresentMon download, the update check and download, and the
approved result upload) at run time from System32 only and
does not import it. Neither binary may ever import `winhttp.dll`, `wininet.dll` or `ws2_32.dll`; the
import-table allowlist above applies to both.

`oleaut32.dll` (pulled in by `windows-core`) and `advapi32.dll` are KnownDLLs. `dxgi.dll` / `d3d12.dll` are
never imported: dxgi.dll is loaded at run time from System32 only.

V1-3 adds the internal workspace crate `mbench-pack` (normal dependencies: mbench-detect, mbench-runtime,
serde, serde_json, sha2, toml, getrandom, windows; dev: mbench-testkit; no build script) and one crates.io crate, `toml`,
used only by mbench-pack (gate `v1_3_toml_only_in_lbench_pack_and_no_unbounded`; profiles stay JSON, E3-8).
`toml` is pinned `=1.2.3` with `default-features = false` and features `parse` + `serde` only: no `std`
(not needed by the pinned version), no `display`, never `unbounded` (the parser keeps its built-in recursion
limit of 80) or `preserve_order`. The lock gains exactly these registry packages (named set
`V13_REGISTRY_ADDS` in `s6_9_4_lock_package_set_unchanged`, each with its crates.io source and checksum):

| Crate | Version | Licence | Why |
|---|---|---|---|
| `toml` | 1.2.3+spec-1.1.0 | MIT OR Apache-2.0 | parses scene-pack TOML (`lbench-scenepack/1`) and the compiled-in manifest/vocabularies; pure Rust, no build script, no network |
| `toml_parser` | 1.1.7+spec-1.1.0 | MIT OR Apache-2.0 | the TOML lexer/parser behind `toml`'s `parse` feature (holds the recursion guard) |
| `toml_datetime` | 1.1.3+spec-1.1.0 | MIT OR Apache-2.0 | TOML date-time values (a required dependency of `toml`) |
| `serde_spanned` | 1.1.3 | MIT OR Apache-2.0 | span-carrying values for `toml`'s serde support |
| `winnow` | 1.0.5 | MIT | parser combinators used by `toml_parser` |

`windows` features used by mbench-pack (no new crate, no new static import DLL): `Win32_System_Threading`
(`CreateEventW`, `OpenEventW` for the arm event), `Win32_Foundation` (`GetHandleInformation`, `CloseHandle`) and
`Win32_Storage_FileSystem` (`GetFileInformationByHandle`, `GetFinalPathNameByHandleW`); all kernel32. The
one-launch nonce comes from `getrandom` 0.4.4 (already in `Cargo.lock`, `default-features = false`, no new
package), which calls `ProcessPrng` in bcryptprimitives.dll as Rust std already does; `BCryptGenRandom` was
not used because bcrypt.dll is not a KnownDLL and the A#11 import allowlist refuses it. The pack files are
opened only through `mbench_detect::fsread::open_read_deny_write`.

## All crates in Cargo.lock

`proc-macro` and `build.rs` mark crates that run code at build time.

| Crate | Version | Licence | Build-time code |
|---|---|---|---|
| adler2 | 2.0.1 | 0BSD OR MIT OR Apache-2.0 |  |
| aho-corasick | 1.1.5 | Unlicense OR MIT |  |
| anstream | 1.0.1 | MIT OR Apache-2.0 |  |
| anstyle | 1.0.15 | MIT OR Apache-2.0 |  |
| anstyle-parse | 1.0.1 | MIT OR Apache-2.0 |  |
| anstyle-query | 1.1.6 | MIT OR Apache-2.0 |  |
| anstyle-wincon | 3.0.12 | MIT OR Apache-2.0 |  |
| bitflags | 2.13.2 | MIT OR Apache-2.0 |  |
| block-buffer | 0.12.2 | MIT OR Apache-2.0 |  |
| cfg-if | 1.0.5 | MIT OR Apache-2.0 |  |
| clap | 4.6.10 | MIT OR Apache-2.0 |  |
| clap_builder | 4.6.10 | MIT OR Apache-2.0 |  |
| clap_derive | 4.6.9 | MIT OR Apache-2.0 | proc-macro |
| clap_lex | 1.1.2 | MIT OR Apache-2.0 |  |
| colorchoice | 1.0.6 | MIT OR Apache-2.0 |  |
| const-oid | 0.10.3 | Apache-2.0 OR MIT |  |
| cpufeatures | 0.3.2 | MIT OR Apache-2.0 | build.rs |
| crypto-common | 0.2.2 | MIT OR Apache-2.0 |  |
| digest | 0.11.3 | MIT OR Apache-2.0 |  |
| errno | 0.3.15 | MIT OR Apache-2.0 |  |
| fastrand | 2.5.0 | Apache-2.0 OR MIT |  |
| getrandom | 0.4.4 | MIT OR Apache-2.0 | build.rs |
| heck | 0.5.0 | MIT OR Apache-2.0 |  |
| hybrid-array | 0.4.16 | MIT OR Apache-2.0 |  |
| is_terminal_polyfill | 1.70.2 | MIT OR Apache-2.0 |  |
| itoa | 1.0.19 | MIT OR Apache-2.0 |  |
| libc | 0.2.191 | MIT OR Apache-2.0 | build.rs |
| linux-raw-sys | 0.12.1 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT |  |
| memchr | 2.8.4 | Unlicense OR MIT |  |
| miniz_oxide | 0.9.1 | MIT OR Zlib OR Apache-2.0 |  |
| once_cell | 1.21.4 | MIT OR Apache-2.0 |  |
| once_cell_polyfill | 1.70.2 | MIT OR Apache-2.0 |  |
| proc-macro2 | 1.0.107 | MIT OR Apache-2.0 | build.rs |
| quote | 1.0.47 | MIT OR Apache-2.0 | build.rs |
| r-efi | 7.2.0 | MIT OR Apache-2.0 OR LGPL-2.1-or-later |  |
| regex | 1.13.2 | MIT OR Apache-2.0 |  |
| regex-automata | 0.4.19 | MIT OR Apache-2.0 |  |
| regex-syntax | 0.8.12 | MIT OR Apache-2.0 |  |
| rustix | 1.1.6 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | build.rs |
| serde | 1.0.230 | MIT OR Apache-2.0 | build.rs |
| serde_core | 1.0.230 | MIT OR Apache-2.0 | build.rs |
| serde_derive | 1.0.230 | MIT OR Apache-2.0 | proc-macro |
| serde_json | 1.0.157 | MIT OR Apache-2.0 | build.rs |
| serde_spanned | 1.1.3 | MIT OR Apache-2.0 |  |
| sha2 | 0.11.3 | MIT OR Apache-2.0 |  |
| strsim | 0.11.1 | MIT |  |
| syn | 2.0.119 | MIT OR Apache-2.0 |  |
| syn | 3.0.10 | MIT OR Apache-2.0 |  |
| tempfile | 3.27.0 | MIT OR Apache-2.0 |  |
| toml | 1.2.3+spec-1.1.0 | MIT OR Apache-2.0 |  |
| toml_datetime | 1.1.3+spec-1.1.0 | MIT OR Apache-2.0 |  |
| toml_parser | 1.1.7+spec-1.1.0 | MIT OR Apache-2.0 |  |
| typenum | 1.20.1 | MIT OR Apache-2.0 |  |
| unicode-ident | 1.0.27 | (MIT OR Apache-2.0) AND Unicode-3.0 |  |
| utf8parse | 0.2.2 | Apache-2.0 OR MIT |  |
| windows | 0.101.0 | MIT OR Apache-2.0 |  |
| windows-collections | 0.101.0 | MIT OR Apache-2.0 |  |
| windows-core | 0.101.0 | MIT OR Apache-2.0 |  |
| windows-future | 0.101.0 | MIT OR Apache-2.0 |  |
| windows-implement | 0.101.0 | MIT OR Apache-2.0 | proc-macro |
| windows-interface | 0.101.0 | MIT OR Apache-2.0 | proc-macro |
| windows-link | 0.101.0 | MIT OR Apache-2.0 |  |
| windows-link | 0.2.1 | MIT OR Apache-2.0 |  |
| windows-numerics | 0.101.0 | MIT OR Apache-2.0 |  |
| windows-reference | 0.101.0 | MIT OR Apache-2.0 |  |
| windows-result | 0.101.0 | MIT OR Apache-2.0 |  |
| windows-strings | 0.101.0 | MIT OR Apache-2.0 |  |
| windows-sys | 0.61.2 | MIT OR Apache-2.0 |  |
| windows-threading | 0.101.0 | MIT OR Apache-2.0 |  |
| windows-time | 0.101.0 | MIT OR Apache-2.0 |  |
| winnow | 1.0.5 | MIT |  |
| zmij | 1.0.23 | MIT | build.rs |

## S4 notes: lab plan walk budget

`mbench lab plan` walks the package read-only with a budget of 2,000,000 entries / 120 s (`SCAN_TRUNCATED`, a refusal, when exceeded). The reason: the real install's `cache\shaders` alone holds about 275,000 files, and the slot walk, the seed trees and the cache trees are all counted, so the generic detect budget would truncate a real package. Every planned source path is also checked component by component from the package root (`PACKAGE_REPARSE`, exit 3, on any junction or other reparse/offline entry), because Windows follows junctions in intermediate path components.

## External binary: PresentMon 2.6.1 (S5a, step 0)

mbench never downloads anything. This exe was installed once, by hand, outside the repo; nothing under `tools\` is committed.

- Source: https://github.com/GameTechDev/PresentMon/releases/tag/v2.6.1 (latest stable on 2026-12-11), asset `PresentMon-2.6.1-x64.exe` only, fetched with `gh release download` into a new empty temp folder; never run from there; the download folder was deleted after the copy.
- Size: 980,320 bytes.
- SHA-256: `809c339627136cb618b1c702a330045614d90bed42a9a4c74f0d817d8142845a` (equal to the GitHub release digest; recomputed after download and again after the copy).
- Authenticode (`Get-AuthenticodeSignature`): `Status = Valid`; signer subject `CN=Intel Corporation, O=Intel Corporation, S=California, C=US` (subject RDN `O=` parsed exactly: `Intel Corporation`); leaf SHA-1 thumbprint `BF07AF4995EFFDB3CAA3466D6AB616136A1762CC`; certificate not after 2027-08-02; timestamped (`TimeStamperCertificate` present: `CN=Sectigo Public Time Stamping Signer R37, O=Sectigo Limited`).
- Licence: MIT.
- Download date: 2026-12-11.
- Pinned in `crates/mbench-presentmon/src/pin.rs` (`PM_VERSION`, `PM_ASSET`, `PM_SIZE`, `PM_SHA256`, `PM_SIGNER_O`, `PM_SIGNER_THUMBPRINT`). mbench finds it only through `--presentmon <file>` or `MBENCH_PRESENTMON` (no PATH lookup, no implicit location) and verifies it before every use (`mbench pm verify-exe`).
- Location: `tools\presentmon\` beside the repo (benchmark folder), holding only this file. Protected DACL set at install (`icacls <dir> /inheritance:r /grant:r *S-1-5-18:(OI)(CI)F *S-1-5-32-544:(OI)(CI)F "%USERNAME%":(OI)(CI)F`). `icacls` listing after install (account name redacted):

```
tools\presentmon  <current user>:(OI)(CI)(F)
                   BUILTIN\Administrators:(OI)(CI)(F)
                   NT AUTHORITY\SYSTEM:(OI)(CI)(F)
tools\presentmon\PresentMon-2.6.1-x64.exe  <current user>:(I)(F)
                                            BUILTIN\Administrators:(I)(F)
                                            NT AUTHORITY\SYSTEM:(I)(F)
```

  The folder has no inherited ACE; the file's three ACEs are inherited from that protected folder.
- Import table of the exe (§3.4, S1 PE parser, test `s3_4_exe_imports_are_system32`): `advapi32.dll`, `kernel32.dll`, `shell32.dll`, `tdh.dll`, `user32.dll`. All are System32 DLLs; `tdh.dll` is the only one that is not a KnownDLL on this PC. It is covered in S5b by the clean-folder rule (the exe's folder holds nothing else), the prefer-System32 image-load policy and the System32 working directory.
- Signature check and network (SEC5-9): `WinVerifyTrust` runs with `WTD_UI_NONE`, `WTD_REVOKE_NONE`, `WTD_CACHE_ONLY_URL_RETRIEVAL`, on the held deny-write handle, after the pinned hash matched (so it only parses the pinned bytes). Revocation is not checked because the hash is pinned. Modules observed in lbench after `pm verify-exe` on this PC: `advapi32`, `bcrypt`, `bcryptprimitives`, `combase`, `crypt32`, `cryptbase`, `cryptnet`, `cryptsp`, `gpapi`, `imagehlp`, `kernel32`, `kernelbase`, `msasn1`, `msvcp_win`, `msvcrt`, `ntdll`, `ntmarta`, `oleaut32`, `profapi`, `rpcrt4`, `rsaenh`, `sechost`, `shcore`, `ucrtbase`, `wintrust`. `cryptnet.dll` is loaded by crypt32 even with cache-only retrieval, so it is reported as flag `PM_CRYPTNET_LOADED`, not refused; `winhttp.dll` / `wininet.dll` loaded would be `PM_NET_MODULE_LOADED` (exit 3).
- Folder ACL rule (SEC5-3 d2): note that `%TEMP%` on this PC grants modify rights to accounts other than the user, SYSTEM and Administrators, so a copy of the exe in a plain temp folder is refused with `PM_DIR_WEAK_ACL`; the tests place their copies in a temp folder carrying the step-0 DACL (`mbench_testkit::protected_temp`).
- S5b process launch (`spawn.rs`): the child gets `lpApplicationName` = the verified final path, a handle list of exactly {NUL stdin, stdout and stderr pipe write ends}, the image-load mitigations prefer-System32 / no-remote / no-low-label (always on), an environment of `SystemDrive`, `SystemRoot`, `TEMP`, `TMP`, `windir` only, CWD = System32, and a job with kill-on-close, die-on-unhandled-exception, `ActiveProcessLimit = 1` and 1 GiB process memory. The image path is checked while the child is still suspended.
- S5b self-test observation (2026-12-11, this PC, non-elevated, Performance Log Users): PresentMon 2.6.1 ran under those mitigations, the `lbench-<pid>-<nonce>` real-time session was seen running by lbench's 100 ms query, PresentMon exited 0 after `--timed 2`, and **2.6.1 wrote no `capture.csv`** when no frame arrived (lbench presents none). So the pinned header `PM261_HEADER_LBENCH` (`cmd.rs`, from §0.4) is not yet confirmed against a real file; the S5-13a capture against the sleeping helper is the next place to confirm it. Afterwards `logman query -ets` listed no `lbench-` session and the `%TEMP%` listing was unchanged.
- Access-denied detection: PresentMon's stdout/stderr are matched only against the fixed lowercase substring `access denied` (the testkit fake prints "error: failed to start trace session: access denied.", the wording of plan §4.4; the exact 2.6.1 source line was not re-read in S5b step 4 and could not be observed here, since this account is permitted); the text is never printed.
- Argument encoding (SEC5-7, corrected in S5d R6-4c): PresentMon 2.6.1's console app is `wmain(int argc, wchar_t** argv)` (`PresentMon/MainThread.cpp` line 220 at tag v2.6.1, re-read read-only with `gh api` on 2026-12-11; the S5b note in `cmd.rs` had called it a narrow entry point, which was wrong). The rule is unchanged: lbench passes only printable ASCII without `"` in every argument, argv[0] included (`PM_PATH_NOT_ASCII`, exit 2, before any spawn), because that makes every view of each argument identical: the command-line quoting, the wide `argv`, and any narrow conversion PresentMon may make internally.
- pm out folder (R4-1): `pm self-test` and `pm capture` stage only in the pm out folder: `--out DIR` (must exist) or the default `%LOCALAPPDATA%\lbench\pm\`, created with a protected DACL (current user and SYSTEM only, no inheritance). lbench creates nothing under `%TEMP%`. The out folder and every folder above it up to the volume root are checked before any staging folder exists (`PM_OUT_DIR_WEAK_ACL`, exit 3, if an account other than the user, SYSTEM, Administrators or TrustedInstaller may rename, delete or re-permission it). Consequence on this PC: an explicit `--out` under `%TEMP%` or under `C:\Games\...` is refused; the default folder passes. To undo S5b on a PC, remove `%LOCALAPPDATA%\lbench\` and `%LOCALAPPDATA%\lbench-test\` (test stand-ins) by hand if present.
- `pm capture` (S5b interim, `capture.rs`; superseded by the S5c wiring below): there was no ingest yet, so `--keep-csv` was required (without it: `PM_INGEST_UNAVAILABLE`, exit 2, before the exe or the target is looked at). The target is refused if it is pid 0, 4 or lbench itself (`PM_PID_REFUSED`), or cannot be opened with `PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE` (`PM_PID_NOT_FOUND`); that handle is held until PresentMon exits, and if the target has exited right before the spawn the run stops with `PM_PID_EXITED` (SEC5-11). On success only `capture.csv` (private: process name, pid, swap chain) is moved into the out folder, never replacing an existing file; every failure leaves nothing there.
- S5-13a observation (2026-12-11, this PC, non-elevated): `pm capture --pid <testkit sleeping helper> --seconds 3 --keep-csv` ran PresentMon 2.6.1, which exited 0 after `--timed 3`; **again no `capture.csv` was written** (the helper presents no frames), so nothing was kept and lbench reported `PM_CAPTURE_NO_CSV`. `PM261_HEADER_LBENCH` therefore remains unconfirmed against a real 2.6.1 file until a capture of a presenting process (a later, user-approved session). No `lbench-` ETW session was left.
- Test-only code in release (SEC5-12): the `testkit` feature of `mbench-presentmon` (the `VerifiedExe::for_test` constructor and the `pm capture` pre-spawn test hook) is never enabled by a normal dependency. Gate: `cargo tree -e features,normal -p lbench --locked --offline` must not show `mbench-presentmon feature "testkit"`; a probe copy of the workspace that enables it makes the gate fire.
- S5c CSV facts (PresentMon 2.6.1 source `PresentMon/CsvOutput.cpp` at tag v2.6.1, read-only; and a real 2.6.1 file written on this PC on 2026-12-11 through the S5b capture path against the test's own `present-probe`, with display and GPU tracking switched off for that diagnostic run only): the file is opened with `_wfopen_s(.., L"w,ccs=UTF-8")` and starts with a UTF-8 BOM (`EF BB BF`); lines end in CRLF; `MsBetweenPresents`, `MsBetweenDisplayChange`, `MsInPresentAPI`, `MsRenderPresentLatency` and `TimeInSeconds` carry 14 fraction digits (`%.*lf`, `DBL_DIG - 1`), other ms columns 4; `DisplayTimeAbs` is milliseconds since the session start (`%.4lf`), not QPC ticks; `AnimationTime` is milliseconds since the first application frame. The ingest (`csv.rs`) strips the BOM, accepts up to 14 fraction digits and range-checks `DisplayTimeAbs` / `AnimationTime` as timestamps. All 2,238 data rows of that file passed the field validators.
- R5-3 step 1 (header confirmation with the full lbench argument vector): not met yet on 2026-12-11. With display tracking on, PresentMon 2.6.1 completed no present of `present-probe` (no user input for about 8.5 hours with a 15-minute display timeout, so the display was most likely off and no present was displayed; inferred, not measured), and the S5b interim `pm capture` reported `absent`. `PM261_HEADER_LBENCH` was re-derived from both `WriteCsvHeader` specialisations at v2.6.1 for exactly the lbench flags and matches; the real-file confirmation is still owed.
- R5-3 steps 1 and 2, S5c session B (2026-12-11, about 08:55 local): the real-exe test `r5_3_real_capture_header_and_ingest` (`crates/mbench/tests/pm_capture.rs`) ran `pm capture` (now wired to the ingest) twice for 15 s against the test's own `present-probe`; PresentMon 2.6.1 exited 0, its session was seen running and was gone afterwards, but **again no `capture.csv`** was written (`PM_CAPTURE_TOO_SHORT`, nothing in `--out`). `GetLastInputInfo` read 538 minutes without input, so the display was most likely still off (inferred, not measured; lbench did not wake it). **R5-A3 is not met**: the recorded first line and row count are still owed, from a run with the display awake: `set MBENCH_PRESENTMON=<pinned exe>` then `cargo test --locked -p lbench --test pm_capture -- --nocapture r5_3_real_capture_header_and_ingest`. The test strips one leading UTF-8 BOM before the byte comparison with `PM261_HEADER_LBENCH` (the BOM is a 2.6.1 fact, above) and prints the BOM presence and the row counts as `recorded:` lines.
- R5-A3 diagnosis, S5c fix pass (2026-12-11, about 09:10 local; the verifier's rerun at a240166 failed the same way): the frame source is not the cause. `present-probe` alone ran 1,403 presents in 5 s with every `Present` returning `S_OK`, which is the panel's 280 Hz refresh, so vsync was still ticking. PresentMon 2.6.1, run directly against that probe only (non-elevated, Performance Log Users, session names `lbench-diag-*`, each gone afterwards), wrote CSV rows only with both `--no_track_gpu` and `--no_track_display`; with either tracking left on, including the lbench flag set, it wrote nothing, not even a header. The same held offline: a 3 s file trace of PresentMon's own providers (`logman`, deleted after use) analysed with `--etl_file` gave 0 rows for every process with tracking on and 842 rows for the probe with both trackings off, also when the trace started before the probe did (so missing rundown of an existing GPU context is ruled out). So on this PC, at that time, 2.6.1 completed no present system-wide through its DxgKrnl GPU/display path. Not established: whether the cause is the display being in power save (538+ minutes without input, session unlocked) or something that persists with the display awake (non-elevated tracing, or the OS build / GPU driver). lbench was not changed for this: switching tracking off would drop the display and frame-type columns that `fg_evidence` needs. **R5-A3 stays not met.** Recheck with the display awake and a user present: the command in the previous item. If it still writes no `capture.csv` with the display on, the next step is a main-session decision (the pinned version, or elevation, which mbench never does itself), not an lbench code change.
- S5c `pm capture` (`capture.rs`, S5-13b, SEC5-1b): `--keep-csv` is optional. After a normal PresentMon exit: no `capture.csv` → `PM_CAPTURE_TOO_SHORT` (exit 5); otherwise the §5 ingest with provenance `MbenchCapture { exe_sha256 = the verified exe's SHA-256 }`, the pinned header (BOM tolerated; drift → `PM_CSV_HEADER_DRIFT` with `header_cols` / `header_first_diff`, integers only), the target PID and this machine's `QueryPerformanceFrequency`. An ingest refusal or an `Invalid` summary → its code, exit 5, and nothing reaches the out folder (the summary is still printed: numbers and codes only). A `Valid` summary passes the SR3 privacy self-test (exit 4) and then `summary.json` (shareable) and `capture.json` (private series, `{summary, private}`), plus `capture.csv` with `--keep-csv`, are promoted together; an existing file of the same name refuses the whole set (`PM_KEEP_FAILED`, exit 3), replacing nothing. JSON schema of the command's report: `lbench-pmcapturerun/1`.
- S5c `pm ingest <csv> [--pid N] [--qpc-freq HZ] [--out DIR] [--include-private] [--json]` (`lbench-pmingest/1`): provenance is always `External`, so a user-supplied CSV can never clear `FG_UNMEASURED`. Without `--qpc-freq`, a `TimeInQPC` file is converted with this machine's frequency and flagged `PM_QPC_FREQ_ASSUMED`. Without `--out` nothing is written (S5-25c). `--out` must exist, passes the R4-1 out-dir rule, and receives `summary.json` + `capture.json` for a `Valid` capture only. `--include-private` adds the private series to the printed output; `report --import` refuses that output (`IMPORT_JSON`). Exit codes: 0 valid; 2 path refused, file missing, QPC frequency outside `1..=10^10`, `--out` missing; 3 not a plain file, out folder refused, file already present; 4 privacy self-test; 5 CSV refused or capture not valid.
- S5c S3 binding (§8, SEC5-4, R1-2, R5-2): the run input's `presentmon` is optional and never copied; a launch's in-memory `presentmon` is true only when its `pm_capture { path, sha256 }` names a `summary.json` (≤ 64 KiB; ≤ 4 MiB over all launches, `RUNINPUT_PM_TOO_LARGE`) whose SHA-256 matches (`RUNINPUT_PM_HASH`), which parses as a `PmSummary` (a `capture.json` does not) and passes `check_invariants` (`RUNINPUT_PM_INCONSISTENT`), and for which `fg_evidence` returns `Measured` against the launch's Tier-0 whole-scene rendered fps (15 % relative to the launch value). `presentmon: true` without a capture → `RUNINPUT_PM_UNBACKED`; `presentmon: false` with one → `RUNINPUT_PM_CONFLICT` (all exit 3). This is a **hash-bound, self-attested capture**, not a validated one: only captures with provenance `MbenchCapture` and the pinned exe's hash count, but a run-input author can still forge a consistent summary. When a capture does not count, its reason is one of 9 new info (`I`) codes (`PM_CAPTURE_INVALID`, `PM_NO_FRAMETYPE`, `PM_FRAMETYPE_UNKNOWN`, `PM_EXTERNAL_CAPTURE`, `PM_LAUNCH_FPS_UNAVAILABLE`, `PM_CAPTURE_TOO_SHORT`, `PM_LAUNCH_MISMATCH`, `PM_FG_CONFIG_MISMATCH`, `PM_FG_NOT_TYPED`) next to `FG_UNMEASURED`; they never change the verdict.
- S5d S3 binding (R6-1, R6-2; amends the S5c item above): a launch's `presentmon` is now true only when, in addition, (1c) the summary is bound to exactly that launch: `PmSummary.launch_id` (optional, a `SafeToken`, written by `pm capture --launch-id <ID>`, absent from the JSON when unset so an unbound summary is byte for byte an S5c summary) must equal the run-input launch's `id`, byte for byte, and must not be empty. The binding is **per run input, by launch id, inside the hashed summary bytes, self-attested; not bound to a time, session or log**. Re-using a launch id across sessions with an old `summary.json` is not detected, apart from the rendered-fps check (step 4); launch ids such as `m1` are routinely re-used, so keep one capture folder per session. One summary file may be referenced by several launches (each reference is still read, hashed and counted against the 4 MiB budget), but it clears at most one of them; the others get `FG_UNMEASURED` + `PM_LAUNCH_MISMATCH`. A summary without `launch_id` (`pm ingest`, or `pm capture` without the flag) can never clear `FG_UNMEASURED`. Check order: 1 (invalid, no frame type, unknown rows) → 1b (external or other exe hash) → 1c (launch id) → 2 (launch fps) → 3 → 4 → 5.
  - `PM_LAUNCH_MISMATCH` has two causes (SEC-S5d-5): the summary is bound to another launch id or to none (step 1c), or the launch's rendered fps is outside `LAUNCH_TOLERANCE` (15 %) of the capture's application fps (step 4). The report does not say which.
  - Frame-generation minimum (R6-1, SEC-S5d-4): an FG on / unknown launch needs at least `MIN_FG_ROWS = 120` generated rows (`n_intel_xefg + n_amd_afmf + n_amd_fsr_fg`, any mix of the three kinds); fewer, 0 included, or an overflowing count → `PM_FG_NOT_TYPED` (the overflow case failed open before S5d). It is an absolute count of generated rows, not a share of frames: a valid capture with 3000 application rows and 120 generated rows clears an FG-on launch. It applies to FG on / unknown only; an FG-off launch still needs exactly 0 generated rows (`PM_FG_CONFIG_MISMATCH` otherwise), plus a `Valid` capture (≥ 300 application rows, ≥ 10 s). The committed fixtures hold 361 generated rows (xefg2x, amdmix, multi) or 0 (fgoff), so none moves across the threshold.
  - `--launch-id` handling (SEC-R6-1, SEC-R6-2, SEC-S5d-2): validated as the first step of `pm capture`, before PresentMon is located: not UTF-8, empty, or not 1 to 32 characters from `A-Z a-z 0-9 . _ + -` → `PM_LAUNCH_ID_INVALID` (exit 2) with a fixed text that never contains the value; an id that holds this PC's user or host name → `PRIVACY_HIT` (exit 4) before anything starts. The id is copied into the summary only; it never reaches a PresentMon argument, an ETW session name or a path. clap never judges or echoes a value it accepts. A value that starts with `-` given as a separate argument is not accepted as a value; observed with clap 4.6.10 on 2026-12-11 for `--launch-id -zq7marker` (human and `--json`): clap's own usage error on stderr, `error: unexpected argument '-z' found` plus the `Usage:` line (the token is read as the short-flag cluster `-z...`; only `-z` is echoed, not the whole token), nothing on stdout, exit 2, nothing located, started or created (pinned by `r6_a5_launch_id_hyphen_separate_is_clap_error`). An id that starts with `-` is valid and is given as `--launch-id=-m1`.
  - `pm capture` human output shows `launch: <id>`, or `launch: none (this summary cannot clear FG_UNMEASURED; capture again with --launch-id)`, for lbench captures.
  - Rollback: reverting S5d makes any summary written with `launch_id` unparseable for the S5c build (`deny_unknown_fields` → `INPUT_JSON`); none exists on this PC while R5-A3 is open.
- R5-A3 status after S5d (R6-3): **open, with a narrowed claim.** S5 is complete on this claim: `pm capture` ingest, `fg_evidence` and the S3 binding are verified on synthetic CSVs, fake runners and real-exe self-tests only. On this PC PresentMon 2.6.1 with GPU and display tracking writes no CSV (the R5-A3 diagnosis above), so `PM261_HEADER_LBENCH` for the lbench flag set, and real-capture ingest, are unconfirmed, and until then no real capture can clear `FG_UNMEASURED` here. The recheck happens only at a re-pin to PresentMon 2.7.0, in a later separate slice (new pin, hash and signature verification, header re-derivation, then the R5-3 steps rerun); `r5_3_real_capture_header_and_ingest` stays as that recheck, and its known failure when run with `MBENCH_PRESENTMON` set is expected, not a regression. New evidence, not a status change: during the S5d gate (2026-12-11, `MBENCH_PRESENTMON` set to the pinned exe, the display apparently awake) `r5_3_real_capture_header_and_ingest` **passed**: exit 0 twice, first line equal to `PM261_HEADER_LBENCH` with a UTF-8 BOM, run 1 4040 rows (all application, app fps ≈ 280), run 2 3972 rows, both `Valid`. Whether this closes R5-A3 (and lifts the narrowed claim) is a main-session decision; until it is made the narrowed claim above stands.
- R5-A3 **MET** (2026-12-11, commit d5d6bd9): a fresh verifier ran the real-capture test `r5_3_real_capture_header_and_ingest` 3/3 PASS on master d5d6bd9 (6 captures of lbench's own `present-probe`). The first line equals `PM261_HEADER_LBENCH` byte for byte after BOM and CR removal; the UTF-8 BOM is present; line endings are CRLF; 3930-4181 application rows per run at about 280 fps; no `lbench-*` ETW session was left behind. This supersedes the R5-A3 status item above ("open, with a narrowed claim"): the R6-3 narrowed-claim text and the PresentMon 2.7.0 recheck trigger no longer apply. The 2.7.0 re-pin stays as an optional future re-pin, not a requirement. The earlier no-CSV results (the R5-3 steps 1 and 2 item and the R5-A3 diagnosis item above) were most likely environmental, with the display asleep or in power save (inferred, not measured).
- S5d cleanups (R6-4): the self-test header check (`selftest.rs` `check_csv`) now strips exactly one leading UTF-8 BOM before comparing (the `csv.rs` first-line rule; this closes the S5c open item that a correct 2.6.1 file would show as `PM_CSV_HEADER_DRIFT`). The human `pm self-test` line `trace session seen: ...; CSV: ...` is printed only when the exe verified and a PresentMon child ran (`Report::pm_ran`), so pre-spawn refusals no longer show it; the JSON output is unchanged.

## External binary: ViceHook v0.6.0 (S6-0 built, S6a pinned)

mbench never downloads, loads, maps or runs this DLL. `mbench vh verify` and `mbench vh state` read its bytes
only (gate `s6_9_1_vicehook_never_loads_runs_or_writes`). Only the test copy's launch tool (S6c) ever puts it
into a game, and only per approved session.

- Upstream: https://github.com/0x000NULL/vicehook, tag `v0.6.0`, pinned by commit
  `61ea9b70f4b6ed92b6d3639b09e44f038740b887` and tree `2883ce8ecd6434eb5eed93cf9e8ad7b074d06e8a` (never by tag).
  Licence: MIT ("Copyright (c) 2026 Ethan Aldrich"); its `data/`, the generated `sdk/inc/natives.h` and
  `src/native_table.inc` are CC BY 4.0 (GTA VI NativeDB from ScriptHook VI, see upstream `NOTICE.md`).
  The DLL compiles `src/native_table.inc` (git blob `89cfd803febe46966c3ea9f2d03be8c18bde5d81`) in, so the
  built file carries that CC BY 4.0 data; attribution: NativeDB contributors, via ScriptHook VI, CC BY 4.0
  (https://creativecommons.org/licenses/by/4.0/). The lbench native subset (S6b) adds its own entry.
- MinHook v1.3.3 (BSD-2-Clause, Tsuda Kageyu), linked statically: commit
  `9fbd087432700d73fc571118d6a9697a36443d88`, tree `d9f995c2ac605378a3a3e379f8cbb6e4ec7c25af`.
- **Built locally, not CI** (PLAN-S6 D2): scripted, offline, double-built on this host from the reviewed pinned
  tree by the committed `tools/vicehook/build.cmd` (SHA-256 `ecd3aee1cf3e99a2287082f69140faaf79798b11ff63d7f5f6d1ed07d78190f5`)
  with the installed MSVC 14.29 (`cl` 19.29.30156) and Windows SDK 10.0.19041.0. The two builds from the identical
  path are byte-identical (same-host double build: proves determinism, not toolchain or host integrity). No release
  zip and no prebuilt binary is used. Full record: `research\S6-vicehook-build-record.md` (outside the repo).
- `ViceHook.dll`: SHA-256 `8e33f6193ec134f386ffcd88c6d2aa9bb9ae156afe7818697a034bce1580f78c`, 1,039,872 bytes;
  PE32+ AMD64 DLL. Static imports `d2d1.dll`, `dwrite.dll`, `gdi32.dll`, `kernel32.dll`, `ole32.dll`, `user32.dll`;
  no delay-load import; no network client import. Upstream `selftest.exe`, built from the same tree: exit 0, `PASS`.
- Location: `%LOCALAPPDATA%\lbench\vicehook\out\ViceHook.dll` (protected DACL: current user + SYSTEM, no
  inheritance). Pinned in `crates/mbench-vicehook/src/pin.rs` (`VH_COMMIT`, `VH_TREE`, `VH_TAG`, `MINHOOK_COMMIT`,
  `MINHOOK_TREE`, `VH_DLL_SHA256`, `VH_DLL_SIZE`, `VH_HOOK_VERSION = 0x000600`, `VH_KNOWN_BUILD = 1794606036`,
  `NATIVE_TABLE_BLOB`, `BUILD_CMD_SHA256`, `CL_VERSION`, `SDK_VERSION`, `VH_SELFTEST`, `VH_IMPORTS`,
  `VH_DELAY_IMPORTS`, `VH_EXPORTS`). A re-pin is a new review and a new plan item, never an edit of these values
  to match a file.
- lbench's own checks over the built file (`crates/mbench-vicehook/tests/verify_built_dll.rs`, needs
  `MBENCH_VICEHOOK_DLL`, skips without it): `pe::import_dlls` equals `VH_IMPORTS` (the S6-0 `dumpbin /imports`
  set), the delay-import directory is empty, and the SR3 privacy needle scan (UTF-8 and UTF-16LE at both byte
  alignments, plus the build-root literal) finds nothing, with a planted-needle negative probe. The 2-character
  computer-name needle is below lbench's 3-character needle minimum, which matches PLAN-S6 R1-22 (that needle is
  informational for binaries).

## Our binary: `lbench-director.asi` (V1-4)

The Director plugin is our own C source (`director/**`, MIT), built offline by `tools/director/build.cmd` with the
pinned MSVC 14.29.30133 / SDK 10.0.19041.0 (`/MT`, `/Brepro`, `/PATHMAP`, `/DEPENDENTLOADFLAG:0x800`), twice from
two clean roots in the local build root; the two DLLs must be byte-identical. It links only an import
library generated in each build root from the committed `director/vicehook.def` (the ten SECV14-4 ViceHook names);
no ViceHook rebuild, no `.lib` from elsewhere. Its import table must be a subset of `director/imports.allow`.
ViceHook SDK prototypes come from `sdk\inc\main.h` at the ViceHook commit pinned above (read only).
No third-party code is compiled in: the SHA-256 is our own `director/sha256.c` (FIPS 180-4 vectors in the tests).

| File | SHA-256 | Source tree id | Notes |
|---|---|---|---|
| lbench-director.asi | 2495376089470c5d2e780e958b3a70933b61bdbe7082ea1c67a53a47eb38cc69 | director `e42365fd517dbb4c6ac5e1b2adf7acef7cee1131`, tools/director `719d6e35d24825c4b308e20868f0ce9e8f0d6e34` | 178,688 bytes; A1 double build (two clean roots, byte-identical) at commit `5f21ed7` (OL2 every launcher test in one launch: up to LB_PLAN_MAX_SEATS (4) seat records per plan, each in its own scene with exactly one spawn; route points only in a seat scene, at most 96 per seat scene; else SPAWN_SCENE at arm; every seated scene keeps its own teardown and the scene after it logs SCENE <s> RESET; the Director counts issued seats and stops with INTERNAL before a fifth; no new native, no new import; previous pin bfa66432 at `de0b835`, 0.1.1 clamp_ms: the WINDOW line ends in clamp_ms, the sum over the window's fiber-step gaps of the part beyond LB_FRAME_CAP_US (66,667 us), whole ms, saturating at LB_CLAMP_MAX_MS; QPC only, no new native, no new import; previous pin 25445bf2 at `64c4786`, S-GENERIC v2: a version-3 plan (`lbench-plan/3`, header 144) carries the engine family stem `^[a-z][a-z0-9]{3,15}$` (never larp; PLAN_HEADER otherwise), the Director checks its shape again and selects `<root>\cache\images\<stem>-image-<16 hex>.dll`; a version-2 plan keeps `larp-image-`; no new import; previous pin dbb605e7 at `fdcfc1a`, S-RUN: S-RUN: the package root is <root>\bin\<exe> as before, else a runner <root>\<exe> anchored by exactly one loaded <root>\mods\ViceHook.dll; the root form is checked in both layouts before any file I/O; the plan read and the log create need a final path equal to the requested one; no new import; previous pin 02ce2eba at `19dfc2a`, OL1 one launch: the seat record's scene may lie below the highest scene (exactly one spawn there; every other spawn, up to 3, in the highest scene; route points only in the seat scene; fx only in the highest scene; else SPAWN_SCENE / FX_SCENE); each scene starts with no vehicle of its own; the scene after a seated scene logs SCENE <s> RESET and its window waits for the player's z speed under 0.2 m/s for 1 s (at most 10 s); per-plan budgets never reset; previous pin 5556a6f9 at `5e30278`, F7: after the confirmed seat, SET_VEHICLE_ON_GROUND_PROPERLY(vehicle, 0, 0, 0) once (new director native veh_ground in every seat call set), then the camera, drive and window wait until the vehicle z speed stays under 0.2 m/s for 0.5 s, at most 3 s; previous pin 996d7410 at `b2d9a7a`, T5: the plan file cap raised from 64 KiB to 128 KiB, LB_PLAN_MAX_FILE 131072 and LB_PLAN_MAX_RECORDS 1091, so v02 + v02-combat chain in one session launch; the plan buffer and per-record arrays stay static, every bound check unchanged; previous pin 423598a4 at `ea3ee4d`, N13: the over-the-shoulder combat camera (ATTACH_CAM_TO_ENTITY in the camoff domain, POINT_CAM_AT_COORD) and SET_CURRENT_PED_WEAPON as vs-combat plan natives, issued through the generic record path; previous pin 65bb666b at `94919e3`, D6: the teardown exit starts with TASK_LEAVE_ANY_VEHICLE(player, 0, 0) and a poll-free wait of up to 3 s, then the unseat and its fallback as before; the drive writes the heading on a grade only for a turn step over 0.08 rad at most every 4 batches, no refresh, speed x0.75; FX at_ms up to 110 s, 48 explosions per plan; previous pin d0a52147 at `c03e473`, R26 S8: the crowd readback, one CROWD line per window of a crowd scene through CREATE_ITEMSET / _GET_ENTITIES_NEAR_POINT / GET_ITEMSET_SIZE / DESTROY_ITEMSET; previous pin 66da93df at `180af5f`, fall2: the PLAYER line gains optional z0/zmin/drop z diagnostics in decimetres; previous pin 95f51975 at `be4126a`, fall1: a combat scene's PLAYER_FALL is judged against the previous 1 Hz sample, not the window-open z; previous pin 9dbc3c7d at `0a2340d`, H2: SET_ENTITY_INVINCIBLE(player, 1) right before the driver-seat call of every seated scene, undone once at the teardown; a drive blocked inside the window closes the window early and tears down instead of measuring a parked car; previous pin 14d559ce at `03be8e9`, H1); imports = `director/imports.allow` (unchanged); DependentLoadFlags 0x800. `crates/mbench-vicehook/src/pin.rs` `DIRECTOR_ASI_SHA256` must equal this row (unit test). |

## Bundled font: Inter 4.1 (UI rewrite P1)

The launcher embeds three static Inter faces and the licence in `crates/mbench-ui/assets/fonts/`
(`include_bytes!`, no network, no build step):
- Source: https://github.com/rsms/inter release v4.1 (`Inter-Regular.ttf`, `Inter-Medium.ttf`,
  `Inter-SemiBold.ttf`, `LICENSE.txt`), copied unmodified from the user-supplied extraction.
- Licence: SIL Open Font License 1.1 (the shipped `LICENSE.txt`, also embedded in the binary);
  the font is bundled with the GPL-3.0-or-later launcher as a separate work under the OFL.
- SHA-256:
  - `Inter-Regular.ttf` 40d692fce188e4471e2b3cba937be967878f631ad3ebbbdcd587687c7ebe0c82 (411640 bytes)
  - `Inter-Medium.ttf` 97ad806f526e41546d46365bb3a393145f75b7b1568913db74549ad8b8dba872 (417300 bytes)
  - `Inter-SemiBold.ttf` 78a843fade9d4612a5567302fb595b56976eb5fcebf4fea5a5912d638bafcde3 (419744 bytes)
  - `LICENSE.txt` 262481e844521b326f5ecd053e59b98c8b2da78c8ee1bdbb6e8174305e54935a (4380 bytes)
- DirectWrite loads the faces straight from the embedded byte slices through its in-memory custom
  font loader (`IDWriteInMemoryFontFileLoader`, `IDWriteFontSetBuilder`,
  `IDWriteFactory5::CreateFontCollectionFromFontSet`); nothing is extracted to disk and GDI
  registration is not used, because `AddFontResourceExW(..., FR_PRIVATE)` is invisible to
  DirectWrite's collection on Windows 11. Every text layout has its font collection set to this
  custom collection. If any step fails or the collection lacks "Inter", the backend uses the system
  font collection and falls back to "Segoe UI Variable Text", then "Segoe UI", then "Arial" so the
  launcher and its tests never crash; the resolved family is reported truthfully.
- DirectWrite renders text through Inter weights 400/500/600 (650 maps to SemiBold 600).

## Data: NativeDB native subset (S6b)

- `crates/mbench-vicehook/src/natives.rs` holds 30 rows `{id, name, params, ret, confidence}` copied verbatim from
  ViceHook's `src/native_table.inc` at commit `61ea9b70f4b6ed92b6d3639b09e44f038740b887` (git blob
  `89cfd803febe46966c3ea9f2d03be8c18bde5d81`, SHA-256
  `f66414ad95ddabb88dffd86f3a2326a7ef7761f800a2011c3941e62e0831400c`): the PLAN-S6 §0.1 allowlist (29 rows) plus
  `_SET_WEATHER_TYPE_FROZEN`, which is present only as the §5.1 example of an unusable (`guide`) row.
- Licence and attribution: **CC BY 4.0** (https://creativecommons.org/licenses/by/4.0/). GTA VI NativeDB,
  ScriptHook VI (commit `505c54a`) contributors, via ViceHook's `NOTICE.md`. The rows are unchanged facts (ids,
  names, type letters, confidence) and are used under that licence, which is compatible with this repository's
  GPL-3.0-or-later. The test `natives_match_pinned_table` (needs `MBENCH_VICEHOOK_SRC`) checks every row against
  the pinned file; the gate `s6_9_3_native_rows_only_from_the_list` checks the name set.
- Script generator constant `STORM_WEATHER = "am_thunder_storm"` (`x10-storm`, PLAN-S6 §13 Q5): the weather type id
  Kerosene uses for its "Thunderstorm" entry (github.com/ACDevkit/Kerosene at `cfaa421`,
  `src/weather_types.inc:36`), set with Kerosene's argument shape (`src/weather.cpp:99`: now, persistent, no
  transition). Kerosene's clouds flag (value 2 in a `b` cell) cannot be passed through the console (it turns any
  non-zero `b` into 1), so the generated line passes `false` there, as Kerosene does without clouds. Only the id
  string is used; no Kerosene code or data file is copied.
- No new crate: the checker, generator and `analyze-vh` use only crates already in `Cargo.lock` (`sha2`, `serde`,
  `serde_json`). The test-only git blob id (`crates/mbench-vicehook/tests/natives.rs`) uses a small SHA-1 written
  for that test and checked against known answers, because §9 item 4 forbids adding a SHA-1 crate.

## Launch tool: `tools/run-test.ps1` and `tools/run-test-probes.ps1` (S6c)

- Moved into this repo from `benchmark\tools\run-test.ps1` (PLAN-S6 R1-14). The first S6c commit is a byte-identical
  copy (SHA-256 `bbb0b33044d581c9fe1bcdf6d60e5ef708f5a4e9712dbcac7f4279a4b64c80a3`); every S6 change is a later
  commit. The old path now holds a stub that refuses to run and names the new path.
- No new dependency: Windows PowerShell 5.1 or PowerShell 7 built-ins and .NET only. It runs the `mbench.exe`
  release build of the same checkout (`target\release\mbench.exe`) for `vh verify`, `vh state` and
  `vh script check`; it never runs any other program except `larp.exe` of the test copy (real runs only) and
  `taskkill.exe` (existing kill step).
- ViceHook arm (PLAN-S6 R1): installs only the pinned `ViceHook.dll` (bytes read once and hash-matched to
  `vh verify`) into `<test root>\mods` with a protected DACL, arms only scripts from
  `%LOCALAPPDATA%\lbench\vicehook\scripts\` checked by hash, refuses unless `vh state --bin-baseline` reports exactly
  `BIN_BASELINE_MATCH` with no MFG folder, and uninstalls in `finally`. Every other run sets `LARP_NO_MODS=1`.
  In S6 it is exercised with `-PlanOnly` only.
- `%LOCALAPPDATA%\lbench\vicehook\bin-baseline.json` (written once in S6c by `vh state --write-bin-baseline`):
  `bin\dxgi.dll` (OptiScaler) only, SHA-256 `e2300905b2b7e6e14c8c4b02c0c555c4582fafc92a2e36e117ce027b7e259d59`.
- `tools/run-test-probes.ps1` loads the decision functions of `run-test.ps1` by AST and checks them with canned
  in-memory inputs (writes nothing, starts no process); `-BinDirCheck` checks the real `<test root>\bin` for a
  junction or placeholder on its path.
