// SPDX-License-Identifier: GPL-3.0-or-later
//! Render configuration recorded with every run result: what the game was
//! rendering with at run end, from the benchmark copy's `settings.ini` (read
//! after the run, before the restore) and the run's `play.log` fragments.
//! Missing fields stay `None` (never invented). Tokens only: no paths, no names.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenderConfig {
    /// `on`, `off` or `auto` (settings `ray_tracing`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rt: Option<String>,
    /// Upscaler implementation (`fsr31`, `dlss`, `fsr`, `dittosr`, `off`): play.log when loaded, else settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upscaler: Option<String>,
    /// Upscaler library version from the play.log (`4.1.2`), when logged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upscaler_version: Option<String>,
    /// Layer version (`OptiScaler v0.9.5-final loaded`), when logged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub optiscaler_version: Option<String>,
    /// Upscaler mode (`native`, `quality`, `balanced`, `performance`, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// Render scale ratio, only when a settings/log key states it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ratio: Option<String>,
    /// Internal render resolution (`WxH`), only when stated by a settings/log key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub internal: Option<String>,
    /// Output resolution (`WxH`) from the settings file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    /// Frame generation on or off (play.log `FrameGen.Enabled`, else settings `frame_generation`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_gen_on: Option<bool>,
    /// Frame generation factor (`2x`..`6x`) when stated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_gen_factor: Option<String>,
    /// Frame generator (`dlss`, `fsr`, `mvfg`, `ditto`, or the layer's `xefg`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_gen_generator: Option<String>,
    /// Anti-Lag 2 state (`on`, `off`, ...), from settings `antilag2` or the log.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anti_lag: Option<String>,
}

fn token_ok(s: &str) -> bool {
    (1..=24).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_' | b'+'))
}

fn res_ok(s: &str) -> bool {
    s.split_once('x').is_some_and(|(w, h)| [w, h].iter().all(|n| (3..=5).contains(&n.len()) && n.bytes().all(|c| c.is_ascii_digit())))
}

fn ratio_ok(s: &str) -> bool {
    (1..=8).contains(&s.len()) && s.bytes().any(|c| c.is_ascii_digit()) && s.bytes().all(|c| c.is_ascii_digit() || c == b'.')
}

impl RenderConfig {
    /// Strict validation of the stored tokens (used by `pack-run.json` parse).
    pub fn valid(&self) -> bool {
        token_ok_opt(&self.rt)
            && token_ok_opt(&self.upscaler)
            && token_ok_opt(&self.upscaler_version)
            && token_ok_opt(&self.optiscaler_version)
            && token_ok_opt(&self.mode)
            && self.ratio.as_ref().is_none_or(|s| ratio_ok(s))
            && self.internal.as_ref().is_none_or(|s| res_ok(s))
            && self.output.as_ref().is_none_or(|s| res_ok(s))
            && token_ok_opt(&self.frame_gen_factor)
            && token_ok_opt(&self.frame_gen_generator)
            && token_ok_opt(&self.anti_lag)
    }

    /// True when nothing at all was observed.
    pub fn is_empty(&self) -> bool {
        self == &RenderConfig::default()
    }

    /// Display rows for the launcher Details block and the copy text (missing fields are "-").
    pub fn lines(&self) -> Vec<(String, String)> {
        let d = |o: &Option<String>| o.clone().unwrap_or_else(|| "-".to_string());
        let mut up = d(&self.upscaler);
        if let Some(v) = &self.upscaler_version {
            if self.upscaler.is_some() {
                up.push(' ');
            }
            up.push_str(v);
        }
        if let Some(o) = &self.optiscaler_version {
            up.push_str(&format!(" (OptiScaler {o})"));
        }
        let mut mode = d(&self.mode);
        if let Some(r) = &self.ratio {
            mode.push_str(&format!(", ratio {r}"));
        }
        let fg = self.frame_gen_text().unwrap_or_else(|| {
            // Not observed: the same "-" and qualifiers as before.
            let mut t = "-".to_string();
            if let Some(x) = &self.frame_gen_factor {
                t.push_str(&format!(", {x}"));
            }
            if let Some(g) = &self.frame_gen_generator {
                t.push_str(&format!(", {g}"));
            }
            t
        });
        vec![
            ("Ray tracing".to_string(), d(&self.rt)),
            ("Upscaler".to_string(), up),
            ("Upscaler mode".to_string(), mode),
            ("Render resolution".to_string(), format!("{} > {}", d(&self.internal), d(&self.output))),
            ("Frame generation".to_string(), fg),
            ("Anti-Lag 2".to_string(), d(&self.anti_lag)),
        ]
    }

