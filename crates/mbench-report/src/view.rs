// SPDX-License-Identifier: GPL-3.0-or-later
//! What the HTML shows, as plain values, built from a run (live or imported)
//! or a decoded share code; then laid out with the typed builder. Every
//! string here is rendered through `Text` (escaped). Tests reach every string
//! through [`View::strings_mut`] to inject a sentinel (SEC-F6).

use crate::evaluate::Series;
use crate::html::{el, num, text, Attr, Node};
use crate::run::{Arm, FgConf, Limitation, RunDoc, RunDoc2, SetupEffective};
use crate::share::{EvidencePresence, ShareCode, ShareDoc, ShareDoc2, ShareKey};
use mbench_core::run2::{HwDetail, Opt, Origin, ATTESTATION_TEXT, THREAT_MODEL_TEXT};
use mbench_stats::{Claim, Code, Finite, Reason, Sev, Verdict};

/// SECV17-1: printed on every view of a `mbench-run/1` document.
pub const LEGACY_V1_LABEL: &str = "legacy v1 import";
/// SECV17-3: printed on every view of an `LB1.` code.
pub const LEGACY_SHARE_LABEL: &str = "legacy share code (no tier, runtime or hook)";
/// The row label of the v1 exe hash (kept for legacy v1 views only).
const V1_EXE_ROW: &str = "larp.exe SHA-256";

#[derive(Debug, Clone)]
pub struct ReasonView {
    pub sev: Sev,
    pub code: String,
}

#[derive(Debug, Clone)]
pub struct ArmView {
    pub arm: String,
    pub arm_b: bool,
    pub gm: Finite,
    pub ci: Option<(Finite, Finite)>,
    pub n: u32,
    pub cv_pct: Option<Finite>,
    /// FG configured on/unknown with displayed fps unmeasured: shown greyed, never compared.
    pub greyed: bool,
    /// PresentMon displayed fps over the whole capture (V1-1F.0).
    pub displayed: Option<Finite>,
}

#[derive(Debug, Clone)]
pub struct LaunchRow {
    pub launch: String,
    pub arm: String,
    pub rfps: Option<Finite>,
    pub coverage: Finite,
    pub median: Option<Finite>,
    pub excluded_in_break: u32,
}

#[derive(Debug, Clone)]
pub struct SeriesView {
    pub launch: String,
    pub arm_b: bool,
    pub points: Vec<(Finite, Finite)>,
}

#[derive(Debug, Clone)]
pub struct SceneView {
    pub sid: String,
    pub class: String,
    pub range: Option<(Finite, Finite)>,
    pub verdict: Verdict,
    pub verdict_label: String,
    pub gates: Vec<ReasonView>,
    pub capped: bool,
    pub excluded_in_break: Option<u32>,
    pub arms: Vec<ArmView>,
    pub per_launch: Vec<LaunchRow>,
    pub series: Vec<SeriesView>,
}

#[derive(Debug, Clone)]
pub struct CmpView {
    pub scene: String,
    pub effect: Option<Finite>,
    pub ci: Option<(Finite, Finite)>,
    pub mde: Option<Finite>,
    pub df: i64,
    pub claim: Claim,
}

#[derive(Debug, Clone)]
pub enum SetupVal {
    Text(String),
    Num(Finite, usize),
}

#[derive(Debug, Clone)]
pub struct View {
    pub imported: bool,
    /// Fixed notes shown under the banner (the legacy labels).
    pub notes: Vec<String>,
    pub verdict: Verdict,
    pub verdict_label: String,
    pub reasons: Vec<ReasonView>,
    pub limitations: Vec<String>,
    /// Largest realised MDE over the comparisons, if any.
    pub mde: Option<Finite>,
    /// `Some((n, of))`, `None` = not checked; never shown for imports.
    pub files: Option<(u32, u32)>,
    pub scenes: Vec<SceneView>,
    pub comparisons: Vec<CmpView>,
    pub setup: Vec<(String, SetupVal)>,
    pub share: Option<ShareCode>,
    pub share_note: Option<String>,
    /// The JSON data block (run.json, or the decoded share JSON).
    pub json_data: String,
}

fn sev_label(s: Sev) -> &'static str {
    match s {
        Sev::H => "invalidates (H)",
        Sev::S => "inconclusive (S)",
        Sev::P => "partial (P)",
        Sev::I => "info (I)",
    }
}

fn verdict_str(v: Verdict) -> &'static str {
    match v {
        Verdict::Invalid => "INVALID",
        Verdict::Inconclusive => "INCONCLUSIVE",
        Verdict::Partial => "PARTIAL",
        Verdict::Certified => "CERTIFIED",
    }
}

fn verdict_class(v: Verdict) -> &'static str {
    match v {
        Verdict::Invalid => "banner v-invalid",
        Verdict::Inconclusive => "banner v-inconclusive",
        Verdict::Partial => "banner v-partial",
        Verdict::Certified => "banner v-certified",
    }
}

