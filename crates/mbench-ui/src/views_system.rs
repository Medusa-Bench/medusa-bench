// SPDX-License-Identifier: GPL-3.0-or-later
//! System destination (P2b): This PC (read-only hardware, recorder, benchmark
//! copy, Run with, data), Game settings (read-only ini rows, preset and
//! differences) and Logs (filters, scrollable monospace log, crash strip and
//! diagnostics actions).

use super::components::*;
use super::views_start::is_tool_error_code;
use super::*;
use crate::errors;
use crate::gfx::Font;
use crate::kit::{self, BadgeKind, BannerKind, ButtonKind, ButtonSize, Ui};
use crate::runtime_pick::Source;
use crate::setup_status::PresentmonStatus;
use crate::shell::{Layout, SystemTab};
use crate::theme as th;
use crate::theme::Rc;
use crate::weblink::{self, Link};
use std::path::Path;

type ProblemLine = (String, Font, u32);

const SYS_SUB: &str = "Read automatically from this PC. Nothing is sent anywhere.";

struct SysRow {
    label: String,
    value: String,
    chip: Option<(String, BadgeKind)>,
    dot: Option<u32>,
    tip: String,
}

fn gpu_dot(name: &str) -> u32 {
    let l = name.to_ascii_lowercase();
    if l.contains("nvidia") || l.contains("geforce") || l.contains("rtx") || l.contains("gtx") {
        th::OK
    } else if l.contains("amd") || l.contains("radeon") {
        th::BAD
    } else if l.contains("intel") || l.contains("arc") {
        th::ACCENT
    } else {
        th::FAINT
    }
}

fn gb_text(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
}

fn pm_chip(status: PresentmonStatus) -> (String, BadgeKind) {
    match status {
        PresentmonStatus::Ok => ("OK".into(), BadgeKind::Ok),
        PresentmonStatus::Missing => ("Missing".into(), BadgeKind::Warn),
        PresentmonStatus::Wrong => ("Wrong file".into(), BadgeKind::Bad),
        PresentmonStatus::Unknown => ("Checking".into(), BadgeKind::Neutral),
    }
}

/// Source line for the Run with card; detect-only profiles and blocked runners
/// say plainly why they cannot be started, and a direct install is never
/// labelled as a runner (it is copy material for a benchmark copy).
fn runtime_src_text(rt: &mbench_detect::runtimes::RuntimeInfo, src: Source, role: crate::runtime_pick::Role) -> &'static str {
    if crate::runtime_pick::detect_only(rt) {
        return "Detected - not launchable with this launcher";
    }
    match role {
        crate::runtime_pick::Role::Blocked(n) => {
            if rt.launch == "run" || src == Source::Runner {
                n
            } else {
                "Install (a copy is made on Setup)"
            }
        }
        crate::runtime_pick::Role::Runner => "Runner, starts the game itself",
        crate::runtime_pick::Role::BenchCopy => "Benchmark copy",
    }
}

fn gs_value_text(v: &str) -> String {
    match v.to_ascii_lowercase().as_str() {
        "on" | "true" | "yes" => "On".into(),
        "off" | "false" | "no" => "Off".into(),
        "high" => "High".into(),
        "medium" => "Medium".into(),
        "low" => "Low".into(),
        "native" => "Native".into(),
        "quality" => "Quality".into(),
        "balanced" => "Balanced".into(),
        "performance" => "Performance".into(),
        _ => v.to_string(),
    }
}

impl App {
    fn system_head_h(&self, ui: &Ui, sw: i32) -> i32 {
        line_h(26) + 2 + wrap_h(ui.cv, SYS_SUB, Font::regular(13), sw) + 8 + 38 + 14
    }

    fn system_head(&self, ui: &mut Ui, x: i32, y: i32, sw: i32) -> i32 {
        ui.text_left(Rc::new(x, y, sw, line_h(26)), "System", Font::semibold(26), th::FG_TITLE);
        let mut yy = y + line_h(26) + 2;
        let sh = wrap_h(ui.cv, SYS_SUB, Font::regular(13), sw);
        ui.text_wrap(Rc::new(x, yy, sw, sh), SYS_SUB, Font::regular(13), th::DIM);
        yy += sh + 8;
        let labels: Vec<&str> = SystemTab::ALL.iter().map(|t| t.label()).collect();
        if let Some(i) = ui.tabs(kit::id_of("system-tabs"), Rc::new(x, yy, sw.min(420), 38), &labels, self.system_tab.index(), true) {
            self.queue(Act::SystemTab(SystemTab::ALL[i]));
        }
        yy + 38 + 14
    }

    // ----------------------------------------------------------------- This PC

    fn this_pc_rows(&self) -> Vec<SysRow> {
        let mut rows: Vec<SysRow> = Vec::new();
        let home = self.host.env.user_profile.as_deref();
        match self.sys.as_ref() {
            None => rows.push(SysRow { label: "This PC".into(), value: "Reading this PC...".into(), chip: None, dot: None, tip: String::new() }),
            Some(g) => {
                if let Some(primary) = g.gpus.iter().max_by_key(|x| (!x.integrated(), x.vram_mb)) {
                    let name = primary.name.clone();
                    let value = format!("{}, {}, driver {}", primary.name, pages::vram_text(primary.vram_mb), primary.driver);
                    rows.push(SysRow { label: "Graphics".into(), value, chip: Some(("OK".into(), BadgeKind::Ok)), dot: Some(gpu_dot(&name)), tip: "The graphics card the benchmark records for this PC.".into() });
                    for other in g.gpus.iter().filter(|x| !std::ptr::eq(*x, primary)) {
                        let integ = other.integrated();
                        let value = if integ { format!("{} (integrated)", other.name) } else { format!("{}, {}", other.name, pages::vram_text(other.vram_mb)) };
                        rows.push(SysRow { label: "Other device".into(), value, chip: Some(("Other".into(), BadgeKind::Neutral)), dot: Some(gpu_dot(&other.name)), tip: String::new() });
                    }
                }
                let mem = g.ram_mb.map(|mb| format!("{} memory", pages::vram_text(mb))).unwrap_or_else(|| "memory unknown".into());
                rows.push(SysRow { label: "Processor".into(), value: format!("{} - {}", g.cpu, mem), chip: Some(("OK".into(), BadgeKind::Ok)), dot: None, tip: String::new() });
                rows.push(SysRow { label: "Windows".into(), value: g.os.clone(), chip: Some(("OK".into(), BadgeKind::Ok)), dot: None, tip: String::new() });
                let (text, chip) = match g.free_bytes {
                    None => ("Free disk space could not be read.".to_string(), ("Unknown".into(), BadgeKind::Neutral)),
                    Some(b) => {
                        let min = mbench_detect::preflight::MIN_FREE_BYTES;
                        let warn = mbench_detect::preflight::WARN_FREE_BYTES;
                        let (c, k) = if b < min { (format!("Not enough space: at least {} is needed to start a run.", gb_text(min)), ("Refused".into(), BadgeKind::Bad)) } else if b < warn { (format!("Low space: under {}", gb_text(warn)), ("Low".into(), BadgeKind::Warn)) } else { (String::new(), ("OK".into(), BadgeKind::Ok)) };
                        let extra = if c.is_empty() { format!("A run needs about {}; under {} warns.", gb_text(min), gb_text(warn)) } else { c };
                        (format!("{} free for results. {}", gb_text(b), extra), k)
                    }
                };
                rows.push(SysRow { label: "Disk space".into(), value: text, chip: Some(chip), dot: None, tip: "Free space on the drive that holds the results folder.".into() });
            }
        }
        let pms = self.pm_status();
        rows.push(SysRow { label: "Frame-time recorder".into(), value: format!("PresentMon 2.6.1: {}", self.pm_reason()), chip: Some(pm_chip(pms)), dot: None, tip: "PresentMon records frame times for 1% lows and stutters.".into() });
        let st = &self.sst.benchmark_copy;
        let (cl, ck) = match st.status {
            CopyStatus::Ready => ("Ready", BadgeKind::Ok),
            CopyStatus::NotMarked | CopyStatus::Missing => ("To do", BadgeKind::Warn),
        };
        let copy_val = match (&st.path, st.status) {
            (Some(p), CopyStatus::Ready) => format!("{} - ready to use.", pages::friendly_path(p, home)),
            (Some(p), _) => format!("{} - {}", pages::friendly_path(p, home), st.reason),
            (None, _) => st.reason.clone(),
        };
        rows.push(SysRow { label: "Benchmark copy".into(), value: copy_val, chip: Some((cl.into(), ck)), dot: None, tip: String::new() });
        rows
    }

