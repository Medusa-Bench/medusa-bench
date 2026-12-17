// SPDX-License-Identifier: GPL-3.0-or-later
//! Static rebuild of the environment `bin\launch.ps1` gives larp.exe
//! (PLAN S1 "Env rebuild", SR8). Nothing is executed: user.env and user.ps1 are
//! matched line by line against a whole-line anchored grammar. Anything else is
//! reported as `ENV_NOT_REPRODUCED` with its line number only (never its text,
//! and comment text is never captured).

use regex::Regex;
use std::sync::OnceLock;

/// SR9: the launch.ps1 this model was written against: LarpCity
/// v1.3.1-amd-rc.1 `bin\launch.ps1` (119 lines, LF line ends), read from the
/// reference install on 2026-12-10. Full SHA-256 and size.
pub const LAUNCH_PS1_SHA256: &str = "baabec9017dc88ff0f4ad5de0e7d8c9a524ccd528a1b15a2c244848198776a13";
pub const LAUNCH_PS1_SIZE: u64 = 6159;

/// Where an env value came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnvValue {
    /// `<package>\<suffix>`: a path inside the package, kept as a token.
    PkgPath(&'static str),
    /// A literal value from launch.ps1, options.ini, user.env or user.ps1.
    Literal(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvVar {
    pub name: String,
    pub value: EnvValue,
    pub source: EnvSource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EnvSource {
    LaunchPs1,
    UserEnv,
    UserPs1,
}

/// A note about one line of a user file. Line numbers are 1-based.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum LineNote {
    /// The line could not be reproduced statically: the effective env may differ.
    EnvNotReproduced,
    /// user.env: launch.ps1 skips this line too (not NAME=value).
    UserEnvLineSkipped,
    /// user.ps1 `$opt['frame_rate']` / `fsr_fg_version`: no effect, LARP_* already set.
    OptNoEffect,
    /// user.ps1 `$opt['stream_budget']`: takes effect and skips launch.ps1's validation.
    OptStreamBudgetUnvalidated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct Note {
    pub file: EnvSource,
    pub line: u32,
    pub note: LineNote,
}

/// options.ini as launch.ps1 sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    pub frame_rate: String,
    pub stream_budget: String,
    pub fsr_fg_version: String,
    /// launch.ps1 would throw on these values.
    pub invalid: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options { frame_rate: "60".into(), stream_budget: "default".into(), fsr_fg_version: "default".into(), invalid: false }
    }
}

/// Parse options.ini exactly as launch.ps1 lines 20-41 do.
pub fn parse_options(text: Option<&str>) -> Options {
    let mut o = Options::default();
    let Some(text) = text else { return o };
    for line in text.lines() {
        let t = match line.find([';', '#']) {
            Some(i) => &line[..i],
            None => line,
        }
        .trim();
        if t.is_empty() {
            continue;
        }
        let mut it = t.splitn(2, '=');
        let k = it.next().unwrap_or("").trim().to_lowercase();
        let Some(v) = it.next() else { continue };
        let v = v.trim().to_lowercase();
        match k.as_str() {
            "frame_rate" => o.frame_rate = v,
            "stream_budget" => o.stream_budget = v,
            "fsr_fg_version" => o.fsr_fg_version = v,
            _ => {}
        }
    }
    let re_sb = re(r"^(default|[1-9][0-9]{0,6})$");
    let re_fg = re(r"^(default|[0-9]+(\.[0-9]+){0,2})$");
    o.invalid = !["30", "40", "60"].contains(&o.frame_rate.as_str())
        || !re_sb.is_match(&o.stream_budget)
        || !re_fg.is_match(&o.fsr_fg_version);
    o
}

fn re(p: &'static str) -> Regex {
    Regex::new(p).expect("static regex")
}

/// The most distinct env vars the rebuild keeps. A user.env / user.ps1 line
/// that would add one more is not applied: it is noted `EnvNotReproduced` and
/// its file is put in [`Rebuilt::capped`], so a hostile file cannot make each
/// line scan an ever-growing list (quadratic time) and a dropped var is never
/// silent.
pub const MAX_VARS: usize = 1024;

/// The most per-line notes kept. A note past the cap is not stored, but its
/// file is put in [`Rebuilt::capped`], which the caller always reports as
/// `ENV_NOT_REPRODUCED`: hitting the cap is never silent.
pub const MAX_NOTES: usize = 256;

/// The rebuilt environment.
#[derive(Debug, Clone, Default)]
pub struct Rebuilt {
    pub vars: Vec<EnvVar>,
    pub notes: Vec<Note>,
    /// stream_budget after user.ps1 (it can override it).
    pub stream_budget: String,
    /// Sticky: the files where a cap ([`MAX_VARS`], [`MAX_NOTES`]) dropped a
    /// var or a note, so the rebuilt env is not known to be complete. Set
    /// independently of `notes`; the caller raises `ENV_NOT_REPRODUCED` for each.
    pub capped: Vec<EnvSource>,
}

impl Rebuilt {
    /// Set a var; `false` when it is new and [`MAX_VARS`] are already kept.
    fn set(&mut self, name: &str, value: EnvValue, source: EnvSource) -> bool {
        // Windows env names are case-insensitive; the first spelling is kept.
        if let Some(v) = self.vars.iter_mut().find(|v| v.name.eq_ignore_ascii_case(name)) {
            v.value = value;
            v.source = source;
        } else if self.vars.len() < MAX_VARS {
            self.vars.push(EnvVar { name: name.to_string(), value, source });
        } else {
            self.mark_capped(source);
            return false;
        }
        true
    }
    /// Add a note, up to [`MAX_NOTES`]; past it the file is marked capped.
    fn note(&mut self, file: EnvSource, line: u32, note: LineNote) {
        if self.notes.len() < MAX_NOTES {
            self.notes.push(Note { file, line, note });
        } else {
            self.mark_capped(file);
        }
    }
    fn mark_capped(&mut self, file: EnvSource) {
        if !self.capped.contains(&file) {
            self.capped.push(file);
        }
    }
    fn remove(&mut self, name: &str) {
        self.vars.retain(|v| !v.name.eq_ignore_ascii_case(name));
    }
    pub fn get(&self, name: &str) -> Option<&EnvValue> {
        self.vars.iter().find(|v| v.name.eq_ignore_ascii_case(name)).map(|v| &v.value)
    }
}

/// launch.ps1 lines 43-53: wipe every LARP_* var, then set the package's own:
/// the runtime profile's `env.launch_defaults`, applied in order (V1-0,
/// R2.4 PV-2).
pub fn launch_defaults(o: &Options) -> Rebuilt {
    use mbench_runtime::{LaunchKind, LaunchOption, LaunchWhen};
    let mut r = Rebuilt { stream_budget: o.stream_budget.clone(), ..Default::default() };
    let l = EnvSource::LaunchPs1;
    for d in mbench_runtime::larp().env.launch_defaults.iter() {
        let value = match d.kind {
            LaunchKind::PkgPath => EnvValue::PkgPath(d.value.as_str()),
            LaunchKind::Literal => EnvValue::Literal(d.value.clone()),
            LaunchKind::Option => {
                let v = match d.option() {
                    Some(LaunchOption::FrameRate) => &o.frame_rate,
                    Some(LaunchOption::FsrFgVersion) => &o.fsr_fg_version,
                    None => unreachable!("the validated profile has only known options"),
                };
                if d.when == LaunchWhen::OptionNotDefault && v == "default" {
                    continue;
                }
                EnvValue::Literal(v.clone())
            }
        };
        r.set(d.name.as_str(), value, l);
    }
    r
}

/// user.env, exactly as launch.ps1 reads it: NAME=value lines, `#`/`;`
/// comment lines, one quote layer stripped, an empty value removes the var.
pub fn apply_user_env(r: &mut Rebuilt, text: &str) {
    static RE: OnceLock<Regex> = OnceLock::new();
    let rx = RE.get_or_init(|| re(r"^([A-Za-z_][A-Za-z0-9_]*)\s*=\s*(.*)$"));
    for (i, line) in text.lines().enumerate() {
        let n = (i + 1) as u32;
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') || t.starts_with(';') {
            continue;
        }
        let Some(c) = rx.captures(t) else {
            r.note(EnvSource::UserEnv, n, LineNote::UserEnvLineSkipped);
            continue;
        };
        let name = &c[1];
        let mut val = c[2].to_string();
        let b = val.as_bytes();
        if b.len() >= 2 && ((b[0] == b'"' && b[b.len() - 1] == b'"') || (b[0] == b'\'' && b[b.len() - 1] == b'\'')) {
            val = val[1..val.len() - 1].to_string();
        }
        if val.is_empty() {
            r.remove(name);
        } else if !r.set(name, EnvValue::Literal(val), EnvSource::UserEnv) {
            r.note(EnvSource::UserEnv, n, LineNote::EnvNotReproduced);
        }
    }
}

