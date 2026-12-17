// SPDX-License-Identifier: GPL-3.0-or-later
//! R24 S6: per-launcher profiles and the compatibility matrix. Both are embedded
//! data files; nothing is read from disk at run time. Unknown launchers, versions
//! and game builds are `untested` (tier T0) and never gain pins by default.

use serde::{Deserialize, Serialize};

pub const LAUNCHERS_JSON: &str = include_str!("../profiles/launchers.json");
pub const MATRIX_JSON: &str = include_str!("../profiles/compat-matrix.json");

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LauncherProfile {
    pub id: String,
    pub display: String,
    pub launcher_names: Vec<String>,
    pub exe_stems: Vec<String>,
    pub build_channels: Vec<String>,
    pub version_sources: Vec<String>,
    pub tier: String,
    /// Part of the VIctory-fork runtime family (generic detection applies).
    pub family: bool,
    /// "direct" (`<exe>` with the LARP_* environment, larp style), "run" (the
    /// `run_args` template, VODKA style) or "detect" (detected and classified
    /// only: no verified launch path yet, so `--runtime` refuses it).
    pub launch: String,
    /// Argument template for launch "run"; only `{game}` and `{console}` are placeholders.
    pub run_args: Vec<String>,
    /// Mods folder relative to the runtime exe's folder.
    pub mods_dir: String,
    /// File beside the exe that switches the runtime to portable data.
    pub portable_flag: Option<String>,
    /// Optional GUI launcher exe beside the runtime (version source `pe_launcher`).
    pub launcher_exe: Option<String>,
    /// Per-user folders searched for runners (`base:relative`; base = local or roaming).
    pub search_roots: Vec<String>,
    /// Data roots as `base:relative` (base = exe, local, roaming), most specific first.
    pub data_roots: Vec<String>,
    /// "supported", "untested" or "none" (ViceHook / ASI hand-off).
    pub vicehook: String,
    /// Optional validated launch block (P0). Absent (`null`) means the built-in
    /// larp-style defaults for a `direct` row or the profile's `run_args` for a
    /// `run` row; those defaults reproduce larpcity/larp-amd and VODKA exactly.
    pub launch_block: Option<LaunchBlock>,
    /// Optional compatibility note (P1-P3): shared runtime profiles, detect-only reason,
    /// Linux-only forks, unverified mods loader/hand-off. Present in every row (`null` when none).
    pub note: Option<String>,
}

/// Environment variable names of a launch block (all optional; each present
/// name must start with the block's `env_prefix`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchEnvVars {
    pub data_dir: Option<String>,
    pub cache_dir: Option<String>,
    pub game_dir: Option<String>,
    pub input_script: Option<String>,
    pub no_mods: Option<String>,
    pub frame_rate: Option<String>,
    pub dlss_path: Option<String>,
    pub fsr_path: Option<String>,
    pub ds_triggers: Option<String>,
    pub prompts: Option<String>,
    pub trainer: Option<String>,
    /// S-OPTI (O3): the runtime's output-resolution override, set only on a preset run
    /// to the preset's resolution. Exactly [`RESOLUTION_ENV`] or absent (no other name is
    /// ever accepted for it); absent blocks serialize byte for byte as before (an absent
    /// `Option` field reads as `None`; no default is declared).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolution: Option<String>,
}

/// S-OPTI (O3): the only accepted resolution slot name (a `LARP_`-prefixed block only).
pub const RESOLUTION_ENV: &str = "LARP_RESOLUTION";

/// Meter/log parsing facts of a launch block.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchLogSpec {
    /// Relative to the runtime/package root (`logs\play.log`).
    pub path: String,
    /// Exact target names or prefixes of the meter host target (`larp_gpu`).
    pub meter_targets: Vec<String>,
    /// Meter grammar ids in precedence order (`larp-canonical`, `fork-victory`).
    pub grammar: Vec<String>,
    /// World-reached meter line layout: `semicolon` (`draws/frame;`) or `comma` (`draws/frame,`).
    pub world_layout: String,
    /// Target-name prefixes whose WARN/ERROR lines are crash evidence (`larp`, `victory`).
    pub crash_prefixes: Vec<String>,
    /// Whether the launcher banner carries the `gpu  NAME (vendor ...` line.
    pub gpu_banner: bool,
}

/// A validated, closed launch block for a direct or run profile (P0).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchBlock {
    /// Runtime exe path relative to the runtime/package root (`bin\larp.exe`).
    pub exe: String,
    /// Runtime exe file names (process kill, package detection); default `larp.exe`.
    pub exe_names: Vec<String>,
    /// Environment variable prefix (`LARP_`).
    pub env_prefix: String,
    pub env: LaunchEnvVars,
    pub log: LaunchLogSpec,
    /// Banner/name prefix parsed by BuildId/hardware (`larp`).
    pub banner: String,
    /// Template arg `{console}` is always passed (`run` forks, VODKA); false
    /// keeps the larp-style `--console` only for `series-s`.
    pub console_required: bool,
    /// `package` (`game-dir.txt` in the package) or `runner_launcher_config`.
    pub game_dir_source: String,
    /// Mods staging folders relative to the runtime/package root.
    pub mods_dirs: Vec<String>,
    /// Argument template; only `{game}`, `{console}`, `{exe}` and `{console_flag}` are placeholders.
    pub run_args: Vec<String>,
    /// Runtime profile id (`larp`).
    pub runtime_profile: String,
    /// Settings file relative to the preset root (`data\7952987A\settings.ini`).
    pub settings_ini: String,
}

/// The one `run_args` template the script harness executes today (VODKA).
pub const HARNESS_RUN_TEMPLATE: [&str; 5] = ["run", "{game}", "--execute", "--console", "{console}"];

fn safe_plain_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 120
        && !s.chars().any(|c| c.is_control() || matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
        && !s.ends_with('.')
        && !s.ends_with(' ')
}

fn safe_rel_path(s: &str) -> bool {
    if s.is_empty() || s.len() > 200 {
        return false;
    }
    if s.chars().any(|c| c.is_control() || matches!(c, '*' | '?' | ':' | '/' | '"' | '<' | '>' | '|')) {
        return false;
    }
    s.split('\\').all(|p| !(p.is_empty() || p == "." || p == ".." || p.ends_with('.') || p.ends_with(' ')))
}

fn valid_root_spec(spec: &str) -> bool {
    let Some((base, rel)) = spec.split_once(':') else { return false };
    match base {
        "exe" => rel.is_empty() || safe_rel_path(rel),
        "local" | "roaming" => safe_rel_path(rel),
        _ => false,
    }
}

fn valid_search_spec(spec: &str) -> bool {
    let Some((base, rel)) = spec.split_once(':') else { return false };
    matches!(base, "local" | "roaming") && safe_rel_path(rel)
}

fn valid_template_arg(a: &str) -> bool {
    if a.is_empty() || a.len() > 256 || a.chars().any(|c| c.is_control() || c == '"') {
        return false;
    }
    a == "{game}" || a == "{console}" || a == "{exe}" || a == "{console_flag}" || (!a.contains('{') && !a.contains('}'))
}