    fn sys_row_layout(&self, iw: i32) -> (i32, i32, i32) {
        let label_w = 190.min(iw / 3);
        let chip_w = 112;
        let value_x = label_w + 16;
        let value_w = (iw - value_x - chip_w - 12).max(120);
        (label_w, value_x, value_w)
    }

    fn this_pc_rows_h(&self, ui: &Ui, rows: &[SysRow], iw: i32) -> i32 {
        let (_, _, value_w) = self.sys_row_layout(iw);
        rows.iter().map(|r| wrap_h(ui.cv, &r.value, Font::regular(13), value_w).max(22) + 10).sum()
    }

    fn this_pc_card_h(&self, ui: &Ui, iw: i32) -> i32 {
        let rows = self.this_pc_rows();
        let rh = self.this_pc_rows_h(ui, &rows, iw);
        20 + 24 + 4 + rh + 10 + 36 + 20
    }

    fn paint_this_pc_card(&self, ui: &mut Ui, x: i32, y: i32, sw: i32, iw: i32) -> i32 {
        let h = self.this_pc_card_h(ui, iw);
        let rect = Rc::new(x, y, sw, h);
        card_box(ui, rect, th::SURFACE, th::LINE);
        ui.record_container(rect, "this-pc");
        let ix = x + 20;
        let mut iy = y + 20;
        ui.text_left(Rc::new(ix, iy, iw, 24), "This PC", Font::semibold(15), th::FG_TITLE);
        iy += 24 + 4;
        let rows = self.this_pc_rows();
        let (label_w, value_x, value_w) = self.sys_row_layout(iw);
        let chip_w = 112;
        for (n, r) in rows.iter().enumerate() {
            let vh = wrap_h(ui.cv, &r.value, Font::regular(13), value_w).max(22);
            if n > 0 {
                ui.cv.fill_rect(Rc::new(ix, iy - 5, iw, 1), th::LINE);
            }
            ui.text_left(Rc::new(ix, iy, label_w - 8, 22), &r.label, Font::medium(12), th::DIM);
            if let Some(dot) = r.dot {
                ui.cv.fill_round_rect(Rc::new(ix + label_w, iy + 7, 8, 8), 4.0, dot);
            }
            let vr = Rc::new(ix + value_x, iy, value_w, vh);
            if r.value == "Reading this PC..." {
                ui.text_left(vr, &r.value, Font::regular(13), th::DIM);
            } else {
                ui.text_wrap(vr, &r.value, Font::regular(13), th::FG);
            }
            if let Some((label, kind)) = &r.chip {
                let bw = badge_w(ui, label).min(chip_w - 8);
                let br = Rc::new(ix + iw - chip_w + 4, iy, bw, 22);
                ui.badge(br, label, *kind);
                if !r.tip.is_empty() {
                    ui.tip(br, r.tip.clone());
                }
            }
            iy += vh + 10;
        }
        if ui.button(kit::id_of("sys-check-again"), Rc::new(ix, iy, 130, 36), "Check again", ButtonKind::Default, ButtonSize::Md, !self.running()) {
            self.queue(Act::SysRefresh);
        }
        if ui.button(kit::id_of("sys-open-setup"), Rc::new(ix + 138, iy, 120, 36), "Open setup", ButtonKind::Ghost, ButtonSize::Md, true) {
            self.queue(Act::Nav(Dest::Setup));
        }
        y + h
    }

    fn runwith_h(&self, ui: &Ui, iw: i32) -> i32 {
        let mut h = 20 + 24 + 4;
        if let Some(rt) = self.runtime_pick.current() {
            h += 22 + 2;
            let (src, folder) = (self.rt_source(rt), pages::friendly_path(&crate::runtime_pick::root_of(&rt.exe), self.host.env.user_profile.as_deref()));
            let role = self.runtime_role(rt);
            let src_t = runtime_src_text(rt, src, role);
            h += wrap_h(ui.cv, &format!("{} - {}", src_t, folder), Font::regular(12), iw) + 4;
            if role == crate::runtime_pick::Role::Runner {
                h += wrap_h(ui.cv, "This runner starts the game itself and needs no benchmark copy.", Font::regular(12), iw) + 2;
            }
        } else {
            h += wrap_h(ui.cv, "No game install or runner is chosen yet. Pick one on the Setup page.", Font::regular(13), iw) + 4;
        }
        if matches!(self.sst.runtime.default, mbench_detect::runtimes::DefaultRuntime::Stale { .. }) {
            let t = "The saved default runtime is no longer available. Use the benchmark copy instead, or pick another row on the Setup page.";
            h += 6 + wrap_h(ui.cv, t, Font::regular(13), iw) + 8 + 32 + 8;
        }
        if !self.rt_msg.is_empty() {
            h += 4 + wrap_h(ui.cv, &self.rt_msg, Font::regular(13), iw);
        }
        let hint = "The launcher runs the game through the choice made on the benchmark page.";
        h += 8 + wrap_h(ui.cv, hint, Font::regular(12), iw) + 8 + 32;
        h + 20
    }