    /// The one frame-generation phrase of a run (`off, xess`, `on, 2x, xefg`): the state the
    /// render config observed plus its factor and generator. `None` when the state was not
    /// observed. The Render config row and the score text's `Frame generation:` line both use it.
    pub fn frame_gen_text(&self) -> Option<String> {
        let mut fg = match self.frame_gen_on? {
            true => "on".to_string(),
            false => "off".to_string(),
        };
        if let Some(x) = &self.frame_gen_factor {
            fg.push_str(&format!(", {x}"));
        }
        if let Some(g) = &self.frame_gen_generator {
            fg.push_str(&format!(", {g}"));
        }
        Some(fg)
    }

    /// One-line copy text: "Ray tracing on; Upscaler fsr31 4.1.2; ...".
    pub fn summary(&self) -> String {
        self.lines().iter().map(|(k, v)| format!("{k} {v}")).collect::<Vec<_>>().join("; ")
    }
}

/// Result code: a Fixed-preset run whose measured render config differs from the preset's
/// expectations. The measurement is kept, but the run is not in the Fixed comparability class.
pub const PRESET_RENDER_MISMATCH: &str = "PRESET_RENDER_MISMATCH";

/// The expected render settings of a Fixed preset id (`<res>-<mode>-fg-<off|on>`, the closed
/// table of `mbench-pack::PRESETS`). `None` for any other string (legacy/unknown ids are not checked).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PresetExpect {
    pub mode: &'static str,
    pub output: &'static str,
    pub frame_gen_on: bool,
}

pub fn preset_expect(preset: &str) -> Option<PresetExpect> {
    let mut it = preset.split('-');
    let output = match it.next()? {
        "1080p" => "1920x1080",
        "1440p" => "2560x1440",
        "4k" => "3840x2160",
        _ => return None,
    };
    let mode = match it.next()? {
        "native" => "native",
        "quality" => "quality",
        "balanced" => "balanced",
        "performance" => "performance",
        _ => return None,
    };
    let frame_gen_on = match (it.next()?, it.next()?) {
        ("fg", "off") => false,
        ("fg", "on") => true,
        _ => return None,
    };
    if it.next().is_some() {
        return None;
    }
    Some(PresetExpect { mode, output, frame_gen_on })
}

/// The observed fields of `rc` that contradict the Fixed preset `preset`, as plain phrases
/// (`frame generation on (preset says off)`). Only fields actually observed are compared:
/// absent values never mismatch. Empty when the preset id is unknown or everything observed matches.
pub fn preset_mismatch(preset: &str, rc: &RenderConfig) -> Vec<String> {
    let Some(exp) = preset_expect(preset) else { return Vec::new() };
    let mut out = Vec::new();
    if let Some(fg) = rc.frame_gen_on {
        if fg != exp.frame_gen_on {
            out.push(format!("frame generation {} (preset says {})", if fg { "on" } else { "off" }, if exp.frame_gen_on { "on" } else { "off" }));
        }
    }
    if let Some(m) = &rc.mode {
        if m != exp.mode {
            out.push(format!("upscaler mode {m} (preset says {})", exp.mode));
        }
    }
    if let Some(o) = &rc.output {
        if o != exp.output {
            out.push(format!("output resolution {o} (preset says {})", exp.output));
        }
    }
    out
}

