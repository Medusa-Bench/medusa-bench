// SPDX-License-Identifier: GPL-3.0-or-later
//! The profile schema. Parsing is strict (`deny_unknown_fields`, every key
//! required, closed enums); [`RuntimeProfile::validate`] then checks every
//! newtype, every `NonEmpty` role and the cross-field rules.

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fmt;
use std::ops::Deref;

/// Why a profile was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileError {
    /// The JSON does not have the schema's shape (missing or unknown field,
    /// wrong type, unknown enum value).
    Parse(String),
    /// The shape is right but a value breaks a rule.
    Invalid(String),
}

impl fmt::Display for ProfileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProfileError::Parse(e) => write!(f, "profile parse error: {e}"),
            ProfileError::Invalid(e) => write!(f, "profile validation error: {e}"),
        }
    }
}

type V = Result<(), String>;

trait Check {
    fn check(&self, at: &str) -> V;
}

fn fail(at: &str, what: impl fmt::Display) -> V {
    Err(format!("{at}: {what}"))
}

// ------------------------------------------------------------ containers

/// A value with its citation. Every profile field carries one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sourced<T> {
    pub value: T,
    pub source: String,
}

impl<T> Deref for Sourced<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.value
    }
}

impl<T: Check> Check for Sourced<T> {
    fn check(&self, at: &str) -> V {
        if self.source.trim().is_empty() || self.source.chars().any(char::is_control) {
            return fail(at, "empty or invalid source");
        }
        self.value.check(at)
    }
}

/// A list that must hold at least one entry (checked by validation, so `[]`
/// parses and is then refused).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct NonEmpty<T>(Vec<T>);

impl<T> Deref for NonEmpty<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        &self.0
    }
}

impl<T: Check> Check for NonEmpty<T> {
    fn check(&self, at: &str) -> V {
        if self.0.is_empty() {
            return fail(at, "empty list (NonEmpty)");
        }
        self.0.iter().enumerate().try_for_each(|(i, x)| x.check(&format!("{at}[{i}]")))
    }
}

impl<T: Check> Check for Vec<T> {
    fn check(&self, at: &str) -> V {
        self.iter().enumerate().try_for_each(|(i, x)| x.check(&format!("{at}[{i}]")))
    }
}

impl Check for bool {
    fn check(&self, _: &str) -> V {
        Ok(())
    }
}

impl Check for u32 {
    fn check(&self, _: &str) -> V {
        Ok(())
    }
}

// ------------------------------------------------------------ newtypes

