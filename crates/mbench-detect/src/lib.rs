// SPDX-License-Identifier: GPL-3.0-or-later
//! `mbench detect`: the effective setup of a larp install, read-only.
//! The shareable part holds typed, validated fields only (SR2-SR4); anything
//! personal (paths, raw file text) is in `Private`, printed only on request.

pub mod compat;
pub mod config;
pub mod crash;
pub mod fsread;
pub mod gamesettings;
pub mod guard;
pub mod ini;
pub mod launchenv;
pub mod osevents;
pub mod out;
pub mod paths;
pub mod pe;
pub mod playlog;
pub mod preflight;
pub mod runners;
pub mod runtimes;
pub mod savepaths;
pub mod scan;
pub mod srcread;
pub mod sys;

use fsread::{is_plain_dir, is_plain_file, read_text, sha256_bytes, sha256_file, ReadErr};
use ini::{safe_value, SafeValue};
use launchenv::{EnvSource, EnvValue, Note};
use mbench_core::{Kind, SafeStr, DETECT_SCHEMA};
use serde::Serialize;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};

/// SR9: game_scarlett_master.exe of game version 1.0.2.1 (Xbox PC build),
/// full SHA-256 and size, from research/deep/H03 §9 Stage 5 (VIctory-Launcher
/// checksums/xbox-1.0.2.1.txt). The 8-char prefix is for display only.
pub const GAME_EXE_SHA256_1021: &str = "e95020b2fa4a721db3df59fdecf75621730ac559d8835252f6c3b658d5a08993";
pub const GAME_EXE_SIZE_1021: u64 = 120_181_760;
pub const GAME_EXE_NAME: &str = "game_scarlett_master.exe";
pub const GAME_IDENTITY: &str = "RockstarGamesInc.28872443D20A7";
/// Proxy DLL names checked in `bin\` (H03 §9 Stage 7).
pub const PROXY_NAMES: &[&str] = &["dxgi.dll", "winmm.dll", "version.dll", "d3d12.dll", "dbghelp.dll", "winhttp.dll", "wininet.dll", "xinput1_4.dll"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Code {
    SpoofedVendor,
    AmdWorkaroundsOff,
    PackagePathMismatch,
    LaunchPs1Unknown,
    LaunchPs1Missing,
    EnvNotReproduced,
    GameDirRejected,
    GameDirMissing,
    GameConfigUnparsed,
    GameExeUnknown,
    GameExeMissing,
    UnparsedTooLarge,
    Undecodable,
    NotRegularFile,
    ReadFailed,
    ParsePanic,
    OptionsInvalid,
    LarpExeDiffersFromBuildTxt,
    LogTruncated,
    GpuQueryFailed,
    PeUnparsed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FileId {
    BuildTxt,
    GameDirTxt,
    OptionsIni,
    SettingsIni,
    OptiscalerIni,
    UserEnv,
    UserPs1,
    LaunchPs1,
    MicrosoftGameConfig,
    GameExe,
    LarpExe,
    PlayLog,
    ProxyDll,
}

/// A flag. Carries no path or file text (SR2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Flag {
    pub code: Code,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<FileId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FoundBy {
    Argument,
    Scan,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LarpExeCheck {
    /// The hash equals BUILD.txt's line. Not "verified": BUILD.txt is in the same folder.
    MatchesBuildTxt,
    DiffersFromBuildTxt,
    NoHashInBuildTxt,
    Missing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Pinned {
    Known,
    Unknown,
    Missing,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct Package {
    pub found_by: Option<FoundBy>,
    pub product: Option<SafeStr>,
    pub version: Option<SafeStr>,
    pub channel: Option<SafeStr>,
    pub kind: Option<SafeStr>,
    pub branch: Option<SafeStr>,
    pub commit: Option<SafeStr>,
    pub larp_exe: Option<LarpExeCheck>,
    /// The runtime exe hash (an identity label). Wire key unchanged until V1-7.
    #[serde(rename = "larp_exe_sha256")]
    pub exe_sha256: Option<SafeStr>,
    pub launch_ps1: Option<Pinned>,
    pub titleid: Option<SafeStr>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GameExe {
    /// Size and full SHA-256 equal the pinned 1.0.2.1 values.
    Known1021,
    /// Not the pinned file ("game exe unknown").
    Unknown,
    Missing,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct Game {
    pub dir_ok: bool,
    pub identity_ok: Option<bool>,
    pub version: Option<SafeStr>,
    pub executable: Option<SafeStr>,
    pub exe: Option<GameExe>,
    /// Display only.
    pub exe_sha256_prefix: Option<SafeStr>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProxyProduct {
    Optiscaler,
    Reshade,
    Other,
    NoVersionInfo,
}

#[derive(Debug, Clone, Serialize)]
pub struct Proxy {
    pub name: &'static str,
    pub product: ProxyProduct,
    pub version: Option<SafeStr>,
}

#[derive(Debug, Clone, Serialize)]
pub struct IniKv {
    pub section: &'static str,
    pub key: &'static str,
    pub value: SafeValue,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct OptiScaler {
    pub present: bool,
    pub proxy: Option<&'static str>,
    pub version: Option<SafeStr>,
    pub ini_present: bool,
    pub ini: Vec<IniKv>,
}

#[derive(Debug, Clone, Serialize)]
pub struct OptionsShare {
    pub frame_rate: Option<SafeStr>,
    pub stream_budget: Option<SafeStr>,
    pub fsr_fg_version: Option<SafeStr>,
    pub valid: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SettingKv {
    pub key: &'static str,
    pub value: SafeValue,
}

#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
pub enum EnvShareValue {
    Package(&'static str),
    Value(SafeValue),
}

#[derive(Debug, Clone, Serialize)]
pub struct EnvShare {
    pub name: SafeStr,
    pub value: EnvShareValue,
    pub source: EnvSource,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct LogShare {
    pub present: bool,
    pub larp_gpu_vendor_id: Option<String>,
    pub frame_rate: Option<u32>,
    pub amd_gpu_detected: bool,
    pub lines: u64,
    pub long_lines_skipped: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct GpuShare {
    pub name: Option<SafeStr>,
    pub vendor_id: String,
    pub device_id: String,
    pub dedicated_vram_mb: u64,
    pub umd_driver_version: Option<SafeStr>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct Hardware {
    pub gpu: Option<GpuShare>,
    pub cpu: Option<SafeStr>,
    pub ram_mb: Option<u64>,
    pub os_build: Option<SafeStr>,
}

/// The shareable part: typed fields only.
#[derive(Debug, Clone, Serialize, Default)]
pub struct Shareable {
    pub package: Package,
    pub game: Game,
    pub optiscaler: OptiScaler,
    pub proxies: Vec<Proxy>,
    pub options: Option<OptionsShare>,
    pub settings: Vec<SettingKv>,
    pub env: Vec<EnvShare>,
    pub env_notes: Vec<Note>,
    pub stream_budget_effective: Option<SafeStr>,
    pub log: LogShare,
    pub hardware: Hardware,
    pub launchers: Vec<scan::CensusHit>,
    pub flags: Vec<Flag>,
}

/// Personal data: only with `--include-private`.
#[derive(Debug, Clone, Serialize, Default)]
pub struct Private {
    pub package_dir: String,
    pub game_dir: Option<String>,
    pub log_package_path: Option<String>,
    pub env: Vec<(String, String)>,
    /// (section, [(key, value)]) runs, one per header line in file order
    /// (see [`ini::grouped`]).
    pub settings_ini: Vec<ini::Group>,
    pub optiscaler_ini: Vec<ini::Group>,
    pub proxies: Vec<(String, Vec<(String, String)>)>,
    pub gpu_name: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub schema: &'static str,
    pub shareable: Shareable,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub private: Option<Private>,
}

/// Host facts gathered by the caller (real ones in `main`, fakes in tests).
#[derive(Debug, Clone, Default)]
pub struct HostFacts {
    pub gpu: Option<sys::Gpu>,
    /// Every enumerated non-software adapter (hybrid laptops have several).
    /// Empty in old callers: `gpu` is then used on its own.
    pub gpus: Vec<sys::Gpu>,
    /// Enumerated adapters with their monitor handles (e3 monitor preference).
    /// Empty: `gpus`/`gpu` are used with no monitor links.
    pub adapters: Vec<sys::Adapter>,
    /// `HMONITOR` the game renders to, when the caller knows it; never printed.
    pub monitor: Option<isize>,
    pub gpu_failed: bool,
    pub cpu: Option<String>,
    pub ram_mb: Option<u64>,
    pub os_build: Option<String>,
}

pub struct Input<'a> {
    pub package: PathBuf,
    pub found_by: FoundBy,
    pub env: &'a scan::HostEnv,
    pub host: HostFacts,
    pub drive_is_fixed: &'a mut dyn FnMut(char) -> bool,
}

struct Ctx {
    flags: Vec<Flag>,
}

impl Ctx {
    fn flag(&mut self, code: Code, file: Option<FileId>, line: Option<u32>) {
        let f = Flag { code, file, line };
        if !self.flags.contains(&f) {
            self.flags.push(f);
        }
    }
    /// Read and decode a capped text file. Missing → None, no flag.
    fn text(&mut self, p: &Path, id: FileId) -> Option<(Vec<u8>, String)> {
        match read_text(p) {
            Ok((b, Some(t))) => Some((b, t)),
            Ok((_, None)) => {
                self.flag(Code::Undecodable, Some(id), None);
                None
            }
            Err(ReadErr::Missing) => None,
            Err(ReadErr::TooLarge) => {
                self.flag(Code::UnparsedTooLarge, Some(id), None);
                None
            }
            Err(ReadErr::NotRegular) => {
                self.flag(Code::NotRegularFile, Some(id), None);
                None
            }
            Err(_) => {
                self.flag(Code::ReadFailed, Some(id), None);
                None
            }
        }
    }
    /// SR7: parse under catch_unwind.
    fn guard<T>(&mut self, id: FileId, f: impl FnOnce() -> T) -> Option<T> {
        match catch_unwind(AssertUnwindSafe(f)) {
            Ok(v) => Some(v),
            Err(_) => {
                self.flag(Code::ParsePanic, Some(id), None);
                None
            }
        }
    }
}

fn tok(s: &str) -> Option<SafeStr> {
    SafeStr::new(Kind::Token, s)
}

fn hex4(v: u16) -> String {
    format!("0x{v:04x}")
}

/// Parse BUILD.txt into the package block; returns the larp.exe hash line.
fn parse_build_txt(t: &str, p: &mut Package) -> Option<String> {
    let re1 = regex::Regex::new(r"^(\S+) (v\S+) - Windows (\S+)(?: \[([^\]]{1,16})\])?(?: \((FULL|UPDATE)\))?").unwrap();
    let mut lines = t.lines();
    if let Some(c) = lines.next().and_then(|l| re1.captures(l.trim())) {
        p.product = tok(&c[1]);
        p.version = SafeStr::new(Kind::Version, &c[2]);
        p.channel = tok(&c[3]);
        p.kind = c.get(5).and_then(|m| tok(m.as_str()));
    }
    let mut hash = None;
    for l in t.lines() {
        let l = l.trim();
        if let Some(v) = l.strip_prefix("Branch:") {
            p.branch = SafeStr::new(Kind::Branch, v.trim());
        } else if let Some(v) = l.strip_prefix("Commit:") {
            p.commit = SafeStr::new(Kind::Hex, &v.trim().to_lowercase());
        } else if let Some(v) = l.strip_prefix("larp.exe SHA-256:") {
            let v = v.trim().to_lowercase();
            if v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()) {
                hash = Some(v);
            }
        }
    }
    hash
}

/// Bounded attribute scan of MicrosoftGame.Config (no DTD, no entities).
fn parse_game_config(t: &str) -> Option<(Option<String>, Option<String>, Option<String>)> {
    if t.contains("<!DOCTYPE") || t.contains("<!ENTITY") {
        return None;
    }
    let el = |name: &str| regex::Regex::new(&format!(r"<{name}\b([^<>]{{0,4096}})>")).unwrap();
    let attr = |body: &str, a: &str| {
        regex::Regex::new(&format!(r#"\b{a}="([^"<>&]{{0,128}})""#)).unwrap().captures(body).map(|c| c[1].to_string())
    };
    let id = el("Identity").captures(t).map(|c| c[1].to_string());
    let ex = el("Executable").captures(t).map(|c| c[1].to_string());
    if id.is_none() && ex.is_none() {
        return None;
    }
    Some((
        id.as_deref().and_then(|b| attr(b, "Name")),
        id.as_deref().and_then(|b| attr(b, "Version")),
        ex.as_deref().and_then(|b| attr(b, "Name")),
    ))
}

/// Run detection on one chosen package.
pub fn detect(inp: Input<'_>) -> Report {
    let mut cx = Ctx { flags: Vec::new() };
    let pkg = inp.package.clone();
    let pkg_str = pkg.to_string_lossy().into_owned();
    let mut sh = Shareable::default();
    let mut pv = Private { package_dir: pkg_str.clone(), ..Default::default() };
    sh.package.found_by = Some(inp.found_by);
    sh.launchers = scan::census(inp.env);

    // ---- package identity ----
    let build_hash = cx
        .text(&pkg.join("BUILD.txt"), FileId::BuildTxt)
        .and_then(|(_, t)| cx.guard(FileId::BuildTxt, || parse_build_txt(&t, &mut sh.package)).flatten());
    let larp_exe = pkg.join("bin").join(mbench_runtime::larp().exe_names[0].as_str());
    sh.package.larp_exe = Some(match sha256_file(&larp_exe, None) {
        Ok((h, _)) => {
            sh.package.exe_sha256 = SafeStr::new(Kind::Hex, &h);
            match &build_hash {
                Some(b) if *b == h => LarpExeCheck::MatchesBuildTxt,
                Some(_) => {
                    cx.flag(Code::LarpExeDiffersFromBuildTxt, Some(FileId::LarpExe), None);
                    LarpExeCheck::DiffersFromBuildTxt
                }
                None => LarpExeCheck::NoHashInBuildTxt,
            }
        }
        Err(_) => LarpExeCheck::Missing,
    });

    // ---- titleid + settings.ini ----
    if let Ok(rd) = std::fs::read_dir(pkg.join("data")) {
        let mut ids: Vec<String> = rd
            .flatten()
            .filter_map(|e| e.file_name().to_str().map(str::to_string))
            .filter(|n| n.len() == 8 && n.bytes().all(|b| b.is_ascii_hexdigit()))
            .filter(|n| is_plain_dir(&pkg.join("data").join(n)) && is_plain_file(&pkg.join("data").join(n).join("settings.ini")))
            .collect();
        ids.sort();
        if let Some(id) = ids.first() {
            sh.package.titleid = SafeStr::new(Kind::Token, id);
            if let Some((_, t)) = cx.text(&pkg.join("data").join(id).join("settings.ini"), FileId::SettingsIni) {
                if let Some(e) = cx.guard(FileId::SettingsIni, || ini::parse(&t)) {
                    for k in ini::SETTINGS_KEYS {
                        if let Some(x) = e.iter().rev().find(|x| x.key.eq_ignore_ascii_case(k)) {
                            sh.settings.push(SettingKv { key: k, value: safe_value(k, &x.value, &pkg_str) });
                        }
                    }
                    pv.settings_ini = ini::grouped(e);
                }
            }
        }
    }

    // ---- options.ini, launch.ps1, user.env, user.ps1 ----
    let opt_text = cx.text(&pkg.join("options.ini"), FileId::OptionsIni).map(|x| x.1);
    let opts = cx.guard(FileId::OptionsIni, || launchenv::parse_options(opt_text.as_deref())).unwrap_or_default();
    if opts.invalid {
        cx.flag(Code::OptionsInvalid, Some(FileId::OptionsIni), None);
    }
    sh.options = Some(OptionsShare {
        frame_rate: tok(&opts.frame_rate),
        stream_budget: tok(&opts.stream_budget),
        fsr_fg_version: tok(&opts.fsr_fg_version),
        valid: !opts.invalid,
    });
    sh.package.launch_ps1 = Some(match cx.text(&pkg.join("bin").join("launch.ps1"), FileId::LaunchPs1) {
        // SR9: hash the same buffer that was read.
        Some((b, _)) if b.len() as u64 == launchenv::LAUNCH_PS1_SIZE && sha256_bytes(&b) == launchenv::LAUNCH_PS1_SHA256 => Pinned::Known,
        Some(_) => {
            cx.flag(Code::LaunchPs1Unknown, Some(FileId::LaunchPs1), None);
            Pinned::Unknown
        }
        None => {
            cx.flag(Code::LaunchPs1Missing, Some(FileId::LaunchPs1), None);
            Pinned::Missing
        }
    });
    let mut env = launchenv::launch_defaults(&opts);
    if let Some((_, t)) = cx.text(&pkg.join("user.env"), FileId::UserEnv) {
        cx.guard(FileId::UserEnv, || launchenv::apply_user_env(&mut env, &t));
    }
    let ps1 = pkg.join("user.ps1");
    if is_plain_file(&ps1) || fsread::exists_nofollow(&ps1) {
        match cx.text(&ps1, FileId::UserPs1) {
            Some((_, t)) => {
                cx.guard(FileId::UserPs1, || launchenv::apply_user_ps1(&mut env, &t));
            }
            None => cx.flag(Code::EnvNotReproduced, Some(FileId::UserPs1), None),
        }
    }
    // A cap dropped a var or a note: the env is not known to be complete.
    for src in &env.capped {
        let f = if *src == EnvSource::UserEnv { FileId::UserEnv } else { FileId::UserPs1 };
        cx.flag(Code::EnvNotReproduced, Some(f), None);
    }
    for n in &env.notes {
        if n.note == launchenv::LineNote::EnvNotReproduced {
            let f = if n.file == EnvSource::UserEnv { FileId::UserEnv } else { FileId::UserPs1 };
            cx.flag(Code::EnvNotReproduced, Some(f), Some(n.line));
        }
    }
    for v in &env.vars {
        let Some(name) = SafeStr::new(Kind::Key, &v.name) else { continue };
        let (share, full) = match &v.value {
            EnvValue::PkgPath(s) => (
                EnvShareValue::Package(match *s {
                    "cache" => "<LARP_DIR>\\cache",
                    "data" => "<LARP_DIR>\\data",
                    "bin\\dlss" => "<LARP_DIR>\\bin\\dlss",
                    "bin\\fsr" => "<LARP_DIR>\\bin\\fsr",
                    _ => "<LARP_DIR>",
                }),
                pkg.join(s).to_string_lossy().into_owned(),
            ),
            EnvValue::Literal(l) => (EnvShareValue::Value(safe_value(&v.name, l, &pkg_str)), l.clone()),
        };
        sh.env.push(EnvShare { name, value: share, source: v.source });
        pv.env.push((v.name.clone(), full));
    }
    sh.env_notes = env.notes.clone();
    sh.stream_budget_effective = tok(&env.stream_budget);

    // ---- proxies + OptiScaler ----
    for name in PROXY_NAMES {
        let p = pkg.join("bin").join(name);
        if !fsread::exists_nofollow(&p) {
            continue;
        }
        let vi = cx.guard(FileId::ProxyDll, || pe::version_strings(&p));
        let strings = match vi {
            Some(Ok(s)) => s,
            Some(Err(pe::PeErr::NoVersionInfo)) => Vec::new(),
            _ => {
                cx.flag(Code::PeUnparsed, Some(FileId::ProxyDll), None);
                Vec::new()
            }
        };
        let get = |k: &str| strings.iter().find(|(a, _)| a == k).map(|(_, v)| v.trim().to_string());
        let product = match get("ProductName").as_deref() {
            None => ProxyProduct::NoVersionInfo,
            Some("OptiScaler") => ProxyProduct::Optiscaler,
            Some(x) if x.to_lowercase().contains("reshade") => ProxyProduct::Reshade,
            Some(_) => ProxyProduct::Other,
        };
        let version = (product == ProxyProduct::Optiscaler).then(|| get("ProductVersion")).flatten().and_then(|v| SafeStr::new(Kind::Version, &v));
        if product == ProxyProduct::Optiscaler && !sh.optiscaler.present {
            sh.optiscaler.present = true;
            sh.optiscaler.proxy = Some(name);
            sh.optiscaler.version = version.clone();
        }
        sh.proxies.push(Proxy { name, product, version });
        pv.proxies.push((name.to_string(), strings));
    }
    if let Some((_, t)) = cx.text(&pkg.join("bin").join("OptiScaler.ini"), FileId::OptiscalerIni) {
        sh.optiscaler.ini_present = true;
        if let Some(e) = cx.guard(FileId::OptiscalerIni, || ini::parse(&t)) {
            for (s, k) in ini::OPTISCALER_KEYS {
                if let Some(v) = ini::get(&e, s, k) {
                    sh.optiscaler.ini.push(IniKv { section: s, key: k, value: safe_value(k, v, &pkg_str) });
                }
            }
            pv.optiscaler_ini = ini::grouped(e);
        }
    }

    // ---- game ----
    if let Some((_, t)) = cx.text(&pkg.join("game-dir.txt"), FileId::GameDirTxt) {
        let line = t.lines().next().unwrap_or("").trim().to_string();
        match paths::validate_fixed_path(&line, inp.drive_is_fixed) {
            Err(_) => cx.flag(Code::GameDirRejected, Some(FileId::GameDirTxt), None),
            Ok(gd) => {
                let gd = PathBuf::from(gd);
                pv.game_dir = Some(gd.to_string_lossy().into_owned());
                if !is_plain_dir(&gd) {
                    cx.flag(Code::GameDirMissing, Some(FileId::GameDirTxt), None);
                } else {
                    sh.game.dir_ok = true;
                    let cfg = [gd.join("MicrosoftGame.Config"), gd.parent().map(|p| p.join("MicrosoftGame.Config")).unwrap_or_default()]
                        .into_iter()
                        .find(|p| is_plain_file(p));
                    if let Some(cfg) = cfg {
                        let parsed = cx.text(&cfg, FileId::MicrosoftGameConfig).and_then(|(_, t)| cx.guard(FileId::MicrosoftGameConfig, || parse_game_config(&t)).flatten());
                        match parsed {
                            Some((name, ver, exe)) => {
                                sh.game.identity_ok = Some(name.as_deref() == Some(GAME_IDENTITY));
                                sh.game.version = ver.and_then(|v| SafeStr::new(Kind::Version, &v));
                                sh.game.executable = exe.and_then(|v| tok(&v));
                            }
                            None => cx.flag(Code::GameConfigUnparsed, Some(FileId::MicrosoftGameConfig), None),
                        }
                    }
                    let exe = gd.join(GAME_EXE_NAME);
                    // SR5: a plain regular file of the pinned size before it is hashed.
                    sh.game.exe = Some(if !fsread::exists_nofollow(&exe) {
                        cx.flag(Code::GameExeMissing, Some(FileId::GameExe), None);
                        GameExe::Missing
                    } else {
                        match sha256_file(&exe, Some(GAME_EXE_SIZE_1021)) {
                            Ok((h, _)) => {
                                sh.game.exe_sha256_prefix = SafeStr::new(Kind::Hex, &h[..8]);
                                if h == GAME_EXE_SHA256_1021 {
                                    GameExe::Known1021
                                } else {
                                    cx.flag(Code::GameExeUnknown, Some(FileId::GameExe), None);
                                    GameExe::Unknown
                                }
                            }
                            Err(_) => {
                                cx.flag(Code::GameExeUnknown, Some(FileId::GameExe), None);
                                GameExe::Unknown
                            }
                        }
                    });
                }
            }
        }
    }

    // ---- hardware ----
    let host = &inp.host;
    if host.gpu_failed {
        cx.flag(Code::GpuQueryFailed, None, None);
    }
    sh.hardware = Hardware {
        gpu: host.gpu.as_ref().map(|g| GpuShare {
            name: SafeStr::new(Kind::Model, &g.name),
            vendor_id: hex4(g.vendor_id),
            device_id: hex4(g.device_id),
            dedicated_vram_mb: g.dedicated_vram_mb,
            umd_driver_version: g.umd_version.as_deref().and_then(|v| SafeStr::new(Kind::Version, v)),
        }),
        cpu: host.cpu.as_deref().and_then(|c| SafeStr::new(Kind::Model, c)),
        ram_mb: host.ram_mb,
        os_build: host.os_build.as_deref().and_then(|o| SafeStr::new(Kind::Version, o)),
    };
    pv.gpu_name = host.gpu.as_ref().map(|g| g.name.clone());

    // ---- play.log ----
    let log = pkg.join("logs").join("play.log");
    if let Ok((f, _)) = fsread::open_stream(&log) {
        if let Some(facts) = cx.guard(FileId::PlayLog, || playlog::scan(f)) {
            sh.log = LogShare {
                present: true,
                larp_gpu_vendor_id: facts.gpu_vendor.map(hex4),
                frame_rate: facts.frame_rate,
                amd_gpu_detected: facts.amd_gpu_detected,
                lines: facts.lines,
                long_lines_skipped: facts.long_lines,
            };
            if facts.truncated {
                cx.flag(Code::LogTruncated, Some(FileId::PlayLog), None);
            }
            if let Some(lp) = &facts.package_path {
                let here = std::path::absolute(&pkg).unwrap_or(pkg.clone());
                if paths::cmp_form(lp) != paths::cmp_form(&here.to_string_lossy()) {
                    cx.flag(Code::PackagePathMismatch, Some(FileId::PlayLog), None);
                }
            }
            pv.log_package_path = facts.package_path.clone();
            let adapters: Vec<sys::Adapter> = if !host.adapters.is_empty() {
                host.adapters.clone()
            } else {
                let gpus: Vec<sys::Gpu> = if host.gpus.is_empty() { host.gpu.clone().into_iter().collect() } else { host.gpus.clone() };
                gpus.into_iter().map(|gpu| sys::Adapter { gpu, monitors: Vec::new() }).collect()
            };
            // The banner names one adapter; matching any enumerated adapter
            // vendor is not spoofing (hybrid laptops switch between them).
            // Without any adapter query result there is nothing to compare.
            if let Some(lv) = facts.gpu_vendor.filter(|_| !adapters.is_empty()) {
                if !adapters.iter().any(|a| a.gpu.vendor_id == lv) {
                    cx.flag(Code::SpoofedVendor, Some(FileId::PlayLog), None);
                }
            }
            // e3: record the adapter driving the game's monitor (when known),
            // else the banner-named one, else the discrete adapter with most VRAM.
            if let Some(chosen) = sys::preferred_adapter(&adapters, facts.gpu_vendor.map(|v| (Some(v), None)), host.monitor) {
                let g = &chosen.gpu;
                if sh.hardware.gpu.as_ref().is_none_or(|h| h.vendor_id != hex4(g.vendor_id) || h.device_id != hex4(g.device_id)) {
                    sh.hardware.gpu = Some(GpuShare {
                        name: SafeStr::new(Kind::Model, &g.name),
                        vendor_id: hex4(g.vendor_id),
                        device_id: hex4(g.device_id),
                        dedicated_vram_mb: g.dedicated_vram_mb,
                        umd_driver_version: g.umd_version.as_deref().and_then(|v| SafeStr::new(Kind::Version, v)),
                    });
                    pv.gpu_name = Some(g.name.clone());
                }
            }
            // e3: AMD_WORKAROUNDS_OFF is about the recorded adapter only: an AMD
            // iGPU beside a recorded NVIDIA discrete adapter is not the running GPU.
            let recorded_amd = sh.hardware.gpu.as_ref().is_some_and(|g| g.vendor_id == hex4(0x1002));
            if recorded_amd && !facts.amd_gpu_detected {
                cx.flag(Code::AmdWorkaroundsOff, Some(FileId::PlayLog), None);
            }
        }
    }

    sh.flags = cx.flags;
    Report { schema: DETECT_SCHEMA, shareable: sh, private: Some(pv) }
}

/// Human summary of the shareable part. Untrusted strings are sanitized (SR11);
/// every string here is a validated SafeStr or a constant anyway.
pub fn render_human(s: &Shareable) -> String {
    use std::fmt::Write;
    let d = |o: &Option<SafeStr>| o.as_ref().map(|x| mbench_core::sanitize_display(x.as_str())).unwrap_or_else(|| "-".into());
    fn en<T: Serialize>(v: &Option<T>) -> String {
        v.as_ref().map(|x| serde_json::to_string(x).unwrap_or_default().trim_matches('"').to_string()).unwrap_or_else(|| "-".into())
    }
    let mut o = String::new();
    let p = &s.package;
    let _ = writeln!(o, "package    {} {} (channel {}, {})", d(&p.product), d(&p.version), d(&p.channel), d(&p.kind));
    let _ = writeln!(o, "           branch {}, commit {}", d(&p.branch), d(&p.commit));
    let _ = writeln!(o, "           larp.exe {}, launch.ps1 {}", en(&p.larp_exe), en(&p.launch_ps1));
    let g = &s.game;
    let _ = writeln!(o, "game       version {}, exe {} ({}, sha256 {}...)", d(&g.version), d(&g.executable), en(&g.exe), d(&g.exe_sha256_prefix));
    let os = &s.optiscaler;
    let _ = writeln!(o, "optiscaler present {}, {} via {}", os.present, d(&os.version), os.proxy.unwrap_or("-"));
    for kv in &os.ini {
        let _ = writeln!(o, "           [{}] {} = {}", kv.section, kv.key, serde_json::to_string(&kv.value).unwrap_or_default().trim_matches('"'));
    }
    if let Some(op) = &s.options {
        let _ = writeln!(o, "options    frame_rate {}, stream_budget {}, fsr_fg_version {}", d(&op.frame_rate), d(&op.stream_budget), d(&op.fsr_fg_version));
    }
    let _ = writeln!(o, "env        (as launch.ps1 + user.env + user.ps1 give it)");
    for e in &s.env {
        let _ = writeln!(o, "           {} = {}", e.name, serde_json::to_string(&e.value).unwrap_or_default().trim_matches('"').replace("\\\\", "\\"));
    }
    if let Some(gpu) = &s.hardware.gpu {
        let _ = writeln!(o, "gpu        {} ({} {}), {} MB, driver {}", d(&gpu.name), gpu.vendor_id, gpu.device_id, gpu.dedicated_vram_mb, d(&gpu.umd_driver_version));
    }
    let _ = writeln!(o, "cpu        {}, {} MB RAM, OS {}", d(&s.hardware.cpu), s.hardware.ram_mb.unwrap_or(0), d(&s.hardware.os_build));
    let l = &s.log;
    let _ = writeln!(o, "play.log   present {}, larp gpu vendor {}, frame rate {}", l.present, l.larp_gpu_vendor_id.as_deref().unwrap_or("-"), en(&l.frame_rate));
    let present: Vec<&str> = s.launchers.iter().filter(|h| h.present).map(|h| h.launcher).collect();
    let _ = writeln!(o, "launchers  {}", if present.is_empty() { "none found".to_string() } else { present.join(", ") });
    let _ = writeln!(o, "flags      {}", if s.flags.is_empty() { "none".to_string() } else { s.flags.iter().map(|f| serde_json::to_string(&f.code).unwrap_or_default().trim_matches('"').to_string() + &f.line.map(|l| format!("(line {l})")).unwrap_or_default()).collect::<Vec<_>>().join(", ") });
    o
}
