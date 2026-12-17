// SPDX-License-Identifier: GPL-3.0-or-later
//! The compiled-in allowlist (PV11-2: complete for V1-1; adding an entry is a
//! plan change and goes back to the security reviewer), the never-allowlisted
//! classes (SECV11-3, R1 §1 "Domains") and the env rules (R1, SECV11-4).
//!
//! `LARP_*` names are never written here as literals (V1-0 A3): each is the
//! runtime profile's env prefix plus a suffix.

use crate::codes;
use crate::{refuse, Res};

/// Allowlist file index 0: `bin\OptiScaler.ini`; 1: `data\<id>\settings.ini`.
pub const OPTISCALER: usize = 0;
pub const SETTINGS: usize = 1;

/// How the copied logs show that an edited value was loaded (SECV11-5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Canary {
    /// OptiScaler: `<Section>.<Key>: <value>` after `Config parameters:`.
    OptiConfig,
    /// larp: the settings load line `... options set: ...<key>=<value>...`
    /// with no `` `<value>` is not a value of <key>`` warning.
    LarpOptionsSet,
}

/// One allowlisted (file, section, key) with its closed domain.
#[derive(Debug, Clone)]
pub struct IniEntry {
    pub file: usize,
    pub section: &'static str,
    pub key: &'static str,
    pub domain: &'static [&'static str],
    /// The env switch that overrides this key (suffix after the profile's
    /// env prefix), if any.
    pub override_suffix: Option<&'static str>,
    pub canary: Canary,
    pub source: &'static str,
}

/// One allowlisted env switch (suffix after the prefix) with its domain.
#[derive(Debug, Clone)]
pub struct EnvEntry {
    pub suffix: &'static str,
    pub domain: &'static [&'static str],
    pub canary: &'static str,
    pub source: &'static str,
}

/// The allowlist table a sweep is checked against.
#[derive(Debug, Clone)]
pub struct Table {
    pub ini: Vec<IniEntry>,
    pub env: Vec<EnvEntry>,
}

/// PV11-2 table: exactly three entries; the env allowlist is empty.
pub fn production() -> Table {
    Table {
        ini: vec![
            IniEntry {
                file: OPTISCALER,
                section: "Upscalers",
                key: "Dx12Upscaler",
                domain: &["fsr31", "xess", "fsr22"],
                override_suffix: None,
                canary: Canary::OptiConfig,
                source: "PV11-2 0.0: OptiScaler.ini [Upscalers] comment; s6-l1 play.log :15; dlss and auto excluded",
            },
            IniEntry {
                file: SETTINGS,
                section: "picture",
                key: "upscaler",
                domain: &["dlss", "fsr", "off"],
                override_suffix: Some("UPSCALER"),
                canary: Canary::LarpOptionsSet,
                source: "PV11-2 1.0: settings.ini [picture] comment; larp-game settings.rs:380-388; dittosr and default excluded",
            },
            IniEntry {
                file: SETTINGS,
                section: "picture",
                key: "upscaler_mode",
                domain: &["quality", "balanced", "performance"],
                override_suffix: Some("UPSCALER_SCALE"),
                canary: Canary::LarpOptionsSet,
                source: "PV11-2 1.1: settings.ini [picture] comment; larp-game settings.rs:390-405",
            },
        ],
        env: Vec::new(),
    }
}

impl Table {
    pub fn find(&self, file: usize, section: &str, key: &str) -> Option<&IniEntry> {
        self.ini.iter().find(|e| e.file == file && e.section.eq_ignore_ascii_case(section) && e.key.eq_ignore_ascii_case(key))
    }

    /// SHA-256 over a canonical text of every entry (journal header).
    pub fn sha256(&self) -> [u8; 32] {
        let mut s = String::new();
        for e in &self.ini {
            s.push_str(&format!("ini|{}|{}|{}|{}|{:?}|{:?}\n", e.file, e.section, e.key, e.domain.join(","), e.override_suffix, e.canary));
        }
        for e in &self.env {
            s.push_str(&format!("env|{}|{}|{}\n", e.suffix, e.domain.join(","), e.canary));
        }
        crate::sha256(s.as_bytes())
    }
}

/// The never-allowlisted class of an (file, section, key), with its reason.
pub fn never_class(file: usize, section: &str, key: &str) -> Option<(&'static str, &'static str)> {
    let s = section.to_ascii_lowercase();
    let k = key.to_ascii_lowercase();
    if file == OPTISCALER {
        if k == "checkforupdate" {
            return Some(("network_update", "network/update key; an unattended sweep makes no request (SECV11-3, Q-SECV11-3)"));
        }
        for (sec, class) in [("plugins", "optiscaler_plugins"), ("libraries", "optiscaler_libraries"), ("hooks", "optiscaler_hooks"), ("processfilter", "optiscaler_processfilter"), ("nvapi", "optiscaler_nvapi"), ("spoofing", "optiscaler_spoofing"), ("log", "optiscaler_log")] {
            if s == sec {
                return Some((class, "loader, hook, spoofing or log section (SECV11-3; spoofing would falsify V1-7 vendor labels)"));
            }
        }
        if k == "frameratelimit" || s == "v-sync" || s == "framerate" {
            return Some(("frame_limiter", "frame limiter or v-sync changes the cap (SECV11-5)"));
        }
        if k == "path" || k.ends_with("path") || k.starts_with("load") || k.starts_with("log") {
            return Some(("path_or_loader", "a path, file name, plugin/loader or log toggle (R1 SECV1-3)"));
        }
        if ["framegen", "fsrfg", "xefg", "optifg"].contains(&s.as_str()) {
            return Some(("frame_generation", "frame generation changes presented frames against the title's frames (E7; deferred)"));
        }
        if s == "menu" {
            return Some(("overlay", "overlay menu key"));
        }
    }
    if file == SETTINGS {
        if ["pipeline_cache_dir", "keep_graphics_pipelines", "frame_rate", "sync_interval"].contains(&k.as_str()) {
            return Some(("settings_cache_or_cap", "pipeline cache or frame cap key (SECV11-3, SECV11-5)"));
        }
        if k.contains("path") || k.ends_with("_dir") || k.contains("dittosr") {
            return Some(("path_or_loader", "a path or code-module folder selection (R1 SECV1-3)"));
        }
    }
    None
}