fn arm_str(a: Arm) -> &'static str {
    match a {
        Arm::A => "A",
        Arm::B => "B",
    }
}

pub fn limitation_text(l: Limitation) -> &'static str {
    match l {
        Limitation::MeterWindowsOnly => "Rendered fps comes from larp's own ~5 s meter windows (Tier 0), not from per-frame data.",
        Limitation::DisplayedNotMeasured => "Displayed fps (what reaches the screen, including generated frames) is not measured for every arm: it needs a counting PresentMon capture of every measured launch of the arm.",
        Limitation::IntervalsProvisional => "Every interval is provisional: this PC has no A/A calibration run yet.",
        Limitation::Report01Unavailable => "report-0.1 export: not available until per-frame data (S5).",
        Limitation::FilesNotChecked => "No package or game file hashes were checked in this run.",
        Limitation::SetupNotGiven => "No mbench detect output was given, so the setup is unknown.",
        Limitation::ShareTooLarge => "This result is too large for a share code (over 4096 characters).",
        Limitation::DisplayedWholeCapture => "Displayed fps comes from PresentMon over each launch's capture window (whole capture), not per scene.",
    }
}

fn reasons(v: &[Reason]) -> Vec<ReasonView> {
    v.iter().map(|r| ReasonView { sev: r.sev, code: r.code.as_str().to_string() }).collect()
}

fn f(v: f64) -> Option<Finite> {
    Finite::new(v)
}

fn setup_rows(s: &SetupEffective, out: &mut Vec<(String, SetupVal)>) {
    let mut t = |k: &str, v: Option<String>| out.push((k.to_string(), SetupVal::Text(v.unwrap_or_else(|| "-".into()))));
    let p = &s.package;
    t("larp version", p.version.as_ref().map(|x| x.to_string()));
    t("channel", p.channel.as_ref().map(|x| x.to_string()));
    t("branch", p.branch.as_ref().map(|x| x.to_string()));
    t("commit", p.commit.as_ref().map(|x| x.to_string()));
    t("larp.exe SHA-256", p.exe_sha256.as_ref().map(|x| x.to_string()));
    t("game version", s.game.version.as_ref().map(|x| x.to_string()));
    t("game exe", s.game.exe.map(|e| serde_json::to_string(&e).unwrap_or_default().trim_matches('"').to_string()));
    t("OptiScaler", Some(if s.optiscaler.present { "present".into() } else { "absent".into() }));
    t("OptiScaler version", s.optiscaler.version.as_ref().map(|x| x.to_string()));
    for kv in &s.optiscaler.ini {
        out.push((format!("OptiScaler.ini [{}] {}", kv.section, kv.key), SetupVal::Text(kv.value.to_string())));
    }
    let mut t = |k: &str, v: Option<String>| out.push((k.to_string(), SetupVal::Text(v.unwrap_or_else(|| "-".into()))));
    t("frame rate cap (play.log)", s.log_frame_rate.map(|r| r.to_string()));
    t("frame rate (options.ini)", s.options_frame_rate.as_ref().map(|x| x.to_string()));
    t("detect flags", Some(if s.flags.is_empty() { "none".into() } else { s.flags.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(", ") }));
}

/// A closed enum's wire name (fixed strings only).
fn enum_str<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap_or_default().trim_matches('"').to_string()
}

fn opt_enum<T: serde::Serialize>(v: &Opt<T>) -> String {
    v.as_option().map_or("-".into(), enum_str)
}

/// The comparability key of an LB2 code as setup rows.
fn key_rows(k: &ShareKey) -> Vec<(String, SetupVal)> {
    vec![
        ("origin".into(), SetupVal::Text(enum_str(&k.origin))),
        ("attestation".into(), SetupVal::Text(ATTESTATION_TEXT.into())),
        ("tier".into(), SetupVal::Text(enum_str(&k.tier))),
        ("runtime profile".into(), SetupVal::Text(match (k.runtime_profile_id.as_option(), k.runtime_profile_version.as_option()) {
            (Some(id), Some(ver)) => format!("{id} version {ver}"),
            _ => "-".into(),
        })),
        ("launch mode".into(), SetupVal::Text(opt_enum(&k.launch_mode))),
        ("hook".into(), SetupVal::Text(opt_enum(&k.hook_backend))),
        ("GPU vendor (adapter)".into(), SetupVal::Text(opt_enum(&k.real_vendor))),
        ("GPU vendor spoofed".into(), SetupVal::Text(opt_enum(&k.spoofed))),
        ("evidence".into(), SetupVal::Text(if k.evidence == EvidencePresence::Present { "present".into() } else { "absent".into() })),
    ]
}