    fn paint_runwith_card(&self, ui: &mut Ui, x: i32, y: i32, sw: i32, iw: i32) -> i32 {
        let h = self.runwith_h(ui, iw);
        let rect = Rc::new(x, y, sw, h);
        card_box(ui, rect, th::SURFACE, th::LINE);
        ui.record_container(rect, "run-with");
        let ix = x + 20;
        let mut iy = y + 20;
        ui.text_left(Rc::new(ix, iy, iw, 24), "Run with", Font::semibold(15), th::FG_TITLE);
        iy += 24 + 4;
        if let Some(rt) = self.runtime_pick.current() {
            let name = format!("{} {}", rt.display, rt.version.as_deref().unwrap_or("(version unknown)"));
            ui.text_left(Rc::new(ix, iy, iw, 22), &name, Font::medium(13), th::FG_TITLE);
            iy += 22 + 2;
            let src = self.rt_source(rt);
            let detect = crate::runtime_pick::detect_only(rt);
            let role = self.runtime_role(rt);
            let src_t = runtime_src_text(rt, src, role);
            let folder = pages::friendly_path(&crate::runtime_pick::root_of(&rt.exe), self.host.env.user_profile.as_deref());
            let line = format!("{} - {}", src_t, folder);
            let lh = wrap_h(ui.cv, &line, Font::regular(12), iw);
            ui.text_wrap(Rc::new(ix, iy, iw, lh), &line, Font::regular(12), if detect || matches!(role, crate::runtime_pick::Role::Blocked(_)) && rt.launch == "run" { th::WARN } else { th::DIM });
            iy += lh + 4;
            if role == crate::runtime_pick::Role::Runner {
                let t = "This runner starts the game itself and needs no benchmark copy.";
                let thh = wrap_h(ui.cv, t, Font::regular(12), iw);
                ui.text_wrap(Rc::new(ix, iy, iw, thh), t, Font::regular(12), th::FAINT);
                iy += thh + 2;
            }
        } else {
            let t = "No game install or runner is chosen yet. Pick one on the Setup page.";
            let thh = wrap_h(ui.cv, t, Font::regular(13), iw);
            ui.text_wrap(Rc::new(ix, iy, iw, thh), t, Font::regular(13), th::DIM);
            iy += thh + 4;
        }
        if let mbench_detect::runtimes::DefaultRuntime::Stale { .. } = &self.sst.runtime.default {
            let t = "The saved default runtime is no longer available. Use the benchmark copy instead, or pick another row on the Setup page.";
            let thh = wrap_h(ui.cv, t, Font::regular(13), iw);
            ui.text_wrap(Rc::new(ix, iy + 6, iw, thh), t, Font::regular(13), th::WARN);
            iy += 6 + thh + 8;
            let has_copy = self.runtime_pick.items.iter().any(|r| self.rt_source(r) == Source::BenchCopy);
            if ui.button(kit::id_of("sys-use-bench-default"), Rc::new(ix, iy, 250, 32), "Use the benchmark copy instead", ButtonKind::Default, ButtonSize::Sm, has_copy && !self.running() && self._mutex.is_some()) {
                self.queue(Act::UseBenchCopyDefault);
            }
            iy += 32 + 8;
        }
        if !self.rt_msg.is_empty() {
            let mh = wrap_h(ui.cv, &self.rt_msg, Font::regular(13), iw);
            ui.text_wrap(Rc::new(ix, iy + 4, iw, mh), &self.rt_msg, Font::regular(13), th::DIM);
            iy += 4 + mh;
        }
        let hint = "The launcher runs the game through the choice made on the benchmark page.";
        let hh = wrap_h(ui.cv, hint, Font::regular(12), iw);
        ui.text_wrap(Rc::new(ix, iy + 8, iw, hh), hint, Font::regular(12), th::FAINT);
        iy += 8 + hh + 8;
        if ui.button(kit::id_of("sys-change-runtime"), Rc::new(ix, iy, 240, 32), "Change on the benchmark page", ButtonKind::Default, ButtonSize::Sm, true) {
            self.queue(Act::Nav(Dest::Benchmark));
        }
        y + h
    }

    fn data_rows(&self) -> [(&'static str, String); 3] {
        let folder = pages::friendly_path(self.host.runs_root(), self.host.env.user_profile.as_deref());
        let version = format!("Medusa Bench v{} ({})", env!("CARGO_PKG_VERSION"), env!("MBENCH_BUILD_TAG"));
        [("Results folder", folder), ("App version", version), ("Updates", self.update_status_text())]
    }

    fn update_status_text(&self) -> String {
        if self.update_checking {
            return "Checking for updates...".into();
        }
        match &self.update_answer {
            Some(a) if !a.ok => update_check_failure_sentence(&a.code).to_string(),
            Some(a) if a.available && a.manual => format!("Update available: {}. This update needs a fresh download from the release page (this build is {}).", a.latest, a.current),
            Some(a) if a.available => format!("Update available: {} (this build is {}).", a.latest, a.current),
            Some(a) => format!("Up to date ({}).", a.current),
            None if spawn::update_check_disabled() => "Automatic update check is off.".into(),
            None => "Not checked yet.".into(),
        }
    }

    /// g10: a validated link for a manual update (zip link preferred, else the
    /// release notes page) with the plain button label that copies it.
    pub(super) fn update_manual_link(&self) -> Option<(&'static str, String)> {
        let a = self.update_answer.as_ref().filter(|a| a.ok && a.available && a.manual)?;
        if spawn::update_zip_url_ok(&a.zip_url, &a.latest) {
            return Some(("Copy download link", a.zip_url.clone()));
        }
        if spawn::update_notes_url_ok(&a.notes_url) {
            return Some(("Copy release page link", a.notes_url.clone()));
        }
        None
    }

    fn update_show_download(&self) -> bool {
        self.update_answer.as_ref().is_some_and(|a| a.ok && a.available && !a.manual)
    }

    fn update_show_open(&self) -> bool {
        self.update_download_answer.as_ref().is_some_and(|a| a.ok && !a.saved.is_empty())
    }

    fn update_detail_lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.update_downloading {
            out.push("Downloading the update zip...".to_string());
        }
        if let Some(a) = &self.update_download_answer {
            if a.ok && !a.saved.is_empty() {
                let shown = pages::friendly_path(Path::new(&a.saved), self.host.env.user_profile.as_deref());
                if a.already {
                    out.push(format!("Already saved: {shown}"));
                } else {
                    out.push(format!("Saved to {shown}"));
                }
                out.push(update_install_sentence(self.host.mbench_exe.as_deref().and_then(Path::parent), self.host.env.user_profile.as_deref()));
            } else if !a.ok {
                out.push(update_download_failure_sentence(&a.code).to_string());
            }
        }
        if !self.update_note.is_empty() {
            out.push(self.update_note.clone());
        }
        if self._mutex.is_none() {
            out.push(LOCK_REASON.to_string());
        }
        out
    }

    fn update_detail_h(&self, ui: &Ui, iw: i32) -> i32 {
        self.update_detail_lines().iter().map(|l| wrap_h(ui.cv, l, Font::regular(12), iw) + 4).sum()
    }

