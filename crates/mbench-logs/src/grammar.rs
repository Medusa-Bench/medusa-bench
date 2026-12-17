// SPDX-License-Identifier: GPL-3.0-or-later
//! The line grammars of PLAN-S2 (E1/E2 envelopes and G-*/O-* rows). Every
//! regex is anchored and linear-time (`regex` crate, SR7). The `F` number class
//! is `\d+(?:\.\d+)?`; numbers must parse finite and non-negative.

use mbench_core::Variant;
use regex::Regex;
use std::sync::OnceLock;


/// Log/meter parsing facts for one launcher profile (P0). Built from the
/// validated launcher profile's launch block; the default is the larp block
/// (larpcity/larp-amd/VODKA), with the fork meter targets already included.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogConfig {
    pub meter_targets: Vec<String>,
    pub grammar: Vec<String>,
    pub crash_prefixes: Vec<String>,
    pub banner: String,
    pub gpu_banner: bool,
    pub world_layout: String,
}

impl LogConfig {
    pub fn from_block(b: &mbench_runtime::compat::LaunchBlock) -> LogConfig {
        LogConfig {
            meter_targets: b.log.meter_targets.clone(),
            grammar: b.log.grammar.clone(),
            crash_prefixes: b.log.crash_prefixes.clone(),
            banner: b.banner.clone(),
            gpu_banner: b.log.gpu_banner,
            world_layout: b.log.world_layout.clone(),
        }
    }

    pub fn for_profile_id(id: &str) -> Option<LogConfig> {
        let profiles = mbench_runtime::compat::launcher_profiles();
        let p = profiles.iter().find(|p| p.id == id)?;
        let b = mbench_runtime::compat::effective_launch_block(p)?;
        Some(LogConfig::from_block(&b))
    }

    pub fn matches_target(&self, first: &str) -> bool {
        self.meter_targets.iter().any(|t| first == t || first.starts_with(t.as_str()))
    }

    pub fn matches_crash_prefix(&self, first: &str) -> bool {
        self.crash_prefixes.iter().any(|p| first.starts_with(p.as_str()))
    }
}

impl Default for LogConfig {
    fn default() -> Self {
        LogConfig::from_block(&mbench_runtime::compat::default_direct_launch_block())
    }
}