/// A value that selects a code module not in the V1-P `bin\` manifest
/// (SECV11-3): `dittosr`, and `ditto` wherever it appears.
pub fn value_never(value: &str) -> bool {
    value.to_ascii_lowercase().contains("ditto")
}

/// R1 §1 value rule: no CR, LF, `;`, `#`, `[`, `]`, `=`, no leading or
/// trailing whitespace, printable ASCII only, 1..=64 bytes.
pub fn value_chars_ok(v: &str) -> bool {
    mbench_runtime::ini::value_ok(v.as_bytes())
}

/// The tool's base env (run-test.ps1 `Get-VhPlannedEnv` @ cecd159 :183-198,
/// plus the forced `NO_MODS`), as suffixes in the tool's order.
pub const BASE_ENV_SUFFIXES: [&str; 10] = ["CACHE_DIR", "DATA_DIR", "FRAME_RATE", "DLSS_PATH", "FSR_PATH", "DS_TRIGGERS", "PROMPTS", "TRAINER", "INPUT_SCRIPT", "NO_MODS"];

/// The profile's env prefix.
pub fn prefix() -> &'static str {
    mbench_runtime::larp().env.prefix.value.as_str()
}

pub fn full(suffix: &str) -> String {
    format!("{}{suffix}", prefix())
}

/// Every env-side rule of R1/SECV11-4 for one spec env pair, in order:
/// name form, `_PATH`/`_DIR`/input-script, R1-3 denylist, base-env names
/// (the sweep path), allowlist, value form, domain.
pub fn check_env(table: &Table, name: &str, value: &str) -> Res<()> {
    let p = prefix();
    let suffix = match name.strip_prefix(p) {
        Some(s) if !s.is_empty() && s.bytes().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_') => s,
        _ => return refuse(codes::ENV_NAME_REFUSED, "an env name must be the profile prefix plus A-Z 0-9 _"),
    };
    if suffix.ends_with("_PATH") || suffix.ends_with("_DIR") || suffix == "INPUT_SCRIPT" || suffix == "PATH" || suffix == "DIR" {
        return refuse(codes::ENV_NAME_REFUSED, "a path, folder or input-script env name is never allowlisted");
    }
    if suffix == "NO_MODS" || suffix.starts_with("MFG_UNLOCKER") || suffix == "HOST_NAME" || suffix == "FG_BACKEND" || suffix == "CARD_TIMES" {
        return refuse(codes::ENV_DENYLISTED, "a denylisted env name (R1-3)");
    }
    if BASE_ENV_SUFFIXES.contains(&suffix) {
        return refuse(codes::ENV_BASE_OVERRIDE, "a name of the tool's base env (SECV11-4 sweep path)");
    }
    let Some(e) = table.env.iter().find(|e| e.suffix == suffix) else {
        return refuse(codes::ENV_NOT_ALLOWLISTED, "the env allowlist has no such name");
    };
    if value.is_empty() || value.starts_with('.') || !value.bytes().all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c)) {
        return refuse(codes::ENV_VALUE_REFUSED, "an env value must match ^[A-Za-z0-9._-]+$ and not start with '.'");
    }
    if !e.domain.contains(&value) {
        return refuse(codes::VALUE_OUT_OF_DOMAIN, format!("not in the domain of {name}"));
    }
    Ok(())
}

/// R1 §1 / SECV11-3 / SECV11-11 for one ini edit: never-allowlisted class,
/// allowlist, value characters, never-allowlisted value, domain.
pub fn check_ini<'t>(table: &'t Table, file: usize, section: &str, key: &str, value: &str) -> Res<&'t IniEntry> {
    if let Some((class, why)) = never_class(file, section, key) {
        return refuse(codes::KEY_NEVER_ALLOWLISTED, format!("class {class}: {why}"));
    }
    let Some(e) = table.find(file, section, key) else {
        return refuse(codes::KEY_NOT_ALLOWLISTED, "no allowlist entry for this (file, section, key)");
    };
    if !value_chars_ok(value) {
        return refuse(codes::VALUE_BAD_CHARS, "a value must be printable ASCII without ; # [ ] = or whitespace");
    }
    if value_never(value) {
        return refuse(codes::VALUE_NEVER_ALLOWLISTED, "class code_module_value: selects a code module outside the V1-P bin manifest (SECV11-3)");
    }
    if !e.domain.contains(&value) {
        return refuse(codes::VALUE_OUT_OF_DOMAIN, format!("not in the domain of [{}] {}", e.section, e.key));
    }
    Ok(e)
}