    fn data_card_h(&self, ui: &Ui, iw: i32) -> i32 {
        let label_w = 190.min(iw / 3);
        let value_w = (iw - (label_w + 16)).max(80);
        let rows = self.data_rows();
        let rows_h: i32 = rows.iter().map(|(_, v)| wrap_h(ui.cv, v, Font::regular(13), value_w).max(22) + 10).sum();
        20 + 24 + 4 + rows_h + self.update_detail_h(ui, iw) + 32 + 20
    }

    fn paint_data_card(&self, ui: &mut Ui, x: i32, y: i32, sw: i32, iw: i32) -> i32 {
        let h = self.data_card_h(ui, iw);
        let rect = Rc::new(x, y, sw, h);
        card_box(ui, rect, th::SURFACE, th::LINE);
        ui.record_container(rect, "data-card");
        let ix = x + 20;
        let mut iy = y + 20;
        ui.text_left(Rc::new(ix, iy, iw, 24), "Data", Font::semibold(15), th::FG_TITLE);
        iy += 24 + 4;
        let label_w = 190.min(iw / 3);
        let value_x = label_w + 16;
        let value_w = (iw - value_x).max(80);
        let rows = self.data_rows();
        for (n, (label, value)) in rows.iter().enumerate() {
            let vh = wrap_h(ui.cv, value, Font::regular(13), value_w).max(22);
            if n > 0 {
                ui.cv.fill_rect(Rc::new(ix, iy - 5, iw, 1), th::LINE);
            }
            ui.text_left(Rc::new(ix, iy, label_w - 8, 22), label, Font::medium(12), th::DIM);
            ui.text_wrap(Rc::new(ix + value_x, iy, value_w, vh), value, Font::regular(13), th::FG);
            iy += vh + 10;
        }
        for line in self.update_detail_lines() {
            let lh = wrap_h(ui.cv, &line, Font::regular(12), iw);
            ui.text_wrap(Rc::new(ix, iy, iw, lh), &line, Font::regular(12), th::DIM);
            iy += lh + 4;
        }
        let mut bx = ix;
        let by = iy;
        let check_label = if self.update_checking { "Checking..." } else { "Check for updates" };
        if ui.button(kit::id_of("sys-update-check"), Rc::new(bx, by, 150, 32), check_label, ButtonKind::Default, ButtonSize::Sm, !self.update_checking) {
            self.queue(Act::UpdateCheck);
        }
        bx += 158;
        if self.update_show_download() {
            let dl_label = if self.update_downloading { "Downloading..." } else { "Download update" };
            if ui.button(kit::id_of("sys-update-download"), Rc::new(bx, by, 150, 32), dl_label, ButtonKind::Default, ButtonSize::Sm, !self.update_downloading && self._mutex.is_some()) {
                self.queue(Act::UpdateDownload);
            }
            bx += 158;
        }
        if self.update_show_open() && ui.button(kit::id_of("sys-update-open"), Rc::new(bx, by, 110, 32), "Open folder", ButtonKind::Ghost, ButtonSize::Sm, true) {
            self.queue(Act::OpenUpdatesFolder);
        }
        if self.update_show_open() {
            bx += 118;
        }
        if let Some((label, _)) = self.update_manual_link() {
            if ui.button(kit::id_of("sys-update-copy-link"), Rc::new(bx, by, 176, 32), label, ButtonKind::Default, ButtonSize::Sm, true) {
                self.queue(Act::CopyUpdateLink);
            }
        }
        y + h
    }

    /// The links row: `(id, label, action)`. Ko-fi joins only once its
    /// address is set in `weblink::KOFI`.
    pub(super) fn link_entries() -> Vec<(&'static str, &'static str, Act)> {
        let mut v = vec![
            ("sys-link-community", "Community server", Act::OpenLink(Link::Community)),
            ("sys-link-site", "Website", Act::OpenLink(Link::Site)),
            ("sys-link-repo", "GitHub", Act::OpenLink(Link::Repo)),
        ];
        if !weblink::KOFI.is_empty() {
            v.push(("sys-link-kofi", "Ko-fi", Act::OpenKofi));
        }
        v
    }

    fn links_card_h(&self) -> i32 {
        20 + 24 + 4 + 32 + 20
    }

    fn paint_links_card(&self, ui: &mut Ui, x: i32, y: i32, sw: i32, iw: i32) -> i32 {
        let h = self.links_card_h();
        let rect = Rc::new(x, y, sw, h);
        card_box(ui, rect, th::SURFACE, th::LINE);
        ui.record_container(rect, "links-card");
        let ix = x + 20;
        let iy = y + 20;
        ui.text_left(Rc::new(ix, iy, iw, 24), "Community and links", Font::semibold(15), th::FG_TITLE);
        let mut bx = ix;
        let by = iy + 28;
        for (id, label, act) in Self::link_entries() {
            let bw = (ui.cv.measure_text(label, Font::medium(12)).0.ceil() as i32 + 28).max(90);
            if bx + bw > ix + iw {
                break;
            }
            if ui.button(kit::id_of(id), Rc::new(bx, by, bw, 32), label, ButtonKind::Ghost, ButtonSize::Sm, true) {
                self.queue(act);
            }
            bx += bw + 8;
        }
        y + h
    }

    fn this_pc_warn_h(&self, ui: &Ui, sw: i32) -> i32 {
        match self.sys.as_ref().and_then(|g| pages::gpu_warning(&g.gpus)) {
            Some(t) => banner_box_h(ui, sw, &t) + 10,
            None => 0,
        }
    }

    fn this_pc_total(&self, ui: &Ui, sw: i32) -> i32 {
        let iw = (sw - 40).max(120);
        let mut h = 18 + self.system_head_h(ui, sw);
        h += self.this_pc_warn_h(ui, sw);
        h += self.this_pc_card_h(ui, iw) + 12;
        h += self.runwith_h(ui, iw) + 12;
        h += self.data_card_h(ui, iw) + 12;
        h += self.links_card_h();
        h + 14
    }

    fn view_this_pc(&self, ui: &mut Ui, l: &Layout) {
        let sw = l.content_w();
        let total = self.this_pc_total(ui, sw);
        // "See update" on the Benchmark page: scroll so the Data card is in view.
        if self.scroll_to_data.replace(false) {
            let iw = (sw - 40).max(120);
            ui.state.set_scroll("main", (total - self.links_card_h() - 12 - self.data_card_h(ui, iw) - 14 - 12).max(0) as f32);
        }
        ui.scroll_area("main", l.viewport, total, |ui, inner| {
            let c = l.content_rect(inner);
            let mut y = self.system_head(ui, c.x, c.y, sw);
            let iw = sw - 40;
            if let Some(t) = self.sys.as_ref().and_then(|g| pages::gpu_warning(&g.gpus)) {
                let bh = banner_box(ui, c.x, y, sw, BannerKind::Warn, &t);
                y += bh + 10;
            }
            y = self.paint_this_pc_card(ui, c.x, y, sw, iw) + 12;
            y = self.paint_runwith_card(ui, c.x, y, sw, iw) + 12;
            y = self.paint_data_card(ui, c.x, y, sw, iw) + 12;
            let _ = self.paint_links_card(ui, c.x, y, sw, iw);
        });
    }