fn valid_env_name(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

fn valid_prefix_name(s: &str) -> bool {
    valid_env_name(s) && s.ends_with('_')
}

fn valid_lower_token(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// The default larp-style launch block (larpcity / larp-amd and, for a `run`
/// row without a block, VODKA's template).
pub fn default_direct_launch_block() -> LaunchBlock {
    LaunchBlock {
        exe: r"bin\larp.exe".into(),
        exe_names: vec!["larp.exe".into()],
        env_prefix: "LARP_".into(),
        env: LaunchEnvVars {
            data_dir: Some("LARP_DATA_DIR".into()),
            cache_dir: Some("LARP_CACHE_DIR".into()),
            game_dir: None,
            input_script: Some("LARP_INPUT_SCRIPT".into()),
            no_mods: Some("LARP_NO_MODS".into()),
            frame_rate: Some("LARP_FRAME_RATE".into()),
            dlss_path: Some("LARP_DLSS_PATH".into()),
            fsr_path: Some("LARP_FSR_PATH".into()),
            ds_triggers: Some("LARP_DS_TRIGGERS".into()),
            prompts: Some("LARP_PROMPTS".into()),
            trainer: Some("LARP_TRAINER".into()),
            resolution: None,
        },
        log: LaunchLogSpec {
            path: r"logs\play.log".into(),
            meter_targets: vec!["larp_gpu".into(), "larp_hle".into(), "victory_gpu".into(), "clancy_gpu".into(), "darner_gpu".into(), "jaxe_gpu".into()],
            grammar: vec!["larp-canonical".into(), "fork-victory".into()],
            world_layout: "semicolon".into(),
            crash_prefixes: vec!["larp".into(), "victory".into()],
            gpu_banner: true,
        },
        banner: "larp".into(),
        console_required: false,
        game_dir_source: "package".into(),
        mods_dirs: vec!["mods".into()],
        run_args: vec!["run".into(), "{game}".into(), "--execute".into(), "--console".into(), "{console}".into(), "--".into(), "-skipToIIS".into()],
        runtime_profile: "larp".into(),
        settings_ini: r"data\7952987A\settings.ini".into(),
    }
}

fn validate_launch_block(p: &LauncherProfile, b: &LaunchBlock, at: &str) -> Result<(), String> {
    validate_block_fields(b, at)?;
    if p.launch == "run" && !p.run_args.is_empty() && b.run_args != p.run_args {
        return Err(format!("{at}: launch_block run_args differ from profile run_args"));
    }
    Ok(())
}

/// S-GENERIC (G3): the launch-block validator on a standalone block (no
/// profile row). Every field check of [`validate_launch_block`]; only the
/// row rule (a `run` row's own template) needs a row and is not part of it.
pub fn validate_standalone_block(b: &LaunchBlock) -> Result<(), String> {
    validate_block_fields(b, "launch block")
}

fn validate_block_fields(b: &LaunchBlock, at: &str) -> Result<(), String> {
    if !safe_rel_path(&b.exe) {
        return Err(format!("{at}: launch_block bad exe"));
    }
    if b.exe_names.is_empty() || b.exe_names.iter().any(|n| !safe_plain_name(n) || !n.to_ascii_lowercase().ends_with(".exe")) {
        return Err(format!("{at}: launch_block bad exe_names"));
    }
    if !valid_prefix_name(&b.env_prefix) {
        return Err(format!("{at}: launch_block bad env_prefix"));
    }
    let vars = [
        &b.env.data_dir, &b.env.cache_dir, &b.env.game_dir, &b.env.input_script, &b.env.no_mods,
        &b.env.frame_rate, &b.env.dlss_path, &b.env.fsr_path, &b.env.ds_triggers, &b.env.prompts, &b.env.trainer, &b.env.resolution,
    ];
    // S-OPTI (O3): the resolution slot is exactly LARP_RESOLUTION on a LARP_ block, or absent.
    if b.env.resolution.as_deref().is_some_and(|r| r != RESOLUTION_ENV || b.env_prefix != "LARP_") {
        return Err(format!("{at}: launch_block bad resolution env var"));
    }
    let mut seen: Vec<&str> = Vec::new();
    for v in vars.into_iter().flatten() {
        if !valid_env_name(v) || !v.starts_with(&b.env_prefix) {
            return Err(format!("{at}: launch_block bad env var {v:?}"));
        }
        if seen.contains(&v.as_str()) {
            return Err(format!("{at}: launch_block duplicate env var {v:?}"));
        }
        seen.push(v);
    }
    let l = &b.log;
    if !safe_rel_path(&l.path) || !l.path.to_ascii_lowercase().ends_with(".log") {
        return Err(format!("{at}: launch_block bad log path"));
    }
    if l.meter_targets.is_empty() || l.meter_targets.len() > 32 || l.meter_targets.iter().any(|t| !valid_lower_token(t)) {
        return Err(format!("{at}: launch_block bad log meter_targets"));
    }
    if l.grammar.is_empty() || l.grammar.len() > 8 || l.grammar.iter().any(|g| !matches!(g.as_str(), "larp-canonical" | "fork-victory")) {
        return Err(format!("{at}: launch_block bad log grammar"));
    }
    if !matches!(l.world_layout.as_str(), "semicolon" | "comma") {
        return Err(format!("{at}: launch_block bad world_layout"));
    }
    if l.crash_prefixes.len() > 16 || l.crash_prefixes.iter().any(|c| !valid_lower_token(c)) {
        return Err(format!("{at}: launch_block bad crash_prefixes"));
    }
    if !safe_plain_name(&b.banner) || b.banner.len() > 32 {
        return Err(format!("{at}: launch_block bad banner"));
    }
    if !matches!(b.game_dir_source.as_str(), "package" | "runner_launcher_config") {
        return Err(format!("{at}: launch_block bad game_dir_source"));
    }
    if b.mods_dirs.is_empty() || b.mods_dirs.len() > 8 || b.mods_dirs.iter().any(|m| !safe_rel_path(m)) {
        return Err(format!("{at}: launch_block bad mods_dirs"));
    }
    if b.run_args.is_empty() || b.run_args.len() > 16 || b.run_args.iter().any(|a| !valid_template_arg(a)) {
        return Err(format!("{at}: launch_block bad run_args"));
    }
    if !b.run_args.iter().any(|a| a == "{game}") {
        return Err(format!("{at}: launch_block run_args need {{game}}"));
    }
    if b.runtime_profile.is_empty() || b.runtime_profile.len() > 64 || b.runtime_profile.chars().any(|c| !(c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')) {
        return Err(format!("{at}: launch_block bad runtime_profile"));
    }
    if !safe_rel_path(&b.settings_ini) {
        return Err(format!("{at}: launch_block bad settings_ini"));
    }
    Ok(())
}

/// Check every profile row (closed launch kinds, safe relative roots, closed
/// run_args placeholders). A bad row refuses the whole embedded file.
pub fn validate_profiles(profiles: &[LauncherProfile]) -> Result<(), String> {
    if profiles.is_empty() {
        return Err("no launcher profiles".into());
    }
    let mut ids: Vec<&str> = Vec::new();
    for p in profiles {
        let at = format!("profile {:?}", p.id);
        if p.id.is_empty() || p.id.len() > 64 || p.id.chars().any(|c| !(c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')) {
            return Err(format!("{at}: bad id"));
        }
        if ids.contains(&p.id.as_str()) {
            return Err(format!("{at}: duplicate id"));
        }
        ids.push(&p.id);
        if p.display.trim().is_empty() || p.display.len() > 64 || p.display.chars().any(char::is_control) {
            return Err(format!("{at}: bad display name"));
        }
        if p.launcher_names.iter().any(|n| n.trim().is_empty() || n.len() > 64 || n.chars().any(char::is_control)) {
            return Err(format!("{at}: bad launcher name"));
        }
        if p.exe_stems.is_empty() {
            return Err(format!("{at}: no exe stems"));
        }
        for s in &p.exe_stems {
            if s.is_empty() || s.len() > 64 || s.chars().any(|c| !(c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, ' ' | '-' | '_' | '.'))) {
                return Err(format!("{at}: bad exe stem {s:?}"));
            }
        }
        if p.build_channels.iter().any(|c| c.trim().is_empty() || c.len() > 32 || c.chars().any(char::is_control)) {
            return Err(format!("{at}: bad build channel"));
        }
        if p.version_sources.is_empty() || p.version_sources.iter().any(|s| !matches!(s.as_str(), "pe" | "pe_launcher" | "build_txt")) {
            return Err(format!("{at}: bad version source"));
        }
        if p.version_sources.iter().any(|s| s == "pe_launcher") {
            let Some(l) = &p.launcher_exe else { return Err(format!("{at}: pe_launcher needs launcher_exe")) };
            if !safe_plain_name(l) || !l.to_ascii_lowercase().ends_with(".exe") {
                return Err(format!("{at}: bad launcher exe"));
            }
        }
        if let Some(l) = &p.launcher_exe {
            if !safe_plain_name(l) || !l.to_ascii_lowercase().ends_with(".exe") {
                return Err(format!("{at}: bad launcher exe"));
            }
        }
        if p.tier.trim().is_empty() || p.tier.len() > 8 {
            return Err(format!("{at}: bad tier"));
        }
        if !safe_rel_path(&p.mods_dir) {
            return Err(format!("{at}: bad mods_dir"));
        }
        if let Some(f) = &p.portable_flag {
            if !safe_plain_name(f) {
                return Err(format!("{at}: bad portable flag"));
            }
        }
        if p.search_roots.iter().any(|r| !valid_search_spec(r)) {
            return Err(format!("{at}: bad search root"));
        }
        if p.data_roots.is_empty() || p.data_roots.iter().any(|r| !valid_root_spec(r)) {
            return Err(format!("{at}: bad data root"));
        }
        if !matches!(p.vicehook.as_str(), "supported" | "untested" | "none") {
            return Err(format!("{at}: bad vicehook value"));
        }
        if let Some(b) = &p.launch_block {
            validate_launch_block(p, b, &at)?;
        }
        if let Some(n) = &p.note {
            if n.trim().is_empty() || n.len() > 500 || n.chars().any(char::is_control) {
                return Err(format!("{at}: bad note"));
            }
        }
        match p.launch.as_str() {
            "direct" | "detect" => {
                if !p.run_args.is_empty() {
                    return Err(format!("{at}: run_args only belong to launch run"));
                }
            }
            "run" => {
                if p.run_args.is_empty() || p.run_args.len() > 16 || p.run_args.iter().any(|a| !valid_template_arg(a)) {
                    return Err(format!("{at}: bad run_args"));
                }
                if !p.run_args.iter().any(|a| a == "{game}") {
                    return Err(format!("{at}: run_args need {{game}}"));
                }
            }
            _ => return Err(format!("{at}: unknown launch kind {:?}", p.launch)),
        }
    }
    Ok(())
}

/// The effective launch block of a profile: its own validated block, else the
/// built-in direct default (larpcity/larp-amd) or the profile's VODKA run template.
pub fn effective_launch_block(profile: &LauncherProfile) -> Option<LaunchBlock> {
    if let Some(b) = &profile.launch_block {
        return Some(b.clone());
    }
    match profile.launch.as_str() {
        "direct" => Some(default_direct_launch_block()),
        "run" if profile.run_args.iter().map(String::as_str).eq(HARNESS_RUN_TEMPLATE) => {
            let mut b = default_direct_launch_block();
            b.exe = "vodka.exe".into();
            b.exe_names = vec!["vodka.exe".into()];
            b.console_required = true;
            b.game_dir_source = "runner_launcher_config".into();
            b.run_args = profile.run_args.clone();
            Some(b)
        }
        _ => None,
    }
}

// ---------------------------------------------------------------- S-GENERIC (G3)

/// S-GENERIC: the runtime profile id of a generic (inferred) copy.
pub const GENERIC_PROFILE_ID: &str = "generic-larp";
/// S-GENERIC v1: the only engine family stem.
pub const GENERIC_STEM: &str = "larp";
/// The launcher row whose compiled block a run uses when no runtime is
/// selected (`director_run.rs`, the P0 default); the generic block is that
/// block with only the exe names, the runtime profile and absent optional
/// slots changed.
pub const GENERIC_BASE_ROW: &str = "larpcity";
/// The closed slot suffix list: exactly the suffixes the larpcity block sets.
pub const GENERIC_SLOTS: &[&str] = &["DATA_DIR", "CACHE_DIR", "INPUT_SCRIPT", "NO_MODS", "FRAME_RATE", "DLSS_PATH", "FSR_PATH", "DS_TRIGGERS", "PROMPTS", "TRAINER"];
/// Slots that must be present in the engine exe (absence refuses with
/// `GENERIC_SLOT_MISSING`); the rest become null when absent.
pub const GENERIC_REQUIRED_SLOTS: &[&str] = &["DATA_DIR", "CACHE_DIR", "INPUT_SCRIPT", "NO_MODS"];

/// A recorded engine exe file name: `[a-z0-9._-]{1,48}`, ending `.exe`, not
/// `larp.exe` (that copy goes through the S-TESTER record unchanged), and
/// not a reserved stem ([`generic_exe_stem_reserved`]). Every record, marker
/// and launch check uses this one.
pub fn generic_exe_name_ok(n: &str) -> bool {
    generic_exe_shape_ok(n) && !generic_exe_stem_reserved(n)
}

/// The shape of [`generic_exe_name_ok`] without the reserved stems: only for
/// recognising a copy's layout (make-copy, adopt, the package check), so a
/// reserved stem reaches inference and gets its own refusal there.
pub fn generic_exe_shape_ok(n: &str) -> bool {
    (5..=48).contains(&n.len())
        && n.ends_with(".exe")
        && n != "larp.exe"
        && n.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'.' | b'_' | b'-'))
        && !n.starts_with('.')
}

/// N4: exe stems that would make a system or shared folder a watched root
/// (`%LOCALAPPDATA%\<stem>`, `%APPDATA%\<stem>`): folders Windows, the GPU
/// drivers or this tool keep directly under Local or Roaming AppData, the
/// AppData folders' own names, and generic cache and temp names.
pub const GENERIC_STEM_DENY: &[&str] = &[
    // This tool and its parts (`%LOCALAPPDATA%\mbench`, the old name, the plugin and capture).
    "mbench", "lbench", "medusa", "medusa-bench", "medusabench", "vicehook", "vh", "director", "presentmon", "optiscaler",
    // Windows (Local and Roaming AppData).
    "temp", "tmp", "microsoft", "packages", "programs", "publishers", "virtualstore", "history", "comms", "connecteddevicesplatform", "crashdumps", "d3dscache", "placeholdertilelogofolder", "peerdistrepub",
    "elevateddiagnostics", "diagnostics", "packagestaging", "microsoftedge", "windows", "windowsapps", "system32", "fontcache", "iconcache", "inetcache", "speech", "squirreltemp",
    // The AppData folders' own names.
    "local", "locallow", "roaming", "appdata", "low",
    // GPU drivers and shader caches.
    "nvidia", "amd", "ati", "intel", "dxcache", "glcache", "nv_cache",
    // Generic cache and data names.
    "cache", "caches", "data", "logs", "crashreports", "crashpad",
];

/// N4: the exe name's stem is reserved: on [`GENERIC_STEM_DENY`] (trailing
/// dots ignored: Windows drops them from a folder name), or a Windows device
/// name (`con`, `nul`, `com1`..., also with an extension: `con.x`).
pub fn generic_exe_stem_reserved(n: &str) -> bool {
    let stem = n.strip_suffix(".exe").unwrap_or(n).trim_end_matches('.');
    let first = stem.split('.').next().unwrap_or(stem);
    let device = matches!(first, "con" | "prn" | "aux" | "nul" | "conin$" | "conout$")
        || ((first.starts_with("com") || first.starts_with("lpt")) && first.len() == 4 && first.as_bytes()[3].is_ascii_digit());
    stem.is_empty() || device || GENERIC_STEM_DENY.contains(&stem)
}

/// The `LARP_<SUFFIX>` names of the closed slot list (what inference looks
/// for in the engine exe), as (suffix, name) pairs.
pub fn generic_slot_names() -> Vec<(&'static str, String)> {
    generic_slot_names_with(GENERIC_ENV_PREFIX)
}

/// S-GENERIC v2: the closed slot list's names under another env prefix (`CLANCY_<SUFFIX>`).
pub fn generic_slot_names_with(prefix: &str) -> Vec<(&'static str, String)> {
    GENERIC_SLOTS.iter().map(|s| (*s, format!("{prefix}{s}"))).collect()
}

/// S-GENERIC v2 (R3): the one engine-family stem deny list. The union of
/// [`GENERIC_STEM_DENY`], the inference list (`mbench-vicehook` `STEM_DENY`),
/// the first-start env deny of `tools\run-test.ps1` (`Get-VhFirstStartStemNoMods`,
/// less `larp`: the default family), the Windows device names, and names whose
/// `UPPER(stem)_` prefix or `%LOCALAPPDATA%\<stem>` folder belongs to the system,
/// a toolchain or another program. `tools\run-test.ps1` mirrors it
/// (`Test-VhEngineStem`, a probe row proves the mirror). R1's shape already
/// refuses entries shorter than 4 characters or with `-`, `_`, `$`; they stay
/// listed so the list is the plain union.
pub const ENGINE_STEM_DENY: &[&str] = &[
    // GENERIC_STEM_DENY.
    "mbench", "lbench", "medusa", "medusa-bench", "medusabench", "vicehook", "vh", "director", "presentmon", "optiscaler",
    "temp", "tmp", "microsoft", "packages", "programs", "publishers", "virtualstore", "history", "comms", "connecteddevicesplatform", "crashdumps", "d3dscache", "placeholdertilelogofolder", "peerdistrepub",
    "elevateddiagnostics", "diagnostics", "packagestaging", "microsoftedge", "windows", "windowsapps", "system32", "fontcache", "iconcache", "inetcache", "speech", "squirreltemp",
    "local", "locallow", "roaming", "appdata", "low",
    "nvidia", "amd", "ati", "intel", "dxcache", "glcache", "nv_cache",
    "cache", "caches", "data", "logs", "crashreports", "crashpad",
    // The run-test.ps1 first-start env deny (Windows' own variable names).
    "conin$", "conout$", "comspec", "path", "pathext", "windir", "systemroot", "systemdrive", "homedrive", "homepath", "username", "userprofile", "userdomain", "computername",
    "programdata", "programfiles", "programw6432", "public", "psmodulepath", "os", "processor_architecture", "number_of_processors", "allusersprofile",
    "commonprogramfiles", "driverdata", "logonserver", "onedrive", "sessionname", "localappdata", "prompt",
    // Windows device names.
    "con", "nul", "aux", "prn", "com0", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8", "com9", "lpt0", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
    // S-GENERIC v2 (R3): system, toolchain and other programs' prefixes and folders.
    "processor", "number", "common", "program", "system", "user", "session", "logon", "powershell", "pwsh", "dotnet", "nuget", "msbuild", "vscode", "java", "jdk", "gradle", "maven", "python", "pipenv", "poetry", "conda",
    "node", "yarn", "pnpm", "cargo", "rustup", "rust", "gopath", "docker", "kube", "azure", "google", "mozilla", "discord", "steam", "onedrive", "dropbox", "bitwarden", "onepassword", "keepass", "lastpass",
    "http", "https", "proxy", "cuda", "dxvk", "mesa", "xdg", "home", "generic", "larpcity", "microsoft", "windows", "packages", "programs", "temp", "mbench", "lbench", "medusa",
    // F1 (independent check): Windows program names. Process-name checks must never match a real
    // system, shell or browser process. (`dwm` is listed for completeness; the shape refuses 3 letters.)
    "explorer", "svchost", "lsass", "winlogon", "conhost", "rundll32", "taskmgr", "notepad", "psmodule", "complus",
    "csrss", "wininit", "services", "smss", "dwm", "msedge", "chrome", "firefox",
];

/// S-GENERIC v2 (R1): the engine family stem's shape, `^[a-z][a-z0-9]{3,15}$`.
pub fn engine_stem_shape_ok(s: &str) -> bool {
    let b = s.as_bytes();
    (4..=16).contains(&b.len()) && b[0].is_ascii_lowercase() && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
}

/// S-GENERIC v2 (R1 + R3): a stem that may name an engine family: the shape and
/// not on [`ENGINE_STEM_DENY`]. `larp` (the default family) passes.
pub fn engine_stem_ok(s: &str) -> bool {
    engine_stem_shape_ok(s) && !ENGINE_STEM_DENY.contains(&s)
}

/// S-GENERIC v2: the env prefix of an engine family (`LARP_`, `CLANCY_`).
pub fn engine_env_prefix(stem: &str) -> String {
    format!("{}_", stem.to_ascii_uppercase())
}

/// The generic block's env prefix (the larpcity block's).
pub const GENERIC_ENV_PREFIX: &str = "LARP_";

fn base_block() -> Option<LaunchBlock> {
    launcher_profiles().iter().find(|p| p.id == GENERIC_BASE_ROW).and_then(effective_launch_block)
}

/// S-GENERIC (G3): the generic launch block, a pure compiled function of the
/// recorded exe name and the recorded slot list. Nothing else is inferred:
/// prefix, values, log, meters, layout, crash prefixes, banner, console,
/// settings ini, mods folders and the command line are the larpcity block's.
/// `None` for a bad exe name, an unknown or duplicate slot, a missing
/// required slot, or a result that fails the validator.
pub fn generic_block(exe_name: &str, slots_present: &[String]) -> Option<LaunchBlock> {
    generic_block_for(GENERIC_STEM, exe_name, slots_present)
}

/// S-GENERIC v2: [`generic_block`] for an engine family `stem` (R1 + R3). For
/// `larp` the block is exactly [`generic_block`]'s. For another stem the exe
/// must be `<stem>.exe` (R2), the env prefix and every slot name are
/// `UPPER(stem)_`, and (R7) the meter names are `<stem>_gpu` / `<stem>_hle`,
/// the crash prefix and the banner are the stem; nothing else changes.
pub fn generic_block_for(stem: &str, exe_name: &str, slots_present: &[String]) -> Option<LaunchBlock> {
    if !generic_exe_name_ok(exe_name) || !engine_stem_ok(stem) {
        return None;
    }
    let family = stem != GENERIC_STEM;
    if family && exe_name.strip_suffix(".exe") != Some(stem) {
        return None;
    }
    let prefix = engine_env_prefix(stem);
    let mut seen: Vec<&str> = Vec::new();
    for s in slots_present {
        if !GENERIC_SLOTS.contains(&s.as_str()) || seen.contains(&s.as_str()) {
            return None;
        }
        seen.push(s);
    }
    if GENERIC_REQUIRED_SLOTS.iter().any(|r| !seen.contains(r)) {
        return None;
    }
    let mut b = base_block()?;
    if b.env_prefix != GENERIC_ENV_PREFIX || b.env.game_dir.is_some() {
        return None;
    }
    b.exe = format!("bin\\{exe_name}");
    b.exe_names = vec![exe_name.to_string()];
    b.runtime_profile = GENERIC_PROFILE_ID.to_string();
    if family {
        b.env_prefix = prefix.clone();
        b.log.meter_targets = vec![format!("{stem}_gpu"), format!("{stem}_hle")];
        b.log.crash_prefixes = vec![stem.to_string()];
        b.banner = stem.to_string();
    }
    let e = &mut b.env;
    for (suffix, slot) in [
        ("DATA_DIR", &mut e.data_dir),
        ("CACHE_DIR", &mut e.cache_dir),
        ("INPUT_SCRIPT", &mut e.input_script),
        ("NO_MODS", &mut e.no_mods),
        ("FRAME_RATE", &mut e.frame_rate),
        ("DLSS_PATH", &mut e.dlss_path),
        ("FSR_PATH", &mut e.fsr_path),
        ("DS_TRIGGERS", &mut e.ds_triggers),
        ("PROMPTS", &mut e.prompts),
        ("TRAINER", &mut e.trainer),
    ] {
        if !seen.contains(&suffix) {
            *slot = None;
        } else if slot.as_deref() != Some(format!("{GENERIC_ENV_PREFIX}{suffix}").as_str()) {
            return None;
        } else {
            *slot = Some(format!("{prefix}{suffix}"));
        }
    }
    validate_standalone_block(&b).ok()?;
    Some(b)
}

/// The serialized generic block (what `-LaunchProfileJson` carries).
pub fn generic_block_json(exe_name: &str, slots_present: &[String]) -> Option<String> {
    generic_block(exe_name, slots_present).and_then(|b| serde_json::to_string(&b).ok())
}

/// S-GENERIC v2: [`generic_block_json`] for an engine family `stem`.
pub fn generic_block_json_for(stem: &str, exe_name: &str, slots_present: &[String]) -> Option<String> {
    generic_block_for(stem, exe_name, slots_present).and_then(|b| serde_json::to_string(&b).ok())
}

/// Replace the closed placeholder set in a template token list. `{console_flag}` becomes
/// the MiniXS-style `--series-x` / `--series-s` flag.
pub fn template_args(template: &[String], game: &str, console: &str, exe: &str) -> Vec<String> {
    let flag = format!("--{console}");
    template.iter().map(|a| a.replace("{game}", game).replace("{console_flag}", &flag).replace("{console}", console).replace("{exe}", exe)).collect()
}

/// The argument vector for a profile's launch template (`{game}` and `{console}`
/// replaced). Launch kinds other than `run` have no extra arguments.
pub fn launch_args(profile: &LauncherProfile, game_exe: &str, console: &str) -> Vec<String> {
    let mut out = Vec::new();
    let template: &[String] = if profile.launch == "run" && !profile.run_args.is_empty() { &profile.run_args } else if let Some(b) = &profile.launch_block { if profile.launch == "run" { &b.run_args } else { &[] } } else { &[] };
    if profile.launch == "run" {
        out.extend(template_args(template, game_exe, console, ""));
    }
    out
}

/// The serialized sanitized launch block passed to `tools\run-test.ps1 -LaunchProfileJson`.
pub fn launch_profile_json(profile: &LauncherProfile) -> Option<String> {
    effective_launch_block(profile).and_then(|b| serde_json::to_string(&b).ok())
}

/// May the current harness start this runtime? Direct larp-style profiles are
/// built by the script; only the VODKA `run_args` template is executed today.
/// A `detect` profile, or a run template not yet wired into the harness, is refuse.
pub fn launch_supported(profile: &LauncherProfile) -> bool {
    if profile.launch == "direct" {
        return true;
    }
    profile.launch == "run" && profile.run_args.iter().map(String::as_str).eq(HARNESS_RUN_TEMPLATE)
}

/// Does any profile's exe-stem list name this lowercase stem (exact or prefix)?
/// Short stems (under 3 characters) are ignored so a stray exe name does not match.
pub fn profile_stem_matches(profiles: &[LauncherProfile], stem: &str) -> bool {
    let stem = stem.to_lowercase();
    profiles.iter().any(|p| {
        p.exe_stems.iter().any(|s| {
            let s = s.to_lowercase();
            s.len() >= 3 && (stem == s || stem.starts_with(&s))
        })
    })
}

/// The portable flag file names the profiles know.
pub fn portable_markers(profiles: &[LauncherProfile]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for p in profiles {
        if let Some(f) = &p.portable_flag {
            if !out.iter().any(|x| x.eq_ignore_ascii_case(f)) {
                out.push(f.clone());
            }
        }
    }
    out
}


#[derive(Deserialize)]
struct ProfileFile {
    profiles: Vec<LauncherProfile>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Supported,
    Untested,
    Unsupported,
}

impl Status {
    pub fn text(self) -> &'static str {
        match self {
            Status::Supported => "supported",
            Status::Untested => "untested",
            Status::Unsupported => "unsupported",
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct MatrixRow {
    pub profile: String,
    pub version: String,
    pub game_build: String,
    pub status: Status,
    pub pins: String,
    pub native_table: String,
    pub director: String,
    pub last_verified: String,
    pub note: String,
}

#[derive(Deserialize)]
struct MatrixFile {
    rows: Vec<MatrixRow>,
}

/// What the matrix says about one install.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Verdict {
    pub status: Status,
    pub pins: String,
    pub native_table: String,
    pub director: String,
    pub last_verified: String,
    pub note: String,
}

pub fn parse_profiles(s: &str) -> Result<Vec<LauncherProfile>, String> {
    let f = serde_json::from_str::<ProfileFile>(s).map_err(|e| e.to_string())?;
    validate_profiles(&f.profiles)?;
    Ok(f.profiles)
}

pub fn parse_matrix(s: &str) -> Result<Vec<MatrixRow>, String> {
    serde_json::from_str::<MatrixFile>(s).map(|f| f.rows).map_err(|e| e.to_string())
}

/// The embedded profiles, parsed on each call (a few hundred bytes; no cache, no fallback).
pub fn launcher_profiles() -> Vec<LauncherProfile> {
    parse_profiles(LAUNCHERS_JSON).expect("embedded launchers.json must parse")
}

/// The embedded matrix, parsed on each call.
pub fn matrix() -> Vec<MatrixRow> {
    parse_matrix(MATRIX_JSON).expect("embedded compat-matrix.json must parse")
}

/// `*` matches anything, `prefix*` a prefix, otherwise exact (case-insensitive).
pub fn pattern_matches(pat: &str, s: &str) -> bool {
    let (p, s) = (pat.to_lowercase(), s.to_lowercase());
    match p.strip_suffix('*') {
        Some(prefix) => s.starts_with(prefix),
        None => p == s,
    }
}

/// The profile for a launcher name, runner exe stem (lower case, no `.exe`) and
/// the BUILD.txt channel when known. A channel match beats any stem; then the
/// longest matching stem wins; a tie goes to a profile named after this launcher,
/// then to the earlier profile.
pub fn identify<'a>(profiles: &'a [LauncherProfile], launcher: &str, exe_stem: &str, channel: Option<&str>) -> Option<&'a LauncherProfile> {
    let stem = exe_stem.to_lowercase();
    let mut best: Option<(usize, bool, &LauncherProfile)> = None;
    for p in profiles {
        let named = p.launcher_names.iter().any(|n| n.eq_ignore_ascii_case(launcher))
            || p.id.eq_ignore_ascii_case(launcher)
            || p.display.eq_ignore_ascii_case(launcher);
        if !p.family && !named {
            continue;
        }
        let Some(l) = p.exe_stems.iter().filter(|s| stem.starts_with(s.as_str())).map(|s| s.len()).max() else { continue };
        let ch = channel.is_some_and(|c| p.build_channels.iter().any(|b| b.eq_ignore_ascii_case(c)));
        let score = l + if ch { 1000 } else { 0 };
        let better = match best {
            None => true,
            Some((b, bn, _)) => score > b || (score == b && named && !bn),
        };
        if better {
            best = Some((score, named, p));
        }
    }
    best.map(|(_, _, p)| p)
}