macro_rules! text_newtype {
    ($(#[$m:meta])* $name:ident, $rule:expr) => {
        $(#[$m])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl Deref for $name {
            type Target = str;
            fn deref(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl Check for $name {
            fn check(&self, at: &str) -> V {
                let rule: fn(&str) -> V = $rule;
                rule(&self.0).or_else(|e| fail(at, format!("{:?}: {e}", self.0)))
            }
        }
    };
}

fn charset(s: &str, max: usize, ok: impl Fn(char) -> bool) -> V {
    if s.is_empty() || s.len() > max {
        return Err(format!("length must be 1..={max}"));
    }
    match s.chars().find(|c| !ok(*c)) {
        Some(c) => Err(format!("character {c:?} not allowed")),
        None => Ok(()),
    }
}

/// The role-path rules (R2.2, SECV1-0-9): a relative path of one or more
/// `\`-separated components. Refused: `*`, `?`, `:` anywhere (globs, drive
/// letters, ADS), `/`, any other character Windows forbids in a name, a
/// control character, a leading `\` (root, UNC, `\\?\`), and an empty, `.`
/// or `..` component, or one that ends in a dot or a space.
pub fn role_path_rule(s: &str) -> V {
    if s.is_empty() || s.len() > 200 {
        return Err("length must be 1..=200".into());
    }
    if let Some(c) = s.chars().find(|c| matches!(c, '*' | '?' | ':' | '/' | '"' | '<' | '>' | '|') || c.is_control()) {
        return Err(format!("character {c:?} not allowed"));
    }
    if s.starts_with('\\') {
        return Err("absolute, root or UNC prefix".into());
    }
    for c in s.split('\\') {
        if c.is_empty() {
            return Err("empty component".into());
        }
        if c == "." || c == ".." {
            return Err(format!("{c:?} component"));
        }
        if c.ends_with('.') || c.ends_with(' ') {
            return Err("component ends in a dot or a space".into());
        }
    }
    Ok(())
}

fn file_name_rule(s: &str) -> V {
    role_path_rule(s)?;
    if s.contains('\\') {
        return Err("a file name has one component".into());
    }
    if s.chars().any(|c| !c.is_ascii() || c.is_ascii_uppercase()) {
        return Err("lowercase ASCII only".into());
    }
    Ok(())
}

text_newtype!(
    /// A relative path under its base, checked by [`role_path_rule`].
    RolePath,
    role_path_rule
);
text_newtype!(
    /// One lowercase path component (a file or folder name).
    FileName,
    file_name_rule
);
text_newtype!(
    /// An output label or id: `[a-z0-9_]+`.
    Label,
    |s| charset(s, 64, |c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
);
text_newtype!(
    /// An env name or an upper-case code: `[A-Z0-9_]+`.
    EnvName,
    |s| charset(s, 64, |c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
);
text_newtype!(
    /// An env-name prefix: `[A-Z0-9_]+` ending in `_`.
    EnvPrefix,
    |s| charset(s, 64, |c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_').and_then(|_| if s.ends_with('_') { Ok(()) } else { Err("must end in _".into()) })
);
text_newtype!(
    /// A meter grammar id: `[a-z0-9-]+`.
    GrammarId,
    |s| charset(s, 64, |c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
);
text_newtype!(
    /// A refused lab-root substring: lowercase `[a-z0-9_-]+`.
    Segment,
    |s| charset(s, 64, |c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
);
text_newtype!(
    /// A lowercase SHA-256 hex digest.
    Sha256Hex,
    |s| if s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) { Ok(()) } else { Err("64 lowercase hex digits".into()) }
);

impl NonEmpty<FileName> {
    /// Does the list hold `name` (already lowercase)?
    pub fn has(&self, name: &str) -> bool {
        self.iter().any(|x| x.as_str() == name)
    }
}

impl NonEmpty<EnvName> {
    /// Does the list hold `name` (already upper case)?
    pub fn has(&self, name: &str) -> bool {
        self.iter().any(|x| x.as_str() == name)
    }
}

// ------------------------------------------------------------ closed enums

macro_rules! unit_enum_check {
    ($($t:ty),*) => {
        $(impl Check for $t {
            fn check(&self, _: &str) -> V {
                Ok(())
            }
        })*
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnvWipe {
    /// The launcher wipes every prefixed var (Mode A only).
    LaunchPs1WipesPrefix,
    /// The launcher keeps a list of vars.
    KeptList,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LaunchKind {
    PkgPath,
    Literal,
    Option,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LaunchWhen {
    Always,
    OptionNotDefault,
}

/// The `options.ini` values a launch default can copy (a closed set).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchOption {
    FrameRate,
    FsrFgVersion,
}

impl LaunchOption {
    pub fn from_key(k: &str) -> Option<LaunchOption> {
        match k {
            "frame_rate" => Some(LaunchOption::FrameRate),
            "fsr_fg_version" => Some(LaunchOption::FsrFgVersion),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DirBase {
    /// Relative to the package root.
    Package,
    /// Relative to `%LOCALAPPDATA%` (only if it has no reparse component).
    LocalAppData,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModsOff {
    FilePresence,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinuxPolicy {
    LogOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookBackend {
    B1Vicehook,
}

unit_enum_check!(EnvWipe, ModsOff, LinuxPolicy);

// ------------------------------------------------------------ records

/// One `launch.ps1` default (R2.4 PV-2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchDefault {
    pub name: EnvName,
    pub kind: LaunchKind,
    pub value: String,
    pub when: LaunchWhen,
}

impl LaunchDefault {
    /// The option a `kind: option` entry copies (always `Some` for a
    /// validated `option` entry).
    pub fn option(&self) -> Option<LaunchOption> {
        match self.kind {
            LaunchKind::Option => LaunchOption::from_key(&self.value),
            _ => None,
        }
    }
}

impl Check for LaunchDefault {
    fn check(&self, at: &str) -> V {
        self.name.check(at)?;
        match self.kind {
            LaunchKind::PkgPath => role_path_rule(&self.value).or_else(|e| fail(at, format!("pkg_path {:?}: {e}", self.value)))?,
            LaunchKind::Literal => charset(&self.value, 64, |c| c.is_ascii_graphic()).or_else(|e| fail(at, format!("literal {:?}: {e}", self.value)))?,
            LaunchKind::Option => {
                if LaunchOption::from_key(&self.value).is_none() {
                    return fail(at, format!("option {:?} is not frame_rate or fsr_fg_version", self.value));
                }
            }
        }
        if self.when == LaunchWhen::OptionNotDefault && self.kind != LaunchKind::Option {
            return fail(at, "option_not_default is valid only with kind option");
        }
        Ok(())
    }
}

/// One lab env redirect (R2.4 PV-2): a placeholder template.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvRedirect {
    pub name: EnvName,
    pub value: String,
}

impl Check for EnvRedirect {
    fn check(&self, at: &str) -> V {
        self.name.check(at)?;
        let Some(rest) = self.value.strip_prefix("<R>\\") else { return fail(at, "value must start with <R>\\") };
        for c in rest.split('\\') {
            if c.is_empty() || c == "." || c == ".." {
                return fail(at, "empty, . or .. component");
            }
            // The only placeholders are `<R>` (the prefix) and `<IDENTITY>`.
            let bare = c.replace("<IDENTITY>", "");
            if bare.chars().any(|ch| matches!(ch, '<' | '>' | '*' | '?' | ':' | '/' | '"' | '|') || ch.is_control()) {
                return fail(at, "placeholder or character not allowed");
            }
        }
        Ok(())
    }
}

/// A verdict-bearing mods folder with its v0 output label.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LabeledDir {
    pub label: Label,
    pub path: RolePath,
}

impl Check for LabeledDir {
    fn check(&self, at: &str) -> V {
        self.label.check(at)?;
        self.path.check(at)
    }
}

/// An MFG folder (exact name, never a glob), flag only in V1-0.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MfgDir {
    pub label: Label,
    pub base: DirBase,
    pub path: RolePath,
}

impl Check for MfgDir {
    fn check(&self, at: &str) -> V {
        self.label.check(at)?;
        self.path.check(at)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Handoff {
    pub asi_hosts: Vec<FileName>,
}

impl Check for Handoff {
    fn check(&self, at: &str) -> V {
        self.asi_hosts.check(at)
    }
}

/// A top-level package folder the lab slot does not copy, with its reason code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SlotExclusion {
    pub dir: FileName,
    pub reason: EnvName,
}

impl Check for SlotExclusion {
    fn check(&self, at: &str) -> V {
        self.dir.check(at)?;
        self.reason.check(at)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunnerCaps {
    pub meter_draws: bool,
    pub meter_pager: bool,
    pub pipeline_events: bool,
    pub rain_draws: bool,
}

unit_enum_check!(RunnerCaps);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DetouredId {
    pub backend: HookBackend,
    pub native: EnvName,
}

impl Check for DetouredId {
    fn check(&self, at: &str) -> V {
        self.native.check(at)
    }
}

// ------------------------------------------------------------ sections

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvSection {
    pub prefix: Sourced<EnvPrefix>,
    pub wipe: Sourced<EnvWipe>,
    pub runtime_only_rc1: Sourced<NonEmpty<EnvName>>,
    pub runtime_only_head_extra: Sourced<NonEmpty<EnvName>>,
    pub places_head: Sourced<NonEmpty<EnvName>>,
    pub runtime_only_prefixes: Sourced<NonEmpty<EnvPrefix>>,
    pub launch_defaults: Sourced<NonEmpty<LaunchDefault>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputSection {
    pub timed_script_var: Sourced<EnvName>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogSection {
    pub path: Sourced<RolePath>,
    pub live_path: Sourced<RolePath>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModsSection {
    /// Root-relative verdict-bearing folders; the first is the hook-install folder.
    pub package_dirs: Sourced<NonEmpty<LabeledDir>>,
    /// `%LOCALAPPDATA%`-relative verdict-bearing folders.
    pub per_user_load_dirs: Sourced<NonEmpty<LabeledDir>>,
    /// MFG folders (flag only in V1-0).
    pub mfg_dirs: Sourced<NonEmpty<MfgDir>>,
    pub handoff: Sourced<Handoff>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LabSection {
    /// `LAB_ROOT_HAS_LARP`: case-insensitive substrings of any lab-root component.
    pub root_refused_segment: Sourced<NonEmpty<Segment>>,
    pub pinned_files: Sourced<NonEmpty<FileName>>,
    pub slot_exclusions: Sourced<NonEmpty<SlotExclusion>>,
    pub env_redirects: Sourced<NonEmpty<EnvRedirect>>,
}

/// A list that may be empty (V1-3 SECV13-6). Only the `online` field uses
/// it, and only inside a `Sourced` whose `source` must be non-empty, so an
/// empty list always carries the evidence that nothing is known.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct KnownList<T>(Vec<T>);

impl<T> Deref for KnownList<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        &self.0
    }
}

impl<T: Check> Check for KnownList<T> {
    fn check(&self, at: &str) -> V {
        self.0.check(at)
    }
}

text_newtype!(
    /// An ini section or key name: printable ASCII without `[`, `]`, `=`,
    /// `;`, `#`, and without surrounding whitespace.
    IniName,
    |s| {
        charset(s, 64, |c| c.is_ascii_graphic() && !matches!(c, '[' | ']' | '=' | ';' | '#'))
    }
);

text_newtype!(
    /// An ini value: printable ASCII without `;`, `#`, `[`, `]`, `=`, CR or
    /// LF, and without surrounding whitespace.
    IniValue,
    |s| {
        charset(s, 64, |c| (c.is_ascii_graphic() || c == ' ') && !matches!(c, '[' | ']' | '=' | ';' | '#'))?;
        if s.trim() != s {
            return Err("surrounding whitespace".into());
        }
        Ok(())
    }
);

/// One settings key whose current value can select an online mode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OnlineSettingKey {
    /// Relative to the package root ([`role_path_rule`]).
    pub file: RolePath,
    pub section: IniName,
    pub key: IniName,
    pub online_values: NonEmpty<IniValue>,
}

impl Check for OnlineSettingKey {
    fn check(&self, at: &str) -> V {
        self.file.check(&format!("{at}.file"))?;
        self.section.check(&format!("{at}.section"))?;
        self.key.check(&format!("{at}.key"))?;
        self.online_values.check(&format!("{at}.online_values"))
    }
}

/// V1-3 SECV13-6: the names and settings that select a host, server,
/// session, account or network mode. Both lists may be empty, but only with
/// a non-empty `source` (the `Sourced` wrapper).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OnlineSection {
    pub env_names: KnownList<EnvName>,
    pub settings_keys: KnownList<OnlineSettingKey>,
}

impl Check for OnlineSection {
    fn check(&self, at: &str) -> V {
        self.env_names.check(&format!("{at}.env_names"))?;
        self.settings_keys.check(&format!("{at}.settings_keys"))
    }
}

/// A runtime profile (V1-0 scope 1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeProfile {
    pub id: Sourced<Label>,
    pub lineage: Sourced<Label>,
    pub profile_version: Sourced<u32>,
    pub exe_names: Sourced<NonEmpty<FileName>>,
    /// Known exe hashes: an identity label for matching, never a launch pin.
    pub exe_sha256_known: Sourced<Vec<Sha256Hex>>,
    pub env: EnvSection,
    pub data_dir_vars: Sourced<NonEmpty<EnvName>>,
    pub cache_dir_vars: Sourced<NonEmpty<EnvName>>,
    pub input: InputSection,
    pub log: LogSection,
    /// Meter grammar ids, in precedence order.
    pub meter: Sourced<NonEmpty<GrammarId>>,
    pub mods: ModsSection,
    pub lab: LabSection,
    pub proxy_slots: Sourced<NonEmpty<FileName>>,
    pub mods_off: Sourced<ModsOff>,
    pub runner_caps: Sourced<RunnerCaps>,
    pub override_switches: Sourced<Vec<Label>>,
    pub known_detoured_ids: Sourced<Vec<DetouredId>>,
    pub self_updates: Sourced<bool>,
    pub semantic_canaries: Sourced<Vec<Label>>,
    pub linux: Sourced<LinuxPolicy>,
    /// V1-3 SECV13-6: online switches (env names and settings keys).
    pub online: Sourced<OnlineSection>,
}

fn unique<'a>(at: &str, names: impl Iterator<Item = &'a str>) -> V {
    let mut seen = BTreeSet::new();
    for n in names {
        if !seen.insert(n.to_ascii_lowercase()) {
            return fail(at, format!("{n:?} appears twice"));
        }
    }
    Ok(())
}

impl RuntimeProfile {
    /// Parse, then validate. Either failure refuses the whole profile.
    pub fn parse(json: &str) -> Result<RuntimeProfile, ProfileError> {
        let p: RuntimeProfile = serde_json::from_str(json).map_err(|e| ProfileError::Parse(e.to_string()))?;
        p.validate().map_err(ProfileError::Invalid)?;
        Ok(p)
    }

    /// Every field rule and the cross-field rules.
    pub fn validate(&self) -> Result<(), String> {
        self.id.check("id")?;
        self.lineage.check("lineage")?;
        self.profile_version.check("profile_version")?;
        self.exe_names.check("exe_names")?;
        self.exe_sha256_known.check("exe_sha256_known")?;
        let e = &self.env;
        e.prefix.check("env.prefix")?;
        e.wipe.check("env.wipe")?;
        e.runtime_only_rc1.check("env.runtime_only_rc1")?;
        e.runtime_only_head_extra.check("env.runtime_only_head_extra")?;
        e.places_head.check("env.places_head")?;
        e.runtime_only_prefixes.check("env.runtime_only_prefixes")?;
        e.launch_defaults.check("env.launch_defaults")?;
        self.data_dir_vars.check("data_dir_vars")?;
        self.cache_dir_vars.check("cache_dir_vars")?;
        self.input.timed_script_var.check("input.timed_script_var")?;
        self.log.path.check("log.path")?;
        self.log.live_path.check("log.live_path")?;
        self.meter.check("meter")?;
        self.mods.package_dirs.check("mods.package_dirs")?;
        self.mods.per_user_load_dirs.check("mods.per_user_load_dirs")?;
        self.mods.mfg_dirs.check("mods.mfg_dirs")?;
        self.mods.handoff.check("mods.handoff")?;
        self.lab.root_refused_segment.check("lab.root_refused_segment")?;
        self.lab.pinned_files.check("lab.pinned_files")?;
        self.lab.slot_exclusions.check("lab.slot_exclusions")?;
        self.lab.env_redirects.check("lab.env_redirects")?;
        self.proxy_slots.check("proxy_slots")?;
        self.mods_off.check("mods_off")?;
        self.runner_caps.check("runner_caps")?;
        self.override_switches.check("override_switches")?;
        self.known_detoured_ids.check("known_detoured_ids")?;
        self.self_updates.check("self_updates")?;
        self.semantic_canaries.check("semantic_canaries")?;
        self.linux.check("linux")?;
        self.online.check("online")?;

        // Cross-field rules.
        let prefix = e.prefix.as_str();
        let prefixed = |at: &str, n: &str| if n.starts_with(prefix) { Ok(()) } else { fail(at, format!("{n:?} does not start with env.prefix")) };
        for (at, list) in [
            ("env.runtime_only_rc1", &e.runtime_only_rc1),
            ("env.runtime_only_head_extra", &e.runtime_only_head_extra),
            ("env.places_head", &e.places_head),
            ("data_dir_vars", &self.data_dir_vars),
            ("cache_dir_vars", &self.cache_dir_vars),
        ] {
            list.iter().try_for_each(|n| prefixed(at, n))?;
            unique(at, list.iter().map(|n| n.as_str()))?;
        }
        prefixed("input.timed_script_var", &self.input.timed_script_var)?;
        for p in e.runtime_only_prefixes.iter() {
            if !p.starts_with(prefix) || p.len() <= prefix.len() {
                return fail("env.runtime_only_prefixes", format!("{p:?} must extend env.prefix"));
            }
        }
        unique("env.runtime_only_prefixes", e.runtime_only_prefixes.iter().map(|n| n.as_str()))?;
        e.launch_defaults.iter().try_for_each(|d| prefixed("env.launch_defaults", &d.name))?;
        unique("env.launch_defaults", e.launch_defaults.iter().map(|d| d.name.as_str()))?;
        let declared: Vec<&str> = self.data_dir_vars.iter().chain(self.cache_dir_vars.iter()).map(|n| n.as_str()).chain([self.input.timed_script_var.as_str()]).collect();
        for r in self.lab.env_redirects.iter() {
            if !declared.contains(&r.name.as_str()) {
                return fail("lab.env_redirects", format!("{:?} is not declared in data_dir_vars, cache_dir_vars or input.timed_script_var", r.name.as_str()));
            }
        }
        unique("lab.env_redirects", self.lab.env_redirects.iter().map(|r| r.name.as_str()))?;
        unique("exe_names", self.exe_names.iter().map(|n| n.as_str()))?;
        unique("proxy_slots", self.proxy_slots.iter().map(|n| n.as_str()))?;
        unique("lab.pinned_files", self.lab.pinned_files.iter().map(|n| n.as_str()))?;
        unique("lab.root_refused_segment", self.lab.root_refused_segment.iter().map(|n| n.as_str()))?;
        unique("lab.slot_exclusions", self.lab.slot_exclusions.iter().map(|s| s.dir.as_str()))?;
        unique("meter", self.meter.iter().map(|n| n.as_str()))?;
        let m = &self.mods;
        unique("mods labels", m.package_dirs.iter().map(|d| d.label.as_str()).chain(m.per_user_load_dirs.iter().map(|d| d.label.as_str())).chain(m.mfg_dirs.iter().map(|d| d.label.as_str())))?;
        unique("mods.package_dirs", m.package_dirs.iter().map(|d| d.path.as_str()))?;
        unique("mods.per_user_load_dirs", m.per_user_load_dirs.iter().map(|d| d.path.as_str()))?;
        self.online.env_names.iter().try_for_each(|n| prefixed("online.env_names", n))?;
        unique("online.env_names", self.online.env_names.iter().map(|n| n.as_str()))?;
        Ok(())
    }
}