    // ------------------------------------------------------------ Game settings

    fn gs_rows(&self) -> Option<&[mbench_detect::gamesettings::Row]> {
        let rt = self.runtime_pick.current()?;
        rt.data_root.as_ref()?;
        let g = self.gs.as_ref()?;
        g.found.then_some(g.rows.as_slice())
    }

    fn gs_diffs(&self) -> Option<Vec<(&'static str, String, String)>> {
        let rows = self.gs_rows()?;
        let _ = rows;
        let g = self.gs.as_ref()?;
        Some(mbench_detect::gamesettings::differences(g, &self.setup.wanted()))
    }

    fn gs_current_h(&self, ui: &Ui, sw: i32, iw: i32) -> i32 {
        let mut h = 20 + 24 + 4;
        let rt = self.runtime_pick.current();
        match rt {
            None => {
                h += wrap_h(ui.cv, "No game install is selected, so there are no settings to read.", Font::regular(13), iw) + 10 + 36;
            }
            Some(r) if r.data_root.is_none() => {
                h += wrap_h(ui.cv, "This install has no settings folder to read.", Font::regular(13), iw) + 10 + 36;
            }
            Some(_) => match &self.gs {
                None => h += wrap_h(ui.cv, "Reading the game settings...", Font::regular(13), iw) + 10 + 36,
                Some(g) if !g.found => h += wrap_h(ui.cv, "No settings file was found for this install.", Font::regular(13), iw) + 10 + 36,
                Some(g) if g.rows.is_empty() => h += wrap_h(ui.cv, "The settings file was found but has no known settings.", Font::regular(13), iw) + 10 + 36,
                Some(g) => {
                    h += g.rows.len() as i32 * 28 + 10 + 36;
                }
            },
        }
        let _ = sw;
        h + 20
    }