/// Characters PowerShell treats as quotes besides `'` and `"`.
const CURLY: [char; 7] = ['\u{2018}', '\u{2019}', '\u{201A}', '\u{201B}', '\u{201C}', '\u{201D}', '\u{201E}'];

struct Ps1Grammar {
    env_set: Regex,
    env_rm: Regex,
    opt_set: Regex,
}

fn grammar() -> &'static Ps1Grammar {
    static G: OnceLock<Ps1Grammar> = OnceLock::new();
    G.get_or_init(|| Ps1Grammar {
        // Whole-line anchored. A single-quoted literal is `'` + ([^'] | '')* + `'`.
        env_set: re(r"(?i)^\$env:([A-Za-z_][A-Za-z0-9_]*)\s*=\s*'((?:[^']|'')*)'\s*(?:#.*)?$"),
        env_rm: re(r"(?i)^Remove-Item\s+(?:-(?:Literal)?Path\s+)?'?env:([A-Za-z_][A-Za-z0-9_]*)'?\s*(?:#.*)?$"),
        opt_set: re(r"(?i)^\$opt\[\s*'([A-Za-z_]+)'\s*\]\s*=\s*'((?:[^']|'')*)'\s*(?:#.*)?$"),
    })
}

/// user.ps1, statically (SR8). Accepts only `$env:NAME = '<literal>'`,
/// `Remove-Item env:NAME`, `$opt['k'] = '<literal>'`, comments and blank lines.
pub fn apply_user_ps1(r: &mut Rebuilt, text: &str) {
    let g = grammar();
    let mut in_block = false;
    for (i, line) in text.lines().enumerate() {
        let n = (i + 1) as u32;
        let flag = |r: &mut Rebuilt, note| r.note(EnvSource::UserPs1, n, note);
        let t = line.trim();
        if in_block {
            // Inside <# #>: dead code, nothing applied.
            if let Some(p) = t.find("#>") {
                in_block = false;
                if !t[p + 2..].trim().is_empty() {
                    flag(r, LineNote::EnvNotReproduced);
                }
            }
            continue;
        }
        if t.is_empty() {
            continue;
        }
        if t.contains("<#") {
            // A block comment: flagged once; its body is dead code.
            flag(r, LineNote::EnvNotReproduced);
            in_block = !t[t.find("<#").unwrap() + 2..].contains("#>");
            continue;
        }
        if t.starts_with('#') {
            continue; // comment: never captured
        }
        // Constructs the grammar never models: backticks (escapes and line
        // continuation), here-strings, double quotes (expansion), curly quotes,
        // `${env:...}`.
        if t.contains('`') || t.contains("@'") || t.contains("@\"") || t.contains('"') || t.contains(CURLY) || t.contains("${") {
            flag(r, LineNote::EnvNotReproduced);
            continue;
        }
        if let Some(c) = g.env_set.captures(t) {
            let val = c[2].replace("''", "'");
            if !r.set(&c[1], EnvValue::Literal(val), EnvSource::UserPs1) {
                flag(r, LineNote::EnvNotReproduced);
            }
        } else if let Some(c) = g.env_rm.captures(t) {
            r.remove(&c[1]);
        } else if let Some(c) = g.opt_set.captures(t) {
            let key = c[1].to_lowercase();
            if key == "stream_budget" {
                r.stream_budget = c[2].replace("''", "'");
                flag(r, LineNote::OptStreamBudgetUnvalidated);
            } else {
                flag(r, LineNote::OptNoEffect);
            }
        } else {
            flag(r, LineNote::EnvNotReproduced);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Rebuilt {
        launch_defaults(&Options::default())
    }
    fn lit(r: &Rebuilt, n: &str) -> Option<String> {
        match r.get(n) {
            Some(EnvValue::Literal(s)) => Some(s.clone()),
            _ => None,
        }
    }
    fn not_reproduced(r: &Rebuilt) -> Vec<u32> {
        r.notes.iter().filter(|n| n.note == LineNote::EnvNotReproduced).map(|n| n.line).collect()
    }

    #[test]
    fn defaults_match_launch_ps1() {
        let r = base();
        let names: Vec<_> = r.vars.iter().map(|v| v.name.as_str()).collect();
        assert_eq!(
            names,
            ["LARP_CACHE_DIR", "LARP_DATA_DIR", "LARP_FRAME_RATE", "LARP_DLSS_PATH", "LARP_FSR_PATH", "LARP_DS_TRIGGERS", "LARP_PROMPTS", "LARP_TRAINER"]
        );
        let o = parse_options(Some("fsr_fg_version = 3.1\n"));
        assert_eq!(lit(&launch_defaults(&o), "LARP_FSR_FG_VERSION").as_deref(), Some("3.1"));
    }

    #[test]
    fn options_ini_like_launch_ps1() {
        let o = parse_options(Some("; c\nFrame_Rate = 40 ; x\nwave_lanes = 3\nstream_budget=2000\n"));
        assert_eq!((o.frame_rate.as_str(), o.stream_budget.as_str(), o.invalid), ("40", "2000", false));
        assert!(parse_options(Some("frame_rate = 50")).invalid);
    }

    #[test]
    fn user_ps1_wins_over_default() {
        let mut r = base();
        apply_user_ps1(&mut r, "# c 'x'\r\n$env:LARP_PROMPTS = 'keys'\r\n");
        assert_eq!(lit(&r, "LARP_PROMPTS").as_deref(), Some("keys"));
        assert!(r.notes.is_empty());
    }

    // ---- A#19: one test per SR8 quirk ----
    #[test]
    fn q_semicolon_chain() {
        let mut r = base();
        apply_user_ps1(&mut r, "$env:A = 'x'; $env:B = 'y'\n");
        assert_eq!(not_reproduced(&r), [1]);
        assert!(r.get("A").is_none());
    }
    #[test]
    fn q_semicolon_inside_literal_is_fine() {
        let mut r = base();
        apply_user_ps1(&mut r, "$env:A = 'x;y'\n");
        assert_eq!(lit(&r, "A").as_deref(), Some("x;y"));
    }
    #[test]
    fn q_backtick_continuation() {
        let mut r = base();
        apply_user_ps1(&mut r, "$env:A = `\n'x'\n");
        assert_eq!(not_reproduced(&r), [1, 2]);
    }
    #[test]
    fn q_block_comment_is_dead_code() {
        let mut r = base();
        apply_user_ps1(&mut r, "<#\n$env:LARP_PROMPTS = 'xbox'\n#>\n$env:B = 'b'\n");
        assert_eq!(not_reproduced(&r), [1]);
        assert_eq!(lit(&r, "LARP_PROMPTS").as_deref(), Some("auto"));
        assert_eq!(lit(&r, "B").as_deref(), Some("b"));
    }
    #[test]
    fn q_here_string() {
        let mut r = base();
        apply_user_ps1(&mut r, "$env:A = @'\nx\n'@\n");
        assert!(not_reproduced(&r).contains(&1));
        assert!(r.get("A").is_none());
    }
    #[test]
    fn q_double_quoted_expansion() {
        let mut r = base();
        apply_user_ps1(&mut r, "$env:A = \"$here\\x\"\n");
        assert_eq!(not_reproduced(&r), [1]);
    }
    #[test]
    fn q_curly_quotes() {
        let mut r = base();
        apply_user_ps1(&mut r, "$env:A = \u{2018}x\u{2019}\n$env:B = 'a\u{2019}b'\n");
        assert_eq!(not_reproduced(&r), [1, 2]);
    }
    #[test]
    fn q_braced_env() {
        let mut r = base();
        apply_user_ps1(&mut r, "${env:A} = 'x'\n");
        assert_eq!(not_reproduced(&r), [1]);
    }
    #[test]
    fn q_doubled_quote_escape() {
        let mut r = base();
        apply_user_ps1(&mut r, "$env:A = 'it''s'\n");
        assert_eq!(lit(&r, "A").as_deref(), Some("it's"));
    }
    #[test]
    fn q_names_case_insensitive() {
        let mut r = base();
        apply_user_ps1(&mut r, "$ENV:larp_prompts = 'xbox'\nremove-item ENV:larp_trainer\n");
        assert_eq!(lit(&r, "LARP_PROMPTS").as_deref(), Some("xbox"));
        assert!(r.get("LARP_TRAINER").is_none());
        assert_eq!(r.vars.iter().filter(|v| v.name.eq_ignore_ascii_case("larp_prompts")).count(), 1);
    }
    #[test]
    fn q_opt_frame_rate_no_effect() {
        let mut r = base();
        apply_user_ps1(&mut r, "$opt['frame_rate'] = '30'\n");
        assert_eq!(lit(&r, "LARP_FRAME_RATE").as_deref(), Some("60"));
        assert_eq!(r.notes[0].note, LineNote::OptNoEffect);
    }
    #[test]
    fn q_opt_stream_budget_takes_effect_unvalidated() {
        let mut r = base();
        apply_user_ps1(&mut r, "$opt['stream_budget'] = 'abc'\n");
        assert_eq!(r.stream_budget, "abc");
        assert_eq!(r.notes[0].note, LineNote::OptStreamBudgetUnvalidated);
    }
    #[test]
    fn q_user_env_strips_one_quote_layer() {
        let mut r = base();
        apply_user_env(&mut r, "A=\"'x'\"\nB = 'y'\n");
        assert_eq!(lit(&r, "A").as_deref(), Some("'x'"));
        assert_eq!(lit(&r, "B").as_deref(), Some("y"));
    }
    #[test]
    fn q_user_env_empty_removes() {
        let mut r = base();
        apply_user_env(&mut r, "LARP_TRAINER=\nLARP_PROMPTS=''\n# c\n; c\nnot a line\n");
        assert!(r.get("LARP_TRAINER").is_none());
        assert!(r.get("LARP_PROMPTS").is_none());
        assert_eq!(r.notes.len(), 1);
        assert_eq!(r.notes[0].note, LineNote::UserEnvLineSkipped);
    }
    #[test]
    fn non_literal_line_flagged_with_line_number_only() {
        let mut r = base();
        apply_user_ps1(&mut r, "\n$env:LARP_FSR_PATH = Join-Path $here 'my-fsr'\n");
        assert_eq!(not_reproduced(&r), [2]);
        assert_eq!(lit(&r, "LARP_FSR_PATH"), None); // still the package path
    }
    /// 1 MiB user.env / user.ps1 of distinct names or odd lines: the var list
    /// and the notes stay bounded (each line used to scan every var so far).
    #[test]
    fn hostile_user_files_stay_bounded() {
        let mut env = String::new();
        let mut ps1 = String::new();
        let mut n = 0u32;
        while env.len() < 1024 * 1024 {
            env.push_str(&format!("V{n}=1\n"));
            ps1.push_str(&format!("$env:V{n} = '1'\nx\n"));
            n += 1;
        }
        let mut r = base();
        apply_user_env(&mut r, &env);
        assert_eq!(r.vars.len(), MAX_VARS);
        assert_eq!(lit(&r, "V0").as_deref(), Some("1"));
        assert_eq!(r.notes.len(), MAX_NOTES);
        assert!(r.notes.iter().all(|x| x.note == LineNote::EnvNotReproduced && x.file == EnvSource::UserEnv));
        assert_eq!(r.notes[0].line, (MAX_VARS - base().vars.len()) as u32 + 1, "the first line past the cap");
        assert_eq!(r.capped, [EnvSource::UserEnv]);
        let mut r = base();
        apply_user_ps1(&mut r, &ps1);
        assert_eq!(r.vars.len(), MAX_VARS);
        assert_eq!(not_reproduced(&r).len(), MAX_NOTES);
        assert_eq!(not_reproduced(&r)[0], 2, "the odd line after the first set");
        assert_eq!(r.capped, [EnvSource::UserPs1]);
        assert!(base().capped.is_empty());
    }
}