fn token_ok_opt(o: &Option<String>) -> bool {
    o.as_ref().is_none_or(|s| token_ok(s))
}

/// Lowercase token value; spaces become `-` so "ultra quality" stays one token.
/// `None` for empty, too long, odd characters or the layer's `default` (unset).
fn clean_value(raw: &str, max: usize) -> Option<String> {
    let t = raw.trim().trim_matches('"').trim().to_ascii_lowercase();
    if t.is_empty() || t.len() > max * 2 {
        return None;
    }
    let t = t.split_whitespace().collect::<Vec<_>>().join("-");
    if (1..=max).contains(&t.len()) && t.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_' | b'+')) && t != "default" {
        Some(t)
    } else {
        None
    }
}

fn setting(text: &str, keys: &[&str]) -> Option<String> {
    let entries = mbench_detect::ini::parse(text);
    for k in keys {
        if let Some(e) = entries.iter().rev().find(|e| e.key.eq_ignore_ascii_case(k)) {
            if let Some(v) = clean_value(&e.value, 24) {
                return Some(v);
            }
        }
    }
    None
}

fn setting_res(text: &str, keys: &[&str]) -> Option<String> {
    for k in keys {
        if let Some(v) = setting(text, &[k]) {
            if res_ok(&v) {
                return Some(v);
            }
        }
    }
    None
}

fn play_after(play: &str, marker: &str, max: usize) -> Option<String> {
    for line in play.lines() {
        let Some(i) = line.find(marker) else { continue };
        let tail = line[i + marker.len()..].trim_start_matches(|c: char| c.is_whitespace() || matches!(c, ':' | ',' | ';' | ')' | ']' | '(' | '['));
        let tok = tail.split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | ')' | ']' | '(' | '[')).next().unwrap_or("");
        if let Some(v) = clean_value(tok, max) {
            return Some(v);
        }
    }
    None
}

/// F3b: `s` without ANSI CSI escapes (`ESC [ params final`), as a coloured log writes them.
fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\u{1b}' && it.peek() == Some(&'[') {
            it.next();
            for f in it.by_ref() {
                if ('@'..='~').contains(&f) {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// F3b: `marker` read only on a line that holds `line_marker` (a runtime's own
/// upscaler line, VODKA: `FSR: the title's upscaler context made ... runs="4.1.2"`).
fn play_after_on(play: &str, line_marker: &str, marker: &str, max: usize) -> Option<String> {
    play.lines().filter(|l| l.contains(line_marker)).find_map(|l| play_after(l, marker, max))
}

/// F3b: the output size of a runner layout (VODKA) from its header line
/// `ui layout      output 3840x2160; ...` (the title's own size, no OptiScaler).
fn play_ui_output(play: &str) -> Option<String> {
    play.lines().filter(|l| l.starts_with("ui layout")).find_map(|l| l.find(" output ").and_then(|i| find_resolution_in(&l[i + 8..])))
}

/// `settings ... N of 115 options set: resolution=2560x1440, upscaler=dlss, ...` from the banner.
fn play_settings(play: &str, key: &str) -> Option<String> {
    for line in play.lines() {
        let Some(i) = line.find("options set:") else { continue };
        let rest = &line[i + "options set:".len()..];
        let rest = rest.split(';').next().unwrap_or(rest);
        for part in rest.split(',') {
            let Some((k, v)) = part.split_once('=') else { continue };
            if k.trim().eq_ignore_ascii_case(key) {
                if let Some(x) = clean_value(v, 24) {
                    return Some(x);
                }
            }
        }
    }
    None
}

/// `settings upscaler_mode = quality (now balanced)`: the live mode after the title applied it.
fn play_now_mode(play: &str) -> Option<String> {
    for line in play.lines() {
        let Some(i) = line.find("upscaler_mode") else { continue };
        let tail = &line[i..];
        let Some(j) = tail.find("(now ") else { continue };
        let v = tail[j + 5..].split(')').next().unwrap_or("");
        if let Some(x) = clean_value(v, 24) {
            return Some(x);
        }
    }
    None
}

fn find_resolution_in(rest: &str) -> Option<String> {
    for part in rest.split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '(' | ')' | '[' | ']' | '"' | '\'')) {
        let part = part.trim_start_matches(['=', ':', '-']);
        let t = part.to_ascii_lowercase();
        if res_ok(&t) {
            return Some(t);
        }
    }
    None
}

/// Internal render resolution from a log line naming it (e.g. `render_resolution=2560x1440`).
fn play_resolution(play: &str, markers: &[&str]) -> Option<String> {
    for line in play.lines() {
        let l = line.to_ascii_lowercase();
        for m in markers {
            if let Some(i) = l.find(m) {
                let rest = &line[i + m.len()..];
                if let Some(r) = find_resolution_in(rest) {
                    return Some(r);
                }
            }
        }
    }
    None
}

fn play_ratio(play: &str) -> Option<String> {
    for marker in ["upscaler_scale", "render_scale"] {
        for line in play.lines() {
            let l = line.to_ascii_lowercase();
            let Some(i) = l.find(marker) else { continue };
            let rest = l[i + marker.len()..].trim_start_matches(['=', ':', ' ']);
            let tok = rest.split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | ')' | '(')).next().unwrap_or("");
            if ratio_ok(tok) && (tok.contains('.') || tok.len() <= 3) {
                return Some(tok.to_string());
            }
        }
    }
    None
}