    fn paint_gs_current(&self, ui: &mut Ui, x: i32, y: i32, sw: i32, iw: i32) -> i32 {
        let h = self.gs_current_h(ui, sw, iw);
        let rect = Rc::new(x, y, sw, h);
        card_box(ui, rect, th::SURFACE, th::LINE);
        ui.record_container(rect, "game-settings");
        let ix = x + 20;
        let iy0 = y + 20;
        let rt = self.runtime_pick.current();
        let title = match rt {
            Some(r) => format!("Current settings - {}{}, read only", r.display, r.version.as_deref().map(|v| format!(" {v}")).unwrap_or_default()),
            None => "Current settings, read only".into(),
        };
        ui.text_left(Rc::new(ix, iy0, iw, 24), &title, Font::semibold(15), th::FG_TITLE);
        let mut iy = iy0 + 24 + 4;
        let action: Option<(&'static str, Act)>;
        match rt {
            None => {
                let t = "No game install is selected, so there are no settings to read.";
                let thh = wrap_h(ui.cv, t, Font::regular(13), iw);
                ui.text_wrap(Rc::new(ix, iy, iw, thh), t, Font::regular(13), th::DIM);
                iy += thh + 10;
                action = Some(("Open setup", Act::Nav(Dest::Setup)));
            }
            Some(r) if r.data_root.is_none() => {
                let t = "This install has no settings folder to read.";
                let thh = wrap_h(ui.cv, t, Font::regular(13), iw);
                ui.text_wrap(Rc::new(ix, iy, iw, thh), t, Font::regular(13), th::DIM);
                iy += thh + 10;
                action = Some(("Read again", Act::GsRefresh));
            }
            Some(_) => match &self.gs {
                None => {
                    let t = "Reading the game settings...";
                    let thh = wrap_h(ui.cv, t, Font::regular(13), iw);
                    ui.text_wrap(Rc::new(ix, iy, iw, thh), t, Font::regular(13), th::DIM);
                    iy += thh + 10;
                    action = Some(("Read again", Act::GsRefresh));
                }
                Some(g) if !g.found => {
                    let t = "No settings file was found for this install.";
                    let thh = wrap_h(ui.cv, t, Font::regular(13), iw);
                    ui.text_wrap(Rc::new(ix, iy, iw, thh), t, Font::regular(13), th::DIM);
                    iy += thh + 10;
                    action = Some(("Read again", Act::GsRefresh));
                }
                Some(g) if g.rows.is_empty() => {
                    let t = "The settings file was found but has no known settings.";
                    let thh = wrap_h(ui.cv, t, Font::regular(13), iw);
                    ui.text_wrap(Rc::new(ix, iy, iw, thh), t, Font::regular(13), th::DIM);
                    iy += thh + 10;
                    action = Some(("Read again", Act::GsRefresh));
                }
                Some(g) => {
                    let label_w = 220.min(iw / 3);
                    let val_w = (iw - label_w - 8).max(80);
                    for (n, row) in g.rows.iter().enumerate() {
                        if n > 0 {
                            ui.cv.fill_rect(Rc::new(ix, iy, iw, 1), th::LINE);
                        }
                        ui.text_left(Rc::new(ix, iy, label_w - 8, 28), row.label, Font::regular(13), th::DIM);
                        ui.text_left(Rc::new(ix + label_w, iy, val_w, 28), &gs_value_text(&row.value), Font::medium(13), th::FG_TITLE);
                        iy += 28;
                    }
                    iy += 10;
                    action = Some(("Read again", Act::GsRefresh));
                }
            },
        }
        if let Some((label, act)) = action {
            let id = match act {
                Act::GsRefresh => "gs-read",
                _ => "gs-open-setup",
            };
            if ui.button(kit::id_of(id), Rc::new(ix, iy, 130, 36), label, ButtonKind::Default, ButtonSize::Md, true) {
                self.queue(act);
            }
        }
        let _ = iy;
        y + h
    }

    fn gs_preset_h(&self, ui: &Ui, iw: i32) -> i32 {
        let mut h = 20 + 24 + 4 + 22 + 4;
        let mode = if self.setup.my_settings { "My settings mode is on. Your own settings are used and the result is not comparable." } else { "The fixed benchmark preset is on." };
        h += wrap_h(ui.cv, mode, Font::regular(13), iw) + 8;
        if let Some(diffs) = self.gs_diffs() {
            if diffs.is_empty() {
                h += wrap_h(ui.cv, "Matches the benchmark preset.", Font::regular(13), iw) + 6;
            } else {
                h += 18 + 4;
                for (label, have, want) in &diffs {
                    let line = format!("{label}: {have}, preset {want}");
                    h += wrap_h(ui.cv, &line, Font::regular(13), iw) + 4;
                }
                h += 4;
            }
        }
        if !self.gs_msg.is_empty() {
            h += wrap_h(ui.cv, &self.gs_msg, Font::regular(13), iw) + 6;
        }
        let note = "This page never changes your game files. Presets apply to the benchmark copy only, for the run.";
        h += 10 + 36 + 8 + wrap_h(ui.cv, note, Font::regular(12), iw) + 20;
        h
    }

    fn paint_gs_preset(&self, ui: &mut Ui, x: i32, y: i32, sw: i32, iw: i32) -> i32 {
        let h = self.gs_preset_h(ui, iw);
        let rect = Rc::new(x, y, sw, h);
        card_box(ui, rect, th::SURFACE, th::LINE);
        ui.record_container(rect, "game-preset");
        let ix = x + 20;
        let mut iy = y + 20;
        ui.text_left(Rc::new(ix, iy, iw, 24), "Benchmark preset", Font::semibold(15), th::FG_TITLE);
        iy += 24 + 4;
        let preset = format!("{}, {}, {}", self.setup.profile.console.label(), self.setup.profile.res.label(), self.setup.upscaler.label());
        ui.text_left(Rc::new(ix, iy, iw, 22), &preset, Font::medium(14), th::FG);
        iy += 22 + 4;
        let (mode, mcol) = if self.setup.my_settings {
            ("My settings mode is on. Your own settings are used and the result is not comparable.", th::WARN)
        } else {
            ("The fixed benchmark preset is on.", th::DIM)
        };
        let mh = wrap_h(ui.cv, mode, Font::regular(13), iw);
        ui.text_wrap(Rc::new(ix, iy, iw, mh), mode, Font::regular(13), mcol);
        iy += mh + 8;
        if let Some(diffs) = self.gs_diffs() {
            if diffs.is_empty() {
                let t = "Matches the benchmark preset.";
                let thh = wrap_h(ui.cv, t, Font::regular(13), iw);
                ui.text_wrap(Rc::new(ix, iy, iw, thh), t, Font::regular(13), th::OK);
                iy += thh + 6;
            } else {
                ui.text_left(Rc::new(ix, iy, iw, 18), "Differs from the preset", Font::semibold(12), th::FAINT);
                iy += 18 + 4;
                for (label, have, want) in &diffs {
                    let line = format!("{label}: {have}, preset {want}");
                    let lh = wrap_h(ui.cv, &line, Font::regular(13), iw);
                    ui.text_wrap(Rc::new(ix, iy, iw, lh), &line, Font::regular(13), th::FG);
                    iy += lh + 4;
                }
                iy += 4;
            }
        }
        if !self.gs_msg.is_empty() {
            let mh = wrap_h(ui.cv, &self.gs_msg, Font::regular(13), iw);
            ui.text_wrap(Rc::new(ix, iy, iw, mh), &self.gs_msg, Font::regular(13), th::DIM);
            iy += mh + 6;
        }
        iy += 10;
        if ui.button(kit::id_of("gs-use-preset"), Rc::new(ix, iy, 210, 36), "Use the benchmark preset", ButtonKind::Primary, ButtonSize::Md, self.setup.my_settings) {
            self.queue(Act::UsePreset);
        }
        if ui.button(kit::id_of("gs-change-preset"), Rc::new(ix + 220, iy, 250, 36), "Change on the benchmark page", ButtonKind::Default, ButtonSize::Md, true) {
            self.queue(Act::Nav(Dest::Benchmark));
        }
        iy += 36 + 8;
        let note = "This page never changes your game files. Presets apply to the benchmark copy only, for the run.";
        let nh = wrap_h(ui.cv, note, Font::regular(12), iw);
        ui.text_wrap(Rc::new(ix, iy, iw, nh), note, Font::regular(12), th::FAINT);
        let _ = iy;
        y + h
    }

    fn game_settings_total(&self, ui: &Ui, sw: i32) -> i32 {
        let iw = (sw - 40).max(120);
        18 + self.system_head_h(ui, sw) + self.gs_current_h(ui, sw, iw) + 12 + self.gs_preset_h(ui, iw) + 14
    }

    fn view_game_settings(&self, ui: &mut Ui, l: &Layout) {
        let sw = l.content_w();
        let total = self.game_settings_total(ui, sw);
        ui.scroll_area("main", l.viewport, total, |ui, inner| {
            let c = l.content_rect(inner);
            let mut y = self.system_head(ui, c.x, c.y, sw);
            let iw = sw - 40;
            y = self.paint_gs_current(ui, c.x, y, sw, iw) + 12;
            let _ = self.paint_gs_preset(ui, c.x, y, sw, iw);
        });
    }

    // ------------------------------------------------------------------- Logs

    fn logs_problem_parts(&self) -> Option<(String, Vec<ProblemLine>)> {
        let mut lines: Vec<(String, Font, u32)> = Vec::new();
        let mut any = false;
        if let Some(s) = self.shown.as_ref() {
            let r = &s.report;
            if let Some(c) = &r.crash {
                any = true;
                lines.push((c.title.to_string(), Font::semibold(15), th::BAD));
                lines.push((c.plain.to_string(), Font::regular(13), th::DIM));
                if !c.hint.is_empty() {
                    lines.push((c.hint.to_string(), Font::regular(13), th::DIM));
                }
            } else if !r.game_crashed.is_empty() || s.status == Some(HistoryStatus::EndedEarly) {
                any = true;
                let title = if !r.game_crashed.is_empty() { "The game closed before the run finished".to_string() } else { "The run ended early".to_string() };
                lines.push((title, Font::semibold(15), th::BAD));
                let plain = if !r.game_crashed.is_empty() { "The scenes measured before it are kept.".to_string() } else { s.status_text.strip_prefix("Ended early: ").unwrap_or(&s.status_text).to_string() };
                lines.push((plain, Font::regular(13), th::DIM));
                lines.push(("Run again when you are ready. The log below has the last lines of the run.".into(), Font::regular(13), th::DIM));
            }
        }
        if let Some(code) = self.error.as_deref() {
            let en = errors::lookup(code);
            any = true;
            lines.push((format!("{} ({code})", en.title), Font::semibold(15), th::BAD));
            lines.push((en.what.to_string(), Font::regular(13), th::DIM));
            lines.push((en.fix.to_string(), Font::regular(13), th::DIM));
            if en.recover {
                lines.push(("Press Recover below to put the test copy's saves and settings back before you start again.".into(), Font::regular(12), th::FAINT));
            }
        }
        if let Some(t) = self.tool_tail.as_deref() {
            let tool_error = self.error.as_deref().is_some_and(is_tool_error_code) || self.error.is_none();
            if tool_error {
                any = true;
                lines.push((format!("Last tool output: {t}"), Font::regular(12), th::DIM));
            }
        }
        any.then(|| ("Why it ended".to_string(), lines))
    }

    fn logs_problem_recover(&self) -> bool {
        self.error.as_deref().is_some_and(|c| errors::lookup(c).recover)
    }

    fn logs_problem_h(&self, ui: &Ui, sw: i32) -> i32 {
        let Some((_, lines)) = self.logs_problem_parts() else { return 0 };
        let iw = (sw - 40).max(120);
        let mut h = 20 + 24 + 4;
        for (t, font, _) in &lines {
            h += wrap_h(ui.cv, t, *font, iw) + 4;
        }
        if self.logs_problem_recover() {
            h += 6 + 36;
        }
        h + 20
    }

    fn paint_logs_problem(&self, ui: &mut Ui, x: i32, y: i32, sw: i32) -> i32 {
        let Some((title, lines)) = self.logs_problem_parts() else { return y };
        let iw = sw - 40;
        let mut h = 20 + 24 + 4;
        for (t, font, _) in &lines {
            h += wrap_h(ui.cv, t, *font, iw) + 4;
        }
        if self.logs_problem_recover() {
            h += 6 + 36;
        }
        h += 20;
        let rect = Rc::new(x, y, sw, h);
        ui.cv.fill_round_rect(rect, th::R_CARD as f32, th::BAD_SOFT);
        ui.cv.stroke_round_rect(rect, th::R_CARD as f32, th::tint(th::BAD, 110), 1.0);
        ui.cv.fill_round_rect(Rc::new(x + 1, y + 3, 3, h - 6), 1.5, th::BAD);
        ui.record_container(rect, "logs-problem");
        let ix = x + 20;
        let mut iy = y + 20;
        ui.text_left(Rc::new(ix, iy, iw, 24), &title, Font::semibold(15), th::FG_TITLE);
        iy += 24 + 4;
        for (t, font, color) in &lines {
            let lh = wrap_h(ui.cv, t, *font, iw);
            ui.text_wrap(Rc::new(ix, iy, iw, lh), t, *font, *color);
            iy += lh + 4;
        }
        if self.logs_problem_recover() {
            iy += 6;
            let label = if self.recovering { "Recovering..." } else { "Recover after an interrupted run" };
            if ui.button(kit::id_of("logs-recover"), Rc::new(ix, iy, 282, 36), label, ButtonKind::Primary, ButtonSize::Md, !self.recovering && !self.running()) {
                self.queue(Act::Recover);
            }
            iy += 36;
        }
        let _ = iy;
        y + h
    }

    fn logs_actions_h(&self, ui: &Ui, iw: i32) -> i32 {
        let mut h = 20 + 36;
        if !self.diag_msg.is_empty() {
            h += 8 + wrap_h(ui.cv, &self.diag_msg, Font::regular(13), iw);
        }
        h + 20
    }

    fn paint_logs_actions(&self, ui: &mut Ui, x: i32, y: i32, sw: i32) -> i32 {
        let iw = sw - 40;
        let h = self.logs_actions_h(ui, iw);
        let rect = Rc::new(x, y, sw, h);
        card_box(ui, rect, th::SURFACE, th::LINE);
        ui.record_container(rect, "logs-actions");
        let ix = x + 20;
        let mut iy = y + 20;
        let diag_en = !self.diag_busy && !self.running();
        let diag_label = if self.diag_busy { "Building bundle..." } else { "Copy diagnostics" };
        if ui.button(kit::id_of("logs-copy-diag"), Rc::new(ix, iy, 170, 36), diag_label, ButtonKind::Primary, ButtonSize::Md, diag_en) {
            self.queue(Act::CopyDiag);
        }
        if ui.button(kit::id_of("logs-open-folder"), Rc::new(ix + 178, iy, 156, 36), "Open logs folder", ButtonKind::Default, ButtonSize::Md, true) {
            self.queue(Act::OpenLogs);
        }
        if ui.button(kit::id_of("logs-copy-report"), Rc::new(ix + 342, iy, 156, 36), "Copy report info", ButtonKind::Default, ButtonSize::Md, true) {
            self.queue(Act::CopyReport);
        }
        iy += 36;
        if !self.diag_msg.is_empty() {
            let mh = wrap_h(ui.cv, &self.diag_msg, Font::regular(13), iw);
            let bad = self.diag_msg.starts_with("Could not") || self.diag_msg.starts_with("The diagnostics");
            ui.text_wrap(Rc::new(ix, iy + 8, iw, mh), &self.diag_msg, Font::regular(13), if bad { th::WARN } else if self.diag_msg.starts_with("Copied") || self.diag_msg.starts_with("Diagnostics") { th::OK } else { th::DIM });
            iy += 8 + mh;
        }
        let _ = iy;
        y + h
    }

    fn logs_total(&self, ui: &Ui, sw: i32) -> i32 {
        let mut h = 18 + self.system_head_h(ui, sw);
        h += 36 + 10 + 320 + 8 + 18 + 12;
        h += self.logs_problem_h(ui, sw);
        if self.logs_problem_parts().is_some() {
            h += 12;
        }
        h += self.logs_actions_h(ui, sw - 40);
        h + 14
    }

    fn view_logs(&self, ui: &mut Ui, l: &Layout) {
        let sw = l.content_w();
        let total = self.logs_total(ui, sw);
        // The log box scrolls on its own: work out where it lands this frame so
        // the outer page scroll area leaves the wheel to it when hovered.
        let content_h = total.max(0);
        let max = (content_h - l.viewport.h).max(0) as f32;
        let off = if max <= 0.0 { 0.0 } else { ui.state.scroll_offset("main").clamp(0.0, max) };
        let bar_w = if max > 0.0 { 6 } else { 0 };
        let outer_inner = Rc::new(l.viewport.x, l.viewport.y - off.round() as i32, (l.viewport.w - bar_w).max(0), content_h);
        let outer_c = l.content_rect(outer_inner);
        let box_y = outer_c.y + self.system_head_h(ui, sw) + 36 + 10;
        let log_scroll = Rc::new(outer_c.x, box_y, sw, 320).inset(6);
        ui.scroll_area_excluding("main", l.viewport, total, &[log_scroll], |ui, inner| {
            let c = l.content_rect(inner);
            let mut y = self.system_head(ui, c.x, c.y, sw);
            let labels: Vec<&str> = pages::FILTERS.iter().map(|(_, l)| *l).collect();
            let selected = pages::FILTERS.iter().position(|(f, _)| *f == self.log_filter).unwrap_or(0);
            if let Some(i) = ui.segmented(kit::id_of("logs-filter"), Rc::new(c.x, y, 340, 36), &labels, selected, true) {
                self.queue(Act::LogFilter(i));
            }
            y += 36 + 10;
            let box_r = Rc::new(c.x, y, sw, 320);
            ui.cv.fill_round_rect(box_r, 8.0, th::BG_SUNKEN);
            ui.cv.stroke_round_rect(box_r, 8.0, th::LINE, 1.0);
            ui.record_container(box_r, "logs-box");
            let vis = pages::visible(&self.log_lines, self.log_filter);
            let content_h = (vis.len() as i32 * 20).max(20);
            let mono = Font::mono(12);
            ui.scroll_area("logs-box", box_r.inset(6), content_h, |ui, lin| {
                if vis.is_empty() {
                    let msg = if self.log_lines.is_empty() { "No log lines yet. Start a benchmark or open a run to read its log." } else { "No lines match this filter." };
                    ui.text_left(Rc::new(lin.x + 8, lin.y + 4, lin.w - 16, 20), msg, Font::regular(13), th::DIM);
                    return;
                }
                for (n, line) in vis.iter().enumerate() {
                    let ry = lin.y + n as i32 * 20;
                    let rr = Rc::new(lin.x + 2, ry, (lin.w - 8).max(40), 20);
                    if n % 2 == 1 {
                        ui.cv.fill_rect(Rc::new(lin.x, ry, lin.w - 6, 20), th::tint(th::SURFACE, 120));
                    }
                    let col = if line.is_problem() {
                        if line.level.eq_ignore_ascii_case("WARN") || line.level.eq_ignore_ascii_case("WARNING") { th::WARN } else { th::BAD }
                    } else if line.is_plugin() {
                        th::SAND
                    } else {
                        th::FG
                    };
                    let text = line.text();
                    ui.text_left(rr, &text, mono, col);
                    ui.tip(rr, text);
                }
            });
            y += 320 + 8;
            let count = format!("Showing {} of {} lines.", vis.len(), self.log_lines.len());
            ui.text_left(Rc::new(c.x, y, sw, 18), &count, Font::regular(12), th::FAINT);
            y += 18 + 12;
            if self.logs_problem_parts().is_some() {
                y = self.paint_logs_problem(ui, c.x, y, sw) + 12;
            }
            let _ = self.paint_logs_actions(ui, c.x, y, sw);
        });
    }

    pub(super) fn view_system_tabs(&self, ui: &mut Ui, l: &Layout) {
        match self.system_tab {
            SystemTab::ThisPc => self.view_this_pc(ui, l),
            SystemTab::GameSettings => self.view_game_settings(ui, l),
            SystemTab::Logs => self.view_logs(ui, l),
        }
    }
}

/// g10: fixed plain sentence for a failed update check (the helper's own text
/// is never shown). Codes come from mbench-fetch's closed refusal table.
pub(super) fn update_check_failure_sentence(code: &str) -> &'static str {
    match code {
        "FETCH_HTTP_FAILED" => "Could not check for updates. The update server could not be reached. Check your internet connection and try again.",
        "UPDATE_HELPER_MISSING" | "FETCH_HELPER_MISSING" => "Could not check for updates. The online helper (mbench-fetch.exe) is not next to the benchmark tool.",
        "UPDATE_NOT_STARTED" | "FETCH_NOT_STARTED" => "Could not check for updates. The update helper could not be started.",
        "UPDATE_MANIFEST_INVALID" => "Could not check for updates. The update information from the server is not valid.",
        "UPDATE_CURRENT_INVALID" => "Could not check for updates. This build's version tag is not valid.",
        "UPDATE_MANUAL" => "Could not check for updates. This update needs a fresh download from the release page.",
        "FETCH_HASH_MISMATCH" | "FETCH_SIZE_MISMATCH" => "Could not check for updates. The update information did not match its checksum.",
        "FETCH_OUT_INVALID" | "FETCH_WRITE_FAILED" => "Could not check for updates. The updates folder is not usable.",
        "FETCH_TOO_LARGE" => "Could not check for updates. The update information was larger than allowed.",
        _ => "Could not check for updates. The update helper stopped without a reason this launcher knows.",
    }
}