/// Look up the verdict. Unknown version or game build matches only `*` rows;
/// no row at all is `untested` at T0.
pub fn classify(rows: &[MatrixRow], profile: Option<&str>, version: Option<&str>, game_build: Option<&str>) -> Verdict {
    let hit = profile.and_then(|id| {
        rows.iter().find(|r| r.profile == id && pattern_matches(&r.version, version.unwrap_or("")) && (r.version == "*" || version.is_some()) && pattern_matches(&r.game_build, game_build.unwrap_or("")) && (r.game_build == "*" || game_build.is_some()))
    });
    match hit {
        Some(r) => Verdict { status: r.status, pins: r.pins.clone(), native_table: r.native_table.clone(), director: r.director.clone(), last_verified: r.last_verified.clone(), note: r.note.clone() },
        None => Verdict {
            status: Status::Untested,
            pins: "none".into(),
            native_table: "none".into(),
            director: "T0".into(),
            last_verified: String::new(),
            note: if profile.is_some() { "no matrix row for this version or game build".into() } else { "launcher not recognised".into() },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// N4: every reserved stem is refused by the name check every record,
    /// marker and launch uses, while the layout shape still sees the copy.
    #[test]
    fn n4_reserved_stems_are_refused_by_the_name_check() {
        for s in GENERIC_STEM_DENY {
            let n = format!("{s}.exe");
            if generic_exe_shape_ok(&n) {
                assert!(!generic_exe_name_ok(&n) && generic_exe_stem_reserved(&n), "{n}");
            }
        }
        for n in ["temp.exe", "temp..exe", "mbench.exe", "microsoft.exe", "packages.exe", "programs.exe", "con.exe", "con.x.exe", "nul.exe", "com7.exe", "lpt1.exe", "aux.exe"] {
            assert!(generic_exe_shape_ok(n) && !generic_exe_name_ok(n), "{n}");
        }
        for n in ["vespera.exe", "tempest.exe", "larp-amd.exe", "vodka.exe", "com10.exe", "console.exe"] {
            assert!(generic_exe_name_ok(n), "{n}");
        }
        assert!(generic_block("temp.exe", &GENERIC_SLOTS.iter().map(|s| s.to_string()).collect::<Vec<_>>()).is_none());
    }

    /// S-OPTI (O3): only the VODKA block carries the resolution slot, exactly LARP_RESOLUTION;
    /// any other name, or that name on a non-LARP_ block, is refused by the validator; blocks
    /// without it (the generic block included) serialize byte for byte as before.
    #[test]
    fn o3_resolution_slot_is_exact_and_only_on_vodka() {
        let profiles = launcher_profiles();
        for p in &profiles {
            let res = p.launch_block.as_ref().and_then(|b| b.env.resolution.clone());
            assert_eq!(res.as_deref(), if p.id == "vodka" { Some(RESOLUTION_ENV) } else { None }, "{}", p.id);
        }
        let v = profiles.iter().find(|p| p.id == "vodka").unwrap();
        let j = serde_json::to_string(v.launch_block.as_ref().unwrap()).unwrap();
        assert!(j.contains(r#""resolution":"LARP_RESOLUTION""#), "{j}");
        let d = serde_json::to_string(&default_direct_launch_block()).unwrap();
        assert!(!d.contains("resolution"), "{d}");
        let g = generic_block_json("vespera.exe", &GENERIC_SLOTS.iter().map(|s| s.to_string()).collect::<Vec<_>>()).unwrap();
        assert!(!g.contains("resolution"), "{g}");
        let mut bad = v.launch_block.clone().unwrap();
        bad.env.resolution = Some("LARP_RES".into());
        assert!(validate_launch_block(v, &bad, "t").is_err());
        let mut other = v.launch_block.clone().unwrap();
        other.env_prefix = "CLANCY_".into();
        for slot in [&mut other.env.data_dir, &mut other.env.cache_dir, &mut other.env.input_script, &mut other.env.no_mods, &mut other.env.frame_rate, &mut other.env.dlss_path, &mut other.env.fsr_path, &mut other.env.ds_triggers, &mut other.env.prompts, &mut other.env.trainer] {
            *slot = slot.as_ref().map(|n| n.replacen("LARP_", "CLANCY_", 1));
        }
        assert!(validate_launch_block(v, &other, "t").is_err(), "LARP_RESOLUTION on a CLANCY_ block");
        other.env.resolution = None;
        assert!(validate_launch_block(v, &other, "t").is_ok());
        let mut none = v.launch_block.clone().unwrap();
        none.env.resolution = None;
        assert!(validate_launch_block(v, &none, "t").is_ok());
    }

    #[test]
    fn embedded_files_parse_and_reference_known_profiles() {
        let profiles = launcher_profiles();
        let rows = matrix();
        assert!(profiles.len() >= 30);
        for r in &rows {
            assert!(profiles.iter().any(|p| p.id == r.profile), "{}", r.profile);
        }
        for p in &profiles {
            assert!(rows.iter().any(|r| r.profile == p.id && r.version == "*" && r.status == Status::Untested && r.pins == "none" && r.director == "T0"), "{}", p.id);
        }
        for p in profiles.iter().filter(|p| !matches!(p.id.as_str(), "larpcity" | "larp-amd" | "vodka")) {
            assert_eq!(p.launch, "detect", "{}", p.id);
            assert!(!launch_supported(p), "{}", p.id);
        }
        assert!(launch_supported(profiles.iter().find(|p| p.id == "vodka").unwrap()));
        assert!(launch_supported(profiles.iter().find(|p| p.id == "larpcity").unwrap()));
        let v = profiles.iter().find(|p| p.id == "vodka").unwrap();
        assert_eq!(v.launcher_exe.as_deref(), Some("vodka-launcher.exe"));
        assert_eq!(portable_markers(&profiles), ["vodka-portable.txt"]);
    }

    #[test]
    fn identify_prefers_the_specific_stem() {
        let p = &launcher_profiles();
        assert_eq!(identify(p, "larp", "larp-city", None).unwrap().id, "larpcity");
        assert_eq!(identify(p, "larp", "larp", None).unwrap().id, "larpcity");
        assert_eq!(identify(p, "larp", "larp", Some("AMD")).unwrap().id, "larp-amd");
        assert_eq!(identify(p, "VODKA Launcher", "vodka", None).unwrap().id, "vodka");
        assert!(identify(p, "Ignition", "aura", None).is_none());
        // family forks match by stem under any launcher
        assert_eq!(identify(p, "Ignition", "gimzzy-larp", None).unwrap().id, "gimzzy");
        assert_eq!(identify(p, "larp", "larpception", None).unwrap().id, "larpception");
        assert_eq!(identify(p, "XSEmu", "cnf-larp-x", None).unwrap().id, "cnf");
        // known fork stems and named launchers
        assert_eq!(identify(p, "larp", "leila", None).unwrap().id, "leila");
        assert_eq!(identify(p, "x", "clancy", None).unwrap().id, "clancy");
        assert_eq!(identify(p, "x", "jaxe", None).unwrap().id, "jaxe");
        assert_eq!(identify(p, "x", "kestrel-next", None).unwrap().id, "kestrel-next");
        assert_eq!(identify(p, "x", "thanos larp", None).unwrap().id, "thanos");
        assert_eq!(identify(p, "x", "victory-amd", None).unwrap().id, "bogdy");
        assert_eq!(identify(p, "x", "victory", None).unwrap().id, "victory");
        // a named launcher root disambiguates the shared larp.exe / victory.exe stacks
        assert_eq!(identify(p, "CNF", "larp", None).unwrap().id, "cnf");
        assert_eq!(identify(p, "Gimzzy", "larp", None).unwrap().id, "gimzzy");
        assert_eq!(identify(p, "LARPSLOP", "larp", None).unwrap().id, "larpslop");
        assert_eq!(identify(p, "LarpCity Neo", "larp", None).unwrap().id, "larpcity-neo");
        assert_eq!(identify(p, "ReVIctory", "victory", None).unwrap().id, "revictory");
        assert_eq!(identify(p, "VIctory", "victory", None).unwrap().id, "victory");
        // launcher never wins across different exe stems
        assert_eq!(identify(p, "CNF", "larpcity", None).unwrap().id, "larpcity");
    }

    fn synthetic_profile(launch: &str, extra: &str) -> String {
        format!(
            r#"{{"profiles":[{{"id":"runnerx","display":"Runner X","launcher_names":["Runner X"],"exe_stems":["runnerx"],"build_channels":[],"version_sources":["pe"],"tier":"T0","family":true,"launch":"{launch}","mods_dir":"mods","portable_flag":"runnerx-portable.txt","launcher_exe":null,"search_roots":["local:RunnerX"],"data_roots":["exe:","roaming:RunnerX"],"vicehook":"untested","run_args":{extra},"launch_block":null,"note":null}}]}}"#
        )
    }

    #[test]
    fn a_runner_cli_is_a_profile_row_without_code_changes() {
        let raw = synthetic_profile("run", r#"["launch","{game}","--profile","{console}"]"#);
        let p = parse_profiles(&raw).unwrap();
        assert_eq!(identify(&p, "Runner X", "runnerx", None).unwrap().id, "runnerx");
        assert_eq!(launch_args(&p[0], r"E:\games\game.exe", "series-s"), ["launch", r"E:\games\game.exe", "--profile", "series-s"]);
        assert!(!launch_supported(&p[0]), "a CLI shape the harness does not execute yet is refused");
        assert_eq!(portable_markers(&p), ["runnerx-portable.txt"]);
        assert!(profile_stem_matches(&p, "runnerx-old"));
        // VODKA's row is the template the harness executes today
        let v = launcher_profiles().into_iter().find(|x| x.id == "vodka").unwrap();
        assert_eq!(launch_args(&v, r"G:\g\game.exe", "series-x"), ["run", r"G:\g\game.exe", "--execute", "--console", "series-x"]);
        assert!(launch_supported(&v));
    }

    #[test]
    fn profile_validation_rejects_unsafe_or_unclosed_rows() {
        for (launch, extra) in [
            ("run", r#"["run","{game}","{inject}"]"#.to_string()),
            ("run", r#"["run","--execute"]"#.to_string()),
            ("run", r#"["run","{game}","a\"b"]"#.to_string()),
            ("run", "[]".to_string()),
            ("direct", r#"["run","{game}"]"#.to_string()),
            ("shell", "[]".to_string()),
        ] {
            let raw = synthetic_profile(launch, &extra);
            assert!(parse_profiles(&raw).is_err(), "{launch} {extra}");
        }
        for bad in ["local:../x", "local:..", "local:a/b", "other:x"] {
            let raw = synthetic_profile("detect", "[]").replace(r#""roaming:RunnerX""#, &format!("\"{bad}\""));
            assert!(parse_profiles(&raw).is_err(), "{bad}");
        }
        let bare = synthetic_profile("detect", "[]").replace(r#","launcher_exe":null"#, "");
        assert!(parse_profiles(&bare).is_ok());
    }


    #[test]
    fn launch_block_is_closed_validated_and_reproduces_larpcity_and_vodka() {
        let profiles = launcher_profiles();
        let lc = profiles.iter().find(|p| p.id == "larpcity").unwrap();
        let lb = effective_launch_block(lc).unwrap();
        assert_eq!(lb, lc.launch_block.clone().unwrap());
        assert_eq!(lb.exe, r"bin\larp.exe");
        assert_eq!(lb.env_prefix, "LARP_");
        assert_eq!(lb.run_args, ["run", "{game}", "--execute", "--console", "{console}", "--", "-skipToIIS"]);
        assert_eq!(template_args(&lb.run_args, r"G:\g.exe", "series-x", r"C:\bin\larp.exe"), ["run", r"G:\g.exe", "--execute", "--console", "series-x", "--", "-skipToIIS"]);
        assert!(lb.log.meter_targets.contains(&"clancy_gpu".to_string()));
        assert!(lb.log.meter_targets.contains(&"darner_gpu".to_string()));
        assert!(lb.log.meter_targets.contains(&"jaxe_gpu".to_string()));
        assert!(lb.log.meter_targets.contains(&"victory_gpu".to_string()));
        let v = profiles.iter().find(|p| p.id == "vodka").unwrap();
        let vb = effective_launch_block(v).unwrap();
        assert_eq!(vb.run_args, ["run", "{game}", "--execute", "--console", "{console}"]);
        assert!(vb.console_required);
        assert_eq!(vb.game_dir_source, "runner_launcher_config");
        assert_eq!(launch_args(v, r"G:\g\game.exe", "series-x"), ["run", r"G:\g\game.exe", "--execute", "--console", "series-x"]);
        // The sanitized JSON passed to run-test.ps1 round-trips through serde.
        let j = launch_profile_json(lc).unwrap();
        let back: LaunchBlock = serde_json::from_str(&j).unwrap();
        assert_eq!(back, lb);
        // A direct row without a block resolves to the built-in larpcity default; a custom run template has no block.
        let raw = synthetic_profile("direct", "[]");
        let p = parse_profiles(&raw).unwrap();
        assert_eq!(effective_launch_block(&p[0]), Some(default_direct_launch_block()));
        // {exe} is a closed placeholder.
        let mut t = lb.clone();
        t.run_args = vec!["run".into(), "{exe}".into(), "{game}".into()];
        assert_eq!(template_args(&t.run_args, "g", "c", "x.exe"), ["run", "x.exe", "g"]);
        // Unknown field at profile level or inside the launch block is refused (strict schema).
        let raw = synthetic_profile("detect", "[]").replace(r#""id":"runnerx""#, r#""id":"runnerx","extra":1"#);
        assert!(parse_profiles(&raw).is_err());
        let raw = synthetic_profile("detect", "[]").replace(r#""launch_block":null"#, r#""launch_block":{"extra":1}"#);
        assert!(parse_profiles(&raw).is_err());
        // Full valid block with an unknown nested field is refused.
        let good = serde_json::to_value(&lb).unwrap();
        for bad in [
            { let mut v = good.clone(); v["extra"] = serde_json::json!(1); v },
            { let mut v = good.clone(); v["env"]["extra"] = serde_json::json!("X"); v },
            { let mut v = good.clone(); v["log"]["extra"] = serde_json::json!(true); v },
            { let mut v = good.clone(); v["log"]["grammar"] = serde_json::json!(["unknown-grammar"]); v },
            { let mut v = good.clone(); v["env"]["data_dir"] = serde_json::json!("OTHER_DIR"); v },
            { let mut v = good.clone(); v["run_args"] = serde_json::json!(["run", "{bad}"]); v },
        ] {
            let raw = synthetic_profile("direct", "[]").replace(r#""launch_block":null"#, &format!(r#""launch_block":{}"#, bad));
            assert!(parse_profiles(&raw).is_err(), "{bad}");
        }
        // The valid explicit block parses.
        let raw = synthetic_profile("direct", "[]").replace(r#""launch_block":null"#, &format!(r#""launch_block":{}"#, good));
        let parsed = parse_profiles(&raw).unwrap();
        assert_eq!(parsed[0].launch_block.as_ref().map(|b| b.banner.as_str()), Some("larp"));
    }

    #[test]
    fn runtime_profile_selection_is_profile_driven_with_larp_default() {
        for id in ["larp", "larpcity", "larp-amd", "vodka", "cnf", "delusion"] {
            assert_eq!(crate::runtime_profile_for(id).unwrap().id.as_str(), "larp", "{id}");
        }
        for (launcher, profile) in [
            ("larpcity-neo", "larp_neo"),
            ("larpslop", "larpslop"),
            ("vespera", "vespera"),
            ("kestrel", "kestrel"),
            ("kestrel-next", "kestrel_next"),
            ("thanos", "thanos"),
            ("clancy", "clancy"),
            ("darner", "darner"),
            ("jaxe", "jaxe"),
            ("victory", "victory"),
            ("revictory", "victory"),
            ("sandbar", "victory"),
            ("bogdy", "bogdy"),
            ("minixs", "minixs"),
        ] {
            assert_eq!(crate::runtime_profile_for(launcher).unwrap().id.as_str(), profile, "{launcher}");
        }
        assert!(crate::runtime_profile_for("xmem").is_none());
        assert!(crate::runtime_profile_for("donpollo").is_none());
        assert!(crate::runtime_profile_for("no-such-profile").is_none());
        let root = std::path::Path::new(r"C:\copy");
        assert_eq!(crate::test_copy_exe_with(root, crate::larp()), root.join("bin").join("larp.exe"));
        assert_eq!(crate::test_copy_exe(root), root.join("bin").join("larp.exe"));
        // Every embedded fork runtime profile validates and is reachable by its launcher rows.
        let ids: Vec<&str> = crate::runtime_profiles().map(|p| p.id.as_str()).collect();
        for want in ["larp", "larp_neo", "larpslop", "vespera", "kestrel", "kestrel_next", "thanos", "clancy", "darner", "jaxe", "victory", "bogdy", "minixs"] {
            assert!(ids.contains(&want), "{want}");
        }
    }

    #[test]
    fn new_rows_are_validated_and_never_launchable() {
        let profiles = launcher_profiles();
        let by = |id: &str| profiles.iter().find(|p| p.id == id).unwrap();
        for (id, block, profile, exe, prefix, targets, grammar, world, crash, gpu) in [
            ("larpcity-neo", true, "larp_neo", r"bin\larp.exe", "LARP_", vec!["larp_gpu", "larp_hle"], vec!["larp-canonical", "fork-victory"], "semicolon", vec!["larp"], true),
            ("cnf", true, "larp", r"bin\larp.exe", "LARP_", vec!["larp_gpu", "larp_hle"], vec!["larp-canonical", "fork-victory"], "semicolon", vec!["larp"], true),
            ("delusion", true, "larp", r"bin\larp.exe", "LARP_", vec!["larp_gpu", "larp_hle"], vec!["larp-canonical", "fork-victory"], "semicolon", vec!["larp"], true),
            ("larpslop", true, "larpslop", r"bin\larp.exe", "LARP_", vec!["larp_gpu", "larp_hle"], vec!["larp-canonical", "fork-victory"], "semicolon", vec!["larp"], true),
            ("vespera", true, "vespera", r"bin\vespera.exe", "LARP_", vec!["larp_gpu", "larp_hle"], vec!["larp-canonical", "fork-victory"], "semicolon", vec!["larp"], true),
            ("kestrel", true, "kestrel", r"bin\kestrel.exe", "LARP_", vec!["larp_gpu", "larp_hle"], vec!["larp-canonical", "fork-victory"], "semicolon", vec!["larp"], true),
            ("kestrel-next", true, "kestrel_next", r"bin\kestrel-next.exe", "LARP_", vec!["larp_gpu", "larp_hle"], vec!["larp-canonical", "fork-victory"], "semicolon", vec!["larp"], true),
            ("thanos", true, "thanos", r"bin\Thanos Larp.exe", "LARP_", vec!["larp_gpu", "larp_hle"], vec!["larp-canonical", "fork-victory"], "semicolon", vec!["larp"], true),
            ("clancy", true, "clancy", r"bin\clancy.exe", "CLANCY_", vec!["clancy_gpu"], vec!["larp-canonical"], "semicolon", vec!["clancy"], true),
            ("darner", true, "darner", r"bin\darner.exe", "DARNER_", vec!["darner_gpu"], vec!["larp-canonical"], "semicolon", vec!["darner"], true),
            ("jaxe", true, "jaxe", r"bin\jaxe.exe", "JAXE_", vec!["jaxe_gpu"], vec!["larp-canonical"], "semicolon", vec!["jaxe"], false),
            ("victory", true, "victory", "victory.exe", "VICTORY_", vec!["victory_gpu"], vec!["fork-victory"], "comma", vec![], false),
            ("bogdy", true, "bogdy", "victory-amd.exe", "VICTORY_", vec!["victory_gpu"], vec!["fork-victory"], "comma", vec![], false),
            ("revictory", true, "victory", "victory.exe", "VICTORY_", vec!["victory_gpu"], vec!["fork-victory"], "comma", vec![], false),
            ("sandbar", true, "victory", "victory.exe", "VICTORY_", vec!["victory_gpu"], vec!["fork-victory"], "comma", vec![], false),
            ("minixs", true, "minixs", "MiniXS.exe", "LARP_", vec!["larp_gpu", "larp_hle", "victory_gpu"], vec!["larp-canonical", "fork-victory"], "semicolon", vec!["larp"], true),
        ] {
            let p = by(id);
            assert_eq!(p.launch, "detect", "{id}");
            assert!(!launch_supported(p), "{id}");
            let b = effective_launch_block(p).unwrap_or_else(|| panic!("{id}: block"));
            if block {
                assert_eq!(b.exe, exe, "{id}");
                assert_eq!(b.env_prefix, prefix, "{id}");
                assert_eq!(b.runtime_profile, profile, "{id}");
                assert_eq!(b.log.meter_targets, targets, "{id}");
                assert_eq!(b.log.grammar, grammar, "{id}");
                assert_eq!(b.log.world_layout, world, "{id}");
                assert_eq!(b.log.crash_prefixes, crash, "{id}");
                assert_eq!(b.log.gpu_banner, gpu, "{id}");
                // The sanitized block JSON round-trips through the harness schema.
                let j = launch_profile_json(p).unwrap();
                let back: LaunchBlock = serde_json::from_str(&j).unwrap();
                assert_eq!(back, b, "{id}");
            }
            assert!(matches!(crate::runtime_profile_for(id).map(|r| r.id.as_str()), Some("larp") | Some("larp_neo") | Some("larpslop") | Some("vespera") | Some("kestrel") | Some("kestrel_next") | Some("thanos") | Some("clancy") | Some("darner") | Some("jaxe") | Some("victory") | Some("bogdy") | Some("minixs")), "{id}");
        }
        let x = by("xmem");
        assert_eq!(x.launch, "detect");
        assert!(x.launch_block.is_none());
        assert!(x.note.as_deref().is_some_and(|n| n.contains("Linux-only")));
        let d = by("donpollo");
        assert_eq!(d.display, "larp-donpollo");
        assert_eq!(d.launcher_names, ["larp-donpollo", "DonPollo"]);
        assert_eq!(d.exe_stems, ["larp-donpollo", "donpollo", "larp"]);
        assert_eq!(d.tier, "T0");
        assert!(d.family);
        assert_eq!(d.launch, "detect");
        assert_eq!(d.mods_dir, "mods");
        assert_eq!(d.search_roots, ["local:donpollo", "local:larp-donpollo"]);
        assert_eq!(d.data_roots, ["exe:", "local:donpollo", "local:larp"]);
        assert_eq!(d.vicehook, "untested");
        assert!(d.note.is_some());
        // Per-fork launch features: console flag placeholder, empty crash prefixes, partial env.
        let m = effective_launch_block(by("minixs")).unwrap();
        assert_eq!(template_args(&m.run_args, "G:\\g.exe", "series-s", "MiniXS.exe"), ["play", "G:\\g.exe", "--series-s"]);
        assert!(m.console_required);
        let v = effective_launch_block(by("revictory")).unwrap();
        assert!(v.console_required);
        assert_eq!(v.env.input_script, None);
        assert_eq!(v.env.cache_dir.as_deref(), Some("VICTORY_CACHE_DIR"));
        assert!(v.log.crash_prefixes.is_empty());
        assert!(by("revictory").note.as_deref().is_some_and(|n| n.contains("VICTORY_MODS=1")));
        assert!(by("clancy").launch_block.as_ref().unwrap().env.trainer.is_some());
        for id in ["victory", "sandbar"] {
            assert!(by(id).note.as_deref().is_some_and(|n| n.contains("T0-only candidate")), "{id}");
        }
    }

    #[test]
    fn classify_fails_closed() {
        let m = &matrix();
        let v = classify(m, Some("larp-amd"), Some("1.3.1-amd-rc.1"), Some("1.0.2.1"));
        assert_eq!(v.status, Status::Supported);
        assert_eq!(v.pins, "larp-testcopy-pins");
        // other game build -> the catch-all row
        assert_eq!(classify(m, Some("larp-amd"), Some("1.3.1-amd-rc.1"), Some("other")).status, Status::Untested);
        // unknown version and unknown build never match a specific row
        let v = classify(m, Some("larp-amd"), None, None);
        assert_eq!((v.status, v.pins.as_str(), v.director.as_str()), (Status::Untested, "none", "T0"));
        let v = classify(m, None, None, None);
        assert_eq!((v.status, v.director.as_str()), (Status::Untested, "T0"));
        assert_eq!(classify(m, Some("vodka"), Some("2.0"), None).pins, "none");
        // every vodka row stays untested until a live run
        for r in m.iter().filter(|r| r.profile == "vodka") {
            assert_eq!((r.status, r.pins.as_str(), r.director.as_str()), (Status::Untested, "none", "T0"), "{}", r.version);
        }
        assert!(classify(m, Some("vodka"), Some("0.7.3"), Some("1.0.2.1")).note.contains("0.7.x"));
    }
    #[test]
    fn closed_block_accepts_empty_crash_prefixes_and_missing_input_script() {
        let mut b = default_direct_launch_block();
        b.log.crash_prefixes = vec![];
        b.env.input_script = None;
        let v = serde_json::to_value(&b).unwrap();
        let raw = synthetic_profile("direct", "[]").replace(r#""launch_block":null"#, &format!(r#""launch_block":{v}"#));
        let parsed = parse_profiles(&raw).unwrap();
        assert!(parsed[0].launch_block.as_ref().unwrap().log.crash_prefixes.is_empty());
        assert!(parsed[0].launch_block.as_ref().unwrap().env.input_script.is_none());
        // A bad note is refused.
        let bad = synthetic_profile("detect", "[]").replace(r#""note":null"#, r#""note":"bad\u000anote""#);
        assert!(parse_profiles(&bad).is_err());
    }

    #[test]
    fn portwatch_rows_are_detect_only_and_carry_official_source() {
        let profiles = launcher_profiles();
        let by = |id: &str| profiles.iter().find(|p| p.id == id).unwrap();
        let rows = matrix();
        for (id, family, needle) in [
            ("victory-nvidia", true, "Official source no longer available"),
            ("port-gellhorn", true, "luannzin/port-gellhorn"),
            ("dexnom", true, "Official source no longer available"),
            ("kelvaroq", true, "https://kelvaroq.eu"),
            ("nvictory", true, "n-romanovich/NVIctory"),
            ("zettrox", true, "Official source no longer available"),
            ("sixth-star", true, "ihaterockstargames/sixth-star"),
            ("revive", true, "VictoryX-dev/Revive"),
            ("victory-gta6", true, "Official source no longer available"),
            ("vitoriabr", true, "Official source no longer available"),
            ("tequesta", true, "0v3rr/Tequesta"),
            ("xcl", false, "Official source no longer available"),
            ("lnx-victory", true, "Linox-IDK/LNX-xsp"),
        ] {
            let p = by(id);
            assert_eq!(p.launch, "detect", "{id}");
            assert!(!launch_supported(p), "{id}");
            assert_eq!(p.family, family, "{id}");
            assert!(p.launch_block.is_none(), "{id}");
            assert!(effective_launch_block(p).is_none(), "{id}");
            assert!(crate::runtime_profile_for(id).is_none(), "{id}");
            assert!(p.note.as_deref().is_some_and(|n| n.contains("PortWatch 2026-12-16") && n.contains(needle)), "{id}");
            assert!(rows.iter().any(|r| r.profile == id && r.version == "*" && r.game_build == "*" && r.status == Status::Untested && r.pins == "none" && r.director == "T0"), "{id}");
        }
        assert!(by("victory").note.as_deref().is_some_and(|n| n.contains("Official source no longer available")));
        assert!(by("minixs").note.as_deref().is_some_and(|n| n.contains("Official source no longer available")));
        for (launcher, stem, want) in [
            ("x", "victory-nvidia", "victory-nvidia"),
            ("x", "port-gellhorn", "port-gellhorn"),
            ("x", "dexnom", "dexnom"),
            ("x", "kelvaroq", "kelvaroq"),
            ("x", "kelvaroq-engine", "kelvaroq"),
            ("x", "nvictory", "nvictory"),
            ("x", "zettrox", "zettrox"),
            ("x", "ztrx", "zettrox"),
            ("x", "sixth-star", "sixth-star"),
            ("x", "revive", "revive"),
            ("x", "victory-gta6", "victory-gta6"),
            ("x", "vitoriabr", "vitoriabr"),
            ("x", "tequesta", "tequesta"),
            ("XCL", "xcl", "xcl"),
            ("x", "lnx-xsp", "lnx-victory"),
            ("x", "lnx-victory", "lnx-victory"),
        ] {
            assert_eq!(identify(&profiles, launcher, stem, None).map(|p| p.id.as_str()), Some(want), "{launcher} {stem}");
        }
        // Fragments of the shared "victory" stem keep their existing owners.
        assert_eq!(identify(&profiles, "x", "victory", None).unwrap().id, "victory");
        assert_eq!(identify(&profiles, "x", "victory-amd", None).unwrap().id, "bogdy");
        assert!(identify(&profiles, "x", "xcl", None).is_none(), "xcl stays out of generic family detection");
    }

}