fn play_anti_lag(play: &str) -> Option<String> {
    for line in play.lines() {
        let l = line.to_ascii_lowercase();
        if !(l.contains("anti-lag 2") || l.contains("antilag2")) {
            continue;
        }
        let tail = l.rsplit(':').next().unwrap_or(&l).trim();
        if tail == "on" || tail.ends_with(" on") || tail == "enabled" || tail.ends_with(" enabled") {
            return Some("on".to_string());
        }
        if tail == "off" || tail.ends_with(" off") || tail == "disabled" || tail.ends_with(" disabled") {
            return Some("off".to_string());
        }
    }
    None
}

/// Frame-generation factor stated with the FSR generator line (`... (2x)`), only when the
/// log names `xefg`/FSR as the active generator.
fn play_fsr_fg_factor(play: &str) -> Option<String> {
    for line in play.lines() {
        let l = line.to_ascii_lowercase();
        if !l.contains("frame generation by fsr available") {
            continue;
        }
        if let Some(open) = l.rfind('(') {
            let inner = l[open + 1..].split(')').next().unwrap_or("").trim();
            if let Some(v) = clean_value(inner, 8) {
                if v.len() >= 2 && v.ends_with('x') && v[..v.len() - 1].bytes().all(|c| c.is_ascii_digit()) {
                    return Some(v);
                }
            }
        }
    }
    None
}

fn fg_setting_on(v: &str) -> Option<bool> {
    match v {
        "off" | "false" | "0" | "none" => Some(false),
        "on" | "true" | "1" => Some(true),
        x if x.len() >= 2 && x.ends_with('x') && x[..x.len() - 1].bytes().all(|c| c.is_ascii_digit()) => Some(true),
        _ => None,
    }
}

fn is_factor(v: &str) -> bool {
    v.len() >= 2 && v.len() <= 3 && v.ends_with('x') && v[..v.len() - 1].bytes().all(|c| c.is_ascii_digit())
}