/// g10: fixed plain sentence for a failed update download.
/// Where to extract an update zip. Its files sit in one top folder, `MedusaBench`, so
/// extracting it into the folder that holds the app's `MedusaBench` folder replaces the
/// files in place; extracting it "over" the app folder itself would nest a second one.
/// `app_dir` is the folder of the launcher (None when it is not known).
pub(super) fn update_install_sentence(app_dir: Option<&Path>, home: Option<&Path>) -> String {
    let named_medusa = |d: &Path| d.file_name().is_some_and(|n| n.eq_ignore_ascii_case("MedusaBench"));
    match app_dir {
        Some(d) if named_medusa(d) && d.parent().is_some_and(|p| !p.as_os_str().is_empty()) => {
            let parent = d.parent().unwrap_or(d);
            format!(
                "To install: close Medusa Bench, then extract the zip into {} (the folder that holds your MedusaBench folder) and choose to replace the files. Then start the launcher again.",
                pages::friendly_path(parent, home)
            )
        }
        Some(d) => format!(
            "To install: close Medusa Bench, open the zip, and copy everything inside its MedusaBench folder into {}, replacing the files. Then start the launcher again.",
            pages::friendly_path(d, home)
        ),
        None => "To install: close Medusa Bench, open the zip, and copy everything inside its MedusaBench folder into the folder that holds mbench-launcher.exe, replacing the files. Then start the launcher again.".to_string(),
    }
}

