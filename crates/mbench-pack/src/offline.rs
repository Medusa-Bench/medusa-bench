// SPDX-License-Identifier: GPL-3.0-or-later
//! Host offline-config check (R1.2a SECV1-14 as amended by SECV13-6).
//!
//! Every input is passed in, so this needs no V1-1 or V1-4 code: V1-4's
//! run verbs call it and supply V1-1's env allowlist (empty while V1-1 is
//! not CONFIRMED: fail closed) and the tool's fixed base-env names.
//!
//! - Env side (allowlist): every env name the launch will carry must be in
//!   (V1-1 allowlist) ∪ (profile `env.launch_defaults` names) ∪ (tool base
//!   env) ∪ {`LBENCH_PLAN_NONCE`, `LBENCH_PLAN_SHA256`}, and not in the
//!   profile's `online.env_names`. Names compare case-insensitively.
//! - Settings side: the current value of every `online.settings_keys` entry
//!   is read from the package (read only, whole file). A value on
//!   `online_values`, a missing file, a missing key or a duplicated key
//!   refuses. An empty list reads nothing.
//!
//! `offline_asserted = 1` only when both sides pass. Any failure is
//! `OFFLINE_CONFIG_REFUSED` naming the first offender; no plan is written.

use crate::error::{err, Code, PackErr};
use mbench_detect::fsread;
use mbench_runtime::RuntimeProfile;
use std::path::Path;

/// The two `MBENCH_*` names the tool sets itself.
pub const DIRECTOR_ENV: [&str; 2] = ["LBENCH_PLAN_NONCE", "LBENCH_PLAN_SHA256"];
/// Cap for one settings file read.
pub const SETTINGS_CAP: u64 = 1024 * 1024;

pub struct OfflineInputs<'a> {
    /// Every env name the launch will carry.
    pub env_names: &'a [String],
    /// V1-1's env allowlist (empty until V1-1 is CONFIRMED).
    pub v11_allowlist: &'a [String],
    /// The launch tool's fixed base-env names (supplied by the caller).
    pub tool_base_env: &'a [String],
    pub profile: &'a RuntimeProfile,
    /// The package root whose settings files are read (never in tests: fixtures in temp dirs).
    pub package_root: &'a Path,
}

/// Passed: the value for the plan header's `offline_asserted` byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OfflineOk {
    pub offline_asserted: u8,
}

fn refused<T>(what: impl Into<String>) -> Result<T, PackErr> {
    err(Code::OfflineConfigRefused, what)
}

pub fn offline_config_check(i: &OfflineInputs) -> Result<OfflineOk, PackErr> {
    let online = &i.profile.online;
    let up = |s: &str| s.to_ascii_uppercase();
    let mut allowed: Vec<String> = i.v11_allowlist.iter().map(|s| up(s)).collect();
    allowed.extend(i.profile.env.launch_defaults.iter().map(|d| up(d.name.as_str())));
    allowed.extend(i.tool_base_env.iter().map(|s| up(s)));
    allowed.extend(DIRECTOR_ENV.iter().map(|s| up(s)));
    for n in i.env_names {
        let u = up(n);
        if online.env_names.iter().any(|o| up(o.as_str()) == u) {
            return refused(format!("env {n}: an online switch"));
        }
        if !allowed.contains(&u) {
            return refused(format!("env {n}: not on the launch allowlist"));
        }
    }
    for k in online.settings_keys.iter() {
        let p = k.file.split('\\').fold(i.package_root.to_path_buf(), |a, c| a.join(c));
        let what = format!("{} [{}] {}", k.file.as_str(), k.section.as_str(), k.key.as_str());
        let bytes = fsread::read_capped(&p, SETTINGS_CAP).or_else(|_| refused(format!("{what}: file missing or unreadable")))?;
        let Some(text) = fsread::decode_text(&bytes) else { return refused(format!("{what}: not text")) };
        let values = ini_values(&text, k.section.as_str(), k.key.as_str());
        match values.as_slice() {
            [] => return refused(format!("{what}: key missing")),
            [v] => {
                if k.online_values.iter().any(|o| o.as_str().eq_ignore_ascii_case(v)) {
                    return refused(format!("{what}: online value"));
                }
            }
            _ => return refused(format!("{what}: key appears more than once")),
        }
    }
    Ok(OfflineOk { offline_asserted: 1 })
}

/// Every value of `key` in `[section]` (section and key compare
/// case-insensitively; values trimmed).
fn ini_values(text: &str, section: &str, key: &str) -> Vec<String> {
    let mut cur = String::new();
    let mut out = Vec::new();
    for l in text.lines() {
        let l = l.trim();
        if l.is_empty() || l.starts_with(';') || l.starts_with('#') {
            continue;
        }
        if let Some(s) = l.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            cur = s.trim().to_string();
            continue;
        }
        if let Some((k, v)) = l.split_once('=') {
            if cur.eq_ignore_ascii_case(section) && k.trim().eq_ignore_ascii_case(key) {
                out.push(v.trim().to_string());
            }
        }
    }
    out
}