impl View {
    /// A live run (`imported = false`) or an imported run.json (`true`).
    pub fn from_run(r: &RunDoc, series: &[Vec<Series>], json_data: String, share: Option<ShareCode>, imported: bool) -> View {
        let mut setup = Vec::new();
        if let Some(m) = &r.machine {
            if let Some(g) = &m.gpu {
                setup.push(("GPU".into(), SetupVal::Text(g.name.as_ref().map_or("-".into(), |n| n.to_string()))));
                setup.push(("GPU vendor id".into(), SetupVal::Text(format!("0x{:04x}", g.vendor_id))));
                if let Some(gb) = f(g.dedicated_vram_mb as f64 / 1024.0) {
                    setup.push(("GPU memory (GB)".into(), SetupVal::Num(gb, 1)));
                }
                setup.push(("GPU driver".into(), SetupVal::Text(g.umd_driver_version.as_ref().map_or("-".into(), |v| v.to_string()))));
            }
            setup.push(("CPU".into(), SetupVal::Text(m.cpu.as_ref().map_or("-".into(), |c| c.to_string()))));
            if let Some(gb) = m.ram_mb.and_then(|r| f(r as f64 / 1024.0)) {
                setup.push(("RAM (GB)".into(), SetupVal::Num(gb, 1)));
            }
            setup.push(("OS build".into(), SetupVal::Text(m.os_build.as_ref().map_or("-".into(), |v| v.to_string()))));
        }
        if let Some(s) = &r.setup_effective {
            setup_rows(s, &mut setup);
        }
        let scenes = r
            .scenes
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let fg_off = |a: Arm| s.fg.iter().find(|x| x.arm == a).is_some_and(|x| x.configured == FgConf::Off);
                SceneView {
                    sid: s.sid.as_str().to_string(),
                    class: serde_json::to_string(&s.class).unwrap_or_default().trim_matches('"').to_string(),
                    range: s.range.as_ref().and_then(|r| Some((f(r.t_start_ms as f64 / 1000.0)?, f(r.t_end_ms as f64 / 1000.0)?))),
                    verdict: s.verdict,
                    verdict_label: verdict_str(s.verdict).to_string(),
                    gates: reasons(&s.gates),
                    capped: s.gates.iter().any(|g| g.code == Code::Capped),
                    excluded_in_break: Some(s.excluded_in_break),
                    arms: s
                        .rfps
                        .iter()
                        .map(|a| ArmView { arm: arm_str(a.arm).into(), arm_b: a.arm == Arm::B, gm: a.gm, ci: a.ci95.map(|[l, h]| (l, h)), n: a.n, cv_pct: a.cv_pct, greyed: !fg_off(a.arm), displayed: r.arms.iter().find(|x| x.arm == a.arm).and_then(|x| x.displayed_fps) })
                        .collect(),
                    per_launch: s
                        .per_launch
                        .iter()
                        .map(|p| LaunchRow { launch: p.launch.to_string(), arm: arm_str(p.arm).into(), rfps: p.rfps, coverage: p.coverage, median: p.median_window_fps, excluded_in_break: p.excluded_in_break })
                        .collect(),
                    series: series
                        .get(i)
                        .map(|v| {
                            v.iter()
                                .map(|x| SeriesView { launch: x.launch.clone(), arm_b: x.arm == Arm::B, points: x.points.iter().filter_map(|&(t, y)| Some((f(t)?, f(y)?))).collect() })
                                .collect()
                        })
                        .unwrap_or_default(),
                }
            })
            .collect();
        let comparisons: Vec<CmpView> = r
            .comparisons
            .iter()
            .map(|c| CmpView { scene: c.scene.as_str().to_string(), effect: c.effect_pct, ci: c.ci95_pct.map(|[l, h]| (l, h)), mde: c.mde_pct, df: c.df, claim: c.claim })
            .collect();
        let mut limitations: Vec<String> = r.limitations.iter().map(|l| limitation_text(*l).to_string()).collect();
        if share.is_none() && !imported && !r.limitations.contains(&Limitation::ShareTooLarge) {
            limitations.push(limitation_text(Limitation::ShareTooLarge).to_string());
        }
        View {
            imported,
            notes: Vec::new(),
            verdict: r.verdict,
            verdict_label: verdict_str(r.verdict).to_string(),
            reasons: reasons(&r.reasons),
            limitations,
            mde: comparisons.iter().filter_map(|c| c.mde).fold(None, |a: Option<Finite>, b| Some(a.map_or(b, |a| if b.get() > a.get() { b } else { a }))),
            files: r.files_verified_unchanged.as_ref().map(|x| (x.n, x.of)),
            scenes,
            comparisons,
            setup,
            share,
            share_note: None,
            json_data,
        }
    }

    /// A v2 run (live or imported). The body is the shared v1-shaped view;
    /// the V1-7 header blocks are added as setup rows (closed enums and
    /// validated newtypes only), and the attestation is the fixed text.
    pub fn from_run2(d: &RunDoc2, series: &[Vec<Series>], json_data: String, share: Option<ShareCode>, imported: bool) -> View {
        let mut v = View::from_run(&d.body(), series, json_data, share, imported);
        v.setup.retain(|(k, _)| k != V1_EXE_ROW);
        let rt = &d.runtime;
        let mut rows: Vec<(String, SetupVal)> = vec![
            ("origin".into(), SetupVal::Text(enum_str(&d.origin))),
            ("attestation".into(), SetupVal::Text(ATTESTATION_TEXT.into())),
            ("runtime".into(), SetupVal::Text(rt.id.to_string())),
            ("runtime profile".into(), SetupVal::Text(match (rt.profile_id.as_option(), rt.profile_version.as_option()) {
                (Some(id), Some(ver)) => format!("{id} version {ver}"),
                _ => "-".into(),
            })),
            ("runtime profile state".into(), SetupVal::Text(enum_str(&rt.profile_state))),
            ("runtime exe SHA-256".into(), SetupVal::Text(rt.exe_sha256.as_option().map_or("-".into(), |h| h.to_string()))),
            ("launch mode".into(), SetupVal::Text(d.launcher.as_option().map_or("-".into(), |l| enum_str(&l.mode)))),
            ("hook".into(), SetupVal::Text(d.hook.as_option().map_or("-".into(), |h| enum_str(&h.backend)))),
            ("GPU vendor (adapter)".into(), SetupVal::Text(opt_enum(&d.gpu.real_vendor))),
            ("GPU vendor spoofed".into(), SetupVal::Text(opt_enum(&d.gpu.spoofed))),
            ("hardware detail".into(), SetupVal::Text(enum_str(&d.hardware_detail))),
        ];
        match d.evidence_ref.as_option() {
            Some(r) => {
                rows.push(("evidence.json SHA-256".into(), SetupVal::Text(r.file_sha256.to_string())));
                rows.push(("evidence check".into(), SetupVal::Text(THREAT_MODEL_TEXT.into())));
            }
            None => rows.push(("evidence.json SHA-256".into(), SetupVal::Text("none".into()))),
        }
        rows.append(&mut v.setup);
        v.setup = rows;
        if d.origin == Origin::LegacyV1 {
            v.notes.push(LEGACY_V1_LABEL.into());
        }
        v
    }

    /// An imported `mbench-run/1` document, rendered exactly as before V1-7a
    /// plus the legacy label; no share code is made from it.
    pub fn from_legacy_v1(r: &RunDoc, json_data: String) -> View {
        let mut v = View::from_run(r, &[], json_data, None, true);
        v.notes.push(LEGACY_V1_LABEL.into());
        v.share_note = Some("No share code is made from a legacy v1 document.".into());
        v
    }

    /// An imported `LB1.` code (legacy, data only).
    pub fn from_share_legacy(d: &ShareDoc, code: ShareCode, json_data: String) -> View {
        let mut v = View::from_share(d, code, json_data);
        v.notes.push(LEGACY_SHARE_LABEL.into());
        v
    }

    /// An imported `LB2.` code (data only).
    pub fn from_share2(d: &ShareDoc2, code: ShareCode, json_data: String) -> View {
        let v1 = ShareDoc { schema: d.schema.clone(), verdict: d.verdict, reasons: d.reasons.clone(), scenes: d.scenes.clone(), comparisons: d.comparisons.clone(), setup: Default::default() };
        let mut v = View::from_share(&v1, code, json_data);
        let s = &d.setup;
        let gb = match s.hardware_detail {
            HwDetail::CoarseGb => " (GB, coarse bucket)",
            _ => " (GB)",
        };
        let mut rows = key_rows(&d.key);
        if let Opt::Present(id) = s.gpu_vendor_id {
            rows.push(("GPU vendor id".into(), SetupVal::Text(format!("0x{id:04x}"))));
        }
        if let Some(g) = s.vram_gb.as_option().and_then(|g| f(f64::from(*g))) {
            rows.push((format!("GPU memory{gb}"), SetupVal::Num(g, 0)));
        }
        if let Some(g) = s.ram_gb.as_option().and_then(|g| f(f64::from(*g))) {
            rows.push((format!("RAM{gb}"), SetupVal::Num(g, 0)));
        }
        if let Opt::Present(r) = s.frame_rate {
            rows.push(("frame rate cap (play.log)".into(), SetupVal::Text(r.to_string())));
        }
        if let Opt::Present(e) = s.game_exe {
            rows.push(("game exe".into(), SetupVal::Text(enum_str(&e))));
        }
        if let Opt::Present(o) = s.optiscaler {
            rows.push(("OptiScaler".into(), SetupVal::Text(if o { "present".into() } else { "absent".into() })));
        }
        if let Some(h) = d.evidence_sha256.as_option() {
            rows.push(("evidence.json SHA-256".into(), SetupVal::Text(h.to_string())));
            rows.push(("evidence check".into(), SetupVal::Text(THREAT_MODEL_TEXT.into())));
        }
        v.setup = rows;
        if d.key.origin == Origin::LegacyV1 {
            v.notes.push(LEGACY_V1_LABEL.into());
        }
        v
    }

    /// An imported share code (data only).
    fn from_share(d: &ShareDoc, code: ShareCode, json_data: String) -> View {
        let mut setup = Vec::new();
        let s = &d.setup;
        if let Some(v) = s.gpu_vendor_id {
            setup.push(("GPU vendor id".into(), SetupVal::Text(format!("0x{v:04x}"))));
        }
        if let Some(gb) = s.vram_mb.and_then(|m| f(m as f64 / 1024.0)) {
            setup.push(("GPU memory (GB)".into(), SetupVal::Num(gb, 1)));
        }
        if let Some(gb) = s.ram_mb.and_then(|m| f(m as f64 / 1024.0)) {
            setup.push(("RAM (GB)".into(), SetupVal::Num(gb, 1)));
        }
        if let Some(r) = s.frame_rate {
            setup.push(("frame rate cap (play.log)".into(), SetupVal::Text(r.to_string())));
        }
        if let Some(e) = s.game_exe {
            setup.push(("game exe".into(), SetupVal::Text(serde_json::to_string(&e).unwrap_or_default().trim_matches('"').to_string())));
        }
        if let Some(o) = s.optiscaler {
            setup.push(("OptiScaler".into(), SetupVal::Text(if o { "present".into() } else { "absent".into() })));
        }
        let comparisons: Vec<CmpView> =
            d.comparisons.iter().map(|c| CmpView { scene: c.scene.as_str().to_string(), effect: c.effect_pct, ci: c.ci95_pct.map(|[l, h]| (l, h)), mde: c.mde_pct, df: c.df, claim: c.claim }).collect();
        View {
            imported: true,
            notes: Vec::new(),
            verdict: d.verdict,
            verdict_label: verdict_str(d.verdict).to_string(),
            reasons: reasons(&d.reasons),
            limitations: vec![limitation_text(Limitation::MeterWindowsOnly).into(), limitation_text(Limitation::DisplayedNotMeasured).into(), limitation_text(Limitation::IntervalsProvisional).into()],
            mde: comparisons.iter().filter_map(|c| c.mde).fold(None, |a: Option<Finite>, b| Some(a.map_or(b, |a| if b.get() > a.get() { b } else { a }))),
            files: None,
            scenes: d
                .scenes
                .iter()
                .map(|sc| SceneView {
                    sid: sc.sid.as_str().to_string(),
                    class: "-".into(),
                    range: None,
                    verdict: d.verdict,
                    verdict_label: verdict_str(d.verdict).to_string(),
                    gates: Vec::new(),
                    capped: d.reasons.iter().any(|g| g.code == Code::Capped),
                    excluded_in_break: None,
                    arms: sc.rfps.iter().map(|a| ArmView { arm: arm_str(a.arm).into(), arm_b: a.arm == Arm::B, gm: a.gm, ci: a.ci95.map(|[l, h]| (l, h)), n: a.n, cv_pct: None, greyed: false, displayed: None }).collect(),
                    per_launch: Vec::new(),
                    series: Vec::new(),
                })
                .collect(),
            comparisons,
            setup,
            share: Some(code),
            share_note: None,
            json_data,
        }
    }

    /// Every string field (test hook for the sentinel injection, SEC-F6).
    pub fn strings_mut(&mut self) -> Vec<&mut String> {
        let mut v: Vec<&mut String> = vec![&mut self.verdict_label, &mut self.json_data];
        v.extend(self.reasons.iter_mut().map(|r| &mut r.code));
        v.extend(self.limitations.iter_mut());
        v.extend(self.notes.iter_mut());
        for (k, val) in self.setup.iter_mut() {
            v.push(k);
            if let SetupVal::Text(t) = val {
                v.push(t);
            }
        }
        if let Some(n) = self.share_note.as_mut() {
            v.push(n);
        }
        for c in self.comparisons.iter_mut() {
            v.push(&mut c.scene);
        }
        for s in self.scenes.iter_mut() {
            v.push(&mut s.sid);
            v.push(&mut s.class);
            v.push(&mut s.verdict_label);
            v.extend(s.gates.iter_mut().map(|g| &mut g.code));
            v.extend(s.arms.iter_mut().map(|a| &mut a.arm));
            for p in s.per_launch.iter_mut() {
                v.push(&mut p.launch);
                v.push(&mut p.arm);
            }
            v.extend(s.series.iter_mut().map(|x| &mut x.launch));
        }
        v
    }

    /// Lay out the page body.
    pub fn body(&self) -> Vec<Node> {
        let s = |x: &'static str| Attr::Static(x);
        let mut b = Vec::new();
        b.push(el("h1", vec![], vec![text("Medusa Bench report")]));
        if self.imported {
            b.push(el("p", vec![("class", s("banner imported"))], vec![text("Imported: not measured on this PC; values unverified")]));
        }
        for n in &self.notes {
            b.push(el("p", vec![("class", s("banner imported"))], vec![text(n.clone())]));
        }
        // Verdict banner with the top 3 reasons.
        let mut banner = vec![el(
            "p",
            vec![],
            vec![text(if self.imported { "Claimed verdict: " } else { "Verdict: " }), el("strong", vec![], vec![text(self.verdict_label.clone())])],
        )];
        if !self.reasons.is_empty() {
            banner.push(el("ol", vec![], self.reasons.iter().take(3).map(|r| el("li", vec![], vec![text(r.code.clone()), text(" - "), text(sev_label(r.sev))])).collect()));
        }
        b.push(el("section", vec![("class", s(verdict_class(self.verdict)))], banner));

        // Rendered vs displayed.
        b.push(el("h2", vec![], vec![text("Rendered and displayed fps")]));
        let mut rows = vec![el(
            "tr",
            vec![],
            ["Scene", "Arm", "Rendered fps (geometric mean)", "95% CI (provisional)", "Launches", "Displayed fps"].iter().map(|h| el("th", vec![], vec![text(*h)])).collect(),
        )];
        for sc in &self.scenes {
            for a in &sc.arms {
                let mut gm = Vec::new();
                if sc.capped {
                    gm.push(text("\u{2265} "));
                }
                gm.push(num(a.gm, 2));
                let cell = |kids: Vec<Node>| if a.greyed { el("td", vec![("class", s("greyed"))], kids) } else { el("td", vec![], kids) };
                rows.push(el(
                    "tr",
                    vec![],
                    vec![
                        el("td", vec![], vec![text(sc.sid.clone())]),
                        el("td", vec![], vec![text(a.arm.clone())]),
                        cell(gm),
                        cell(match a.ci {
                            Some((lo, hi)) => vec![num(lo, 2), text(" to "), num(hi, 2)],
                            None => vec![text("none")],
                        }),
                        el("td", vec![], vec![num(Finite::new(f64::from(a.n)).expect("finite"), 0)]),
                        el("td", vec![], match a.displayed {
                            Some(d) => vec![num(d, 2), text(" (whole capture)")],
                            None => vec![text("not measured")],
                        }),
                    ],
                ));
            }
        }
        b.push(el("table", vec![], rows));
        if self.scenes.iter().any(|sc| sc.arms.iter().any(|a| a.greyed)) {
            b.push(el("p", vec![("class", s("muted"))], vec![text("Greyed numbers: frame generation is configured on or unknown, so the rendered number is never compared.")]));
        }
        b.push(el(
            "p",
            vec![],
            match self.mde {
                Some(m) => vec![text("Differences below "), num(m, 2), text("% cannot be detected with this run.")],
                None => vec![text("Not enough launches to estimate a detectable difference.")],
            },
        ));

        // Charts.
        for sc in &self.scenes {
            b.push(el("h2", vec![], vec![text("Scene "), text(sc.sid.clone())]));
            b.push(bars(sc));
            if !sc.series.is_empty() {
                b.push(time_graph(sc));
            }
            let mut info = vec![text("Class "), text(sc.class.clone()), text(". Scene verdict: "), text(sc.verdict_label.clone()), text(".")];
            if let Some((lo, hi)) = sc.range {
                info.extend([text(" Log time "), num(lo, 1), text(" s to "), num(hi, 1), text(" s.")]);
            } else if !self.imported {
                info.push(text(" Whole log: first to last in-world window."));
            }
            b.push(el("p", vec![], info));
            if let Some(x) = sc.excluded_in_break {
                b.push(el(
                    "p",
                    vec![],
                    vec![
                        text("Scene statistics use in-world windows outside reported scene breaks; "),
                        num(Finite::new(f64::from(x)).expect("finite"), 0),
                        text(" in-world windows inside a break were left out."),
                    ],
                ));
            }
            if !sc.gates.is_empty() {
                b.push(el("ul", vec![], sc.gates.iter().map(|g| el("li", vec![], vec![text(g.code.clone()), text(" - "), text(sev_label(g.sev))])).collect()));
            }
            if !sc.per_launch.is_empty() {
                let mut rows = vec![el(
                    "tr",
                    vec![],
                    ["Launch", "Arm", "Rendered fps", "Coverage", "Median window fps", "Windows left out (break)"].iter().map(|h| el("th", vec![], vec![text(*h)])).collect(),
                )];
                for p in &sc.per_launch {
                    rows.push(el(
                        "tr",
                        vec![],
                        vec![
                            el("td", vec![], vec![text(p.launch.clone())]),
                            el("td", vec![], vec![text(p.arm.clone())]),
                            el("td", vec![], vec![p.rfps.map_or(text("none"), |v| num(v, 2))]),
                            el("td", vec![], vec![num(p.coverage, 3)]),
                            el("td", vec![], vec![p.median.map_or(text("none"), |v| num(v, 1))]),
                            el("td", vec![], vec![num(Finite::new(f64::from(p.excluded_in_break)).expect("finite"), 0)]),
                        ],
                    ));
                }
                b.push(el("table", vec![], rows));
            }
        }

        // Comparisons.
        if !self.comparisons.is_empty() {
            b.push(el("h2", vec![], vec![text("A/B comparison (B against A)")]));
            let mut rows = vec![el("tr", vec![], ["Scene", "Effect", "95% CI (provisional)", "Detectable (MDE)", "df", "Result"].iter().map(|h| el("th", vec![], vec![text(*h)])).collect())];
            for c in &self.comparisons {
                let pct = |v: Option<Finite>| v.map_or(vec![text("none")], |v| vec![num(v, 2), text("%")]);
                let claim = match c.claim {
                    Claim::BFaster => vec![text("B faster")],
                    Claim::BSlower => vec![text("B slower")],
                    Claim::NoDifference => {
                        let m = c.mde.map_or(2.0, |m| m.get().max(2.0));
                        vec![text("No difference larger than "), num(Finite::new(m).expect("finite"), 2), text("% could be detected")]
                    }
                    Claim::NotCompared => vec![text("Not compared (see the reasons)")],
                };
                rows.push(el(
                    "tr",
                    vec![],
                    vec![
                        el("td", vec![], vec![text(c.scene.clone())]),
                        el("td", vec![], pct(c.effect)),
                        el("td", vec![], c.ci.map_or(vec![text("none")], |(l, h)| vec![num(l, 2), text("% to "), num(h, 2), text("%")])),
                        el("td", vec![], pct(c.mde)),
                        el("td", vec![], vec![num(Finite::new(c.df as f64).expect("finite"), 0)]),
                        el("td", vec![], claim),
                    ],
                ));
            }
            b.push(el("table", vec![], rows));
        }

        // All reasons.
        if !self.reasons.is_empty() {
            b.push(el("h2", vec![], vec![text("All reasons")]));
            b.push(el("ul", vec![], self.reasons.iter().map(|r| el("li", vec![], vec![text(r.code.clone()), text(" - "), text(sev_label(r.sev))])).collect()));
        }

        // Limitations (always visible).
        b.push(el("h2", vec![], vec![text("Limitations")]));
        b.push(el("ul", vec![], self.limitations.iter().map(|l| el("li", vec![], vec![text(l.clone())])).collect()));

        // Your files (never for imports).
        if !self.imported {
            b.push(el(
                "p",
                vec![],
                match self.files {
                    Some((n, of)) => vec![num(Finite::new(f64::from(n)).expect("finite"), 0), text(" of "), num(Finite::new(f64::from(of)).expect("finite"), 0), text(" of your files match recorded hashes.")],
                    None => vec![text("Your files: not checked.")],
                },
            ));
        }

        // Setup as run.
        b.push(el("h2", vec![], vec![text(if self.imported { "Setup (as claimed)" } else { "Setup as run" })]));
        if self.setup.is_empty() {
            b.push(el("p", vec![], vec![text("Not given.")]));
        } else {
            let mut kids = Vec::new();
            for (k, v) in &self.setup {
                kids.push(el("dt", vec![], vec![text(k.clone())]));
                kids.push(el(
                    "dd",
                    vec![],
                    vec![match v {
                        SetupVal::Text(t) => text(t.clone()),
                        SetupVal::Num(x, d) => num(*x, *d),
                    }],
                ));
            }
            b.push(el("dl", vec![], kids));
        }

        // Share code.
        b.push(el("h2", vec![], vec![text("Share code")]));
        match &self.share {
            Some(c) => {
                b.push(el("p", vec![], vec![el("code", vec![], vec![text(c.as_str())])]));
                b.push(el("p", vec![], vec![el("a", vec![("href", Attr::Share(c.clone()))], vec![text("Link to this result (the code stays in this page)")])]));
            }
            None => b.push(el("p", vec![], vec![text(self.share_note.clone().unwrap_or_else(|| "No share code: the result is too large.".into()))])),
        }
        b
    }
}