pub(super) fn update_download_failure_sentence(code: &str) -> &'static str {
    match code {
        "FETCH_HASH_MISMATCH" => "The update could not be downloaded. The file did not match its checksum, so it was not saved.",
        "FETCH_SIZE_MISMATCH" => "The update could not be downloaded. The file was not the expected size, so it was not saved.",
        "FETCH_OUT_INVALID" => "The update could not be saved. The updates folder is not usable.",
        "FETCH_WRITE_FAILED" => "The update could not be saved to the updates folder.",
        "FETCH_ALREADY_DIFFERENT" => "The update was not saved. A different file with the same name is already in the updates folder.",
        "FETCH_TOO_LARGE" => "The update could not be downloaded. The file was larger than allowed.",
        "FETCH_HTTP_FAILED" => "The update could not be downloaded. The download server could not be reached. Check your internet connection and try again.",
        "FETCH_NOT_STARTED" | "UPDATE_NOT_STARTED" => "The update could not be downloaded. The update helper could not be started.",
        "FETCH_HELPER_MISSING" | "UPDATE_HELPER_MISSING" => "The update could not be downloaded. The online helper (mbench-fetch.exe) is not next to the benchmark tool.",
        "UPDATE_MANUAL" => "This update needs a fresh download from the release page. Check for updates again to get the link.",
        "UPDATE_NOT_AVAILABLE" => "No newer published update is available for this build.",
        "UPDATE_MANIFEST_INVALID" => "The update information from the server is not valid, so nothing was downloaded.",
        "UPDATE_CURRENT_INVALID" => "This build's version tag is not valid.",
        _ => "The update could not be downloaded. Nothing was changed.",
    }
}

/// Height of a wrapped banner without drawing it (matches `banner_box`).
fn banner_box_h(ui: &Ui, sw: i32, text: &str) -> i32 {
    (wrap_h(ui.cv, text, Font::medium(13), (sw - 30).max(40)) + 16).max(40)
}