pub struct Grammar {
    pub ansi: Regex,
    pub e1: Regex,
    pub e2: Regex,
    pub launch_rate: Regex,
    pub iv: Regex,
    pub fps: Regex,
    pub fps_v: Regex,
    pub mem: Regex,
    pub sw_min: Regex,
    pub sw_min0: Regex,
    pub sw_brk: Regex,
    pub pw: Regex,
    pub pw_frame: Regex,
    pub pready: Regex,
    pub kv: [(&'static str, Regex); 5],
    pub wm: Regex,
    pub fi: Regex,
    pub ds: Regex,
    pub o_load: Regex,
    pub o_fg: Regex,
    pub o_jump: Regex,
    pub o_ups: Regex,
}

/// One meter layout of the registry (V1-0 scope 3): its id (a runtime
/// profile's `meter` id), the variant it reports, and its meter-line regex.
pub struct MeterLayout {
    pub id: &'static str,
    pub variant: Variant,
    pub line: fn(&Grammar) -> &Regex,
}

fn canonical_line(g: &Grammar) -> &Regex {
    &g.fps
}

fn victory_line(g: &Grammar) -> &Regex {
    &g.fps_v
}

/// The meter grammar registry, keyed by meter id. A profile id with no entry
/// here selects nothing (`PARSE_UNKNOWN`, unchanged behaviour). New layouts
/// join only with a fixture of recorded provenance (A7).
pub struct GrammarSet {
    layouts: [MeterLayout; 2],
}

pub const GRAMMAR_SET: GrammarSet = GrammarSet {
    layouts: [
        MeterLayout { id: "larp-canonical", variant: Variant::LarpCanonical, line: canonical_line },
        MeterLayout { id: "fork-victory", variant: Variant::ForkVictory, line: victory_line },
    ],
};

impl GrammarSet {
    pub fn get(&self, id: &str) -> Option<&MeterLayout> {
        self.layouts.iter().find(|l| l.id == id)
    }
    pub fn layouts(&self) -> &[MeterLayout] {
        &self.layouts
    }
}

const F: &str = r"(\d+(?:\.\d+)?)";

fn rx(s: &str) -> Regex {
    Regex::new(s).expect("static regex")
}

pub fn grammar() -> &'static Grammar {
    static G: OnceLock<Grammar> = OnceLock::new();
    G.get_or_init(|| {
        let f = F;
        let kv = |k: &'static str| (k, rx(&format!(r"(?:^|\s){k}=(\d+)(?:\s|$)")));
        Grammar {
            // S1's ANSI strip.
            ansi: rx(r"\x1b\[[0-9;?]*[ -/]*[@-~]"),
            e1: rx(r"^(\d{4}-\d\d-\d\d)T(\d\d):(\d\d):(\d\d)(?:\.(\d{1,9}))?Z\s+(TRACE|DEBUG|INFO|WARN|ERROR)\s+([a-z0-9_]+(?:::[a-z0-9_]+)*): (.*)$"),
            e2: rx(r"^\[(\d{4}-\d\d-\d\d) (\d\d):(\d\d):(\d\d)\.(\d{3})\] \[(trace|debug|info|warning|error|critical)\] (.*)$"),
            launch_rate: rx(r"^launch\s.*\bLARP_FRAME_RATE=([0-9]{1,4})\b"),
            iv: rx(&format!(
                r"^times between presents over (\d+) frames: shortest {f} ms, median {f}, 95th percentile {f}, 99th {f}, longest {f}; change from one to the next: median {f} ms, 95th percentile {f}, largest {f}(?:; total interval \d+ us)?$"
            )),
            fps: rx(&format!(
                r"^{f} fps, {f} ms/frame \({f} ms preparing: copies {f} ms {f} MB; {f} ms on the GPU; {f} ms copying back {f} MB\), (\d+) draws/frame; dropped per frame: (\d+) without a host pipeline \((\d+) being made\), (\d+) indirect executions(?:; (?:the card about (\d+)% busy|the card's busy share unknown \(no card clock\)))?$"
            )),
            fps_v: rx(&format!(
                r"^{f} fps, {f} ms/frame \({f} preparing: .*?\), (\d+) draws/frame, dropped (\d+) without a host pipeline \((\d+) being made\) and (\d+) indirect;.* gpu (\d+)% busy ram (\d+) MB$"
            )),
            mem: rx(r"^  card memory, the system's count: the card's own in use (\d+) MB of a budget of (\d+) MB, the PC's shared with the card in use (\d+) MB of (\d+) MB$"),
            sw_min: rx(&format!(
                r"^session watch \(LARP_SESSION_WATCH=0 for none\): minute (\d+): in the world {f} fps with {f} ms a frame waiting for the GPU"
            )),
            sw_min0: rx(r"^session watch \(LARP_SESSION_WATCH=0 for none\): minute (\d+): no second of it in the world"),
            sw_brk: rx(r"^session watch: scene break (\d+) \((\d+) s with under 500 draws a frame: a load, a menu or a cut to black\)(?: and (\d+) s of the world since)?"),
            pw: rx(r"^pipeline: a draw or dispatch waited for its pipeline in play ms=(\d+) "),
            pw_frame: rx(r"\sframe=(\d+)(?:\s|$)"),
            pready: rx(r"^pipelines: every queued one is made, the title gets its input "),
            kv: [kv("made"), kv("created_without_blob"), kv("loaded_with_blob"), kv("skipped_with_blob"), kv("manifest_skipped")],
            wm: rx(r"^pipeline warm manifest: (loaded|off|not read|no entries)\b"),
            fi: rx(&format!(r"^frame interval: requested and selected interval={f}ms selected={f}ms$")),
            ds: rx(r"^dstorage store: read dir=(.*?) entries=(\d+) mb=(\d+) cap_gb=(\d+) bad_records=(\d+)"),
            o_load: rx(r"^OptiScaler v(\S+)(?: \(([0-9a-f]{7,40})\))? loaded$"),
            o_fg: rx(r"^FrameGen\.(Enabled|FGInput|FGOutput): (\S+)$"),
            o_jump: rx(r"^IFGFeature::StartNewFrame Frame count jumped too much!"),
            o_ups: rx(r"^.*Upscaler.*created"),
        }
    })
}

/// A finite, non-negative number, else `None` (the line then counts as unparsed).
pub fn num(s: &str) -> Option<f64> {
    s.parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0)
}