const W: f64 = 600.0;
const H: f64 = 220.0;
const X0: f64 = 50.0;
const Y0: f64 = 190.0;

fn fin(v: f64) -> Finite {
    Finite::new(v).unwrap_or(Finite::new(0.0).expect("finite"))
}

fn n(v: f64) -> Attr {
    Attr::Num(fin(v), 1)
}

fn svg(kids: Vec<Node>) -> Node {
    el("svg", vec![("viewBox", Attr::Static("0 0 600 220")), ("width", Attr::Static("600")), ("height", Attr::Static("220")), ("role", Attr::Static("img"))], kids)
}

/// Bars of rendered fps per arm with CI whiskers.
fn bars(sc: &SceneView) -> Node {
    let top = sc.arms.iter().map(|a| a.ci.map_or(a.gm.get(), |c| c.1.get().max(a.gm.get()))).fold(1.0, f64::max) * 1.1;
    let scale = |v: f64| Y0 - v / top * (Y0 - 20.0);
    let mut kids = vec![
        el("title", vec![], vec![text("Rendered fps per arm, scene "), text(sc.sid.clone())]),
        el("line", vec![("x1", n(X0)), ("y1", n(Y0)), ("x2", n(W - 10.0)), ("y2", n(Y0)), ("class", Attr::Static("axis"))], vec![]),
    ];
    for (i, a) in sc.arms.iter().enumerate() {
        let x = X0 + 30.0 + i as f64 * 160.0;
        let y = scale(a.gm.get());
        kids.push(el("rect", vec![("x", n(x)), ("y", n(y)), ("width", n(100.0)), ("height", n(Y0 - y)), ("class", Attr::Static(if a.arm_b { "bar-b" } else { "bar-a" }))], vec![]));
        if let Some((lo, hi)) = a.ci {
            kids.push(el("line", vec![("x1", n(x + 50.0)), ("y1", n(scale(lo.get()))), ("x2", n(x + 50.0)), ("y2", n(scale(hi.get()))), ("class", Attr::Static("whisker"))], vec![]));
        }
        kids.push(el("text", vec![("x", n(x + 50.0)), ("y", n(Y0 + 16.0)), ("text-anchor", Attr::Static("middle")), ("class", Attr::Static("label"))], vec![text("Arm "), text(a.arm.clone())]));
        kids.push(el("text", vec![("x", n(x + 50.0)), ("y", n(y - 6.0)), ("text-anchor", Attr::Static("middle")), ("class", Attr::Static("label"))], vec![num(a.gm, 1)]));
    }
    el("figure", vec![], vec![svg(kids)])
}