/// Build the render config from the `settings.ini` text read after the run and the
/// run's `play.log` text; either may be missing (the other still fills what it says).
pub fn detect(settings: Option<&str>, play: Option<&str>) -> RenderConfig {
    let s = settings.unwrap_or("");
    // F3b: a runtime that logs with colours (VODKA's tracing lines) wraps field
    // names and `=` in ANSI escapes; read the plain text.
    let plain = play.map(strip_ansi);
    let p = plain.as_deref().unwrap_or("");
    let has_s = settings.is_some();
    let has_p = play.is_some();

    // run-test.ps1 restores settings.ini byte-for-byte before exiting a preset run, so
    // the settings text read at run end is the pre-run original for preset-set options
    // (resolution, upscaler, upscaler_mode, frame_generation). The play.log `options set:`
    // banner is the value the launcher actually put in; prefer it and keep settings as fallback.
    let rt = if has_s { setting(s, &["ray_tracing", "raytracing", "rt_mode", "rt"]) } else { None }
        .or_else(|| has_p.then(|| play_settings(p, "ray_tracing")).flatten())
        .or_else(|| has_p.then(|| play_settings(p, "raytracing")).flatten());

    let upscaler_play = if has_p { play_after(p, "Upscalers.Dx12Upscaler:", 24) } else { None };
    let upscaler_set = if has_s { setting(s, &["upscaler"]) } else { None };
    let upscaler = upscaler_play
        .or_else(|| if has_p { play_settings(p, "upscaler") } else { None })
        .or(upscaler_set)
        // F3b: a runner layout without OptiScaler (VODKA): the runtime's own FidelityFX line.
        .or_else(|| if has_p { play_after(p, "FidelityFX context upscaler=", 24) } else { None });
    let upscaler_version = if has_p { play_after(p, "FFX upscaler [0]:", 16).or_else(|| play_after_on(p, "upscaler context made", "runs=", 16)) } else { None };
    let optiscaler_version = if has_p { play_after(p, "OptiScaler v", 24) } else { None };
    let mode = if has_p { play_now_mode(p).or_else(|| play_settings(p, "upscaler_mode")) } else { None }
        .or_else(|| if has_s { setting(s, &["upscaler_mode"]) } else { None });
    let ratio = if has_s { setting(s, &["upscaler_scale", "upscaler_ratio", "render_scale"]) } else { None }
        .filter(|v| ratio_ok(v))
        .or_else(|| if has_p { play_ratio(p) } else { None });
    let internal = if has_s { setting_res(s, &["render_resolution", "internal_resolution", "render_size"]) } else { None }
        .or_else(|| if has_p { play_resolution(p, &["render_resolution", "internal_resolution", "render size", "internal resolution"]) } else { None });
    let output = if has_p { play_settings(p, "resolution").filter(|v| res_ok(v)) } else { None }
        .or_else(|| if has_s { setting_res(s, &["resolution", "output_resolution"]) } else { None })
        .or_else(|| if has_p { play_ui_output(p) } else { None });

    let fg_log = if has_p { play_after(p, "FrameGen.Enabled:", 8).and_then(|v| fg_setting_on(&v)) } else { None };
    let fg_play = if has_p { play_settings(p, "frame_generation").and_then(|v| fg_setting_on(&v)) } else { None };
    let fg_set = if has_s { setting(s, &["frame_generation"]).and_then(|v| fg_setting_on(&v)) } else { None };
    let frame_gen_on = fg_log.or(fg_play).or(fg_set);
    let generator_set = if has_s { setting(s, &["frame_generator"]) } else { None };
    let generator_log = if has_p { play_after(p, "FrameGen.FGOutput:", 16) } else { None };
    let frame_gen_generator = generator_set.or_else(|| generator_log.clone());
    let factor_play = if has_p { play_settings(p, "frame_generation").filter(|v| is_factor(v)) } else { None };
    let factor_set = if has_s { setting(s, &["frame_generation"]).filter(|v| is_factor(v)) } else { None };
    let frame_gen_factor = if frame_gen_on == Some(false) {
        None
    } else {
        factor_play.or(factor_set).or_else(|| {
            if has_p && frame_gen_on == Some(true) && matches!(generator_log.as_deref(), Some("xefg") | Some("fsr")) {
                play_fsr_fg_factor(p)
            } else {
                None
            }
        })
    };

    let anti_lag = if has_s { setting(s, &["antilag2", "anti_lag2", "antilag"]) } else { None }
        .or_else(|| if has_p { play_anti_lag(p) } else { None });

    RenderConfig { rt, upscaler, upscaler_version, optiscaler_version, mode, ratio, internal, output, frame_gen_on, frame_gen_factor, frame_gen_generator, anti_lag }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SETTINGS: &str = "[picture]\nresolution = 2560x1440\nupscaler = dlss\nupscaler_mode = balanced\nframe_generation = 2x\nray_tracing = on\nantilag2 = off\nlanguage = en\n";
    const PLAY: &str = "[2026-12-15 00:34:08.801] [warning] OptiScaler v0.9.5-final (90d9568) loaded\n[2026-12-15 00:34:08.802] [info] Upscalers.Dx12Upscaler: fsr31\n[2026-12-15 00:34:08.802] [info] FrameGen.Enabled: true\n[2026-12-15 00:34:08.802] [info] FrameGen.FGInput: upscaler\n[2026-12-15 00:34:08.802] [info] FrameGen.FGOutput: xefg\nsettings C:\\x\\settings.ini: 4 of 115 options set: resolution=2560x1440, upscaler=dlss, upscaler_mode=balanced, frame_generation=off; fixed by the environment: frame_rate=60\ndlss frame generation by FSR available: at most 1 generated to each frame of the title (2x); versions 4.0.2, 3.1.6\n[2026-12-15 00:36:14.632] [info] FSR31Feature::LogUpscalerVersions FFX upscaler [0]: 4.1.2, id: F5A5CA1E01001002\n";

    /// Padding never hides a later value: after 20,000 filler lines, or after a
    /// 129-byte header, the last `frame_generation=on` is read and mismatches.
    #[test]
    fn padding_never_hides_a_preset_mismatch() {
        let pads = (0..20_000).map(|i| format!("pad{i}=1\n")).collect::<String>();
        for mid in [pads, format!("[{}]\n", "h".repeat(129))] {
            let rc = detect(Some(&format!("[video]\nframe_generation=off\n{mid}frame_generation=on\n")), None);
            assert_eq!(rc.frame_gen_on, Some(true));
            let m = preset_mismatch("1440p-balanced-fg-off", &rc);
            assert!(m.iter().any(|x| x.starts_with("frame generation on")), "{m:?}");
        }
    }

    /// F3b: a VODKA run (runner layout, no OptiScaler, no resolution in the
    /// options banner or settings.ini) reads the runtime's own lines: the
    /// FidelityFX upscaler and its version, and the header's output size. The
    /// render size is only logged as the context's maximum: never used.
    #[test]
    fn vodka_runner_layout_reads_its_own_upscaler_and_output_lines() {
        let play = "settings       C:\\x\\settings.ini: 3 of 114 options set: upscaler_mode=balanced, frame_generation=off, frame_generator=xess; fixed by the environment: frame_rate=60 (LARP_FRAME_RATE)\nresolution     the title's output size this run: the title's own, its saved setting\nui layout      output 3840x2160; the title's UI plane as it came: on 0, 0x0\n2026-12-16T20:59:45.308705Z  INFO larp_gpu::fsr: FSR: the title's upscaler context made flags=0x29 max_render=2224x1248 max_upscale=3840x2160 headers=\"4.1.1\" runs=\"4.1.2\"\n2026-12-16T20:59:45.309246Z  INFO larp_gpu::dlss: upscaler: the title made its FidelityFX context upscaler=\"FSR\" flags=0x29 hdr=true depth_inverted=true auto_exposure=true max_render=2224x1248 max_upscale=3840x2160\n";
        let rc = detect(Some("[picture]\nframe_generation = 2x\nframe_generator = xess\n"), Some(play));
        assert_eq!((rc.upscaler.as_deref(), rc.upscaler_version.as_deref(), rc.output.as_deref()), (Some("fsr"), Some("4.1.2"), Some("3840x2160")));
        assert_eq!((rc.internal.as_deref(), rc.ratio.as_deref(), rc.optiscaler_version.as_deref()), (None, None, None), "the maximum render size is never taken as the render size");
        assert_eq!((rc.mode.as_deref(), rc.frame_gen_on, rc.frame_gen_generator.as_deref()), (Some("balanced"), Some(false), Some("xess")));
        assert!(rc.valid());
        // The same lines as VODKA writes them with colours (ANSI escapes around fields).
        let coloured = play.replace(" upscaler=", " \u{1b}[3mupscaler\u{1b}[0m\u{1b}[2m=\u{1b}[0m").replace(" runs=", " \u{1b}[3mruns\u{1b}[0m\u{1b}[2m=\u{1b}[0m").replace("INFO", "\u{1b}[32m INFO\u{1b}[0m");
        assert!(coloured.contains('\u{1b}'));
        let rc = detect(None, Some(&coloured));
        assert_eq!((rc.upscaler.as_deref(), rc.upscaler_version.as_deref(), rc.output.as_deref()), (Some("fsr"), Some("4.1.2"), Some("3840x2160")));
        // A LarpCity log keeps its OptiScaler values first.
        let both = format!("{PLAY}{play}");
        let rc = detect(Some(SETTINGS), Some(&both));
        assert_eq!((rc.upscaler.as_deref(), rc.upscaler_version.as_deref(), rc.output.as_deref()), (Some("fsr31"), Some("4.1.2"), Some("2560x1440")));
    }

    #[test]
    fn detects_settings_and_log_fields_without_inventing_missing_ones() {
        let rc = detect(Some(SETTINGS), Some(PLAY));
        assert_eq!(rc.rt.as_deref(), Some("on"));
        assert_eq!(rc.upscaler.as_deref(), Some("fsr31"), "the loaded layer upscaler wins over the requested one");
        assert_eq!(rc.upscaler_version.as_deref(), Some("4.1.2"));
        assert_eq!(rc.optiscaler_version.as_deref(), Some("0.9.5-final"));
        assert_eq!(rc.mode.as_deref(), Some("balanced"));
        assert_eq!(rc.ratio, None, "no ratio key, never guessed from the mode");
        assert_eq!(rc.internal, None, "no internal resolution line, never invented");
        assert_eq!(rc.output.as_deref(), Some("2560x1440"));
        assert_eq!(rc.frame_gen_on, Some(true), "the layer's Enabled overrides the title's off");
        assert_eq!(rc.frame_gen_factor.as_deref(), Some("2x"));
        assert_eq!(rc.frame_gen_generator.as_deref(), Some("xefg"));
        assert_eq!(rc.anti_lag.as_deref(), Some("off"));
        assert!(rc.valid());
        assert!(!rc.is_empty());
        let all = rc.summary();
        assert!(all.contains("Ray tracing on") && all.contains("Upscaler fsr31 4.1.2 (OptiScaler 0.9.5-final)") && all.contains("- > 2560x1440"), "{all}");
        assert!(!all.contains('\\') && !all.contains(":/"), "{all}");

        let none = detect(None, None);
        assert!(none.is_empty() && none.valid());
        for (_, v) in none.lines() {
            assert!(!v.is_empty(), "missing values show a dash, not nothing");
        }
        assert!(none.summary().contains("Ray tracing -"));
        // Settings only, play only, and the layer's `default` values (unset).
        let s_only = detect(Some("resolution=1920x1080\nupscaler_mode=quality\nframe_generation=off\nray_tracing=auto\n"), None);
        assert_eq!((s_only.output.as_deref(), s_only.mode.as_deref(), s_only.frame_gen_on, s_only.rt.as_deref()), (Some("1920x1080"), Some("quality"), Some(false), Some("auto")));
        let p_only = detect(None, Some("settings x: 1 of 9 options set: upscaler_mode=balanced\nFrameGen.Enabled: false\n"));
        assert_eq!((p_only.mode.as_deref(), p_only.frame_gen_on), (Some("balanced"), Some(false)));
        let defaults = detect(Some("resolution=default\nupscaler=default\nupscaler_mode=default\nframe_generation=default\nray_tracing=default\nantilag2=default\n"), None);
        assert!(defaults.is_empty(), "default means unset: {:?}", defaults);
        let ultra = detect(Some("upscaler_mode = ultra performance\nupscaler_scale = 0.33\nrender_resolution=1280x720\n"), None);
        assert_eq!((ultra.mode.as_deref(), ultra.ratio.as_deref(), ultra.internal.as_deref()), (Some("ultra-performance"), Some("0.33"), Some("1280x720")));
        assert!(ultra.valid());
    }

    #[test]
    fn preset_set_options_come_from_the_play_log_not_the_restored_settings_file() {
        // run-test.ps1 restores settings.ini byte-for-byte before exiting a preset run, so the
        // settings read at run end is the pre-run original for the preset-set options; the play.log
        // `options set:` banner carries what the launcher actually applied. (A my-settings run is
        // not preset-set and still gets its values from the settings file.)
        let restored = "[picture]\nresolution = 1920x1080\nupscaler = fsr\nupscaler_mode = quality\nframe_generation = off\nray_tracing = on\n";
        let play = "settings  x\\settings.ini: 4 of 115 options set: resolution=2560x1440, upscaler=dlss, upscaler_mode=balanced, frame_generation=2x; fixed by the environment: frame_rate=60\n";
        let rc = detect(Some(restored), Some(play));
        assert_eq!(rc.output.as_deref(), Some("2560x1440"));
        assert_eq!(rc.mode.as_deref(), Some("balanced"));
        assert_eq!(rc.frame_gen_on, Some(true));
        assert_eq!(rc.frame_gen_factor.as_deref(), Some("2x"));
        assert_eq!(rc.upscaler.as_deref(), Some("dlss"));
        assert_eq!(rc.rt.as_deref(), Some("on"), "RT is not preset-set: settings still counts");
        assert!(rc.valid());
        // Settings-only (my-settings run, log without the banner): settings fill what the log omits.
        let rc2 = detect(Some("resolution=1920x1080\nupscaler_mode=quality\nframe_generation=off\n"), Some("no options set here\n"));
        assert_eq!((rc2.output.as_deref(), rc2.mode.as_deref(), rc2.frame_gen_on), (Some("1920x1080"), Some("quality"), Some(false)));
        // Banner alone, no FrameGen.Enabled line: frame generation on+factor from the banner.
        let rc3 = detect(None, Some(play));
        assert_eq!((rc3.frame_gen_on, rc3.frame_gen_factor.as_deref()), (Some(true), Some("2x")));
    }

    #[test]
    fn validation_is_strict() {
        let mut rc = detect(Some(SETTINGS), Some(PLAY));
        assert!(rc.valid());
        rc.rt = Some("on|evil".into());
        assert!(!rc.valid());
        rc.rt = Some("on".into());
        rc.output = Some("C:\\Users\\x".into());
        assert!(!rc.valid());
        rc.output = Some("2560x1440".into());
        rc.ratio = Some("abc".into());
        assert!(!rc.valid());
        rc.ratio = Some("0.58".into());
        assert_eq!(serde_json::from_str::<RenderConfig>(&serde_json::to_string(&rc).unwrap()).unwrap(), rc);
        assert!(serde_json::from_str::<RenderConfig>(r#"{"rt":"on","path":"x"}"#).is_err(), "unknown fields refused");
    }
}