/// Does a `::host` message belong to the fail-closed meter family?
pub fn is_meter_family(msg: &str) -> bool {
    msg.starts_with("times between presents") || msg.contains(" fps, ") || msg.contains(" ms/frame") || msg.starts_with("  card memory, the system's count")
}

/// Days since 1970-01-01 of a civil date (Hinnant).
pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = (if y >= 0 { y } else { y - 399 }) / 400;
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Milliseconds since the epoch of the captured date and time fields; `None`
/// for impossible values. `frac` is the fractional-second digits (ms = first 3).
pub fn epoch_ms(date: &str, h: &str, mi: &str, s: &str, frac: Option<&str>) -> Option<i64> {
    let mut it = date.split('-').map(|x| x.parse::<i64>().ok());
    let (y, mo, d) = (it.next()??, it.next()??, it.next()??);
    let (h, mi, s) = (h.parse::<i64>().ok()?, mi.parse::<i64>().ok()?, s.parse::<i64>().ok()?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || s > 60 {
        return None;
    }
    let ms = frac.map_or(0, |f| format!("{:0<3}", &f[..f.len().min(3)]).parse::<i64>().unwrap_or(0));
    Some(((days_from_civil(y, mo, d) * 24 + h) * 60 + mi) * 60_000 + s * 1000 + ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epoch_math() {
        assert_eq!(epoch_ms("1970-01-01", "00", "00", "00", None), Some(0));
        assert_eq!(epoch_ms("2026-12-09", "15", "49", "16", Some("361281")).unwrap() - epoch_ms("2026-12-09", "15", "49", "15", None).unwrap(), 1361);
        assert_eq!(epoch_ms("2026-12-10", "00", "00", "00", None).unwrap() - epoch_ms("2026-12-09", "00", "00", "00", None).unwrap(), 86_400_000);
        assert_eq!(epoch_ms("2026-13-01", "00", "00", "00", None), None);
        assert_eq!(epoch_ms("2026-12-09", "25", "00", "00", None), None);
        assert_eq!(epoch_ms("2026-12-09", "00", "00", "00", Some("5")), Some(epoch_ms("2026-12-09", "00", "00", "00", None).unwrap() + 500));
    }

    #[test]
    fn numbers_must_be_finite_and_non_negative() {
        assert_eq!(num("12.5"), Some(12.5));
        assert_eq!(num("NaN"), None);
        assert_eq!(num("-1"), None);
        assert_eq!(num(&"9".repeat(400)), None);
    }

    /// VODKA 0.7.3 meter lines: no busy share on the fps line, a total
    /// interval at the end of the interval line. Both must parse (a VODKA
    /// run's PresentMon watch waits for the world in these lines).
    #[test]
    fn vodka_meter_lines_parse() {
        let g = grammar();
        let iv = "times between presents over 258 frames: shortest 1.5 ms, median 16.7, 95th percentile 16.9, 99th 63.1, longest 671.1; change from one to the next: median 0.1 ms, 95th percentile 6.6, largest 658.7; total interval 5538579 us";
        assert!(g.iv.is_match(iv));
        assert!(g.iv.is_match(iv.split("; total").next().unwrap()));
        assert!(!g.iv.is_match(&format!("{iv} x")));
        let fps = "47.6 fps, 21.0 ms/frame (5.9 ms preparing: copies 0.1 ms 1.1 MB; 0.1 ms on the GPU; 0.1 ms copying back 0.0 MB), 7010 draws/frame; dropped per frame: 0 without a host pipeline (0 being made), 0 indirect executions";
        let c = g.fps.captures(fps).expect("VODKA fps line");
        assert_eq!((&c[9], c.get(13)), ("7010", None));
        let larp = format!("{fps}; the card about 93% busy");
        let c = g.fps.captures(&larp).expect("larp fps line");
        assert_eq!(&c[13], "93");
        assert!(g.fps.is_match(&format!("{fps}; the card's busy share unknown (no card clock)")));
        assert!(!g.fps.is_match(&format!("{fps}; something else")));
    }
}