/// Window fps over log time, one line per launch.
fn time_graph(sc: &SceneView) -> Node {
    let all = sc.series.iter().flat_map(|s| s.points.iter());
    let (mut tmin, mut tmax, mut ymax) = (f64::MAX, f64::MIN, 1.0f64);
    for (t, y) in all {
        tmin = tmin.min(t.get());
        tmax = tmax.max(t.get());
        ymax = ymax.max(y.get());
    }
    if tmax <= tmin {
        tmax = tmin + 1.0;
    }
    ymax *= 1.1;
    let mut kids = vec![
        el("title", vec![], vec![text("Window fps over log time, scene "), text(sc.sid.clone())]),
        el("line", vec![("x1", n(X0)), ("y1", n(Y0)), ("x2", n(W - 10.0)), ("y2", n(Y0)), ("class", Attr::Static("axis"))], vec![]),
        el("line", vec![("x1", n(X0)), ("y1", n(20.0)), ("x2", n(X0)), ("y2", n(Y0)), ("class", Attr::Static("axis"))], vec![]),
        el("text", vec![("x", n(X0 - 6.0)), ("y", n(24.0)), ("text-anchor", Attr::Static("end")), ("class", Attr::Static("label"))], vec![num(fin(ymax), 0)]),
        el("text", vec![("x", n(X0)), ("y", n(H - 8.0)), ("text-anchor", Attr::Static("start")), ("class", Attr::Static("label"))], vec![num(fin(tmin), 0), text(" s")]),
        el("text", vec![("x", n(W - 10.0)), ("y", n(H - 8.0)), ("text-anchor", Attr::Static("end")), ("class", Attr::Static("label"))], vec![num(fin(tmax), 0), text(" s")]),
    ];
    for s in &sc.series {
        let pts: Vec<(Finite, Finite)> = s
            .points
            .iter()
            .map(|(t, y)| (fin(X0 + (t.get() - tmin) / (tmax - tmin) * (W - 10.0 - X0)), fin(Y0 - y.get() / ymax * (Y0 - 20.0))))
            .collect();
        kids.push(el("polyline", vec![("points", Attr::Points(pts)), ("class", Attr::Static(if s.arm_b { "line-b" } else { "line-a" }))], vec![el("title", vec![], vec![text("Launch "), text(s.launch.clone())])]));
    }
    el("figure", vec![], vec![svg(kids)])
}
