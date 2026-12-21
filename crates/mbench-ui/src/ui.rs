// SPDX-License-Identifier: GPL-3.0-or-later
//! UI-3: the launcher window. Plain Win32, custom painted with the Direct2D /
//! DirectWrite canvas through the layout kit (P2a shell): four destinations
//! (Benchmark, Results, Setup, System) in a slim header, a bottom status bar
//! and a scrollable content column. All layout is measured from the actual
//! client size in logical pixels each frame; the window is resizable.
//!
//! The only stop is the graceful one (L2): "Stop after this scene" asks mbench
//! (`pack stop`) to end the run after the scene being measured, with its own
//! cleanup; the launcher never kills anything. Closing the window during a run
//! hides it and lets the run finish; the process ends with the run.

use crate::args::{self, Choice, Pack, EVERY};
use crate::compare::{self, Comparison};
use crate::consent;
use crate::errors;
use crate::eta;
use crate::gamewin::Tracker;
use crate::gfx::{self, Canvas, ImageId, RectF};
use crate::history::{self, HistoryEntry, HistoryStatus, Row};
use crate::host::Host;
use crate::kit::{self, FrameInput, FrameOutput, Ui, UiState};
use crate::overlay::{self, Gate, SceneTiming};
use crate::overlaywin::Overlay;
use crate::pages::{self, Filter, LogLine};
use crate::parse::Stage;
use crate::precheck;
use crate::profile::{self, Setup};
use crate::report::{self, Report};
use crate::runtime_pick::{RuntimePicker, Source};
use crate::setup_status::{self, CopyStatus, PresentmonStatus, SetupState, ToolsStatus};
use crate::shell::{Dest, Layout, ResultsTab, SystemTab};
use crate::slider;
use crate::spawn::{self, Run};
use crate::sweep::{self, Sweep};
use crate::theme::{self as th, Rc};
use crate::thumb;
use crate::update_notice;
use crate::view::{self, View};
use crate::warmup;
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetDC, GetDeviceCaps, GetMonitorInfoW, InvalidateRect, MonitorFromPoint, MonitorFromWindow, ReleaseDC, ScreenToClient, LOGPIXELSX, MONITORINFO, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY,
    MONITOR_FROM_FLAGS, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::*;

#[path = "components.rs"]
mod components;
#[path = "views_compare.rs"]
mod views_compare;
#[path = "views_consent.rs"]
mod views_consent;
#[path = "views_details.rs"]
mod views_details;
#[path = "views_history.rs"]
mod views_history;
#[path = "views_results.rs"]
mod views_results;
/// 0.1.5: History shows a benchmark's combined score with the Results page's own rule.
pub(crate) use views_results::combine_reports;
#[path = "views_setup.rs"]
mod views_setup;
#[path = "views_start.rs"]
mod views_start;
#[path = "views_sweep.rs"]
mod views_sweep;
#[path = "views_system.rs"]
mod views_system;

/// Header logo: 256x256 raw 24-bit BGR, top-down (made by assets/make_assets.py).
const LOGO_BGR: &[u8] = include_bytes!("../assets/logo-sidebar.bgr");
const LOGO_PX: i32 = 256;
/// App icon (PNG-compressed .ico) for the window class.
const APP_ICO: &[u8] = include_bytes!("../assets/app-icon.ico");

/// The PNG payload of the `size` x `size` entry of an .ico file.
fn ico_entry(ico: &[u8], size: u8) -> Option<&[u8]> {
    let n = usize::from(u16::from_le_bytes([*ico.get(4)?, *ico.get(5)?]));
    for i in 0..n {
        let e = ico.get(6 + 16 * i..6 + 16 * i + 16)?;
        if e[0] == size {
            let len = u32::from_le_bytes(e[8..12].try_into().ok()?) as usize;
            let off = u32::from_le_bytes(e[12..16].try_into().ok()?) as usize;
            return ico.get(off..off.checked_add(len)?);
        }
    }
    None
}

fn make_icon(size: u8) -> HICON {
    let Some(d) = ico_entry(APP_ICO, size) else { return HICON::default() };
    // SAFETY: reads the embedded PNG bytes only.
    unsafe { CreateIconFromResourceEx(d, true, 0x0003_0000, i32::from(size), i32::from(size), LR_DEFAULTCOLOR).unwrap_or_default() }
}

const TIMER: usize = 1;

/// One `WM_MOUSEWHEEL` delta in notches (120 = one notch), fractions kept.
fn wheel_step(delta: i16) -> f32 {
    f32::from(delta) / 120.0
}
const TICK_MS: u32 = 500;

/// 0.1.3: the share window's line after a cancelled "Save as" that follows an
/// earlier save (the earlier file stays listed as "Saved earlier").
const SAVE_CANCELLED_TEXT: &str = "Save cancelled. Nothing new was saved.";

/// What an action does. Kept as a plain value the widget code queues and the
/// window applies after the frame's paint pass.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Act {
    Nav(Dest),
    ResultsTab(ResultsTab),
    SystemTab(SystemTab),
    Card(usize),
    /// The Benchmark page's update notice: open System > This PC at the Data card.
    OpenUpdate,
    TogglePm,
    /// The one HUD-level control of Start options (Off, Strip, Advanced, Full).
    CycleHud,
    ToggleFx,
    /// The v0.2 benchmark card's choice: Standard, Extended, Night or City skyline.
    Variant(Choice),
    ToggleWarm,
    Console(usize),
    Resolution(usize),
    Up(usize),
    /// false = fixed preset (comparable), true = my settings (personal).
    Mode(bool),
    /// T3: next entry of the Run with picker.
    CycleRuntime,
    Run,
    Recover,
    /// P1-6: untick Record frame times because the account lacks permission.
    PmPermOff,
    /// P1-6: untick Record frame times and start the run with it off.
    StartWithoutPm,
    /// d5: start despite a running cargo build (results may be noisy).
    CargoAnyway,
    /// S-TESTER-UI: the consent card's "Use this runtime" click (accepts the code on the card).
    ConsentUse,
    /// S-TESTER-UI: run the record step again (shows the copy's current code).
    ConsentCheck,
    /// d8: remove the unfinished `.partial` copy folder through the tool.
    CleanPartial,
    /// Save import: copy the play install's save into the benchmark copy.
    ImportSave,
    /// L2: end the run after the scene that is being measured.
    StopScene,
    Open,
    /// g5: open the results root itself (History/Compare skipped-folder note).
    OpenRuns,
    Copy,
    CheckAgain,
    // P2a onboarding / setup / results / share.
    OnbStart,
    OnbSkip,
    OnbPickFolder,
    OpenOnboarding,
    SetupPick(usize),
    SetupStep(usize),
    /// P1-9: start the benchmark copy once so the game creates its saves/settings.
    StartBenchCopyOnce,
    SetupRescan,
    SetupVerify,
    OpenCopyDir,
    ManageToggle,
    RtPick(usize),
    RtOpen(usize),
    RtDefault(usize),
    RtScan,
    UseBenchCopyDefault,
    OpenShare,
    CloseShare,
    ShareExport,
    /// 0.1.2: save the result picture through the "Save as" dialog.
    SharePicture,
    ShareCopyPath,
    ShareOpenFolder,
    ShareOpenUpload,
    /// Result upload: show the consent (no helper starts here).
    UploadBegin,
    /// The consent's Upload button: the only act that starts the upload helper.
    UploadConfirm,
    /// Leave the consent, or stop the running upload helper.
    UploadCancel,
    /// Open the approval page for the helper's validated code.
    UploadApprove,
    UploadOpenResult,
    UploadCopyLink,
    OpenDetails,
    OpenLogsView,
    WizPick,
    WizCheck,
    WizPmCheck,
    WizReady,
    WizRemove,
    WizRemoveGo,
    WizRemoveCancel,
    OpenWizard,
    // Retained for the screens P2b rebuilds and the worker logic they use.
    Hist(usize),
    PickA(usize),
    PickB(usize),
    SweepAdd,
    SweepUps,
    SweepRes,
    SweepClear,
    SweepRepeat,
    SweepGo,
    SweepStop,
    SweepDel(usize),
    CmpPics,
    CmpScene(i32),
    LogFilter(usize),
    CopyDiag,
    CopyReport,
    OpenLogs,
    VerifyAll,
    ShowStart,
    UsePreset,
    RunAnyway,
    CancelPre,
    Part(usize),
    // P2b screens: history, system tabs and the online PresentMon fallback.
    HistEntry(usize),
    HistPart(usize, usize),
    HistSelect(usize),
    HistExpand(usize),
    HistCompare,
    HistFilter(usize),
    HistRefresh,
    SysRefresh,
    GsRefresh,
    FetchPresentmon,
    UpdateCheck,
    /// "Update now": download, check and stage the signed update, then restart into it.
    UpdateNow,
    /// "Restart to update": start the switch helper and close the launcher.
    UpdateRestart,
    /// Open one of the project's fixed web addresses (System page links row).
    OpenLink(crate::weblink::Link),
    /// Open the Ko-fi page (only offered while its address is set).
    OpenKofi,
    /// 0.1.6: open the shown benchmark's page on medusabench.com (from its link files).
    OnlineOpen,
    /// 0.1.6: only some parts are on the site: the share window at the upload consent.
    OnlineUploadRest,
    /// 0.1.6: History's site cell: open the page, or (incomplete) the result with "Upload the rest".
    HistOnline(usize),
    /// 0.1.6: "Remove from medusabench.com": ask in the window first (nothing runs).
    RemoveAsk,
    /// 0.1.6: the question's Remove button: the only act that starts the delete helper.
    RemoveConfirm,
    /// 0.1.6: the question's Keep button.
    RemoveKeep,
    /// 0.1.6: the outcome's "Open its page" after the site had no result for the key (`GONE`).
    RemoveOpenPage,
}

/// 0.1.6: removing the shown benchmark from the site.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RemoveStage {
    /// The Remove button only.
    Idle,
    /// The question with Remove and Keep; nothing has started.
    Confirm,
    /// Started (or refused before starting): its progress and final word.
    Active,
}

/// The upload panel of the share window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UploadStage {
    /// Only the "Upload to medusabench.com" button.
    Idle,
    /// The consent text with Upload and Cancel; nothing has started.
    Consent,
    /// Started (or refused before starting): the helper's progress and final word.
    Active,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tag {
    Show,
    Parts,
    A,
    B,
}

/// A worker's answer: which view asked, the reports (newest first) and the run folder.
struct Loaded {
    rows: Vec<Row>,
    entries: Vec<HistoryEntry>,
    dirs: Vec<PathBuf>,
    skipped: usize,
}
/// A worker's report answer with its request identity (tag, generation and
/// primary file key): a slow answer from an older request is discarded.
#[derive(Debug, Clone, PartialEq)]
struct LoadAnswer {
    tag: Tag,
    gen: u64,
    key: PathBuf,
    reps: Vec<Option<Report>>,
}

/// A setup step's answer: which step and the tool's answer (ok, code, plain sentence).
type SetupAnswer = (usize, spawn::WizAnswer);

/// A setup state worker answer: the new state (when it ran) and an optional plain message.
struct StateMsg {
    state: Option<SetupState>,
    msg: Option<(bool, String)>,
    roots: Option<Vec<PathBuf>>,
}

/// Which wizard row an answer belongs to.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WizKind {
    Adopt,
    Build,
    Pm,
    Ready,
    RemoveAsk,
    RemoveGo,
}

/// What the advanced setup tools show.
#[derive(Default)]
struct Wiz {
    busy: bool,
    adopt: Option<spawn::WizAnswer>,
    build: Option<spawn::WizAnswer>,
    ready: Option<spawn::WizAnswer>,
    remove: Option<spawn::WizAnswer>,
    /// The confirm word of the copy about to be removed: the confirm block is up while this is set.
    confirm: Option<String>,
}

/// Build the share document of one run folder and save it as `result.lbshare` in that
/// folder. A readable `result.lbshare` already there is reused (same `submission_id`, so the
/// site never counts the run twice); it is rebuilt once, keeping that id, when the graphics
/// card or driver in it differs from what the run itself recorded (an older build took them
/// from the PC at export time). The GPU and driver come from the run's own records when it
/// has them. The document passes the plausibility validator and the host privacy self-test
/// first. 0.1.2: also rebuilt (same id) when its validity is not the card's verdict.
/// 0.1.4: the file is `mbench-share/4` with the benchmark this part belongs to (its
/// `session`; a benchmark saved before 0.1.4 gets its one id here, for all its parts); an
/// older file, or one whose session differs, is rebuilt once with the same id.
/// Returns the file's full path and whether the file already there was kept as it was.
fn export_lbshare(env: &mbench_detect::scan::HostEnv, dir: &std::path::Path) -> Result<(PathBuf, bool), String> {
    let name = format!("result.{}", mbench_score::share::EXT);
    let png_name = format!("result.{}", "png");
    let existing = dir.join(&name);
    let old = if existing.is_file() {
        let doc = mbench_detect::fsread::read_capped(&existing, 4 * 1024 * 1024).ok().and_then(|b| String::from_utf8(b).ok()).and_then(|t| mbench_score::share::parse(&t));
        if doc.is_none() {
            return Err("A result.lbshare file in this run's folder could not be read. Remove it and try again.".into());
        }
        doc
    } else {
        None
    };
    let (gpu, source) = crate::report::gpu_for_dir(dir);
    let session = mbench_score::session::of_dir_or_mint(dir, &args::infer_test);
    if let Some(o) = &old {
        // 0.1.2: an older file whose validity is not the card's verdict (an older
        // build counted an unscored scene's exclusion) is rebuilt too.
        let verdict = mbench_score::build_card(&[mbench_score::load::load_run(dir, None)], gpu.clone()).verdict();
        let same_verdict = o.validity.valid == verdict.valid && o.validity.codes == verdict.codes;
        let same_session = o.schema == mbench_score::share::SCHEMA && o.session == session;
        if same_verdict && same_session && !share_gpu_outdated(o, gpu.as_ref().filter(|_| source == crate::report::GpuSource::Recorded)) {
            return Ok((existing, true));
        }
    }
    let id = old.as_ref().map_or_else(mbench_score::share::new_submission_id, |o| o.submission_id.clone());
    let (json, doc) = match share_doc_of(env, dir, gpu, &id, session) {
        Ok(v) => v,
        // The run cannot be rebuilt (for example it no longer scores): keep the file it has.
        Err(_) if old.is_some() => return Ok((existing, true)),
        Err(e) => return Err(e),
    };
    if old.is_some() {
        // Rebuild: replace the older file and its picture (same submission id).
        if !mbench_detect::out::discard_loose_file_in(dir, &name) {
            return Err("Could not replace the older share file in this run's folder.".into());
        }
        let _ = mbench_detect::out::discard_loose_file_in(dir, &png_name);
    }
    mbench_detect::out::write_new_file_in(dir, &name, json.as_bytes()).map_err(|_| "Could not write the share file.".to_string())?;
    let _ = mbench_detect::out::write_new_file_in(dir, &png_name, &crate::sharecard::png(&doc));
    Ok((existing, false))
}

/// 0.1.2: what a "Save as" dialog worker hands back: the bytes to write and the
/// path the user chose (`None` = cancelled, nothing changes).
struct SaveAnswer {
    bytes: Vec<u8>,
    chosen: Option<PathBuf>,
}

/// An older share file holds another card or driver than the run itself recorded.
/// Without a recorded adapter there is nothing to correct it with.
fn share_gpu_outdated(old: &mbench_score::share::ShareDoc, recorded: Option<&mbench_score::GpuInfo>) -> bool {
    recorded.is_some_and(|g| old.hw.gpu_name.as_deref() != Some(g.name.as_str()) || old.hw.driver != g.driver)
}

/// The checked share document of one run folder: its JSON and the document.
fn share_doc_of(env: &mbench_detect::scan::HostEnv, dir: &std::path::Path, gpu: Option<mbench_score::GpuInfo>, id: &str, session: Option<mbench_score::share::ShareSession>) -> Result<(String, mbench_score::share::ShareDoc), String> {
    let run = mbench_score::load::load_run(dir, None);
    let card = mbench_score::build_card(&[run], gpu);
    if card.partial {
        return Err("This part did not finish all of its scenes, so it cannot be shared. Only a part that finished every scene can go on the site.".into());
    }
    if card.score.is_none() {
        return Err("This part has no score, so it cannot be shared.".into());
    }
    let mut doc = mbench_score::share::from_card(&card, id);
    doc.session = session;
    if !mbench_score::validate::is_ok(&mbench_score::validate::validate(&doc)) {
        return Err("This part's numbers did not pass the share check (odd or inconsistent values), so it cannot be shared.".into());
    }
    let json = mbench_score::share::to_json(&doc);
    if !mbench_detect::sys::host_needles(env).self_test(json.as_bytes()).is_empty() {
        return Err("The export was stopped by the privacy check. Nothing was written.".into());
    }
    Ok((json, doc))
}

/// The two offered cards: the v0.2 benchmark (Standard, Extended, Night or City skyline) and Explosions only.
const CARD_V02: usize = 0;
const CARD_FX: usize = 1;
const CARD_COUNT: usize = 2;

fn card_pack(card: usize) -> Pack {
    match card {
        CARD_FX => Pack::V02Fx,
        _ => Pack::V02,
    }
}

/// A run shown on the Results screen.
#[derive(Clone)]
struct Shown {
    title: String,
    test_label: String,
    when: String,
    report: Report,
    cmp: Option<Comparison>,
    prev_when: Option<String>,
    dir: Option<PathBuf>,
    status: Option<HistoryStatus>,
    status_text: String,
    /// The test the user started when this is one part of a multi-part run
    /// ("Standard benchmark"); the Results header names it instead of the part.
    session_label: Option<String>,
}

impl Shown {
    fn new(test_label: String, when: String, dir: Option<PathBuf>) -> Shown {
        let title = format!("{}   {}", test_label, when);
        Shown { title, test_label, when, report: Report::empty(), cmp: None, prev_when: None, dir, status: None, status_text: String::new(), session_label: None }
    }

    /// The test named in the Results header: the session's test for a part of a
    /// multi-part run, else the run's own label.
    fn header_label(&self) -> &str {
        self.session_label.as_deref().unwrap_or(&self.test_label)
    }
}

/// One part of a chained session waiting to be loaded.
struct PartPlan {
    test_label: String,
    when: String,
    dir: PathBuf,
    prev_label: Option<String>,
    status: Option<HistoryStatus>,
    status_text: String,
}

/// The declared shape and entry status of the chained session shown on
/// Results, so missing parts stay visible even though only present parts load.
#[derive(Debug, Clone, Default, PartialEq)]
struct SessionScope {
    /// Every part pack id the session declared, in session order.
    declared: Vec<String>,
    /// Declared pack ids that have no loaded result (missing or unreadable).
    missing: Vec<String>,
    /// Entry-level status/text from history (e.g. Partial).
    status: Option<HistoryStatus>,
    status_text: String,
}

impl SessionScope {
    fn partial(&self) -> bool {
        !self.missing.is_empty() || self.status == Some(HistoryStatus::Partial)
    }
}

/// The two run folders, the scene number shown and their decoded pictures (`None` when either cannot be read).
type PicCache = (PathBuf, PathBuf, u32, Option<(slider::Pic, slider::Pic)>);
/// The cached composited compare picture: folders, scene, split pixel, size and BGRA pixels.
type PicComp = (PathBuf, PathBuf, u32, i32, u32, u32, Vec<u8>);
/// P1-9 test seam: the first start (production: `spawn::first_start`, the `mbench setup first-start` verb).
#[cfg(test)]
type CopyStartSeam = fn(&Host, &(dyn Fn(&str) + Sync)) -> spawn::WizAnswer;

/// Scroll lag: the inputs `ViewCache` was computed from (all in memory, cheap to compare).
#[derive(Debug, Clone, PartialEq)]
struct ViewKey {
    bench_root: PathBuf,
    runs_root: PathBuf,
    play_install: Option<PathBuf>,
    items: Vec<RtKey>,
}

/// One runtime row's in-memory identity: exe, data folder, launch kind, profile id.
#[derive(Debug, Clone, PartialEq)]
struct RtKey {
    exe: PathBuf,
    data_root: Option<PathBuf>,
    launch: String,
    id: String,
}

impl RtKey {
    fn of(r: &mbench_detect::runtimes::RuntimeInfo) -> Self {
        RtKey { exe: r.exe.clone(), data_root: r.data_root.clone(), launch: r.launch.clone(), id: r.id.clone() }
    }
}

/// One runtime row's shown facts. `stamp` (size, modified time) lets a refresh
/// keep the role of an unchanged program file without hashing it again.
#[derive(Debug, Clone)]
struct RtFacts {
    key: RtKey,
    stamp: Option<(u64, Option<std::time::SystemTime>)>,
    source: Source,
    role: crate::runtime_pick::Role,
}

/// Scroll lag: what the screens show from the disk, computed once per refresh
/// instead of on every draw (a wheel tick repaints the whole window).
#[derive(Debug, Clone, Default)]
struct ViewCache {
    key: Option<ViewKey>,
    copy_todo: Option<(&'static str, &'static str, Act)>,
    stale_partial: bool,
    copy_path_ok: bool,
    helper_present: bool,
    rt: Vec<RtFacts>,
}

#[allow(dead_code)]
struct App {
    hwnd: HWND,
    scale: f64,
    /// The resolution of the monitor the window is on (for the preset check).
    monitor_px: Option<(u32, u32)>,
    canvas: RefCell<Option<Canvas>>,
    // Navigation.
    dest: Dest,
    results_tab: ResultsTab,
    system_tab: SystemTab,
    // Start options.
    card: usize,
    setup: Setup,
    pm: bool,
    /// The HUD level over the game (saved in the preferences).
    hud: overlay::HudLevel,
    fx: bool,
    /// The v0.2 benchmark card's choice (one of [`args::BENCH_CHOICES`]; Standard by default).
    variant: Choice,
    offered: Vec<Pack>,
    /// S-TESTER-UI: the consent card, open after a run or setup step reported
    /// COPY_RECORD_MISSING, COPY_CONSENT_MISSING or COPY_RECORD_CHANGED.
    consent: Option<consent::Card>,
    /// The answer of the card's step: (was it the accept step, the answer).
    consent_slot: Arc<Mutex<Option<(bool, consent::Answer)>>>,
    /// The choice the current chain was started with (its name on Running and Results).
    chain_choice: Choice,
    /// 0.1.4: the benchmark the current chain runs, fixed once per press of Start (id, test,
    /// explosions, the warm-up lead and the part count) and reused for every launch of it.
    /// 0.1.5: never recomputed from `warm_lead`, which a History refresh clears mid-chain.
    bench_plan: Option<BenchPlan>,
    // Run lifecycle.
    run: Option<Run>,
    chain: Vec<Pack>,
    session: Vec<Pack>,
    chain_i: usize,
    chain_started: Option<Instant>,
    chain_wait: Option<Instant>,
    ranges: Vec<(Pack, u64, u64)>,
    results: Vec<Shown>,
    sel_part: usize,
    parts_plan: Vec<PartPlan>,
    session_scope: SessionScope,
    exited_at: Option<(Instant, u32)>,
    gate: Gate,
    overlay: Option<Overlay>,
    timeline: crate::timelinelog::TimelineLog,
    tracker: Option<Tracker>,
    view: Option<View>,
    progress_smooth: view::Smooth,
    /// 0.1.5: the time left of the running benchmark.
    eta: eta::Eta,
    scene_timing: SceneTiming,
    error: Option<String>,
    /// g10 leftover: the code of [`Self::error`] when it came from a first start (its card
    /// then offers the first-start action); dropped as soon as the error changes.
    first_start_error: Option<String>,
    tool_tail: Option<String>,
    stop_asked: bool,
    stop_slot: Arc<Mutex<Option<bool>>>,
    taskbar: Option<crate::taskbar::Taskbar>,
    taskbar_tried: bool,
    recovering: bool,
    recover_slot: Arc<Mutex<Option<Result<(), String>>>>,
    // Setup state and workers.
    sst: SetupState,
    /// P1-6: this Windows account's frame-capture permission (read-only token check).
    pm_perm: mbench_sweep::PermState,
    #[cfg(test)]
    pm_perm_override: Option<mbench_sweep::PermState>,
    state_slot: Arc<Mutex<Option<StateMsg>>>,
    pm_answer: Option<spawn::WizAnswer>,
    pm_slot: Arc<Mutex<Option<spawn::WizAnswer>>>,
    pm_busy: bool,
    verify_busy: bool,
    setup_busy: Option<usize>,
    setup_scan_busy: bool,
    setup_slot: Arc<Mutex<Option<SetupAnswer>>>,
    /// First start: the verb's newest progress line, and its answer.
    first_start_line: Arc<Mutex<Option<String>>>,
    first_start_slot: Arc<Mutex<Option<spawn::WizAnswer>>>,
    setup_msgs: [Option<(bool, String)>; 4],
    setup_codes: [String; 4],
    pm_fetch_busy: bool,
    pm_fetch_msg: Option<(bool, String)>,
    pm_fetch_slot: Arc<Mutex<Option<spawn::WizAnswer>>>,
    pm_helper_present_override: Option<bool>,
    // Self-update: the signed check (at start and every few hours), the
    // download-and-stage step, and the restart into the switch helper.
    update_checking: bool,
    update_answer: Option<spawn::UpdateCheck>,
    update_check_slot: Arc<Mutex<Option<spawn::UpdateCheck>>>,
    update_last_check: Option<Instant>,
    update_preparing: bool,
    update_prepare_slot: Arc<Mutex<Option<spawn::UpdatePrepare>>>,
    /// The user pressed Update now: restart as soon as the update is staged.
    update_restart_when_ready: bool,
    /// The version of a verified, staged update.
    update_ready: Option<String>,
    /// The last update step failed: (plain sentence, offer the releases page).
    update_failed: Option<(&'static str, bool)>,
    /// The version installed by the last switch (shown once after the restart).
    update_done: Option<String>,
    update_restarting: bool,
    update_note: String,
    /// Tests: what starting the switch helper returns (never a real process).
    #[cfg(test)]
    update_switch_seam: Option<Result<(), (String, String)>>,
    setup_note: String,
    custom_roots: Vec<PathBuf>,
    runtime_pick: RuntimePicker,
    runtime_user_picked: bool,
    rt_default: Option<PathBuf>,
    rt_msg: String,
    /// Exe pins used by the launcher's launchability predicate (compiled-in; tests set fixtures).
    pins: Vec<mbench_runtime::exe_pins::ExePin>,
    /// Scroll lag: the disk facts the screens show, refreshed on the timer, after
    /// state changes and after actions. Paint only reads them.
    vc: ViewCache,
    /// The next This PC frame scrolls to the Data card (set by the update notice).
    scroll_to_data: std::cell::Cell<bool>,
    /// True while `paint` runs: shown facts come from `vc`, never from the disk.
    /// Start, `next_part` and every action keep their fresh checks.
    painting: std::cell::Cell<bool>,
    /// Tests: keep `vc` across frames like the window does (frames refresh it otherwise).
    #[cfg(test)]
    vc_hold: bool,
    host: Host,
    /// Save import test seam: replaces `spawn::import_save` (no real game folder is read in tests).
    #[cfg(test)]
    import_save_seam: Option<fn(&Host) -> spawn::WizAnswer>,
    /// P1-9 test seam: replaces `spawn::first_start` (no game is launched in tests).
    #[cfg(test)]
    copy_start_seam: Option<CopyStartSeam>,
    wiz: Wiz,
    wiz_slot: Arc<Mutex<Vec<(WizKind, spawn::WizAnswer)>>>,
    wiz_again: bool,
    // Notices and pages the next slice rebuilds.
    message: String,
    pre_block: bool,
    log_filter: Filter,
    log_lines: Vec<LogLine>,
    diag_msg: String,
    diag_busy: bool,
    diag_slot: Arc<Mutex<Option<Result<PathBuf, String>>>>,
    sys: Option<pages::SysInfo>,
    sys_slot: Arc<Mutex<Option<pages::SysInfo>>>,
    setup_skipped: bool,
    onboarding_forced: bool,
    manage_open: bool,
    share_open: bool,
    share_msg: String,
    /// The share file written (or reused) by the last export (inside the run folder;
    /// the upload helper reads this one).
    share_path: Option<PathBuf>,
    /// 0.1.2: the file the user last saved through the "Save as" dialog.
    saved_path: Option<PathBuf>,
    /// 0.1.3: the last "Save as" dialog was cancelled after an earlier save:
    /// the earlier file stays listed, labelled "Saved earlier".
    save_cancelled: bool,
    /// 0.1.2: a "Save as" dialog is open (one at a time).
    save_busy: bool,
    /// 0.1.2: the dialog worker's answer: what was saved, the bytes, the chosen path.
    save_slot: Arc<Mutex<Option<SaveAnswer>>>,
    /// Tests: the "Save as" dialog's answer (`Some(None)` = cancelled); never a real dialog.
    #[cfg(test)]
    save_seam: Option<Option<PathBuf>>,
    /// Result upload from the share window (`upload.rs`, `spawn::start_upload`).
    upload_stage: UploadStage,
    upload_run: Option<spawn::UploadRun>,
    /// What the helper said so far, copied on the timer; paint reads only this.
    upload_view: crate::upload::Progress,
    /// Feedback of the open and copy buttons.
    upload_note: String,
    /// The window was closed while an approved upload was sending: the launcher
    /// (window hidden) exits when it ends, at the latest at this time.
    upload_exit_at: Option<Instant>,
    /// Tests: start this stand-in (exe, argv) instead of the real helper.
    #[cfg(test)]
    upload_seam: Option<(PathBuf, Vec<std::ffi::OsString>)>,
    /// Tests: the command line the launcher built for the real helper.
    #[cfg(test)]
    upload_argv_seen: Vec<std::ffi::OsString>,
    #[cfg(test)]
    upload_off_override: Option<bool>,
    /// 0.1.6: the part folders of the running upload, in `--file` order: a `RESULT` line's
    /// link goes into the matching folder; `upload_links` of them are written.
    upload_dirs: Vec<PathBuf>,
    upload_links: usize,
    /// 0.1.6: the shown benchmark's place on the site, keyed by its part folders.
    online_cache: RefCell<Option<(Vec<PathBuf>, crate::online::Online)>>,
    /// 0.1.6: removing the shown benchmark from the site.
    takedown_stage: RemoveStage,
    takedown_run: Option<spawn::RemoveRun>,
    takedown_view: crate::online::RemoveProgress,
    /// The part folders the remove was started for (their link files are updated once).
    takedown_dirs: Vec<PathBuf>,
    /// The ids in those folders' link files when the question was asked: exactly these are sent.
    takedown_ids: Vec<String>,
    takedown_applied: bool,
    /// The page of the first part the site reported `GONE` (from its link file, read before
    /// that file was dropped): the outcome's "Open its page".
    takedown_gone_url: Option<String>,
    /// Tests: start this stand-in (exe, argv) instead of the real helper.
    #[cfg(test)]
    takedown_seam: Option<(PathBuf, Vec<std::ffi::OsString>)>,
    /// Tests: the command line the launcher built for the real helper.
    #[cfg(test)]
    takedown_argv_seen: Vec<std::ffi::OsString>,
    result_note: String,
    rows: Vec<Row>,
    entries: Vec<HistoryEntry>,
    hist_loading: bool,
    hist_skipped: usize,
    hist_sel: Vec<usize>,
    hist_expanded: Option<usize>,
    hist_filter: usize,
    pending_part: usize,
    scroll: usize,
    hist_slot: Arc<Mutex<Option<Loaded>>>,
    load_slot: Arc<Mutex<Vec<LoadAnswer>>>,
    view_gen: u64,
    pick_gen: [u64; 2],
    finished: Option<Option<PathBuf>>,
    shown: Option<Shown>,
    loading: bool,
    pick: [Option<usize>; 2],
    pick_rep: [Option<Report>; 2],
    pics: bool,
    sweep_rep: usize,
    pic_scene: usize,
    pic_split: std::cell::Cell<f32>,
    pic_drag: std::cell::Cell<bool>,
    pic_rect: std::cell::Cell<(i32, i32, i32, i32)>,
    pic_cache: RefCell<Option<PicCache>>,
    pic_comp: RefCell<Option<PicComp>>,
    sweep_q: sweep::Queue,
    sweep: Option<Sweep>,
    sweep_last: Vec<sweep::Row>,
    sweep_msg: String,
    sweep_stop: bool,
    gs: Option<mbench_detect::gamesettings::GameSettings>,
    gs_msg: String,
    // Before a run: disk and load check on a worker, its notes.
    pre_slot: Arc<Mutex<Option<mbench_detect::preflight::Facts>>>,
    pre_busy: bool,
    pre_ok: bool,
    pre_warn: Vec<String>,
    /// The precheck refusal shown in the notice card (for its extra action).
    pre_blocker: Option<precheck::Blocker>,
    /// d5: the user chose "Run anyway" over a running cargo build.
    ignore_cargo: bool,
    #[cfg(test)]
    pre_facts_seam: Option<precheck::Facts>,
    /// Tests: the consent steps the window asked for (nothing is spawned in tests).
    #[cfg(test)]
    consent_runs: Vec<args::RecordCmd>,
    // R31: the saves' completion bucket and tutorial state of the selected runtime.
    save_state: mbench_score::save::SaveState,
    // Warm-up.
    warm: bool,
    warm_lead: bool,
    warm_done: bool,
    warm_ranges: Vec<(Pack, u64, u64)>,
    closing: bool,
    ticks: u32,
    _mutex: Option<mbench_sweep::spawn::Lock>,
    /// The named mutex the launcher lock is taken on (test override: unique per test).
    launcher_lock_name: String,
    // Kit interaction state.
    ui_state: RefCell<UiState>,
    frame_input: RefCell<FrameInput>,
    last_frame: RefCell<FrameOutput>,
    pending_acts: RefCell<Vec<Act>>,
    shift: bool,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    /// The App's state folder, readable while `APP` itself is borrowed (the
    /// window place is saved from WM_DESTROY triggered inside a tick).
    static HOST_STATE_DIR: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

/// The fixed name of the launcher's single-instance mutex.
const LAUNCHER_LOCK_NAME: &str = r"Local\lbench-launcher-v1";
/// Shown while another launcher holds the single-instance mutex.
/// How often the open launcher checks for an update again (never during a run).
const UPDATE_RECHECK: Duration = Duration::from_secs(6 * 60 * 60);

const LOCK_REASON: &str = "Another launcher is already open. Close it before changing setup, starting a run or recovering.";
/// P1-6: frame capture needs a Windows group no normal user has by default.
const PM_PERM_TITLE: &str = "Frame-time capture needs permission";
const PM_PERM_BODY: &str = "Frame capture needs the Windows group \"Performance Log Users\". Ask an administrator to add your account to it (Computer Management -> Local Users and Groups -> Groups), then sign out and back in. mbench never asks for administrator rights itself.";
const PM_PERM_BLOCK: &str = "Frame-time capture is not permitted for your Windows account yet. Turn off Record frame times, or ask an administrator to add your account to the group Performance Log Users, then sign out and back in.";
/// State shown while `mbench recover` runs (it can wait for the game and the helper).
const RECOVERY_RUNNING: &str = "Recovery is still running. This can take a few minutes; please wait.";
/// d8: plain note beside the stale `.partial` cleanup action.
const PARTIAL_NOTE: &str = "An earlier benchmark copy did not finish. Remove the unfinished copy folder, then press Make the benchmark copy again.";

impl App {
    fn selected_pack(&self) -> Option<Pack> {
        let p = card_pack(self.card);
        self.offered.contains(&p).then_some(p)
    }

    /// The choice Start runs: the v0.2 card's variant, or Explosions only.
    fn selected_choice(&self) -> Option<Choice> {
        self.selected_pack().map(|p| if p == Pack::V02 { self.variant } else { Choice::ExplosionsOnly })
    }

    /// P1-6: re-read the token's frame-capture permission (read-only, never
    /// elevates). Tests inject a fixed value through `pm_perm_override`.
    fn refresh_pm_perm(&mut self) {
        #[cfg(test)]
        if let Some(p) = self.pm_perm_override {
            self.pm_perm = p;
            return;
        }
        self.pm_perm = mbench_sweep::pm_permission();
    }

    /// True when frame times are ticked and this account cannot capture them.
    fn pm_needs_permission(&self) -> bool {
        self.pm_perm == mbench_sweep::PermState::NeedsPermission && self.pm
    }

    fn pm_perm_block(&self) -> Option<String> {
        self.pm_needs_permission().then(|| PM_PERM_BLOCK.to_string())
    }

    /// Plain note for the setup PresentMon card while permission is missing.
    fn pm_perm_note(&self) -> Option<&'static str> {
        (self.pm_perm == mbench_sweep::PermState::NeedsPermission).then_some(PM_PERM_BODY)
    }

    /// Re-try taking the single-instance mutex (d6/f6): a second window may
    /// acquire it once the first launcher (e.g. a hidden one finishing a run)
    /// has exited.
    fn ensure_launcher_lock(&mut self) -> bool {
        if self._mutex.is_none() {
            match mbench_sweep::spawn::acquire(&self.launcher_lock_name) {
                Ok(l) => {
                    self._mutex = Some(l);
                    if self.message == ANOTHER_OPEN {
                        self.message.clear();
                    }
                }
                Err(_) => return false,
            }
        }
        true
    }

    fn lock_reason(&self) -> Option<&'static str> {
        self._mutex.is_none().then_some(LOCK_REASON)
    }

    /// d8: the default target `mbench setup make-copy` uses (its store folder
    /// plus `bench-copy`), whose `.partial` sibling the cleanup verb removes.
    fn default_copy_target(&self) -> Option<PathBuf> {
        let la = self.host.env.local_appdata.as_deref()?;
        Some(mbench_detect::config::store_dir(la).join("bench-copy"))
    }

    /// d8: does the default copy target have a stale `.partial` folder?
    fn stale_partial_present(&self) -> bool {
        if self.cached() {
            return self.vc.stale_partial;
        }
        let Some(to) = self.default_copy_target() else { return false };
        let mut s = to.as_os_str().to_os_string();
        s.push(".partial");
        let p = PathBuf::from(s);
        mbench_detect::fsread::exists_nofollow(&p) && mbench_detect::fsread::is_plain_dir(&p)
    }

    fn partial_cleanup_needed(&self) -> bool {
        self.stale_partial_present() || self.setup_codes[1] == "COPY_PARTIAL_LEFTOVER"
    }

    fn clear_pre(&mut self) {
        self.pre_block = false;
        self.pre_blocker = None;
    }

    /// Precheck facts for one start attempt (tests inject fixed facts through
    /// `pre_facts_seam` so a real cargo.exe cannot change the result).
    fn precheck_facts(&self, pack: Pack, child_alive: bool, fx_opt_in: bool, save_root: &std::path::Path) -> precheck::Facts {
        #[cfg(test)]
        if let Some(f) = &self.pre_facts_seam {
            return f.clone();
        }
        precheck::gather(pack, child_alive, fx_opt_in, save_root, &self.host)
    }

    fn fill_picker(&mut self) {
        self.offered = args::offered(&self.host.repo_root, self.fx);
        if self.card >= CARD_COUNT || !self.offered.contains(&card_pack(self.card)) {
            self.card = CARD_V02;
        }
    }

    fn running(&self) -> bool {
        self.run.is_some() || self.chain_wait.is_some()
    }

    fn queue(&self, a: Act) {
        self.pending_acts.borrow_mut().push(a);
    }

    fn reset_scroll(&self) {
        self.ui_state.borrow_mut().set_scroll("main", 0.0);
    }

    fn bench_root(&self) -> PathBuf {
        self.sst.benchmark_copy.path.clone().unwrap_or_else(|| self.host.config.bench_root.clone())
    }

    /// The role of one runtime for this launcher (one predicate for every screen).
    fn runtime_role(&self, r: &mbench_detect::runtimes::RuntimeInfo) -> crate::runtime_pick::Role {
        if let Some(f) = self.cached_rt(r) {
            return f.role;
        }
        crate::runtime_pick::role(r, &self.bench_root(), self.host.config.play_install.as_deref(), &self.pins)
    }

    /// Where one runtime comes from (install, benchmark copy, runner); cached while painting.
    pub(crate) fn rt_source(&self, r: &mbench_detect::runtimes::RuntimeInfo) -> Source {
        if let Some(f) = self.cached_rt(r) {
            return f.source;
        }
        crate::runtime_pick::source_of(r, &self.bench_root())
    }

    /// Scroll lag: true while painting with a filled cache (paint reads, never the disk).
    fn cached(&self) -> bool {
        self.painting.get() && self.vc.key.is_some()
    }

    fn cached_rt(&self, r: &mbench_detect::runtimes::RuntimeInfo) -> Option<&RtFacts> {
        if !self.cached() {
            return None;
        }
        self.vc.rt.iter().find(|f| f.key.exe == r.exe && f.key.id == r.id && f.key.launch == r.launch && f.key.data_root == r.data_root)
    }

    fn view_key(&self) -> ViewKey {
        ViewKey {
            bench_root: self.bench_root(),
            runs_root: self.host.config.runs_root.clone(),
            play_install: self.host.config.play_install.clone(),
            items: self.runtime_pick.items.iter().map(RtKey::of).collect(),
        }
    }

    /// Scroll lag: recompute the shown disk facts (timer, state change, action).
    /// A runtime whose program file has the same size and time keeps its role, so
    /// a runner is not hashed again on every refresh.
    fn refresh_view_cache(&mut self) {
        let key = self.view_key();
        let same_ctx = self.vc.key.as_ref().is_some_and(|k| k.bench_root == key.bench_root && k.play_install == key.play_install);
        let old = std::mem::take(&mut self.vc.rt);
        let play = self.host.config.play_install.clone();
        let rt = self
            .runtime_pick
            .items
            .iter()
            .map(|r| {
                let k = RtKey::of(r);
                let source = crate::runtime_pick::source_of(r, &key.bench_root);
                let stamp = std::fs::metadata(&r.exe).ok().map(|m| (m.len(), m.modified().ok()));
                let kept = old.iter().find(|o| same_ctx && o.key == k && o.source == source && o.stamp.is_some() && o.stamp == stamp).map(|o| o.role);
                let role = kept.unwrap_or_else(|| crate::runtime_pick::role(r, &key.bench_root, play.as_deref(), &self.pins));
                RtFacts { key: k, stamp, source, role }
            })
            .collect();
        self.vc.key = None;
        self.vc.copy_todo = self.copy_todo();
        self.vc.stale_partial = self.stale_partial_present();
        self.vc.copy_path_ok = self.copy_path_ok();
        self.vc.helper_present = self.helper_present();
        // 0.1.6: the shown benchmark's link files are read again after an action or the timer.
        *self.online_cache.borrow_mut() = None;
        self.vc.rt = rt;
        self.vc.key = Some(key);
    }

    /// The benchmark copy folder is a plain folder (Open folder / Remove are offered).
    pub(crate) fn copy_path_ok(&self) -> bool {
        if self.cached() {
            return self.vc.copy_path_ok;
        }
        self.sst.benchmark_copy.path.as_ref().is_some_and(|p| mbench_detect::fsread::is_plain_dir(p))
    }

    /// The online helper (mbench-fetch.exe) is beside the tool.
    pub(crate) fn helper_present(&self) -> bool {
        if self.cached() {
            return self.vc.helper_present;
        }
        spawn::fetch_helper(&self.host).is_some()
    }

    /// The selected runtime when it is a launchable runner forwarded with `--runtime`.
    fn forwarded_runtime(&self) -> Option<&mbench_detect::runtimes::RuntimeInfo> {
        self.runtime_pick.current().filter(|r| self.runtime_role(r) == crate::runtime_pick::Role::Runner)
    }

    /// True when the selected runtime is a runner profile (launch "run").
    fn selected_runner_launch(&self) -> bool {
        self.runtime_pick.current().is_some_and(|r| r.launch == "run")
    }

    /// `(effective presentmon, forwarded runner exe)` for the Start command line.
    /// S2b: frame-time recording is wired for runner runtimes too, so PresentMon
    /// is sent alongside `--runtime` when ticked.
    fn launch_inputs(&self) -> (bool, Option<PathBuf>) {
        let rt = self.forwarded_runtime().map(|r| r.exe.clone());
        (self.pm, rt)
    }

    /// The exact argv and PresentMon env the next Start would use (same builder as spawn).
    #[cfg(test)]
    fn launch_plan_for(&self, pack: Pack, parts: &[Pack]) -> std::io::Result<spawn::LaunchPlan> {
        let (pm, rt) = self.launch_inputs();
        spawn::launch_plan(&self.host, pack, parts, pm, self.fx, self.setup, self.hud.on(), false, rt.as_deref(), None)
    }

    /// R31: the package root whose saves the run will use: a runner's own data
    /// folder when one is selected, else the benchmark copy.
    fn save_root(&self) -> PathBuf {
        match self.forwarded_runtime() {
            Some(rt) => rt.data_root.clone().unwrap_or_else(|| crate::runtime_pick::root_of(&rt.exe)),
            None => self.bench_root(),
        }
    }

    fn refresh_save(&mut self) {
        self.save_state = mbench_score::save::state(&self.save_root());
    }

    /// R31: refuse a run while the newest save is still in the opening tutorial.
    /// Unknown saves pass (fail-open, the warning stays visible).
    fn save_gate(&mut self) -> bool {
        match precheck::save_block(self.save_state) {
            Some(b) => {
                self.note_block(b);
                false
            }
            None => true,
        }
    }

    fn onboarding_visible(&self) -> bool {
        !self.setup_skipped && (self.sst.first_run || self.onboarding_forced)
    }

    fn pm_status(&self) -> PresentmonStatus {
        match &self.pm_answer {
            Some(a) if a.ok => PresentmonStatus::Ok,
            Some(a) if a.code == "PRESENTMON_WRONG" => PresentmonStatus::Wrong,
            Some(_) => PresentmonStatus::Missing,
            None => self.sst.presentmon.status,
        }
    }

    fn pm_reason(&self) -> String {
        match &self.pm_answer {
            Some(a) if !a.text.trim().is_empty() => a.text.clone(),
            _ => match self.sst.presentmon.status {
                PresentmonStatus::Unknown => "Checking the PresentMon file...".into(),
                _ => self.sst.presentmon.reason.clone(),
            },
        }
    }

    fn tools_reason(&self) -> String {
        match self.sst.tools.status {
            ToolsStatus::Installed if self.sst.tools.verified => "The benchmark tools are installed and match their pins.".into(),
            _ => self.sst.tools.reason.clone(),
        }
    }

    fn tools_ok(&self) -> bool {
        self.sst.tools.status == ToolsStatus::Installed && self.sst.tools.verified
    }

    /// A11: the install step answered while the Start card showed the tools
    /// refusal: a success clears it (Start works again); a failure says why.
    fn after_tools_reinstall(&mut self, ok: bool, text: &str) {
        if !self.pre_blocker.as_ref().is_some_and(|b| matches!(b.refusal, precheck::Refusal::ToolsOutOfDate | precheck::Refusal::ToolsChanged)) {
            return;
        }
        if ok {
            self.message = TOOLS_REINSTALLED.into();
            self.pre_block = false;
            self.pre_blocker = None;
        } else {
            self.message = text.to_string();
        }
    }

    /// A11: the tools are there but need reinstalling (out of date or changed).
    fn tools_reinstall(&self) -> bool {
        matches!(self.sst.tools.status, ToolsStatus::OutOfDate | ToolsStatus::Tampered)
    }

    fn pm_ok(&self) -> bool {
        self.pm_status() == PresentmonStatus::Ok
    }

    fn selected_is_runner(&self) -> bool {
        self.forwarded_runtime().is_some()
    }

    /// Why the currently selected runtime cannot be started, when it is a
    /// detect-only profile (found on this PC, but with no verified launch path).
    fn detect_only_block(&self) -> Option<String> {
        self.runtime_pick.current().filter(|r| crate::runtime_pick::detect_only(r)).map(|r| format!("{} was detected, but this launcher cannot start it yet. Pick a benchmark copy or a supported runner.", r.display))
    }

    /// Why the currently selected runner cannot be used (non-portable, unpinned, ...).
    fn runner_block(&self) -> Option<String> {
        let r = self.runtime_pick.current()?;
        // Same rule as `runtime_pick::runner_block_note`, through the (paint-cached) role.
        let runnerish = r.launch == "run" || self.rt_source(r) == Source::Runner;
        let note = match self.runtime_role(r) {
            crate::runtime_pick::Role::Blocked(n) if runnerish => n,
            _ => return None,
        };
        Some(format!("{} cannot be used for a run: {}. Pick another runner or a benchmark copy.", r.display, note))
    }

    /// Any refusal of the selected runtime or options before Start.
    fn start_block_reason(&self) -> Option<String> {
        self.detect_only_block().or_else(|| self.runner_block()).or_else(|| self.pm_perm_block()).or_else(|| self.setup_helper_block()).or_else(|| self.consent_block())
    }

    /// S-TESTER-UI: while the consent card's step runs, Start waits for it.
    fn consent_block(&self) -> Option<String> {
        self.consent.as_ref().is_some_and(|c| c.busy()).then(|| "The benchmark copy is being checked. Wait for it to finish, then start.".to_string())
    }

    /// S-TESTER-UI: open the consent card for `code` (only the three card codes
    /// open it) and run the record step, which shows the copy's code. Never accepts.
    fn open_consent(&mut self, code: &str) {
        if let Some(card) = consent::Card::open(code) {
            self.consent = Some(card);
            self.consent_run(args::RecordCmd::Check);
        }
    }

    /// Run one consent step off the window thread (the hardened `mbench setup` helper path).
    fn consent_run(&mut self, cmd: args::RecordCmd) {
        #[cfg(test)]
        {
            self.consent_runs.push(cmd);
        }
        #[cfg(not(test))]
        {
            let (host, slot) = (self.host.clone(), Arc::clone(&self.consent_slot));
            std::thread::spawn(move || {
                let accept = matches!(cmd, args::RecordCmd::Accept(_));
                let a = spawn::record_copy(&host, &cmd);
                if let Ok(mut s) = slot.lock() {
                    *s = Some((accept, a));
                }
            });
        }
    }

    /// Tests: what `finish` does with a run that ended with refusal `code`.
    #[cfg(test)]
    fn finish_error_for_test(&mut self, code: &str) {
        self.error = Some(code.to_string());
        if consent::opens_card(code) {
            self.open_consent(code);
        }
    }

    /// The answer of a consent step.
    fn on_consent_answer(&mut self, accept: bool, a: consent::Answer) {
        let Some(card) = self.consent.as_mut() else { return };
        if !accept {
            card.on_check(a);
            return;
        }
        if card.on_accept(a) {
            // The copy changed after the code was shown: fetch the new code (never accept it).
            // uiwire2 A2: keyboard focus leaves the accept button, so a second Enter cannot
            // accept the new code unseen; it goes to Check again.
            {
                let mut st = self.ui_state.borrow_mut();
                if st.is_focused(kit::id_of("consent-use")) {
                    st.set_focus(Some(kit::id_of("consent-check")));
                }
            }
            self.consent_run(args::RecordCmd::Check);
        } else if card.accepted() {
            // Start works now, without a restart: the old refusal card goes.
            self.error = None;
            self.tool_tail = None;
            self.message.clear();
            self.pre_block = false;
            self.pre_blocker = None;
        }
    }

    /// S3b (verifier P2): while our own mutating setup/wizard helper runs
    /// (copy, install, adopt, remove, partial cleanup), Start is refused so a
    /// benchmark never races the helper's writes.
    fn setup_helper_block(&self) -> Option<String> {
        (self.setup_busy.is_some() || self.wiz.busy).then(|| "A setup step is running. Wait for it to finish, then start.".to_string())
    }

    /// The render-config rows of the Full HUD: what this run asked the game
    /// for (the preset), the rest unknown during the run.
    fn hud_config(&self) -> Vec<crate::hud::ConfigRow> {
        use crate::hud::ConfigRow;
        let (preset, upscaler) = if self.setup.my_settings { (String::new(), String::new()) } else { (self.setup.profile.label(), self.setup.upscaler.label().to_string()) };
        vec![ConfigRow::known("Preset", &preset), ConfigRow::known("Upscaler", &upscaler), ConfigRow::unknown("Frame gen"), ConfigRow::unknown("Ray tracing"), ConfigRow::unknown("Anti-Lag 2")]
    }

    fn save_prefs(&self) {
        if let Some(dir) = self.host.state_dir.as_deref() {
            crate::prefs::save_to(dir, &crate::prefs::Prefs { hud: self.hud });
        }
    }

    fn setup_ready(&self) -> bool {
        if self.start_block_reason().is_some() {
            return false;
        }
        let copy_ok = self.sst.benchmark_copy.status == CopyStatus::Ready || self.selected_is_runner();
        copy_ok && self.tools_ok() && self.pm_ok()
    }

    fn setup_ready_reason(&self) -> Option<String> {
        if let Some(m) = self.start_block_reason() {
            return Some(m);
        }
        if self.setup_ready() {
            return None;
        }
        let copy_ok = self.sst.benchmark_copy.status == CopyStatus::Ready || self.selected_is_runner();
        let mut missing: Vec<&str> = Vec::new();
        if !copy_ok {
            if self.runtime_pick.current().is_none() {
                missing.push("choose a game or runner");
            } else {
                missing.push("a benchmark copy (or a runner)");
            }
        }
        if !self.tools_ok() {
            missing.push("install the benchmark tools");
        }
        if !self.pm_ok() {
            missing.push("install PresentMon");
        }
        Some(format!("Still needed: {}.", missing.join(", ")))
    }

    fn persist_default(&mut self, exe: &std::path::Path) -> bool {
        if !self.ensure_launcher_lock() {
            self.rt_msg = LOCK_REASON.into();
            return false;
        }
        let Some(dir) = self.host.state_dir.clone() else { return false };
        match mbench_detect::runtimes::write_default(&dir, exe) {
            Ok(()) => {
                self.rt_default = Some(exe.to_path_buf());
                true
            }
            Err(_) => false,
        }
    }

    /// Re-read the history on a worker thread; with `of`, also find the run
    /// folder of the run that just ended (pack, spawn time, exit time).
    fn load_history(&mut self, of: Vec<(Pack, u64, u64)>) {
        let slot = Arc::clone(&self.hist_slot);
        let warm_ranges = std::mem::take(&mut self.warm_ranges);
        let mark = if self.warm_lead || self.warm_done { warmup::Mark::Warm } else { warmup::Mark::Cold };
        self.warm_lead = false;
        self.hist_loading = true;
        self.hist_sel.clear();
        let root = self.host.config.runs_root.clone();
        std::thread::spawn(move || {
            let mut rows = history::list(&root);
            for (p, a, b) in &warm_ranges {
                if let Some(d) = history::find_current(&rows, *a, *b, *p).map(|r| r.dir.clone()) {
                    warmup::write(&d, warmup::Mark::WarmupRun);
                    rows.retain(|r| r.dir != d);
                }
            }
            let (entries, skipped) = history::list_entries_report(&root);
            let dirs: Vec<PathBuf> = of.iter().filter_map(|(p, a, b)| history::find_current(&rows, *a, *b, *p).map(|r| r.dir.clone())).collect();
            for d in &dirs {
                warmup::write(d, mark);
            }
            if let Ok(mut s) = slot.lock() {
                *s = Some(Loaded { rows, entries, dirs, skipped });
            }
        });
    }

    /// Read run folders on a worker thread (the score parse can take a moment).
    /// The answer carries the request tag, generation and first run folder so a
    /// stale answer can never overwrite the currently shown run.
    fn load_reports(&self, tag: Tag, gen: u64, jobs: Vec<(PathBuf, Option<i32>)>) {
        let slot = Arc::clone(&self.load_slot);
        let key = jobs.first().map(|(d, _)| d.clone()).unwrap_or_default();
        std::thread::spawn(move || {
            let reps = jobs.iter().map(|(d, tz)| Some(report::load(d, *tz))).collect();
            if let Ok(mut s) = slot.lock() {
                s.push(LoadAnswer { tag, gen, key, reps });
            }
        });
    }

    fn open_run(&mut self, i: usize) {
        let Some(row) = self.rows.get(i) else { return };
        let mut test_label = row.pack.clone();
        let mut when = row.when.clone();
        let mut status = None;
        let mut status_text = String::new();
        let mut prev: Option<(PathBuf, Option<i32>, String)> = None;
        if let Some((ei, pi)) = match_entry(&self.entries, &row.dir) {
            let e = &self.entries[ei];
            let part = pi.and_then(|k| e.parts.get(k));
            match part {
                Some(p) => {
                    test_label = p.test_label.clone();
                    when = e.when.clone();
                    status = Some(p.status);
                    status_text = p.status_text.clone();
                    prev = previous_for(&self.entries, ei, &p.pack_id, p.quick, p.comparability.as_deref(), p.personal);
                }
                None => {
                    test_label = e.test_label.clone();
                    when = e.when.clone();
                    status = Some(e.status);
                    status_text = e.status_text.clone();
                    prev = previous_for(&self.entries, ei, &e.pack_id, e.quick, e.comparability.as_deref(), e.personal);
                }
            }
        }
        let mut jobs = vec![(row.dir.clone(), row.tz_min)];
        let mut sh = Shown::new(test_label, when, Some(row.dir.clone()));
        sh.status = status;
        sh.status_text = status_text;
        if let Some((pd, ptz, pw)) = prev {
            jobs.push((pd, ptz));
            sh.prev_when = Some(pw);
        }
        self.shown = Some(sh);
        self.results.clear();
        self.sel_part = 0;
        self.session_scope = SessionScope::default();
        self.loading = true;
        self.dest = Dest::Results;
        self.results_tab = ResultsTab::Summary;
        self.reset_scroll();
        self.view_gen = self.view_gen.wrapping_add(1);
        let gen = self.view_gen;
        self.load_reports(Tag::Show, gen, jobs);
    }

    /// The Results screen of a chained session: one tab per part, each read like a single run.
    fn open_parts(&mut self, dirs: &[PathBuf]) {
        let (mut jobs, mut plan) = (Vec::new(), Vec::new());
        let mut session_label: Option<String> = None;
        for d in dirs {
            let Some(row) = self.rows.iter().find(|r| &r.dir == d) else { continue };
            let mut test_label = row.pack.clone();
            let mut when = row.when.clone();
            let mut status = None;
            let mut status_text = String::new();
            let mut prev: Option<(PathBuf, Option<i32>, String)> = None;
            if let Some((ei, pi)) = match_entry(&self.entries, d) {
                let e = &self.entries[ei];
                if e.chained && session_label.is_none() {
                    session_label = Some(e.test_label.clone());
                }
                if let Some(k) = pi.and_then(|k| e.parts.get(k)) {
                    test_label = k.test_label.clone();
                    when = e.when.clone();
                    status = Some(k.status);
                    status_text = k.status_text.clone();
                    prev = previous_for(&self.entries, ei, &k.pack_id, k.quick, k.comparability.as_deref(), k.personal);
                } else {
                    test_label = e.test_label.clone();
                    when = e.when.clone();
                    status = Some(e.status);
                    status_text = e.status_text.clone();
                }
            } else {
                let ids: Vec<&str> = self.rows.iter().map(|r| r.pack_id.as_str()).collect();
                if let Some(i) = self.rows.iter().position(|r| r.dir == *d) {
                    if let Some(j) = compare::previous_same_pack(&ids, i) {
                        let pr = &self.rows[j];
                        prev = Some((pr.dir.clone(), pr.tz_min, pr.when.clone()));
                    }
                }
            }
            jobs.push((d.clone(), row.tz_min));
            let mut prev_label = None;
            if let Some((pd, ptz, pw)) = prev {
                jobs.push((pd, ptz));
                prev_label = Some(pw);
            }
            plan.push(PartPlan { test_label, when, dir: d.clone(), prev_label, status, status_text });
        }
        if plan.is_empty() {
            return;
        }
        let mut scope = SessionScope::default();
        if let Some(first) = dirs.first() {
            if let Some((ei, _)) = match_entry(&self.entries, first) {
                let e = &self.entries[ei];
                if e.chained {
                    let declared: Vec<String> = if e.declared_parts.is_empty() { e.parts.iter().map(|p| p.pack_id.clone()).collect() } else { e.declared_parts.clone() };
                    let present: Vec<&str> = e.parts.iter().filter(|p| dirs.iter().any(|d| d == &p.dir)).map(|p| p.pack_id.as_str()).collect();
                    let missing = declared.iter().filter(|id| !present.iter().any(|x| x == &id.as_str())).cloned().collect();
                    scope = SessionScope { declared, missing, status: Some(e.status), status_text: e.status_text.clone() };
                }
            }
        }
        let first_when = plan.first().map(|p| p.when.clone()).unwrap_or_default();
        let label = session_label.unwrap_or_else(|| self.chain_choice.title().to_string());
        let mut sh = Shown::new(label.clone(), first_when, plan.first().map(|p| p.dir.clone()));
        sh.test_label = label;
        self.shown = Some(sh);
        self.results.clear();
        self.sel_part = 0;
        self.pending_part = 0;
        self.session_scope = scope;
        self.parts_plan = plan;
        self.loading = true;
        self.dest = Dest::Results;
        self.results_tab = ResultsTab::Summary;
        self.reset_scroll();
        self.view_gen = self.view_gen.wrapping_add(1);
        let gen = self.view_gen;
        self.load_reports(Tag::Parts, gen, jobs);
    }

    fn set_pick(&mut self, slot: usize, i: usize) {
        let Some(e) = self.entries.get(i) else { return };
        let dir = e.data_dir().to_path_buf();
        let tz = e.tz_min;
        self.pick[slot] = Some(i);
        self.pick_rep[slot] = None;
        self.pic_scene = 0;
        self.pic_drag.set(false);
        let slot_idx = slot.min(1);
        self.pick_gen[slot_idx] = self.pick_gen[slot_idx].wrapping_add(1);
        let gen = self.pick_gen[slot_idx];
        self.load_reports(if slot == 0 { Tag::A } else { Tag::B }, gen, vec![(dir, tz)]);
    }

    fn auto_pick(&mut self) {
        if self.pick.iter().any(Option::is_some) || self.entries.is_empty() {
            return;
        }
        self.set_pick(0, 0);
        let partner = compare::previous_comparable_entries(&self.entries, 0).or_else(|| (self.entries.len() > 1).then_some(1));
        if let Some(j) = partner {
            self.set_pick(1, j);
        }
    }

    /// Open a history entry (or one part of a chained session) on Results -> Summary.
    fn open_entry(&mut self, ei: usize, part: usize) {
        let Some(e) = self.entries.get(ei).cloned() else { return };
        self.results.clear();
        self.sel_part = 0;
        self.loading = true;
        self.dest = Dest::Results;
        self.results_tab = ResultsTab::Summary;
        self.reset_scroll();
        self.session_scope = SessionScope::default();
        let declared: Vec<String> = if e.declared_parts.is_empty() {
            e.parts.iter().map(|p| p.pack_id.clone()).collect()
        } else {
            e.declared_parts.clone()
        };
        if e.chained && (e.parts.len() > 1 || declared.len() > 1) {
            // Build the plan from the declared session parts so missing parts are
            // known; only present parts get a load job.
            let mut used = vec![false; e.parts.len()];
            let mut chosen: Vec<usize> = Vec::new();
            let mut missing: Vec<String> = Vec::new();
            for id in &declared {
                if let Some(k) = e.parts.iter().enumerate().position(|(k, p)| !used[k] && p.pack_id == *id) {
                    used[k] = true;
                    chosen.push(k);
                } else {
                    missing.push(id.clone());
                }
            }
            for (k, was) in used.iter().enumerate() {
                if !*was {
                    chosen.push(k);
                }
            }
            let mut jobs = Vec::new();
            let mut plan = Vec::new();
            for k in chosen {
                let p = &e.parts[k];
                let prev = previous_for(&self.entries, ei, &p.pack_id, p.quick, p.comparability.as_deref(), p.personal);
                jobs.push((p.dir.clone(), e.tz_min));
                let mut prev_label = None;
                if let Some((pd, ptz, pw)) = prev {
                    jobs.push((pd, ptz));
                    prev_label = Some(pw);
                }
                plan.push(PartPlan { test_label: p.test_label.clone(), when: e.when.clone(), dir: p.dir.clone(), prev_label, status: Some(p.status), status_text: p.status_text.clone() });
            }
            if plan.is_empty() {
                return;
            }
            let mut sh = Shown::new(e.test_label.clone(), e.when.clone(), plan.first().map(|p| p.dir.clone()));
            sh.test_label = e.test_label.clone();
            self.shown = Some(sh);
            self.session_scope = SessionScope { declared, missing, status: Some(e.status), status_text: e.status_text.clone() };
            self.pending_part = part.min(plan.len() - 1);
            self.parts_plan = plan;
            self.view_gen = self.view_gen.wrapping_add(1);
            let gen = self.view_gen;
            self.load_reports(Tag::Parts, gen, jobs);
            return;
        }
        let (dir, test_label, status, status_text, pack_id, quick, comparability, personal) = if e.chained {
            let Some(p) = e.parts.get(part).or_else(|| e.parts.first()) else { return };
            (p.dir.clone(), p.test_label.clone(), p.status, p.status_text.clone(), p.pack_id.clone(), p.quick, p.comparability.clone(), p.personal)
        } else {
            (e.dir.clone(), e.test_label.clone(), e.status, e.status_text.clone(), e.pack_id.clone(), e.quick, e.comparability.clone(), e.personal)
        };
        let mut jobs = vec![(dir.clone(), e.tz_min)];
        let mut sh = Shown::new(test_label, e.when.clone(), Some(dir));
        sh.status = Some(status);
        sh.status_text = status_text;
        if let Some((pd, ptz, pw)) = previous_for(&self.entries, ei, &pack_id, quick, comparability.as_deref(), personal) {
            jobs.push((pd, ptz));
            sh.prev_when = Some(pw);
        }
        self.shown = Some(sh);
        self.pending_part = 0;
        self.view_gen = self.view_gen.wrapping_add(1);
        let gen = self.view_gen;
        self.load_reports(Tag::Show, gen, jobs);
    }

    fn fetch_presentmon(&mut self) {
        if self.pm_fetch_busy || self.running() || self.setup_busy.is_some() {
            return;
        }
        if !self.ensure_launcher_lock() {
            self.pm_fetch_msg = Some((false, LOCK_REASON.into()));
            self.message = LOCK_REASON.into();
            return;
        }
        self.pm_fetch_msg = None;
        self.pm_fetch_busy = true;
        let slot = Arc::clone(&self.pm_fetch_slot);
        let host = self.host.clone();
        std::thread::spawn(move || {
            let a = spawn::fetch_presentmon(&host);
            if let Ok(mut s) = slot.lock() {
                *s = Some(a);
            }
        });
    }

    fn apply_pm_fetch(&mut self, a: spawn::WizAnswer) {
        if a.ok {
            let text = a.text.trim_end_matches('.').to_string();
            self.pm_fetch_msg = Some((true, format!("{text}. Installing the tools...")));
            if !self.running() && self.setup_busy.is_none() {
                self.run_setup_step(2);
            }
        } else {
            self.pm_fetch_msg = Some((false, a.text));
        }
    }

    fn start_sweep(&mut self) {
        if self.sweep_q.items.is_empty() || self.running() || self.sweep.is_some() {
            return;
        }
        let (rounds, order, _) = sweep::REPEATS[self.sweep_rep % sweep::REPEATS.len()];
        let q = sweep::run_order(&self.sweep_q.items, rounds, order);
        self.sweep_last.clear();
        self.sweep_msg.clear();
        self.setup = q[0];
        self.sweep = Some(Sweep::new(q));
        self.start_inner();
        if self.run.is_none() {
            self.sweep = None;
            self.sweep_msg = format!("The sweep did not start: {}", self.message);
        }
        self.dest = Dest::Results;
        self.results_tab = ResultsTab::Sweep;
    }

    fn end_sweep(&mut self, why: &str) {
        if let Some(sw) = self.sweep.take() {
            self.sweep_last = sw.rows;
        }
        self.sweep_msg = why.to_string();
    }

    fn sweep_step(&mut self) {
        if self.sweep.is_none() || self.run.is_some() || self.chain_started.is_some() || self.loading {
            return;
        }
        let parts: Vec<Report> = if self.results.is_empty() { self.shown.iter().map(|s| s.report.clone()).collect() } else { self.results.iter().map(|s| s.report.clone()).collect() };
        let refs: Vec<&Report> = parts.iter().collect();
        let stop = self.sweep_stop;
        let Some(sw) = self.sweep.as_mut() else { return };
        let Some(cur) = sw.current() else { return };
        let row = sweep::row_of(cur, &refs);
        let next = sw.finish_current(row);
        self.dest = Dest::Results;
        self.results_tab = ResultsTab::Sweep;
        match next {
            Some(_) if stop => self.end_sweep("Sweep stopped. The results so far are below."),
            Some(setup) => {
                self.setup = setup;
                self.start_inner();
                if self.run.is_none() {
                    let why = format!("Sweep stopped: {}", self.message);
                    self.end_sweep(&why);
                }
                self.dest = Dest::Results;
                self.results_tab = ResultsTab::Sweep;
            }
            None => self.end_sweep("Sweep finished."),
        }
        self.sweep_stop = false;
    }

    fn start(&mut self) {
        if self.pre_busy || self.running() {
            self.ignore_cargo = false;
            return;
        }
        let _ = self.ensure_launcher_lock();
        if self.recovering {
            self.message = RECOVERY_RUNNING.into();
            self.pre_block = false;
            self.pre_blocker = None;
            self.ignore_cargo = false;
            return;
        }
        // P1-8: a new Start attempt supersedes any earlier run's error card.
        self.error = None;
        if self.consent.as_ref().is_some_and(|c| !c.busy()) {
            self.consent = None;
        }
        self.tool_tail = None;
        if let Some(m) = self.start_block_reason() {
            self.message = m;
            self.pre_block = true;
            self.pre_blocker = None;
            self.ignore_cargo = false;
            return;
        }
        if let Some(m) = start_refusal(self._mutex.is_some()) {
            self.message = m.into();
            self.pre_block = false;
            self.pre_blocker = None;
            self.ignore_cargo = false;
            return;
        }
        // A11: out-of-date or changed tools refuse before anything starts, with the reinstall action.
        if let Some(b) = precheck::tools_block(self.sst.tools.status) {
            self.note_block(b);
            self.ignore_cargo = false;
            return;
        }
        // R31: the save state is read fresh on every Start / Check again.
        self.refresh_save();
        if !self.save_gate() {
            self.pre_ok = false;
            self.pre_warn.clear();
            self.ignore_cargo = false;
            return;
        }
        self.pre_block = false;
        self.pre_blocker = None;
        if self.pre_ok {
            self.pre_ok = false;
            self.start_inner();
            return;
        }
        self.ignore_cargo = false;
        self.pre_busy = true;
        self.pre_warn.clear();
        self.message = "Checking free disk space and background load...".into();
        let (slot, root) = (Arc::clone(&self.pre_slot), self.host.config.runs_root.clone());
        std::thread::spawn(move || {
            let f = mbench_detect::preflight::gather(&root);
            if let Ok(mut s) = slot.lock() {
                *s = Some(f);
            }
        });
    }

    fn collect_pre(&mut self) {
        let Some(f) = self.pre_slot.lock().ok().and_then(|mut s| s.take()) else { return };
        self.pre_busy = false;
        let v = mbench_detect::preflight::judge(&f);
        self.message.clear();
        self.pre_blocker = None;
        if let Some(r) = v.refuse {
            self.message = r;
            self.pre_block = true;
        } else if v.warn.is_empty() {
            self.pre_ok = true;
            self.start();
        } else {
            self.pre_warn = v.warn;
        }
    }

    fn note_block(&mut self, b: precheck::Blocker) {
        self.message = b.text();
        self.pre_block = true;
        self.pre_blocker = Some(b);
        self.error = None;
        self.tool_tail = None;
    }

    /// Start without the load check (a sweep goes on to its next setup by itself). The disk is still checked.
    fn start_inner(&mut self) {
        let _ = self.ensure_launcher_lock();
        self.error = None;
        self.tool_tail = None;
        if let Some(m) = self.start_block_reason() {
            self.message = m;
            self.pre_block = true;
            self.pre_blocker = None;
            self.ignore_cargo = false;
            return;
        }
        if let Some(m) = start_refusal(self._mutex.is_some()) {
            self.message = m.into();
            self.pre_block = false;
            self.pre_blocker = None;
            self.ignore_cargo = false;
            return;
        }
        if let Some(b) = mbench_detect::preflight::free_bytes(self.host.runs_root()).filter(|b| *b < mbench_detect::preflight::MIN_FREE_BYTES) {
            self.message = mbench_detect::preflight::judge(&mbench_detect::preflight::Facts { free_bytes: Some(b), ..Default::default() }).refuse.unwrap_or_default();
            self.pre_block = true;
            self.pre_blocker = None;
            self.ignore_cargo = false;
            return;
        }
        let Some(choice) = self.selected_choice() else {
            self.message = "That pack is not available in this build.".into();
            self.ignore_cargo = false;
            return;
        };
        let (pm, rt) = self.launch_inputs();
        let (fx, setup) = (self.fx, self.setup);
        self.error = None;
        let avail: Vec<Pack> = EVERY.into_iter().filter(|p| mbench_detect::fsread::is_plain_dir(&p.dir(&self.host.repo_root))).collect();
        let wants_warm = self.warm && !self.warm_done && self.sweep.is_none();
        let plan = match plan_start(choice, fx, wants_warm, &avail) {
            Ok(p) => p,
            Err(m) => {
                self.message = m.into();
                self.ignore_cargo = false;
                return;
            }
        };
        let StartPlan { chain, session, warm: warm_pack } = plan;
        let warm_skipped = wants_warm && warm_pack.is_none();
        let first = chain[0];
        let save_root = self.save_root();
        let mut facts = self.precheck_facts(first, self.running(), fx, &save_root);
        self.save_state = facts.save;
        facts.child_pid = self.run.as_ref().map(|r| r.pid);
        // Only the unmeasured warm-up launch is shortened; every scored part runs in full.
        let (ovl, quick) = (self.hud.on(), warm_pack.is_some());
        let first_parts: Vec<Pack> = if warm_pack.is_none() { session.clone() } else { Vec::new() };
        // 0.1.4: one id for the whole benchmark (every scored launch of this Start).
        let bench_plan = BenchPlan::new(choice, &mbench_score::share::new_submission_id(), &chain, &session, warm_pack.is_some());
        let bench = bench_plan.at(chain.len(), !session.is_empty(), 0);
        let ignore_cargo = std::mem::take(&mut self.ignore_cargo);
        match precheck::decide_detail_with(first, &facts, &precheck::game_exe(), ignore_cargo) {
            Err(b) => self.note_block(b),
            Ok(()) => match launch_one(&self.host, first, &first_parts, pm, fx, setup, ovl, quick, rt.as_deref(), bench.as_ref()) {
                Err(_) => {
                    self.message = "Could not start mbench.".into();
                    self.pre_block = true;
                    self.pre_blocker = None;
                }
                Ok(run) => {
                    self.tracker = run.job.clone().and_then(|j| Tracker::new(j, &self.host.config.bench_root, rt.as_deref()));
                    self.warm_lead = warm_pack.is_some();
                    if warm_skipped {
                        self.message = "Warm-up skipped: this test has no warm-up pack in this build.".into();
                    }
                    self.warm_ranges.clear();
                    self.chain = chain;
                    self.chain_choice = choice;
                    self.bench_plan = Some(bench_plan);
                    self.session = session;
                    self.chain_i = 0;
                    self.chain_started = Some(Instant::now());
                    self.chain_wait = None;
                    self.ranges.clear();
                    self.results.clear();
                    self.session_scope = SessionScope::default();
                    self.run = Some(run);
                    self.exited_at = None;
                    self.gate = Gate::new();
                    self.view = None;
                    self.progress_smooth.reset();
                    self.eta = eta::Eta::new();
                    self.scene_timing.reset();
                    self.finished = None;
                    self.shown = None;
                    self.message.clear();
                    self.pre_block = false;
                    self.pre_blocker = None;
                    self.tool_tail = None;
                    if self.sweep.is_none() {
                        self.dest = Dest::Benchmark;
                    }
                }
            },
        }
    }

    /// 0.1.5: the scenes of every launch of the running benchmark, for [`eta`] (the warm-up
    /// launch runs quick: its first three scenes).
    fn eta_plan(&self) -> Vec<Vec<eta::SceneTime>> {
        (0..self.chain.len())
            .map(|i| {
                let parts = self.session_parts_at(i);
                let quick = self.warm_lead && i == 0;
                eta::launch_plan(if parts.is_empty() { &self.chain[i..=i] } else { parts }, quick)
            })
            .collect()
    }

    fn session_parts_at(&self, i: usize) -> &[Pack] {
        if !self.session.is_empty() && i + 1 == self.chain.len() {
            &self.session
        } else {
            &[]
        }
    }

    fn recover(&mut self) {
        if self.running() || self.recovering {
            return;
        }
        if !self.ensure_launcher_lock() {
            self.message = LOCK_REASON.into();
            self.pre_block = false;
            self.pre_blocker = None;
            return;
        }
        self.recovering = true;
        self.pre_block = false;
        self.pre_blocker = None;
        self.message = RECOVERY_RUNNING.into();
        let slot = Arc::clone(&self.recover_slot);
        let host = self.host.clone();
        std::thread::spawn(move || {
            let r = spawn::recover(&host);
            if let Ok(mut s) = slot.lock() {
                *s = Some(r);
            }
        });
    }

    fn stop_scene(&mut self) {
        if self.run.is_none() || self.stop_asked {
            return;
        }
        self.stop_asked = true;
        if self.sweep.is_some() {
            self.sweep_stop = true;
        }
        let slot = Arc::clone(&self.stop_slot);
        let host = self.host.clone();
        std::thread::spawn(move || {
            let ok = spawn::request_stop(&host);
            if let Ok(mut s) = slot.lock() {
                *s = Some(ok);
            }
        });
    }

    fn run_setup_step(&mut self, i: usize) {
        if self.running() || self.setup_busy.is_some() || i >= args::SETUP_STEPS.len() {
            return;
        }
        if !self.ensure_launcher_lock() {
            self.setup_msgs[i % 4] = Some((false, LOCK_REASON.into()));
            self.setup_note = LOCK_REASON.into();
            self.message = LOCK_REASON.into();
            return;
        }
        self.setup_busy = Some(i);
        self.setup_msgs[i] = None;
        let (step, slot) = (args::SETUP_STEPS[i], Arc::clone(&self.setup_slot));
        let pick = self.runtime_pick.current().map(|r| (crate::runtime_pick::root_of(&r.exe), crate::runtime_pick::source_of(r, &self.host.config.bench_root)));
        let host = self.host.clone();
        std::thread::spawn(move || {
            let r = match (step, pick) {
                (args::SetupStep::Copy, Some((root, crate::runtime_pick::Source::BenchCopy))) => {
                    let a = spawn::wizard(&host, &args::WizardCmd::Adopt(root));
                    spawn::WizAnswer { ok: a.ok, code: a.code.clone(), text: if a.ok { "This benchmark copy is ready to use. Your own game install was not changed.".to_string() } else { a.text }, lines: Vec::new() }
                }
                (args::SetupStep::Copy, Some((_, crate::runtime_pick::Source::Runner))) => spawn::WizAnswer { ok: false, code: "RUNNER_NOT_COPY".into(), text: "That entry is a runner, not a game install, so there is nothing to copy. Pick a larp install in step 1.".to_string(), lines: Vec::new() },
                (args::SetupStep::Copy, Some((root, _))) => spawn::setup_step_answer(&host, step, Some(&root)),
                _ => spawn::setup_step_answer(&host, step, None),
            };
            if let Ok(mut s) = slot.lock() {
                *s = Some((i, r));
            }
        });
    }

    fn run_wiz(&mut self, jobs: Vec<(WizKind, args::WizardCmd)>) {
        if self.running() || self.wiz.busy || jobs.is_empty() {
            return;
        }
        let mutates = jobs.iter().any(|(k, _)| matches!(k, WizKind::Adopt | WizKind::RemoveAsk | WizKind::RemoveGo));
        if mutates && !self.ensure_launcher_lock() {
            self.wiz.remove = Some(spawn::WizAnswer { ok: false, text: LOCK_REASON.into(), ..Default::default() });
            self.setup_note = LOCK_REASON.into();
            self.message = LOCK_REASON.into();
            return;
        }
        self.wiz.busy = true;
        let slot = Arc::clone(&self.wiz_slot);
        let host = self.host.clone();
        std::thread::spawn(move || {
            for (k, c) in jobs {
                let a = spawn::wizard(&host, &c);
                if let Ok(mut s) = slot.lock() {
                    s.push((k, a));
                }
            }
            if let Ok(mut s) = slot.lock() {
                s.push((WizKind::Ready, spawn::WizAnswer { code: "DONE".into(), ..Default::default() }));
            }
        });
    }

    fn wiz_checks(&mut self) {
        let ready = self.sst.benchmark_copy.status == CopyStatus::Ready;
        let mut jobs = Vec::new();
        if ready {
            jobs.push((WizKind::Build, args::WizardCmd::Verdict(self.bench_root())));
        } else {
            self.wiz.build = Some(spawn::WizAnswer { text: "No benchmark copy is set up yet. Make one or use a folder you already have.".into(), ..Default::default() });
        }
        jobs.push((WizKind::Ready, args::WizardCmd::Ready));
        self.run_wiz(jobs);
    }

    fn wiz_ready(&mut self) {
        self.run_wiz(vec![(WizKind::Ready, args::WizardCmd::Ready)]);
    }

    fn wiz_pick(&mut self) {
        if self.running() || self.wiz.busy {
            return;
        }
        if !self.ensure_launcher_lock() {
            self.wiz.adopt = Some(spawn::WizAnswer { ok: false, text: LOCK_REASON.into(), ..Default::default() });
            self.setup_note = LOCK_REASON.into();
            self.message = LOCK_REASON.into();
            return;
        }
        self.wiz.busy = true;
        self.wiz.adopt = None;
        let (owner, slot, host) = (self.hwnd.0 as isize, Arc::clone(&self.wiz_slot), self.host.clone());
        std::thread::spawn(move || {
            let a = match crate::picker::pick_folder(owner) {
                Some(p) => spawn::wizard(&host, &args::WizardCmd::Adopt(p)),
                None => spawn::WizAnswer { text: "No folder was chosen.".into(), ..Default::default() },
            };
            if let Ok(mut s) = slot.lock() {
                s.push((WizKind::Adopt, a));
                s.push((WizKind::Ready, spawn::WizAnswer { code: "DONE".into(), ..Default::default() }));
            }
        });
    }

    fn wiz_answer(&mut self, k: WizKind, a: spawn::WizAnswer) {
        if a.code == "DONE" && a.text.is_empty() {
            self.wiz.busy = false;
            self.refresh_setup();
            return;
        }
        match k {
            WizKind::Adopt => {
                if a.code == "UNSUPPORTED_BUILD" {
                    self.wiz.build = Some(a.clone());
                }
                let ok = a.ok;
                self.wiz.adopt = Some(a);
                if ok {
                    self.wiz.build = None;
                    self.wiz.confirm = None;
                    self.wiz.remove = None;
                    self.wiz_again = true;
                    self.refresh_setup();
                }
            }
            WizKind::Build => self.wiz.build = Some(a),
            WizKind::Pm => {
                setup_status::apply_presentmon_check(&mut self.sst, a.ok, &a.code, &a.text);
                self.pm_answer = Some(a);
            }
            WizKind::Ready => self.wiz.ready = Some(a),
            WizKind::RemoveAsk => match (a.code.as_str(), spawn::confirm_word_of(&a.text)) {
                ("CONFIRM_NEEDED", Some(w)) => {
                    self.wiz.confirm = Some(w);
                    self.reset_scroll();
                }
                _ => self.wiz.remove = Some(a),
            },
            WizKind::RemoveGo => {
                if a.ok {
                    self.wiz.build = None;
                    self.wiz_again = true;
                    self.refresh_setup();
                }
                self.wiz.confirm = None;
                self.wiz.remove = Some(a);
            }
        }
    }

    /// An upload helper is running (started and not finished).
    fn upload_busy(&self) -> bool {
        self.upload_run.as_ref().is_some_and(|r| !r.snapshot().done)
    }

    /// An approved upload is sending (the helper must be left to finish).
    fn upload_sending(&self) -> bool {
        self.upload_run.as_ref().is_some_and(|r| r.sending())
    }

    /// An online helper that must be left to finish: an approved upload sending, or a
    /// remove (its helper ends when the launcher does, so a close waits for it, bounded).
    fn helper_must_finish(&self) -> bool {
        self.upload_sending() || self.takedown_busy()
    }

    /// Closed during an approved upload or a remove: exit once it has ended or the wait ran out.
    fn upload_exit_due(&self, now: Instant) -> bool {
        self.upload_exit_at.is_some_and(|limit| self.run.is_none() && (!self.helper_must_finish() || now >= limit))
    }

    /// WM_CLOSE: `true` keeps the launcher (window hidden) while a run lives (SECUI-1/SECUI-11)
    /// or an online helper must finish (bounded by [`spawn::UPLOAD_EXIT_WAIT`]).
    fn close_keep(&mut self, now: Instant) -> bool {
        if self.run.is_some() {
            self.closing = true;
            return true;
        }
        if self.helper_must_finish() {
            self.closing = true;
            self.upload_exit_at = Some(now + spawn::UPLOAD_EXIT_WAIT);
            return true;
        }
        false
    }

    fn upload_reset(&mut self) {
        self.upload_stage = UploadStage::Idle;
        self.upload_run = None;
        self.upload_view = crate::upload::Progress::default();
        self.upload_note.clear();
    }

    /// `MBENCH_NO_UPLOAD` is set (not empty, not `0`).
    fn upload_off(&self) -> bool {
        #[cfg(test)]
        if let Some(v) = self.upload_off_override {
            return v;
        }
        crate::upload::opted_out()
    }

    /// 0.1.6: the part folders of the shown benchmark (what an upload sends), in order.
    fn shown_part_dirs(&self) -> Vec<PathBuf> {
        self.share_parts().iter().filter_map(|p| p.dir.clone()).collect()
    }

    /// 0.1.6: the shown benchmark's place on the site, from its link files (cached by folders).
    pub(crate) fn online(&self) -> crate::online::Online {
        let dirs = self.shown_part_dirs();
        if dirs.is_empty() {
            return crate::online::Online::default();
        }
        if let Some((k, o)) = self.online_cache.borrow().as_ref() {
            if *k == dirs {
                return o.clone();
            }
        }
        let o = crate::online::Online::of_dirs(&dirs);
        *self.online_cache.borrow_mut() = Some((dirs, o.clone()));
        o
    }

    /// 0.1.6: link files changed: read them again for the Results page and History.
    fn online_changed(&mut self, dirs: &[PathBuf]) {
        *self.online_cache.borrow_mut() = None;
        for e in self.entries.iter_mut() {
            if e.parts.iter().any(|p| dirs.contains(&p.dir)) || dirs.contains(&e.dir) {
                e.online = crate::online::Online::of_dirs(&e.parts.iter().map(|p| p.dir.clone()).collect::<Vec<_>>());
            }
        }
    }

    /// 0.1.6: write the link file of every part the helper has reported since the last look.
    fn record_upload_links(&mut self) {
        let results = self.upload_view.results.clone();
        if results.len() <= self.upload_links {
            return;
        }
        let mut changed: Vec<PathBuf> = Vec::new();
        for (k, r) in results.iter().enumerate().skip(self.upload_links) {
            if let (Some(dir), Some(link)) = (self.upload_dirs.get(k), crate::online::Link::from_url(&r.url)) {
                if crate::online::write_link(dir, &link) {
                    changed.push(dir.clone());
                }
            }
        }
        self.upload_links = results.len();
        self.online_changed(&changed);
    }

    /// The remove state belongs to the benchmark shown (another one shows the Remove button only).
    fn takedown_stage_shown(&self) -> RemoveStage {
        if self.takedown_stage != RemoveStage::Idle && self.takedown_dirs == self.shown_part_dirs() {
            self.takedown_stage
        } else {
            RemoveStage::Idle
        }
    }

    fn takedown_busy(&self) -> bool {
        self.takedown_run.as_ref().is_some_and(|r| !r.snapshot().done)
    }

    /// Remove is not offered (and its acts do nothing) while an upload is sending or a remove runs.
    fn takedown_blocked(&self) -> bool {
        self.upload_sending() || self.takedown_busy()
    }

    fn takedown_reset(&mut self) {
        self.takedown_stage = RemoveStage::Idle;
        self.takedown_run = None;
        self.takedown_view = crate::online::RemoveProgress::default();
        self.takedown_dirs.clear();
        self.takedown_ids.clear();
        self.takedown_applied = false;
        self.takedown_gone_url = None;
    }

    /// 0.1.6: "Remove from medusabench.com": ask in the window, and keep the shown benchmark's
    /// part folders and the ids in their link files now (Remove sends exactly these).
    fn ask_remove(&mut self) {
        if self.takedown_blocked() || !self.online().any() {
            return;
        }
        self.takedown_reset();
        self.takedown_stage = RemoveStage::Confirm;
        self.takedown_dirs = self.shown_part_dirs();
        self.takedown_ids = crate::online::Online::of_dirs(&self.takedown_dirs).ids;
    }

    /// The outcome's "Open its page": the first `GONE` part's page, checked again on open.
    fn takedown_open_target(&self) -> Option<&str> {
        self.takedown_gone_url.as_deref().filter(|u| crate::upload::result_url_ok(u))
    }

    /// 0.1.6: the question's Remove button: start `mbench-fetch.exe delete --id <id> ...` for
    /// the ids kept when the question was asked. Nothing starts without the question.
    fn start_remove(&mut self) {
        if self.takedown_stage != RemoveStage::Confirm || self.takedown_blocked() {
            return;
        }
        // The question was asked for the benchmark shown then; another one shown now starts nothing.
        if self.takedown_dirs != self.shown_part_dirs() {
            self.takedown_reset();
            return;
        }
        // A link changed since the question (for example a new upload of a part): send nothing
        // and close the question, so the next question names the ids that are on the site now.
        if crate::online::Online::of_dirs(&self.takedown_dirs).ids != self.takedown_ids {
            self.takedown_reset();
            return;
        }
        self.takedown_stage = RemoveStage::Active;
        self.takedown_applied = false;
        let ids = self.takedown_ids.clone();
        #[cfg(test)]
        let started = match self.takedown_seam.clone() {
            Some((exe, argv)) => match spawn::fetch_helper(&self.host).ok_or(spawn::REMOVE_NO_HELPER).and_then(|_| spawn::takedown_argv(&ids).ok_or(spawn::REMOVE_NO_IDS)) {
                Ok(real) => {
                    self.takedown_argv_seen = real;
                    spawn::spawn_remove(&exe, &argv, Duration::from_secs(30)).map_err(|_| spawn::REMOVE_NOT_STARTED)
                }
                Err(e) => Err(e),
            },
            None => Err(spawn::REMOVE_NOT_STARTED),
        };
        #[cfg(not(test))]
        let started = spawn::start_remove(&self.host, &ids);
        match started {
            Ok(run) => {
                self.takedown_view = run.snapshot();
                self.takedown_run = Some(run);
            }
            Err(why) => self.takedown_view = crate::online::RemoveProgress::not_started(why),
        }
    }

    /// 0.1.6: once the helper is done, drop the link file of every part it reported as no
    /// longer on the site (only this benchmark's part folders, only those ids).
    fn apply_remove(&mut self) {
        if self.takedown_applied || !self.takedown_view.done {
            return;
        }
        self.takedown_applied = true;
        let off: Vec<&String> = self.takedown_view.off_site().filter(|id| self.takedown_ids.contains(id)).collect();
        let dirs: Vec<PathBuf> = crate::online::dirs_with_ids(&self.takedown_dirs, &off).into_iter().cloned().collect();
        // GONE may also mean the key does not match: keep the page to open before its link goes.
        let gone: Vec<&String> = self.takedown_view.gone.iter().filter(|id| self.takedown_ids.contains(id)).collect();
        self.takedown_gone_url = crate::online::dirs_with_ids(&self.takedown_dirs, &gone).first().and_then(|d| crate::online::read_link(d)).map(|l| l.url);
        for d in &dirs {
            let _ = crate::online::takedown_link(d);
        }
        let all = self.takedown_dirs.clone();
        self.online_changed(&all);
    }

    /// The consent's Upload button: save (or reuse) the share file, then start
    /// `mbench-fetch.exe upload --file <path>`. Nothing starts without the
    /// consent shown in this share window.
    fn start_upload(&mut self) {
        if self.upload_stage != UploadStage::Consent || self.upload_busy() {
            return;
        }
        self.upload_note.clear();
        self.upload_run = None;
        self.upload_stage = UploadStage::Active;
        if self.upload_off() {
            self.upload_view = crate::upload::Progress::not_started(crate::upload::OPTED_OUT_TEXT);
            return;
        }
        // 0.1.2: a run that cannot be uploaded says why before anything is saved or started.
        if let Some(why) = self.upload_block() {
            self.upload_view = crate::upload::Progress::not_started(&why);
            return;
        }
        self.share_export();
        if self.share_path.is_none() {
            let why = std::mem::take(&mut self.share_msg);
            self.upload_view = crate::upload::Progress::not_started(&why);
            return;
        }
        self.share_msg.clear();
        // 0.1.2: every part of a one-launch run goes in the one upload (0.1.4: one benchmark, one result).
        let mut files: Vec<PathBuf> = Vec::new();
        let parts = self.upload_parts();
        let many = parts.len() > 1;
        self.upload_dirs = parts.iter().map(|(_, d)| d.clone()).collect();
        self.upload_links = 0;
        for (name, dir) in parts {
            match export_lbshare(&self.host.env, &dir) {
                Ok((f, _)) => files.push(f),
                Err(e) => {
                    let why = if many { format!("The {name} part: {e}") } else { e };
                    self.upload_view = crate::upload::Progress::not_started(&why);
                    return;
                }
            }
        }
        #[cfg(test)]
        let started = match self.upload_seam.clone() {
            Some((exe, argv)) => match spawn::fetch_helper(&self.host).ok_or(spawn::UPLOAD_NO_HELPER).and_then(|_| spawn::upload_argv(&files).ok_or(spawn::UPLOAD_BAD_FILE)) {
                Ok(real) => {
                    self.upload_argv_seen = real;
                    spawn::spawn_upload_n(&exe, &argv, Duration::from_secs(30), files.len()).map_err(|_| spawn::UPLOAD_NOT_STARTED)
                }
                Err(e) => Err(e),
            },
            None => Err(spawn::UPLOAD_NOT_STARTED),
        };
        #[cfg(not(test))]
        let started = spawn::start_upload(&self.host, &files);
        match started {
            Ok(run) => {
                self.upload_view = run.snapshot();
                self.upload_run = Some(run);
            }
            Err(why) => self.upload_view = crate::upload::Progress::not_started(why),
        }
    }

    /// 0.1.2: the parts one Share/Upload covers: every part of a one-launch
    /// run, else the result shown.
    /// What an upload sends: one result file per part, as (part name, run
    /// folder), in order. The consent text and the upload both use this list.
    pub(crate) fn upload_parts(&self) -> Vec<(String, PathBuf)> {
        self.share_parts().iter().map(|p| (views_results::part_tab_label(&p.report.pack_id, &p.test_label), p.dir.clone().unwrap_or_default())).collect()
    }

    fn share_parts(&self) -> Vec<&Shown> {
        if self.results.len() > 1 {
            self.results.iter().collect()
        } else {
            self.shown.iter().collect()
        }
    }

    /// 0.1.2: why this run cannot be uploaded, in one plain line with what to
    /// do (shown under the disabled Upload button); `None` when it can.
    fn upload_block(&self) -> Option<String> {
        let parts = self.share_parts();
        if parts.is_empty() || parts.iter().any(|p| p.dir.is_none()) {
            return Some("Open a result first.".into());
        }
        if parts.len() > spawn::UPLOAD_MAX_FILES {
            return Some(format!("This benchmark has {} parts; one upload takes at most {}.", parts.len(), spawn::UPLOAD_MAX_FILES));
        }
        let many = parts.len() > 1;
        parts.iter().find_map(|p| crate::report::not_valid_text(&p.report.verdict, many.then(|| views_results::part_tab_label(&p.report.pack_id, &p.test_label)).as_deref()))
    }

    /// 0.1.2: Save share file / Save picture: the share file is made (or reused)
    /// in the run folder as before, then the normal Windows "Save as" dialog,
    /// owned by the launcher window, asks where the copy goes (Downloads the first
    /// time, then the last folder chosen), with a readable default name. Never
    /// while a benchmark runs; one dialog at a time; Cancel changes nothing.
    fn begin_save(&mut self, picture: bool) {
        if self.save_busy {
            return;
        }
        if self.running() {
            self.share_msg = "Saving is available once the benchmark has finished.".into();
            return;
        }
        self.share_export();
        let Some(internal) = self.share_path.clone() else { return };
        let bytes = if picture {
            match std::fs::read(internal.with_extension("png")).ok().filter(|b| !b.is_empty()) {
                Some(b) => b,
                None => match mbench_detect::fsread::read_capped(&internal, 4 * 1024 * 1024).ok().and_then(|b| String::from_utf8(b).ok()).and_then(|t| mbench_score::share::parse(&t)) {
                    Some(doc) => crate::sharecard::png(&doc),
                    None => {
                        self.share_msg = "Could not make the picture of this result.".into();
                        return;
                    }
                },
            }
        } else {
            match mbench_detect::fsread::read_capped(&internal, 4 * 1024 * 1024) {
                Ok(b) => b,
                Err(_) => {
                    self.share_msg = "Could not read the share file of this result.".into();
                    return;
                }
            }
        };
        let (when, test) = self.shown.as_ref().map(|s| (s.when.clone(), s.test_label.clone())).unwrap_or_default();
        let part = (self.results.len() > 1).then(|| self.shown.as_ref().map(|s| views_results::part_tab_label(&s.report.pack_id, &s.test_label))).flatten();
        let ext = if picture { "png" } else { mbench_score::share::EXT };
        let name = crate::savefile::default_name(&when, &test, part.as_deref(), ext);
        self.share_msg.clear();
        #[cfg(test)]
        if let Some(chosen) = self.save_seam.clone() {
            self.finish_save(SaveAnswer { bytes, chosen });
            return;
        }
        self.save_busy = true;
        let (owner, slot, state) = (self.hwnd.0 as isize, Arc::clone(&self.save_slot), self.host.state_dir.clone());
        std::thread::spawn(move || {
            let start = crate::savefile::start_dir(state.as_deref());
            let chosen = crate::savefile::ask_save_path(owner, start.as_deref(), &name, ext);
            if let Ok(mut s) = slot.lock() {
                *s = Some(SaveAnswer { bytes, chosen });
            }
        });
    }

    /// 0.1.2: write the copy where the user chose and show the full path (with
    /// Open folder, which selects the file). A cancelled dialog changes nothing.
    fn finish_save(&mut self, a: SaveAnswer) {
        self.save_busy = false;
        // 0.1.3: Cancel after an earlier save keeps that file listed, labelled
        // as the earlier save, with one calm line; with no earlier save it
        // changes nothing (it used to show the earlier path with no word).
        let Some(path) = a.chosen else {
            if self.saved_path.is_some() {
                self.save_cancelled = true;
                self.share_msg = SAVE_CANCELLED_TEXT.into();
            }
            return;
        };
        if crate::savefile::write_chosen(&path, &a.bytes).is_err() {
            self.share_msg = "Could not save the file there. Pick another folder and try again.".into();
            return;
        }
        if let Some(state) = self.host.state_dir.as_deref() {
            crate::savefile::remember_dir(state, &path);
        }
        self.share_msg = format!("Saved to {}. Nothing was sent anywhere.", path.display());
        self.saved_path = Some(path);
        self.save_cancelled = false;
    }

    fn share_export(&mut self) {
        self.share_path = None;
        let Some(dir) = self.shown.as_ref().and_then(|s| s.dir.clone()) else {
            self.share_msg = "Open a result first.".into();
            return;
        };
        self.share_msg = match export_lbshare(&self.host.env, &dir) {
            Ok((path, reused)) => {
                self.share_path = Some(path);
                if reused { "Saved earlier: this is the same file. Nothing was sent anywhere.".into() } else { "Saved. Nothing was sent anywhere.".into() }
            }
            Err(e) => e,
        };
    }

    fn log_dir(&self) -> PathBuf {
        self.shown.as_ref().and_then(|s| s.dir.clone()).or_else(|| self.rows.first().map(|r| r.dir.clone())).unwrap_or_else(|| self.host.config.runs_root.clone())
    }

    fn refresh_logs(&mut self) {
        if let Some(run) = self.run.as_ref() {
            let text = run.shared.lock().map(|s| String::from_utf8_lossy(&s.stdout).into_owned()).unwrap_or_default();
            self.log_lines = pages::console_lines(&text);
            return;
        }
        self.log_lines = pages::log_in(&self.log_dir()).map(|p| pages::parse_log(&pages::read_tail(&p))).unwrap_or_default();
    }

    fn refresh_game_settings(&mut self) {
        self.gs = self.runtime_pick.current().and_then(|r| r.data_root.as_deref()).map(mbench_detect::gamesettings::read);
    }

    fn copy_diagnostics(&mut self) {
        if self.diag_busy || self.running() {
            return;
        }
        if !self.ensure_launcher_lock() {
            self.diag_msg = LOCK_REASON.into();
            return;
        }
        self.diag_busy = true;
        self.diag_msg = "Building the diagnostics bundle...".into();
        let (dir, slot, host) = (self.log_dir(), Arc::clone(&self.diag_slot), self.host.clone());
        std::thread::spawn(move || {
            let r = spawn::bugbundle(&host, &dir);
            if let Ok(mut s) = slot.lock() {
                *s = Some(r);
            }
        });
    }

    fn gather_sys(&mut self) {
        if self.sys.is_none() {
            let slot = Arc::clone(&self.sys_slot);
            let runs_root = self.host.config.runs_root.clone();
            std::thread::spawn(move || {
                let i = pages::gather(&runs_root);
                if let Ok(mut s) = slot.lock() {
                    *s = Some(i);
                }
            });
        }
    }

    /// The startup update check unless `MBENCH_NO_UPDATE_CHECK=1`; the timer
    /// repeats it every [`UPDATE_RECHECK`] while the launcher stays open.
    fn kick_update_check(&mut self) {
        if self.update_checking || spawn::update_check_disabled() {
            return;
        }
        self.start_update_check();
    }

    /// The timer's repeat check: due, no run, nothing else of the update busy.
    fn update_recheck_due(&self, now: Instant) -> bool {
        !spawn::update_check_disabled()
            && !self.running()
            && !self.update_checking
            && !self.update_preparing
            && !self.update_restarting
            && self.update_last_check.is_some_and(|t| now.saturating_duration_since(t) >= UPDATE_RECHECK)
    }

    fn start_update_check(&mut self) {
        if self.update_checking {
            return;
        }
        self.update_checking = true;
        self.update_last_check = Some(Instant::now());
        self.update_note.clear();
        let slot = Arc::clone(&self.update_check_slot);
        let host = self.host.clone();
        std::thread::spawn(move || {
            let a = spawn::update_check(&host);
            if let Ok(mut s) = slot.lock() {
                *s = Some(a);
            }
        });
    }

    /// "Update now": download, check and stage the signed update; the launcher
    /// restarts into it when that finished (unless a benchmark started meanwhile).
    fn start_update_now(&mut self) {
        if self.update_preparing || self.update_restarting {
            return;
        }
        if self.running() {
            self.update_failed = Some(update_notice::failure("UPDATE_RUN_ACTIVE"));
            return;
        }
        if self.update_ready.is_some() {
            self.restart_to_update();
            return;
        }
        let can = self.update_answer.as_ref().is_some_and(|a| a.ok && a.available && !a.manual);
        if !can {
            return;
        }
        if !self.ensure_launcher_lock() {
            self.update_note = LOCK_REASON.into();
            self.message = LOCK_REASON.into();
            return;
        }
        self.update_preparing = true;
        self.update_restart_when_ready = true;
        self.update_failed = None;
        self.update_note.clear();
        let slot = Arc::clone(&self.update_prepare_slot);
        let host = self.host.clone();
        std::thread::spawn(move || {
            let a = spawn::update_prepare(&host);
            if let Ok(mut s) = slot.lock() {
                *s = Some(a);
            }
        });
    }

    fn apply_update_prepare(&mut self, a: spawn::UpdatePrepare) {
        self.update_preparing = false;
        if a.ok {
            self.update_ready = Some(update_notice::plain_version(&a.version));
            self.update_failed = None;
            if std::mem::take(&mut self.update_restart_when_ready) && !self.running() {
                self.restart_to_update();
            }
        } else {
            self.update_restart_when_ready = false;
            self.update_failed = Some(update_notice::failure(&a.code));
        }
    }

    /// "Restart to update": start the switch helper (it waits for this
    /// launcher to close), then close. Never during a benchmark run.
    fn restart_to_update(&mut self) {
        if self.update_restarting {
            return;
        }
        if self.running() {
            self.update_failed = Some(update_notice::failure("UPDATE_RUN_ACTIVE"));
            return;
        }
        if self.helper_must_finish() {
            // An approved upload or a remove is running from the app folder: the switch would
            // wait on it (and closing would end the remove mid-request).
            self.update_failed = Some(update_notice::failure("UPDATE_BUSY"));
            return;
        }
        #[cfg(test)]
        let started = self.update_switch_seam.clone().unwrap_or_else(|| Err(("UPDATE_NOT_INSTALLED".into(), String::new())));
        #[cfg(not(test))]
        let started = spawn::start_update_switch(&self.host);
        match started {
            Ok(()) => {
                self.update_restarting = true;
                self.update_failed = None;
                if !cfg!(test) {
                    // SAFETY: this process's own window; the helper waits for this process to end.
                    let _ = unsafe { DestroyWindow(self.hwnd) };
                }
            }
            Err((code, _)) => {
                self.update_failed = Some(update_notice::failure(&code));
                if code == "UPDATE_NOT_STAGED" || code == "UPDATE_ROLLBACK" || code == "UPDATE_NOT_NEWER" || code == "UPDATE_SIGNATURE_INVALID" {
                    self.update_ready = None;
                }
            }
        }
    }

    /// What the launcher found at start (recovery, the last switch's result,
    /// a staged update).
    fn apply_update_startup(&mut self, s: spawn::UpdateStartup) {
        if let Some(t) = s.recovered {
            // F1: a recovery that could not finish, or a folder that was
            // incomplete until it ran, is the launcher's main message.
            if s.urgent {
                self.message = t.clone();
            }
            self.update_note = t;
        }
        match s.last_result.as_deref().map(update_notice::last_result) {
            Some(Ok(v)) => self.update_done = Some(v),
            Some(Err(f)) => self.update_failed = Some(f),
            None => {}
        }
        self.update_ready = s.ready;
    }

    /// The bottom-left notice for the current update state.
    pub(super) fn update_notice(&self) -> update_notice::Notice {
        update_notice::decide(&update_notice::Inputs {
            checks_off: spawn::update_check_disabled(),
            answer: self.update_answer.as_ref(),
            preparing: self.update_preparing,
            ready: self.update_ready.as_deref(),
            restarting: self.update_restarting,
            failed: self.update_failed,
            updated: self.update_done.as_deref(),
        })
    }

    fn verify_all(&mut self) {
        self.refresh_setup();
        self.refresh_pm_check();
        self.wiz.build = None;
        self.wiz_checks();
    }

    fn open_folder(&mut self) {
        let dir = self.shown.as_ref().and_then(|s| s.dir.clone()).or_else(|| self.finished.clone().flatten()).unwrap_or_else(|| self.host.config.runs_root.clone());
        if !spawn::open_folder(&dir) {
            self.message = "Could not open the results folder.".into();
            self.result_note = self.message.clone();
            self.pre_block = false;
        }
    }

    fn copy(&mut self) {
        let text = if self.results.len() > 1 {
            Some(self.results.iter().map(|s| s.report.summary_text(&s.title)).collect::<Vec<_>>().join("\n\n"))
        } else {
            self.shown.as_ref().filter(|s| !self.loading && !s.report.scenes.is_empty()).map(|s| s.report.summary_text(&s.title))
        };
        let msg = match text {
            None => "Nothing to copy yet.".to_string(),
            Some(t) if spawn::copy_text(&t) => "Results copied.".to_string(),
            Some(_) => "Could not copy.".to_string(),
        };
        self.result_note = msg.clone();
        self.message = msg.clone();
        if self.share_open {
            self.share_msg = msg;
        }
    }

    /// P1-9: do the benchmark copy's saves and settings exist (it has been started once)?
    /// The copy's first start counts as done: its saves and settings are there and no "not
    /// confirmed" note (g10: the game closed or crashed by itself) names it.
    /// The catalogue card of `code`; the first-start variant when it came from a first start.
    pub(crate) fn card_entry(&self, code: &str) -> errors::Entry {
        if self.first_start_error.as_deref() == Some(code) { errors::first_start_card(code) } else { errors::entry(code) }
    }

    /// Whether the card of `code` offers "Start the benchmark copy once".
    pub(crate) fn card_offers_first_start(&self, code: &str) -> bool {
        if self.first_start_error.as_deref() == Some(code) { errors::first_start_card_offers_first_start(code) } else { errors::offers_first_start(code) }
    }

    fn copy_saves_ready(&self) -> bool {
        let root = self.bench_root();
        setup_status::copy_saves_ready(&root) && !mbench_detect::config::first_start_unconfirmed(&self.host.config.runs_root, &root)
    }

    /// S-GENERIC order: the copy's game program is not `bin\larp.exe` (its first
    /// start waits for the accepted record; the verb refuses until then).
    pub(crate) fn copy_is_generic(&self) -> bool {
        let root = self.bench_root();
        !root.as_os_str().is_empty() && std::fs::symlink_metadata(root.join("bin")).is_ok() && std::fs::symlink_metadata(root.join("bin").join(mbench_runtime::pins::larp_exe_folded())).is_err()
    }

    /// P1-9 / first start: run `mbench setup first-start` (or the test seam) on
    /// a worker; its progress lines replace the copy step's note while it runs.
    fn start_bench_copy(&mut self) {
        if self.running() || self.setup_busy.is_some() {
            return;
        }
        if !self.ensure_launcher_lock() {
            self.setup_msgs[1] = Some((false, LOCK_REASON.into()));
            self.setup_note = LOCK_REASON.into();
            self.message = LOCK_REASON.into();
            return;
        }
        let msg = "The benchmark copy is starting. mbench closes the game again once it has made its saves and settings.".to_string();
        self.setup_busy = Some(1);
        self.setup_msgs[1] = Some((true, msg.clone()));
        self.error = None;
        self.tool_tail = None;
        self.message = msg;
        self.clear_pre();
        #[cfg(test)]
        let run: CopyStartSeam = self.copy_start_seam.unwrap_or(spawn::first_start);
        #[cfg(not(test))]
        let run = spawn::first_start;
        let (host, line, slot) = (self.host.clone(), Arc::clone(&self.first_start_line), Arc::clone(&self.first_start_slot));
        std::thread::spawn(move || {
            let on_line = |l: &str| {
                if l.starts_with("first start: ") {
                    if let Ok(mut s) = line.lock() {
                        *s = Some(l.to_string());
                    }
                }
            };
            let a = run(&host, &on_line);
            if let Ok(mut s) = slot.lock() {
                *s = Some(a);
            }
        });
    }

    /// First start: show the newest progress line, then the answer.
    fn poll_first_start(&mut self) {
        if self.setup_busy == Some(1) {
            if let Some(l) = self.first_start_line.lock().ok().and_then(|mut s| s.take()) {
                let l = l.trim_start_matches("first start: ");
                let l = format!("{}{}", l[..1].to_uppercase(), &l[1..]);
                self.setup_msgs[1] = Some((true, l.clone()));
                self.message = l;
            }
        }
        if let Some(a) = self.first_start_slot.lock().ok().and_then(|mut s| s.take()) {
            self.setup_busy = None;
            self.setup_msgs[1] = Some((a.ok, a.text.clone()));
            self.setup_codes[1] = a.code.clone();
            self.message = a.text.clone();
            let own_card = !a.ok && matches!(a.code.as_str(), "FIRST_START_GAME_CLOSED" | "GAME_CRASHED_BEFORE_START" | "FIRST_START_STILL_PREPARING");
            if !a.ok && !own_card {
                self.pre_block = true;
                self.pre_blocker = None;
            }
            // g10 leftover: a game that closed or crashed by itself during the first start gets
            // its card with the first-start action.
            if own_card {
                self.error = Some(a.code.clone());
                self.first_start_error = Some(a.code.clone());
            }
            // S-GENERIC order: a generic copy not recorded and accepted yet (or changed by its
            // first start) opens the existing consent card; accepting it makes the next press start.
            if !a.ok && matches!(a.code.as_str(), "COPY_RECORD_MISSING" | "COPY_CONSENT_MISSING" | "COPY_RECORD_CHANGED") {
                let code = a.code.clone();
                self.open_consent(&code);
            }
            self.refresh_setup();
        }
    }

    /// Save import: does the benchmark copy hold a save? (`false` when it cannot be told.)
    fn copy_has_save(&self) -> bool {
        mbench_detect::savepaths::package_has_save(&self.bench_root()) == Some(true)
    }

    /// The copy's open to-do after it is ready: the first start, then the save
    /// (text, button label, action); `None` when both are done.
    fn copy_todo(&self) -> Option<(&'static str, &'static str, Act)> {
        if self.cached() {
            return self.vc.copy_todo;
        }
        if !self.copy_saves_ready() {
            // S-GENERIC order: a generic copy names the record-and-accept step first.
            let t = if self.copy_is_generic() { views_setup::FIRST_START_TODO_GENERIC } else { views_setup::FIRST_START_TODO };
            Some((t, views_setup::START_COPY_LABEL, Act::StartBenchCopyOnce))
        } else if !self.copy_has_save() {
            Some((views_setup::NO_SAVE_TODO, views_setup::IMPORT_SAVE_LABEL, Act::ImportSave))
        } else {
            None
        }
    }

    /// Save import: run `mbench setup import-save` on a worker (one click, no
    /// path typed); its answer lands on the copy step like the other setup steps.
    fn import_save(&mut self) {
        if self.running() || self.setup_busy.is_some() {
            return;
        }
        if !self.ensure_launcher_lock() {
            self.setup_msgs[1] = Some((false, LOCK_REASON.into()));
            self.setup_note = LOCK_REASON.into();
            self.message = LOCK_REASON.into();
            return;
        }
        self.setup_busy = Some(1);
        self.setup_msgs[1] = Some((true, "Copying your save into the benchmark copy...".into()));
        self.error = None;
        self.clear_pre();
        #[cfg(test)]
        let run: fn(&Host) -> spawn::WizAnswer = self.import_save_seam.unwrap_or(spawn::import_save);
        #[cfg(not(test))]
        let run = spawn::import_save;
        let (host, slot) = (self.host.clone(), Arc::clone(&self.setup_slot));
        std::thread::spawn(move || {
            let a = run(&host);
            if let Ok(mut s) = slot.lock() {
                *s = Some((1, a));
            }
        });
    }

    /// d8: remove the stale `.partial` copy folder through the tool (clickable
    /// cleanup action instead of asking the user to delete it by hand).
    fn clean_partial(&mut self) {
        if self.running() || self.setup_busy.is_some() {
            return;
        }
        if !self.ensure_launcher_lock() {
            self.setup_msgs[1] = Some((false, LOCK_REASON.into()));
            self.setup_note = LOCK_REASON.into();
            self.message = LOCK_REASON.into();
            return;
        }
        self.setup_busy = Some(1);
        self.setup_msgs[1] = None;
        let (host, slot) = (self.host.clone(), Arc::clone(&self.setup_slot));
        std::thread::spawn(move || {
            let a = spawn::discard_partial(&host);
            if let Ok(mut s) = slot.lock() {
                *s = Some((1, a));
            }
        });
    }

    fn refresh_setup(&mut self) {
        if self.setup_scan_busy {
            return;
        }
        self.setup_scan_busy = true;
        let slot = Arc::clone(&self.state_slot);
        let env = self.host.env.clone();
        let roots = self.custom_roots.clone();
        std::thread::spawn(move || {
            let st = setup_status::collect_with(&env, &roots);
            if let Ok(mut s) = slot.lock() {
                *s = Some(StateMsg { state: Some(st), msg: None, roots: None });
            }
        });
    }

    fn start_rescan(&mut self) {
        if self.setup_scan_busy || self.running() {
            return;
        }
        self.setup_scan_busy = true;
        self.setup_msgs[0] = None;
        let slot = Arc::clone(&self.state_slot);
        let roots = self.custom_roots.clone();
        let env = self.host.env.clone();
        std::thread::spawn(move || {
            let found = setup_status::detect_local(&env, &roots);
            let st = setup_status::state_with(&env, &found);
            let n = st.runtime.runtimes.len();
            let msg = if n == 0 { (false, "No install found yet. Pick another folder or press Look again.".to_string()) } else { (true, format!("Found {n} install(s) and runner(s).")) };
            if let Ok(mut s) = slot.lock() {
                *s = Some(StateMsg { state: Some(st), msg: Some(msg), roots: None });
            }
        });
    }

    fn start_pick_folder(&mut self) {
        if self.setup_scan_busy || self.running() || self.setup_busy.is_some() {
            return;
        }
        if !self.ensure_launcher_lock() {
            self.setup_msgs[0] = Some((false, LOCK_REASON.into()));
            self.setup_note = LOCK_REASON.into();
            self.message = LOCK_REASON.into();
            return;
        }
        self.setup_scan_busy = true;
        self.setup_msgs[0] = None;
        let (owner, slot, roots, env, state_dir) = (self.hwnd.0 as isize, Arc::clone(&self.state_slot), self.custom_roots.clone(), self.host.env.clone(), self.host.state_dir.clone());
        std::thread::spawn(move || {
            let m = match crate::picker::pick_folder(owner) {
                None => StateMsg { state: None, msg: Some((false, "No folder was chosen.".into())), roots: None },
                Some(p) => match setup_status::validate_scan_root(&p) {
                    Err(e) => StateMsg { state: None, msg: Some((false, e)), roots: None },
                    Ok(root) => {
                        let mut rs = roots;
                        if !rs.iter().any(|r| r == &root) {
                            rs.push(root);
                        }
                        // b6: persist the validated roots in the state folder so refresh/restart keep them.
                        if let Some(sd) = state_dir.as_deref() {
                            if mbench_detect::scan::write_custom_roots(sd, &rs).is_err() {
                                let m = StateMsg { state: None, msg: Some((false, "That folder could not be saved to the search list.".into())), roots: None };
                                if let Ok(mut s) = slot.lock() {
                                    *s = Some(m);
                                }
                                return;
                            }
                        }
                        let found = setup_status::detect_local(&env, &rs);
                        let st = setup_status::state_with(&env, &found);
                        StateMsg { state: Some(st), msg: Some((true, "Added that folder to the search.".into())), roots: Some(rs) }
                    }
                },
            };
            if let Ok(mut s) = slot.lock() {
                *s = Some(m);
            }
        });
    }

    fn refresh_pm_check(&mut self) {
        if self.pm_busy {
            return;
        }
        self.pm_busy = true;
        let slot = Arc::clone(&self.pm_slot);
        let host = self.host.clone();
        std::thread::spawn(move || {
            let a = spawn::wizard(&host, &args::WizardCmd::Presentmon);
            if let Ok(mut s) = slot.lock() {
                *s = Some(a);
            }
        });
    }

    fn apply_state(&mut self, mut st: SetupState) {
        self.refresh_pm_perm();
        if let Some(a) = &self.pm_answer {
            setup_status::apply_presentmon_check(&mut st, a.ok, &a.code, &a.text);
        }
        // The setup file may have changed (copy made/adopted, tools installed);
        // re-read it from the injected host profile so later uses (run overlay
        // image, PresentMon path, runs folder) see the new paths as before.
        self.host.reload_config();
        let prev_exe = self.runtime_pick.current().map(|r| r.exe.clone());
        let bench_root = st.benchmark_copy.path.clone().unwrap_or_else(|| self.host.config.bench_root.clone());
        let mut pick = RuntimePicker::new(st.runtime.runtimes.clone());
        let is_runner = |r: &mbench_detect::runtimes::RuntimeInfo| r.launch == "run" || crate::runtime_pick::source_of(r, &bench_root) == Source::Runner;
        let mut chosen: Option<usize> = None;
        if self.runtime_user_picked {
            if let Some(exe) = &prev_exe {
                if let Some(i) = mbench_detect::runtimes::index_of(&pick.items, exe) {
                    if pick.items.get(i).is_some_and(|r| !crate::runtime_pick::detect_only(r)) {
                        chosen = Some(i);
                    }
                }
            }
        }
        // b7: an explicitly saved default is honored on reload, including a launchable
        // runner (runners are only skipped for first-run auto-preselection below).
        if chosen.is_none() {
            if let mbench_detect::runtimes::DefaultRuntime::Valid { index, .. } = &st.runtime.default {
                if let Some(r) = pick.items.get(*index) {
                    let role = crate::runtime_pick::role(r, &bench_root, self.host.config.play_install.as_deref(), &self.pins);
                    let runner_ok = role == crate::runtime_pick::Role::Runner;
                    let direct_ok = !is_runner(r);
                    if !crate::runtime_pick::detect_only(r) && (runner_ok || direct_ok) {
                        chosen = Some(*index);
                    }
                }
            }
        }
        // Auto-preselection (no explicit saved default): a benchmark copy first, never a runner.
        if chosen.is_none() {
            if let Some(i) = pick.items.iter().position(|r| !is_runner(r) && !crate::runtime_pick::detect_only(r) && crate::runtime_pick::source_of(r, &bench_root) == Source::BenchCopy) {
                chosen = Some(i);
            }
        }
        if chosen.is_none() {
            if let Some(p) = st.play_install.chosen.as_ref().or_else(|| st.play_install.detected.first()) {
                if let Some(i) = pick.items.iter().position(|r| !is_runner(r) && !crate::runtime_pick::detect_only(r) && crate::runtime_pick::root_of(&r.exe).to_string_lossy().eq_ignore_ascii_case(&p.to_string_lossy())) {
                    chosen = Some(i);
                }
            }
        }
        if chosen.is_none() {
            if let Some(i) = pick.items.iter().position(|r| !is_runner(r) && !crate::runtime_pick::detect_only(r)) {
                chosen = Some(i);
            }
        }
        pick.selected = chosen.unwrap_or(usize::MAX);
        self.runtime_pick = pick;
        self.rt_default = st.runtime.default.exe().map(|p| p.to_path_buf());
        self.sst = st;
        // R31: the pre-run save check follows the selected benchmark copy / runtime.
        self.refresh_save();
    }

    fn remember_runtime(&mut self, i: usize) -> bool {
        if self.running() || i >= self.runtime_pick.items.len() {
            return false;
        }
        if !self.ensure_launcher_lock() {
            self.rt_msg = LOCK_REASON.into();
            self.message = LOCK_REASON.into();
            return false;
        }
        let exe = self.runtime_pick.items[i].exe.clone();
        let display = self.runtime_pick.items[i].display.clone();
        if crate::runtime_pick::detect_only(&self.runtime_pick.items[i]) {
            self.rt_msg = format!("{display} was detected, but this launcher cannot start it yet. Pick a benchmark copy or a supported runner.");
            return false;
        }
        if let Some(note) = crate::runtime_pick::runner_block_note(&self.runtime_pick.items[i], &self.bench_root(), self.host.config.play_install.as_deref(), &self.pins) {
            self.rt_msg = format!("{display} cannot be used for a run: {note}.");
            return false;
        }
        self.runtime_pick.selected = i;
        self.runtime_user_picked = true;
        let role = self.runtime_role(&self.runtime_pick.items[i]);
        if matches!(role, crate::runtime_pick::Role::Runner | crate::runtime_pick::Role::BenchCopy) {
            let ok = self.persist_default(&exe);
            if ok {
                self.sst.runtime.default = mbench_detect::runtimes::DefaultRuntime::Valid { exe, index: i };
                self.rt_msg = if role == crate::runtime_pick::Role::Runner { format!("Runs will use {display}.") } else { format!("The benchmark copy ({display}) is now the run target.") };
            } else {
                self.sst.runtime.default = mbench_detect::runtimes::DefaultRuntime::Missing;
            }
        } else {
            // A direct game install chosen for setup (making the copy): never a run target.
            self.rt_msg = format!("{display} is used for setup only; runs still use the benchmark copy.");
        }
        self.refresh_save();
        true
    }

    fn act(&mut self, a: Act) {
        let mutating = matches!(
            a,
            Act::Run
                | Act::StartWithoutPm
                | Act::Recover
                | Act::StartBenchCopyOnce
                | Act::SetupStep(_)
                | Act::SetupPick(_)
                | Act::RtPick(_)
                | Act::RtDefault(_)
                | Act::UseBenchCopyDefault
                | Act::OnbPickFolder
                | Act::WizPick
                | Act::WizRemove
                | Act::WizRemoveGo
                | Act::FetchPresentmon
                | Act::UpdateNow
                | Act::UpdateRestart
                | Act::CopyDiag
                | Act::CleanPartial
                | Act::ImportSave
        );
        if mutating && !self.ensure_launcher_lock() {
            self.message = LOCK_REASON.into();
            self.setup_note = LOCK_REASON.into();
            self.rt_msg = LOCK_REASON.into();
            self.update_note = LOCK_REASON.into();
            self.diag_msg = LOCK_REASON.into();
            self.setup_msgs[0] = Some((false, LOCK_REASON.into()));
            self.pre_block = false;
            self.pre_blocker = None;
            return;
        }
        match a {
            Act::Nav(s) => {
                self.ui_state.borrow_mut().close_select();
                self.dest = s;
                self.reset_scroll();
                self.share_open = false;
                if !self.running() {
                    // g3: transient status/notice text belongs to the page it was raised on;
                    // never carry it to another page as a "Check again" card.
                    self.message.clear();
                    self.pre_block = false;
                }
                if s == Dest::Benchmark {
                    self.refresh_save();
                }
                if s == Dest::System {
                    match self.system_tab {
                        SystemTab::Logs => {
                            self.refresh_logs();
                            self.gather_sys();
                        }
                        SystemTab::ThisPc => self.gather_sys(),
                        SystemTab::GameSettings => self.refresh_game_settings(),
                    }
                }
            }
            Act::ResultsTab(t) => {
                self.ui_state.borrow_mut().close_select();
                self.dest = Dest::Results;
                self.results_tab = t;
                self.reset_scroll();
                if !self.running() {
                    self.message.clear();
                    self.pre_block = false;
                }
                if t == ResultsTab::Compare {
                    self.auto_pick();
                }
            }
            Act::OpenUpdate => {
                self.act(Act::SystemTab(SystemTab::ThisPc));
                self.scroll_to_data.set(true);
            }
            Act::SystemTab(t) => {
                self.ui_state.borrow_mut().close_select();
                self.system_tab = t;
                self.dest = Dest::System;
                self.reset_scroll();
                match t {
                    SystemTab::ThisPc => self.gather_sys(),
                    SystemTab::GameSettings => {
                        self.refresh_game_settings();
                    }
                    SystemTab::Logs => {
                        self.refresh_logs();
                        self.gather_sys();
                    }
                }
            }
            Act::Card(i) => {
                if i >= CARD_COUNT {
                    return;
                }
                if i == CARD_FX && !self.fx {
                    self.message = "Tick Include Explosions to use that test.".into();
                } else {
                    self.card = i;
                }
            }
            Act::TogglePm => self.pm = !self.pm,
            Act::CycleHud => {
                self.hud = self.hud.next();
                self.save_prefs();
            }
            Act::Variant(c) => {
                if !self.running() && args::BENCH_CHOICES.contains(&c) {
                    self.variant = c;
                }
            }
            Act::ToggleFx => {
                // Explosions only is fixed-length: its card hides the toggle and ignores it.
                if self.selected_pack() == Some(Pack::V02Fx) {
                    return;
                }
                let keep_v02 = self.selected_pack() == Some(Pack::V02);
                self.fx = !self.fx;
                self.fill_picker();
                if keep_v02 && self.offered.contains(&Pack::V02) {
                    self.card = CARD_V02;
                }
            }
            Act::Console(i) => self.setup = self.setup.with_console(profile::CONSOLES[i % 2]),
            Act::Resolution(i) => self.setup = self.setup.with_res(profile::RESOLUTIONS[i % 3]),
            Act::Up(i) => {
                if profile::MBENCH_HAS_UPSCALER {
                    self.setup.upscaler = profile::UPSCALERS[i % 4];
                }
            }
            Act::Mode(my) => self.setup.my_settings = my,
            Act::CycleRuntime => {
                if !self.running() {
                    let bench_root = self.bench_root();
                    let play = self.host.config.play_install.clone();
                    self.runtime_pick.cycle(&bench_root, play.as_deref(), &self.pins);
                    self.runtime_user_picked = true;
                    self.refresh_save();
                }
            }
            Act::Run => {
                self.pre_warn.clear();
                self.clear_pre();
                self.ignore_cargo = false;
                self.start();
            }
            Act::PmPermOff => {
                self.pm = false;
                if self.message == PM_PERM_BLOCK {
                    self.message.clear();
                }
                self.clear_pre();
            }
            Act::StartWithoutPm => {
                self.pm = false;
                self.pre_warn.clear();
                self.clear_pre();
                self.ignore_cargo = false;
                self.start();
            }
            Act::ConsentUse => {
                // The click is the only way to accept: it sends exactly the code on the card.
                if let Some(code) = self.consent.as_mut().and_then(|c| c.begin_accept()) {
                    self.consent_run(args::RecordCmd::Accept(code));
                }
            }
            Act::ConsentCheck => {
                if self.consent.as_mut().is_some_and(|c| c.begin_check()) {
                    self.consent_run(args::RecordCmd::Check);
                }
            }
            Act::CargoAnyway => {
                if self.running() {
                    return;
                }
                self.pre_warn.clear();
                self.clear_pre();
                self.message.clear();
                self.ignore_cargo = true;
                self.pre_ok = true;
                self.start();
            }
            Act::CleanPartial => self.clean_partial(),
            Act::ImportSave => self.import_save(),
            Act::Recover => self.recover(),
            Act::StopScene => self.stop_scene(),
            Act::Open => self.open_folder(),
            Act::OpenRuns => {
                let dir = self.host.config.runs_root.clone();
                if !spawn::open_folder(&dir) {
                    self.result_note = "Could not open the results folder.".into();
                    self.message = self.result_note.clone();
                    self.pre_block = false;
                }
            }
            Act::Copy => self.copy(),
            Act::CheckAgain => {
                self.message.clear();
                self.clear_pre();
                self.pre_warn.clear();
                self.ignore_cargo = false;
                self.start();
            }
            Act::OnbStart => {
                if self.setup_ready() && !self.running() && self.setup_busy.is_none() && !self.setup_scan_busy {
                    self.setup_skipped = true;
                    self.onboarding_forced = false;
                    self.dest = Dest::Benchmark;
                    self.reset_scroll();
                    self.refresh_save();
                }
            }
            Act::OnbSkip => {
                self.setup_skipped = true;
                self.onboarding_forced = false;
                self.dest = Dest::Benchmark;
                self.reset_scroll();
                self.refresh_save();
            }
            Act::OnbPickFolder => self.start_pick_folder(),
            Act::OpenOnboarding => {
                self.onboarding_forced = true;
                self.setup_skipped = false;
                self.dest = Dest::Setup;
                self.reset_scroll();
            }
            Act::SetupPick(i) => {
                if !self.running() && self.setup_busy.is_none() && !self.setup_scan_busy && i < self.runtime_pick.items.len() {
                    self.setup_msgs[1] = None;
                    if !self.remember_runtime(i) && !self.rt_msg.is_empty() {
                        self.setup_msgs[0] = Some((false, self.rt_msg.clone()));
                    }
                }
            }
            Act::SetupStep(i) => self.run_setup_step(i),
            Act::StartBenchCopyOnce => {
                self.start_bench_copy();
            }
            Act::SetupRescan => self.start_rescan(),
            Act::SetupVerify => {
                if self.running() || self.verify_busy {
                    return;
                }
                self.verify_busy = true;
                self.refresh_setup();
                self.refresh_pm_check();
            }
            Act::OpenCopyDir => {
                let path = self.sst.benchmark_copy.path.clone();
                if path.is_some_and(|d| spawn::open_folder(&d)) {
                    self.setup_note.clear();
                } else {
                    self.setup_note = "Could not open the benchmark copy folder.".into();
                }
            }
            Act::ManageToggle => self.manage_open = !self.manage_open,
            Act::RtPick(i) => {
                if !self.running() && !self.setup_scan_busy && self.remember_runtime(i) {
                    let r = self.runtime_pick.items.get(i);
                    if r.is_some_and(|r| self.runtime_role(r) == crate::runtime_pick::Role::Runner) {
                        self.rt_msg = format!("Runs will use {}.", r.map_or(String::new(), |r| r.display.clone()));
                    }
                }
            }
            Act::RtOpen(i) => {
                let dir = self.runtime_pick.items.get(i).and_then(|r| r.exe.parent().map(PathBuf::from));
                self.rt_msg = if dir.is_some_and(|d| spawn::open_folder(&d)) { String::new() } else { "Could not open that folder.".into() };
            }
            Act::RtDefault(i) => {
                let Some(r) = self.runtime_pick.items.get(i) else { return };
                if crate::runtime_pick::detect_only(r) {
                    self.rt_msg = format!("{} was detected, but this launcher cannot start it yet. Pick a benchmark copy or a supported runner.", r.display);
                    return;
                }
                let role = self.runtime_role(r);
                if let crate::runtime_pick::Role::Blocked(note) = role {
                    self.rt_msg = format!("{} cannot be the default runtime: {}.", r.display, note);
                    return;
                }
                if !self.running() && !self.setup_scan_busy {
                    let exe = r.exe.clone();
                    let disp = format!("{} {}", r.display, r.version.as_deref().unwrap_or("(version unknown)"));
                    self.runtime_user_picked = true;
                    let ok = self.persist_default(&exe);
                    if ok {
                        self.runtime_pick.selected = i;
                        self.sst.runtime.default = mbench_detect::runtimes::DefaultRuntime::Valid { exe, index: i };
                        self.rt_msg = format!("Default runtime: {disp}.");
                        self.refresh_save();
                    } else {
                        self.rt_msg = "Could not save the default runtime.".into();
                    }
                }
            }
            Act::RtScan => {
                self.rt_msg = "Looking for runtimes...".into();
                self.start_rescan();
            }
            Act::UseBenchCopyDefault => {
                let bench_root = self.bench_root();
                if let Some(i) = self.runtime_pick.items.iter().position(|r| !crate::runtime_pick::detect_only(r) && crate::runtime_pick::source_of(r, &bench_root) == Source::BenchCopy) {
                    if self.remember_runtime(i) {
                        self.setup_note = "The benchmark copy is now the default runtime.".into();
                    } else {
                        self.setup_note = "Could not save the default runtime.".into();
                    }
                } else {
                    self.setup_note = "No benchmark copy was found to use instead.".into();
                }
            }
            Act::OpenShare => {
                self.share_open = true;
                self.share_msg.clear();
                self.share_path = None;
                self.saved_path = None;
                self.save_cancelled = false;
                // Each window session asks for consent again; a running upload stays shown.
                if !self.upload_busy() {
                    self.upload_reset();
                }
            }
            Act::UploadBegin => {
                if !self.upload_busy() && !self.upload_off() {
                    self.upload_reset();
                    self.upload_stage = UploadStage::Consent;
                }
            }
            Act::UploadConfirm => self.start_upload(),
            Act::UploadCancel => match self.upload_stage {
                UploadStage::Consent => self.upload_reset(),
                UploadStage::Active => {
                    // Once approved the helper is sending: it is never ended.
                    if let Some(run) = self.upload_run.as_ref().filter(|r| !r.sending()) {
                        run.cancel();
                    }
                }
                UploadStage::Idle => {}
            },
            Act::UploadApprove => {
                let code = self.upload_view.code.as_ref().map(|(c, _)| c.clone()).unwrap_or_default();
                self.upload_note = if spawn::open_upload_approval(&code) { String::new() } else { "Could not open the browser. Type the address below instead.".into() };
            }
            Act::UploadOpenResult => {
                let url = self.upload_view.link().map(|r| r.url.clone()).unwrap_or_default();
                self.upload_note = if spawn::open_upload_result(&url) { String::new() } else { "Could not open the result page.".into() };
            }
            Act::UploadCopyLink => {
                let url = self.upload_view.link().map(|r| r.url.clone()).filter(|u| crate::upload::result_url_ok(u));
                self.upload_note = match url {
                    Some(u) if spawn::copy_text(&u) => "Link copied.".into(),
                    _ => "Could not copy the link.".into(),
                };
            }
            Act::OnlineOpen => {
                let url = self.online().url.unwrap_or_default();
                self.result_note = if spawn::open_upload_result(&url) { String::new() } else { "Could not open the result page.".into() };
            }
            Act::OnlineUploadRest => {
                self.act(Act::OpenShare);
                self.act(Act::UploadBegin);
            }
            Act::HistOnline(i) => match self.entries.get(i).map(|e| (e.online.complete(), e.online.url.clone())) {
                Some((true, url)) => {
                    let url = url.unwrap_or_default();
                    self.result_note = if spawn::open_upload_result(&url) { String::new() } else { "Could not open the result page.".into() };
                }
                // Incomplete: the result itself, where "Upload the rest" is.
                Some((false, _)) => self.open_entry(i, 0),
                None => {}
            },
            Act::RemoveAsk => self.ask_remove(),
            Act::RemoveKeep => {
                if self.takedown_stage == RemoveStage::Confirm {
                    self.takedown_reset();
                }
            }
            Act::RemoveConfirm => self.start_remove(),
            Act::RemoveOpenPage => {
                let url = self.takedown_open_target().unwrap_or_default().to_string();
                self.result_note = if spawn::open_upload_result(&url) { String::new() } else { "Could not open the result page.".into() };
            }
            Act::CloseShare => self.share_open = false,
            Act::ShareExport => self.begin_save(false),
            Act::SharePicture => self.begin_save(true),
            Act::ShareCopyPath => {
                let path = self.saved_path.as_ref().and_then(|p| p.to_str()).map(str::to_string);
                self.share_msg = match path {
                    Some(p) if spawn::copy_text(&p) => "Path copied.".into(),
                    _ => "Could not copy the path.".into(),
                };
            }
            Act::ShareOpenFolder => {
                if !self.saved_path.as_deref().is_some_and(spawn::select_in_folder) {
                    self.share_msg = "Could not open the folder.".into();
                }
            }
            Act::ShareOpenUpload => {
                if !crate::weblink::open(crate::weblink::Link::Upload) {
                    self.share_msg = "Could not open the upload page.".into();
                }
            }
            Act::OpenDetails => {
                self.dest = Dest::Results;
                self.results_tab = ResultsTab::Details;
                self.reset_scroll();
            }
            Act::OpenLogsView => {
                self.dest = Dest::System;
                self.system_tab = SystemTab::Logs;
                self.refresh_logs();
                self.gather_sys();
                self.reset_scroll();
            }
            Act::WizPick => self.wiz_pick(),
            Act::WizCheck => {
                self.wiz.build = None;
                self.wiz_checks();
            }
            Act::WizPmCheck => self.refresh_pm_check(),
            Act::WizReady => self.wiz_ready(),
            Act::WizRemove => {
                self.wiz.remove = None;
                self.run_wiz(vec![(WizKind::RemoveAsk, args::WizardCmd::RemoveAsk)]);
            }
            Act::WizRemoveGo => {
                if let Some(w) = self.wiz.confirm.clone() {
                    self.run_wiz(vec![(WizKind::RemoveGo, args::WizardCmd::RemoveGo(w))]);
                }
            }
            Act::WizRemoveCancel => {
                self.wiz.confirm = None;
                self.wiz.remove = Some(spawn::WizAnswer { ok: true, text: "Cancelled. Nothing was deleted.".into(), ..Default::default() });
            }
            Act::OpenWizard => {
                self.dest = Dest::Setup;
                self.manage_open = true;
                self.reset_scroll();
                self.wiz = Wiz::default();
                self.wiz_checks();
            }
            Act::Hist(i) => self.open_run(i),
            Act::PickA(i) => self.set_pick(0, i),
            Act::PickB(i) => self.set_pick(1, i),
            Act::SweepAdd => {
                let r = self.sweep_q.add(self.setup);
                self.sweep_msg = match r {
                    Ok(()) => String::new(),
                    Err(sweep::QueueErr::Duplicate) => "That setup is already in the queue.".into(),
                    Err(sweep::QueueErr::Full) => format!("The queue holds at most {} setups.", th::SWEEP_MAX),
                };
            }
            Act::SweepUps => self.sweep_q.fill_upscalers(self.setup),
            Act::SweepRes => self.sweep_q.fill_resolutions(self.setup),
            Act::SweepClear => self.sweep_q.items.clear(),
            Act::CmpPics => {
                self.pics = !self.pics;
                self.pic_scene = 0;
                self.pic_drag.set(false);
            }
            Act::SweepRepeat => self.sweep_rep = (self.sweep_rep + 1) % sweep::REPEATS.len(),
            Act::CmpScene(d) => self.pic_scene = (self.pic_scene as i32 + d).max(0) as usize,
            Act::SweepGo => self.start_sweep(),
            Act::SweepStop => self.sweep_stop = true,
            Act::SweepDel(i) => self.sweep_q.remove(i),
            Act::LogFilter(i) => {
                self.log_filter = pages::FILTERS[i % 4].0;
            }
            Act::CopyDiag => self.copy_diagnostics(),
            Act::CopyReport => {
                // e7: measured game window / display record first, else the
                // monitor under the launcher window, else the primary monitor.
                let dir = self.log_dir();
                let display = mbench_detect::fsread::read_capped(&dir.join(mbench_score::display::FILE), 64 * 1024).ok().and_then(|b| mbench_score::display::DisplayRecord::parse(&String::from_utf8_lossy(&b)));
                let mut wr = RECT::default();
                // SAFETY: query on this process's own window.
                let launcher = unsafe { GetWindowRect(self.hwnd, &mut wr) }.is_ok().then_some((wr.left, wr.top, wr.right, wr.bottom));
                let game = self.tracker.as_mut().and_then(|t| t.current_rect()).map(|r| (r.left, r.top, r.right, r.bottom));
                let window = game.or(launcher);
                let res = pages::copy_report_resolution(
                    self.shown.as_ref().map(|s| &s.report),
                    display.as_ref(),
                    window,
                    &crate::winstate::monitor_rects(),
                    crate::winstate::primary_size(),
                );
                let line = pages::report_line(self.sys.as_ref(), env!("CARGO_PKG_VERSION"), res, None);
                self.diag_msg = if spawn::copy_text(&line) { format!("Copied: {line}") } else { "Could not copy to the clipboard.".into() };
            }
            Act::OpenLogs => {
                if !spawn::open_folder(&self.log_dir()) {
                    self.diag_msg = "Could not open the logs folder.".into();
                }
            }
            Act::VerifyAll => self.verify_all(),
            Act::ShowStart => {
                self.setup_skipped = true;
                self.onboarding_forced = false;
                self.dest = Dest::Benchmark;
                self.reset_scroll();
                self.refresh_save();
            }
            Act::UsePreset => {
                self.setup.my_settings = false;
                self.gs_msg = "The fixed benchmark preset is on. It is applied to the test copy only during a run and put back afterwards.".into();
            }
            Act::RunAnyway => {
                self.pre_warn.clear();
                self.clear_pre();
                self.pre_ok = true;
                self.start();
            }
            Act::CancelPre => {
                self.pre_warn.clear();
                self.message.clear();
                self.clear_pre();
            }
            Act::ToggleWarm => self.warm = !self.warm,
            Act::Part(i) => {
                if let Some(s) = self.results.get(i) {
                    self.sel_part = i;
                    self.shown = Some(s.clone());
                    self.reset_scroll();
                }
            }
            Act::HistEntry(i) => self.open_entry(i, 0),
            Act::HistPart(ei, pi) => self.open_entry(ei, pi),
            Act::HistSelect(i) => {
                if let Some(pos) = self.hist_sel.iter().position(|x| *x == i) {
                    self.hist_sel.remove(pos);
                } else {
                    if self.hist_sel.len() >= 2 {
                        self.hist_sel.remove(0);
                    }
                    self.hist_sel.push(i);
                }
            }
            Act::HistExpand(i) => {
                self.hist_expanded = if self.hist_expanded == Some(i) { None } else { Some(i) };
            }
            Act::HistCompare => {
                if self.hist_sel.len() == 2 {
                    let visible = self.hist_filtered();
                    if !self.hist_sel.iter().all(|i| visible.contains(i)) {
                        self.hist_sel.clear();
                    } else {
                        let (mut a, mut b) = (self.hist_sel[0], self.hist_sel[1]);
                        if a > b {
                            std::mem::swap(&mut a, &mut b);
                        }
                        self.pick = [Some(a), Some(b)];
                        self.pick_rep = [None, None];
                        self.pics = false;
                        self.pic_scene = 0;
                        self.results_tab = ResultsTab::Compare;
                        self.reset_scroll();
                        self.set_pick(0, a);
                        self.set_pick(1, b);
                    }
                }
            }
            Act::HistFilter(i) => {
                self.hist_filter = i;
                self.hist_expanded = None;
                self.hist_sel.clear();
            }
            Act::HistRefresh => {
                self.load_history(Vec::new());
                self.reset_scroll();
            }
            Act::SysRefresh => {
                self.sys = None;
                self.gather_sys();
                self.refresh_setup();
                self.refresh_pm_check();
            }
            Act::GsRefresh => {
                self.gs = None;
                self.gs_msg.clear();
                self.refresh_game_settings();
            }
            Act::FetchPresentmon => self.fetch_presentmon(),
            Act::UpdateCheck => self.start_update_check(),
            Act::UpdateNow => self.start_update_now(),
            Act::UpdateRestart => self.restart_to_update(),
            Act::OpenLink(l) => {
                let _ = crate::weblink::open(l);
            }
            Act::OpenKofi => {
                let _ = crate::weblink::open_kofi();
            }
        }
    }

    fn collect(&mut self) {
        if self.first_start_error != self.error {
            self.first_start_error = None;
        }
        self.collect_pre();
        if let Some(load) = self.hist_slot.lock().ok().and_then(|mut s| s.take()) {
            let Loaded { rows, entries, dirs, skipped } = load;
            self.rows = rows;
            self.entries = entries;
            self.hist_skipped = skipped;
            self.hist_loading = false;
            self.hist_sel.clear();
            if self.hist_expanded.is_some_and(|i| i >= self.entries.len()) {
                self.hist_expanded = None;
            }
            self.hist_filter = self.hist_filter.min(self.entries.len());
            self.scroll = 0;
            if self.sweep.is_some() && dirs.is_empty() {
                self.end_sweep("Sweep stopped: a run did not finish.");
            }
            if let (Some(f), Some(d)) = (self.finished.as_mut(), dirs.first().cloned()) {
                *f = Some(d.clone());
                if dirs.len() > 1 {
                    self.open_parts(&dirs);
                } else if let Some(i) = self.rows.iter().position(|r| r.dir == d) {
                    self.open_run(i);
                }
            } else if self.finished.is_some() && dirs.is_empty() {
                // g5: the run folder had no readable pack-run.json, so find_current
                // could not open it. Never leave "Opening the results..." stuck.
                self.finished = None;
                if self.message.starts_with("Run finished. Opening the results") {
                    self.message = "The run finished, but its result record could not be read. Open the results folder to see what was recorded.".into();
                    self.pre_block = false;
                }
            }
        }
        if self.stop_slot.lock().ok().and_then(|mut s| s.take()) == Some(false) {
            self.stop_asked = false;
            self.message = "Could not ask the run to stop. Try again.".into();
        }
        if let Some(r) = self.recover_slot.lock().ok().and_then(|mut s| s.take()) {
            self.recovering = false;
            match r {
                Ok(()) => {
                    self.error = None;
                    self.tool_tail = None;
                    self.message = "Recovery finished. You can press Start again.".into();
                }
                Err(c) => {
                    self.message.clear();
                    self.tool_tail = if views_start::is_tool_error_code(&c) { setup_status::tool_error_tail(&self.host.env) } else { None };
                    self.error = Some(c);
                }
            }
        }
        if let Some(i) = self.sys_slot.lock().ok().and_then(|mut s| s.take()) {
            self.sys = Some(i);
        }
        if let Some(r) = self.diag_slot.lock().ok().and_then(|mut s| s.take()) {
            self.diag_busy = false;
            self.diag_msg = match r {
                Ok(p) if spawn::copy_text(&p.display().to_string()) => "Diagnostics bundle saved. Its path is copied: attach that file to your report.".into(),
                Ok(_) => "Diagnostics bundle saved in the run folder (could not copy its path).".into(),
                Err(e) => e,
            };
        }
        if let Some(m) = self.state_slot.lock().ok().and_then(|mut s| s.take()) {
            self.setup_scan_busy = false;
            self.verify_busy = false;
            if let Some(roots) = m.roots {
                self.custom_roots = roots;
            }
            if let Some(st) = m.state {
                self.apply_state(st);
            }
            if let Some(msg) = m.msg {
                if !self.onboarding_visible() {
                    self.rt_msg = msg.1.clone();
                }
                self.setup_msgs[0] = Some(msg);
            }
        }
        if let Some((accept, a)) = self.consent_slot.lock().ok().and_then(|mut s| s.take()) {
            self.on_consent_answer(accept, a);
        }
        if let Some(a) = self.pm_slot.lock().ok().and_then(|mut s| s.take()) {
            self.pm_busy = false;
            setup_status::apply_presentmon_check(&mut self.sst, a.ok, &a.code, &a.text);
            if a.ok {
                self.pm_fetch_msg = None;
                self.setup_codes[2].clear();
            }
            self.pm_answer = Some(a);
        }
        self.poll_first_start();
        if let Some((i, a)) = self.setup_slot.lock().ok().and_then(|mut s| s.take()) {
            self.setup_busy = None;
            self.setup_msgs[i % 4] = Some((a.ok, a.text.clone()));
            self.setup_codes[i % 4] = a.code.clone();
            if consent::opens_card(&a.code) {
                self.open_consent(&a.code);
            }
            if i == 2 {
                self.after_tools_reinstall(a.ok, &a.text);
            }
            self.refresh_setup();
            self.refresh_pm_check();
        }
        if let Some(a) = self.pm_fetch_slot.lock().ok().and_then(|mut s| s.take()) {
            self.pm_fetch_busy = false;
            self.apply_pm_fetch(a);
        }
        self.collect_helpers();
        if let Some(a) = self.update_check_slot.lock().ok().and_then(|mut s| s.take()) {
            self.update_checking = false;
            self.update_answer = Some(a);
        }
        if let Some(a) = self.update_prepare_slot.lock().ok().and_then(|mut s| s.take()) {
            self.apply_update_prepare(a);
        }
        if let Some(a) = self.save_slot.lock().ok().and_then(|mut s| s.take()) {
            self.finish_save(a);
        }
        let wiz: Vec<(WizKind, spawn::WizAnswer)> = self.wiz_slot.lock().map(|mut s| std::mem::take(&mut *s)).unwrap_or_default();
        for (k, a) in wiz {
            self.wiz_answer(k, a);
        }
        if self.wiz_again && !self.wiz.busy {
            self.wiz_again = false;
            self.wiz_checks();
        }
        let answers: Vec<LoadAnswer> = self.load_slot.lock().map(|mut s| std::mem::take(&mut *s)).unwrap_or_default();
        for LoadAnswer { tag, gen, key, mut reps } in answers {
            match tag {
                Tag::Show => {
                    // g7: ignore a slow answer for an older request or another run.
                    let current_key = self.shown.as_ref().and_then(|s| s.dir.clone());
                    if gen != self.view_gen || current_key.as_ref() != Some(&key) {
                        continue;
                    }
                    self.loading = false;
                    if let Some(s) = self.shown.as_mut() {
                        let cur = reps.first_mut().and_then(Option::take);
                        let prev = reps.get_mut(1).and_then(Option::take);
                        if let Some(cur) = cur {
                            if let Some(prev) = prev.as_ref() {
                                if compare::comparable(&cur, prev) {
                                    s.cmp = Some(compare::compare(&cur, prev));
                                } else {
                                    s.cmp = None;
                                }
                            } else {
                                s.cmp = None;
                            }
                            s.report = cur;
                        }
                    }
                    self.sweep_step();
                }
                Tag::Parts => {
                    if gen != self.view_gen {
                        continue;
                    }
                    let plan_key = self.parts_plan.first().map(|p| p.dir.clone());
                    if plan_key.as_ref() != Some(&key) {
                        continue;
                    }
                    self.loading = false;
                    let mut it = reps.into_iter();
                    let mut parts = Vec::new();
                    // The label open_parts / open_entry gave the session (the test the user started).
                    let session_label = self.shown.as_ref().map(|s| s.header_label().to_string());
                    for plan in std::mem::take(&mut self.parts_plan) {
                        let cur = it.next().flatten();
                        let prev = if plan.prev_label.is_some() { it.next().flatten() } else { None };
                        let Some(cur) = cur else { continue };
                        let mut sh = Shown::new(plan.test_label, plan.when, Some(plan.dir));
                        sh.session_label = session_label.clone();
                        sh.status = plan.status;
                        sh.status_text = plan.status_text;
                        if let Some(prev) = prev.as_ref() {
                            if compare::comparable(&cur, prev) {
                                sh.cmp = Some(compare::compare(&cur, prev));
                                sh.prev_when = plan.prev_label;
                            }
                        }
                        sh.report = cur;
                        parts.push(sh);
                    }
                    if !self.session_scope.declared.is_empty() {
                        let loaded: Vec<String> = parts.iter().map(|s| s.report.pack_id.clone()).collect();
                        self.session_scope.missing = self.session_scope.declared.iter().filter(|id| !loaded.iter().any(|l| l == *id)).cloned().collect();
                    }
                    self.sel_part = self.pending_part.min(parts.len().saturating_sub(1));
                    self.shown = parts.get(self.sel_part).cloned().or_else(|| parts.first().cloned());
                    self.results = parts;
                    self.pending_part = 0;
                    self.sweep_step();
                }
                Tag::A => {
                    if gen == self.pick_gen[0] {
                        self.pick_rep[0] = reps.pop().flatten();
                    }
                }
                Tag::B => {
                    if gen == self.pick_gen[1] {
                        self.pick_rep[1] = reps.pop().flatten();
                    }
                }
            }
        }
    }

    /// The online helpers' progress: write new upload links, apply a finished remove.
    fn collect_helpers(&mut self) {
        if let Some(run) = self.upload_run.as_ref() {
            self.upload_view = run.snapshot();
            self.record_upload_links();
        }
        if let Some(run) = self.takedown_run.as_ref() {
            self.takedown_view = run.snapshot();
            self.apply_remove();
        }
    }

    fn update_taskbar(&mut self, pct: Option<u32>) {
        if !self.taskbar_tried {
            self.taskbar_tried = true;
            self.taskbar = crate::taskbar::Taskbar::create(self.hwnd);
        }
        let mode = crate::taskbar::plan(self.run.is_some(), pct, self.stop_asked, self.error.is_some());
        if let Some(t) = self.taskbar.as_mut() {
            t.set(mode);
        }
    }

    fn tick(&mut self) {
        self.ticks = self.ticks.wrapping_add(1);
        if self.upload_exit_due(Instant::now()) {
            self.upload_exit_at = None;
            // A helper that ended during the wait still gets its link files written or dropped.
            self.collect_helpers();
            // SAFETY: this process's own window (closed by the user earlier).
            let _ = unsafe { DestroyWindow(self.hwnd) };
            return;
        }
        if self.ticks % 50 == 1 {
            self.refresh_pm_perm();
        }
        self.collect();
        if self.update_recheck_due(Instant::now()) {
            self.start_update_check();
        }
        // Scroll lag: the shown disk facts follow the disk on the timer (not during a run,
        // whose screen does not show them).
        if !self.running() {
            self.refresh_view_cache();
        }
        if self.pm_answer.is_none() && !self.pm_busy && self.ticks >= 1 {
            self.refresh_pm_check();
        }
        if self.dest == Dest::System && self.system_tab == SystemTab::Logs && self.ticks.is_multiple_of(2) {
            self.refresh_logs();
        }
        if self.run.is_none() && self.chain_wait.is_some() {
            self.next_part();
        }
        if self.run.is_none() {
            self.update_taskbar(None);
        }
        let Some(run) = self.run.as_mut() else {
            // SAFETY: repaints this window.
            let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
            return;
        };
        if self.exited_at.is_none() {
            if let Some(code) = run.poll_exit() {
                self.exited_at = Some((Instant::now(), code));
            }
        }
        // `hud_frame`: the child's newest `hud/1` line (numbers for the HUD).
        let (progress, since, readers, error, hud_frame) = {
            let s = run.shared.lock().unwrap_or_else(|e| e.into_inner());
            (s.progress.clone(), s.stage_changed.elapsed(), s.readers_done, s.error.clone(), s.hud.clone())
        };
        let pack = run.pack;
        let launch_ms = run.started.elapsed().as_millis() as u64;
        let elapsed = launch_ms / 1000;
        let mut v = view::derive(progress.as_ref(), pack, elapsed, since.as_millis() as u64);
        let total_ms = self.chain_started.map_or(launch_ms, |t| t.elapsed().as_millis() as u64);
        let total_elapsed = total_ms / 1000;
        let one = self.session_parts_at(self.chain_i).to_vec();
        let part = progress.as_ref().and_then(|p| match p.scene {
            (Some(j), Some(m)) => args::part_of_scene(&one, j, m),
            _ => None,
        });
        let elapsed_for_view = if !one.is_empty() || self.chain.len() > 1 { total_elapsed } else { elapsed };
        // 0.1.5: one source for every "Part x/y" (the one-launch session, a chain of launches
        // and the advanced panel): the benchmark fixed at Start.
        let pi = part.map(|(i, _, _)| i).unwrap_or(0).min(one.len().saturating_sub(1));
        let nums = part_numbers(self.bench_plan.as_ref(), self.warm_lead, self.chain.len(), self.chain_i, one.len(), pi);
        if !one.is_empty() {
            let jm = progress.as_ref().and_then(|p| p.scene.0.zip(p.scene.1));
            v.scene_text = view::session_scene_text_of(&one, jm, nums.map_or(one.len(), |n| n.1));
        } else if self.chain.len() > 1 {
            // 0.1.5: the numbers come from the benchmark fixed at Start (a History refresh
            // clears `warm_lead` mid-chain, which made part k of n read k of n+1).
            let lead = self.bench_plan.as_ref().map_or(usize::from(self.warm_lead), |b| b.lead);
            v.scene_text = match nums {
                Some((x, y)) if !(lead == 1 && self.chain_i == 0) => format!("Part {x}/{y}: {}", if v.scene_text.is_empty() { pack.short().to_string() } else { v.scene_text }),
                _ => format!("Warm-up, not scored ({}). The benchmark follows.", if v.scene_text.is_empty() { pack.short().to_string() } else { v.scene_text }),
            };
        }
        // 0.1.5: one estimate of the time left of the whole benchmark (every launch, part and
        // scene) for the "Left" fact, the footer ETA, the HUD strip and both percents; the
        // overall percent is the time spent against spent plus left, so it follows the clock.
        // Displayed progress is monotonic. Only the last part's Done is the whole chain
        // finishing; a part's Refused is not.
        let part_state = view::PartState::of(progress.as_ref().map(|p| p.stage));
        let scene_key = progress.as_ref().map_or((None, None), |p| p.scene);
        let chain_pos = (self.chain_i, self.chain.len());
        let plan = self.eta_plan();
        let est = self.eta.update(&plan, &eta::At { launch: self.chain_i, scene: scene_key, stage: progress.as_ref().map(|p| p.stage), launch_ms });
        let (overall, scene_pct) = match est.left_ms {
            Some(left) => (eta::overall_pct(total_ms, left), est.scene_pct),
            None => (v.overall_pct, v.scene_pct),
        };
        let left_s = est.left_ms.map(|l| l.div_ceil(1000));
        let (overall_s, scene_s, eta_s) = self.progress_smooth.update(overall, scene_key, scene_pct, left_s, part_state, chain_pos);
        v.overall_pct = overall_s;
        v.scene_pct = scene_s;
        v.eta = eta_s;
        v.elapsed = view::mmss(elapsed_for_view);
        let strip_pct = v.scene_pct.unwrap_or(v.overall_pct);
        let view_scene_pct = v.scene_pct;
        let view_eta = v.eta.clone();
        self.view = Some(v);
        let stage = progress.as_ref().map(|p| p.stage);
        // Per-scene timing for the advanced panel (wall clock, reset per part).
        let launch = progress.as_ref().map_or((1, 1), |p| p.launch);
        let timing = self.scene_timing.update(launch, scene_key, elapsed_for_view);
        let part_label = match (nums, one.get(pi)) {
            (Some((x, y)), Some(p)) => format!("Part {x}/{y}: {}", p.short()),
            (Some((x, y)), None) => format!("Part {x}/{y}: {}", pack.short()),
            (None, _) => format!("Warm-up, not scored: {}", pack.short()),
        };
        let scene_label = match &progress {
            Some(p) => match p.scene {
                (Some(j), _) => match part {
                    Some((i, lj, _)) => components::scene_display(args::scene_name(one[i], lj), lj.saturating_sub(1)),
                    None => components::scene_display(args::scene_name(pack, j), j.saturating_sub(1)),
                },
                _ => String::new(),
            },
            None => String::new(),
        };
        self.update_taskbar(if progress.is_some() { Some(strip_pct) } else { None });
        let want = overlay_wanted(&mut self.gate, stage, self.exited_at.is_some(), self.hud.on());
        if self.overlay.is_none() {
            self.overlay = Overlay::create();
        }
        let mut shown = false;
        let hud_config = self.hud_config();
        if want {
            if let (Some(t), Some(o)) = (self.tracker.as_mut(), self.overlay.as_mut()) {
                if let Some(rect) = t.tick() {
                    let (line, pct) = match &progress {
                        Some(p) if !one.is_empty() => (format!("Part {}/{}   {}", part.map_or(1, |x| x.0 + 1), one.len(), view::overlay_line_fmt(p, view_scene_pct, &view_eta, elapsed_for_view)), strip_pct),
                        Some(p) if self.chain.len() > 1 => (format!("Part {}/{}   {}", self.chain_i + 1, self.chain.len(), view::overlay_line_fmt(p, view_scene_pct, &view_eta, elapsed_for_view)), strip_pct),
                        Some(p) => (view::overlay_line_fmt(p, view_scene_pct, &view_eta, elapsed_for_view), strip_pct),
                        None => (format!("Starting the game   ETA {}   elapsed {}", view_eta, view::mmss(elapsed_for_view)), 0),
                    };
                    let detail = overlay::detail(&overlay::DetailInput {
                        line: &line,
                        pct,
                        stage: stage.unwrap_or(Stage::StartingGame),
                        in_stage_ms: since.as_millis() as u64,
                        launch,
                        scene: scene_key,
                        scene_label: &scene_label,
                        scene_pct: view_scene_pct,
                        overall_pct: overall_s,
                        part: &part_label,
                        event: progress.as_ref().and_then(|p| p.event.as_deref()),
                        timing: timing.clone(),
                    });
                    let warming = self.warm_lead && self.chain_i == 0;
                    let data = crate::hud::HudData::live(&detail, hud_frame.as_ref(), warming, hud_config.clone(), total_elapsed);
                    o.show(&rect, self.hud, &data);
                    self.timeline.shown(epoch_ms(), &line, pct);
                    shown = true;
                }
            }
        }
        if !shown {
            self.timeline.hidden(epoch_ms());
            if let Some(o) = self.overlay.as_mut() {
                o.hide();
            }
        }
        if let Some((at, code)) = self.exited_at {
            if readers >= 2 || at.elapsed() > Duration::from_secs(2) {
                self.finish(code, error);
                return;
            }
        }
        // SAFETY: repaints this window's status area.
        let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
    }

    fn finish(&mut self, code: u32, error: Option<String>) {
        let Some(run) = self.run.take() else { return };
        let capped = run.shared.lock().unwrap_or_else(|e| e.into_inner()).stdout_capped;
        self.message = match (&error, code) {
            (Some(_), _) => String::new(),
            (None, 0) => "Run finished. Opening the results...".into(),
            (None, c) => errors::ended_without_code(c).to_string(),
        };
        self.error = error.clone();
        if let Some(c) = error.as_deref().filter(|c| consent::opens_card(c)) {
            self.open_consent(c);
        }
        self.tool_tail = match &error {
            Some(c) if views_start::is_tool_error_code(c) => setup_status::tool_error_tail(&self.host.env),
            _ => None,
        };
        if capped {
            self.message.push_str(" (output cut)");
        }
        let exit_ms = run.started_ms + run.started.elapsed().as_millis() as u64 + 5_000;
        if self.warm_lead && self.chain_i == 0 {
            self.warm_ranges.push((run.pack, run.started_ms, exit_ms));
            if code == 0 && error.is_none() {
                self.warm_done = true;
            }
        } else if !self.session_parts_at(self.chain_i).is_empty() {
            for p in self.session_parts_at(self.chain_i).to_vec() {
                self.ranges.push((p, run.started_ms, exit_ms));
            }
        } else {
            self.ranges.push((run.pack, run.started_ms, exit_ms));
        }
        if error.as_deref() == Some("SESSION_CHAIN") && !self.session_parts_at(self.chain_i).is_empty() && !self.closing {
            let parts = std::mem::take(&mut self.session);
            self.ranges.pop();
            for _ in 1..parts.len() {
                self.ranges.pop();
            }
            self.chain.pop();
            self.chain.extend(parts);
            self.error = None;
            self.tool_tail = None;
            self.stop_asked = false;
            self.chain_wait = Some(Instant::now());
            self.exited_at = None;
            self.view = None;
            self.tracker = None;
            self.message = "These parts cannot share one launch here. Starting them one by one...".into();
            return;
        }
        let stopped = std::mem::take(&mut self.stop_asked);
        if code == 0 && error.is_none() && !self.closing && !stopped && self.chain_i + 1 < self.chain.len() {
            self.chain_i += 1;
            self.chain_wait = Some(Instant::now());
            self.exited_at = None;
            self.view = None;
            self.tracker = None;
            self.message = "Part finished. Starting the next part...".into();
            return;
        }
        let ranges = std::mem::take(&mut self.ranges);
        self.load_history(ranges);
        self.chain_started = None;
        self.chain_wait = None;
        self.timeline.hidden(epoch_ms());
        self.timeline.end();
        if stopped && error.is_none() {
            self.message = "Stopped after the scene you asked for. The results so far are shown as partial.".into();
            self.recover();
        }
        self.finished = Some(None);
        self.view = None;
        self.tracker = None;
        if let Some(o) = self.overlay.as_mut() {
            o.hide();
        }
        // SAFETY: restores this process's own window and repaints it.
        unsafe {
            if self.closing && self.helper_must_finish() {
                self.upload_exit_at = Some(Instant::now() + spawn::UPLOAD_EXIT_WAIT);
            } else if self.closing {
                let _ = DestroyWindow(self.hwnd);
            } else {
                let _ = ShowWindow(self.hwnd, SW_SHOWNORMAL);
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    fn next_part(&mut self) {
        let Some(since) = self.chain_wait else { return };
        let Some(pack) = self.chain.get(self.chain_i).copied() else { return };
        // S2 P3: the selected runner must still be launchable before a part starts
        // (e.g. its exe hash changed between the warm-up and the part). Never fall
        // back silently to the benchmark copy without --runtime.
        if let Some(m) = self.start_block_reason() {
            self.stop_chain(&m);
            return;
        }
        if self.selected_runner_launch() && self.forwarded_runtime().is_none() {
            self.stop_chain("the selected runner is no longer launchable. Pick another runner or a benchmark copy.");
            return;
        }
        let (pm, rt) = self.launch_inputs();
        let (fx, setup, ovl) = (self.fx, self.setup, self.hud.on());
        let save_root = self.save_root();
        let facts = self.precheck_facts(pack, false, fx, &save_root);
        let parts = self.session_parts_at(self.chain_i).to_vec();
        // A later launch is always a scored part (the warm-up is the first), never shortened.
        let quick = false;
        let bench = self.bench_plan.as_ref().and_then(|b| b.at(self.chain.len(), !self.session.is_empty(), self.chain_i));
        match precheck::decide_detail(pack, &facts, &precheck::game_exe()) {
            Err(b) if b.refusal == precheck::Refusal::GameRunning && since.elapsed() < Duration::from_secs(60) => {}
            Err(b) => self.stop_chain(&b.text()),
            Ok(()) => match launch_one(&self.host, pack, &parts, pm, fx, setup, ovl, quick, rt.as_deref(), bench.as_ref()) {
                Ok(run) => {
                    self.tracker = run.job.clone().and_then(|j| Tracker::new(j, &self.host.config.bench_root, rt.as_deref()));
                    self.run = Some(run);
                    self.chain_wait = None;
                    self.exited_at = None;
                    self.gate = Gate::new();
                    self.progress_smooth.reset();
                    self.eta = eta::Eta::new();
                    self.scene_timing.reset();
                    self.message.clear();
                }
                Err(_) => self.stop_chain("Could not start mbench."),
            },
        }
    }

    fn stop_chain(&mut self, why: &str) {
        self.chain_wait = None;
        self.chain_started = None;
        self.message = format!("Stopped before the last part: {why}");
        let ranges = std::mem::take(&mut self.ranges);
        self.load_history(ranges);
        self.finished = Some(None);
        // SAFETY: restores this process's own window.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNORMAL);
        }
    }

    fn ensure_canvas(&self, px_w: u32, px_h: u32) -> std::cell::RefMut<'_, Option<Canvas>> {
        let mut slot = self.canvas.borrow_mut();
        let need = match slot.as_ref() {
            Some(c) => c.px_size() != (px_w, px_h) || (c.scale() - self.scale).abs() > 1e-9,
            None => true,
        };
        if need {
            *slot = Some(Canvas::new(px_w, px_h, self.scale));
        }
        slot
    }

    fn next_input(&self) -> FrameInput {
        let mut inp = self.frame_input.borrow_mut();
        let out = *inp;
        inp.click = false;
        inp.wheel = 0.0;
        out
    }

    fn paint(&self, cv: &mut Canvas) {
        let (w, h) = cv.logical_size();
        let client = Rc::new(0, 0, w, h);
        let l = Layout::new(client);
        let mut input = self.next_input();
        input.shift = self.shift;
        let pointer = input.pointer;
        let out = {
            let mut st = self.ui_state.borrow_mut();
            let mut ui = Ui::new(cv, &mut st, input);
            self.paint_ui(&mut ui, &l);
            ui.finish()
        };
        self.paint_tooltip(cv, client, pointer, &out.tips);
        *self.last_frame.borrow_mut() = out;
    }

    fn paint_ui(&self, ui: &mut Ui, l: &Layout) {
        self.paint_header(ui, l);
        match self.dest {
            Dest::Benchmark => {
                if self.running() {
                    self.view_running(ui, l);
                } else {
                    self.view_start(ui, l);
                }
            }
            Dest::Results => self.view_results(ui, l),
            Dest::Setup => {
                if self.onboarding_visible() {
                    self.view_onboarding(ui, l);
                } else {
                    self.view_setup_manage(ui, l);
                }
            }
            Dest::System => self.view_system_tabs(ui, l),
        }
        self.paint_footer(ui, l);
        self.paint_share_modal(ui, l);
    }

    fn render_to_canvas(&mut self, px_w: u32, px_h: u32) -> bool {
        if self._mutex.is_none() {
            let _ = self.ensure_launcher_lock();
        }
        // Scroll lag: the disk facts are computed at most once per frame and kept
        // across frames; only an in-memory change (or the timer / an action) refreshes them.
        #[cfg(test)]
        if !self.vc_hold {
            self.vc.key = None;
        }
        if self.vc.key.as_ref() != Some(&self.view_key()) {
            self.refresh_view_cache();
        }
        {
            let mut slot = self.ensure_canvas(px_w.max(1), px_h.max(1));
            if let Some(cv) = slot.as_mut() {
                cv.begin_frame(th::BG);
                self.painting.set(true);
                self.paint(cv);
                self.painting.set(false);
                cv.end_frame();
            }
        }
        let acts: Vec<Act> = std::mem::take(&mut *self.pending_acts.borrow_mut());
        let any = !acts.is_empty();
        for a in acts {
            self.act(a);
        }
        if any {
            self.refresh_view_cache();
        }
        any
    }

    #[cfg(test)]
    fn paint_for_test_hits(&mut self) {
        let (w, h) = ((f64::from(th::BASE_W) * self.scale).round() as u32, (f64::from(th::BASE_H) * self.scale).round() as u32);
        let _ = self.render_to_canvas(w, h);
    }

    #[cfg(test)]
    fn snapshot_bmp(&self) -> Vec<u8> {
        self.canvas.borrow().as_ref().map_or_else(Vec::new, |c| c.snapshot_bmp())
    }

    fn pointer_logical(&self, x: i32, y: i32) -> (i32, i32) {
        ((f64::from(x) / self.scale).floor() as i32, (f64::from(y) / self.scale).floor() as i32)
    }

    fn mouse_move(&self, x: i32, y: i32) -> bool {
        let l = self.pointer_logical(x, y);
        let mut inp = self.frame_input.borrow_mut();
        if inp.pointer == l {
            return false;
        }
        inp.pointer = l;
        true
    }

    fn mouse_click(&self, x: i32, y: i32) {
        let l = self.pointer_logical(x, y);
        let mut inp = self.frame_input.borrow_mut();
        inp.pointer = l;
        inp.click = true;
    }

    fn mouse_up(&self) {
        self.pic_drag.set(false);
    }

    fn mouse_wheel(&self, x: i32, y: i32, step: f32) {
        let l = self.pointer_logical(x, y);
        let mut inp = self.frame_input.borrow_mut();
        inp.pointer = l;
        inp.wheel += step;
    }

    /// Keyboard: Tab / arrows move the focus ring over every clickable hit, Enter or Space
    /// presses it, Esc clears it (or closes the share dialog), Page Up / Page Down switch pages.
    fn key(&mut self, vk: u32) -> bool {
        match vk {
            9 | 37 | 38 | 39 | 40 => {
                let back = (vk == 9 && self.shift) || vk == 37 || vk == 38;
                // With a dropdown open, move through every option (including the
                // rows hidden past the 8 visible ones) and scroll it into view.
                let open_id = self.ui_state.borrow().open_select();
                if let Some(id) = open_id {
                    let delta = if back { -1 } else { 1 };
                    if self.ui_state.borrow_mut().select_move(id, delta).is_some() {
                        return true;
                    }
                }
                let ids: Vec<kit::Id> = {
                    let lf = self.last_frame.borrow();
                    lf.hits.iter().filter(|h| h.enabled && h.leaf).map(|h| h.id).collect()
                };
                self.ui_state.borrow_mut().cycle_focus(&ids, !back).is_some()
            }
            13 | 32 => {
                let focus = self.ui_state.borrow().focus;
                let rect = focus.and_then(|f| {
                    let lf = self.last_frame.borrow();
                    lf.hits.iter().find(|h| h.id == f && h.enabled && h.leaf).map(|h| h.rect)
                });
                match rect {
                    Some(r) => {
                        let mut inp = self.frame_input.borrow_mut();
                        inp.pointer = (r.x + r.w / 2, r.y + r.h / 2);
                        inp.click = true;
                        true
                    }
                    None => false,
                }
            }
            27 => {
                if self.ui_state.borrow_mut().close_select() {
                    return true;
                }
                if self.share_open {
                    self.share_open = false;
                    self.ui_state.borrow_mut().focus = None;
                    return true;
                }
                self.ui_state.borrow_mut().focus.take().is_some()
            }
            33 | 34 => {
                let cur = self.dest.index();
                let to = if vk == 34 { (cur + 1) % 4 } else { (cur + 3) % 4 };
                self.ui_state.borrow_mut().focus = None;
                self.act(Act::Nav(Dest::ALL[to]));
                true
            }
            _ => false,
        }
    }

    /// Draws the logo image, scaled into logical rect `r`.
    fn logo(&self, dc: &mut Canvas, r: Rc) {
        static BGRA: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
        if LOGO_BGR.len() != (LOGO_PX * LOGO_PX * 3) as usize {
            return;
        }
        let px = BGRA.get_or_init(|| {
            let mut v = Vec::with_capacity((LOGO_PX * LOGO_PX * 4) as usize);
            for p in LOGO_BGR.as_chunks::<3>().0 {
                v.extend_from_slice(&[p[0], p[1], p[2], 0xFF]);
            }
            v
        });
        dc.image_cached(ImageId::LOGO, RectF::from_rc(r), px, LOGO_PX as u32, LOGO_PX as u32);
    }
}

/// The report row before `idx` (newest first) that is directly comparable with the shown run.
/// A part or a single run matches an older part of a chained session, or an older single
/// run, with the same pack, quick flag, comparability key and not personal.
fn previous_for(entries: &[HistoryEntry], ei: usize, pack_id: &str, quick: bool, comparability: Option<&str>, personal: bool) -> Option<(PathBuf, Option<i32>, String)> {
    if personal || ei >= entries.len() {
        return None;
    }
    let comp_ok = |other: Option<&str>| match (comparability, other) {
        (Some(a), Some(b)) => a == b,
        (None, None) => true,
        _ => false,
    };
    for cand in &entries[ei + 1..] {
        if cand.chained {
            if let Some(part) = cand.parts.iter().find(|p| p.pack_id == pack_id && !p.personal && p.quick == quick && comp_ok(p.comparability.as_deref())) {
                return Some((part.dir.clone(), cand.tz_min, cand.when.clone()));
            }
        } else if !cand.personal && cand.pack_id == pack_id && cand.quick == quick && comp_ok(cand.comparability.as_deref()) {
            return Some((cand.dir.clone(), cand.tz_min, cand.when.clone()));
        }
    }
    None
}

fn match_entry(entries: &[HistoryEntry], dir: &std::path::Path) -> Option<(usize, Option<usize>)> {
    for (ei, e) in entries.iter().enumerate() {
        if e.dir == dir {
            return Some((ei, None));
        }
        if let Some(pi) = e.parts.iter().position(|p| p.dir == dir) {
            return Some((ei, Some(pi)));
        }
    }
    None
}

/// Green for a real gain, red for a real loss, grey inside the noise.
fn change_color(abs: f64, within_noise: Option<bool>) -> u32 {
    match within_noise {
        Some(true) | None => th::DIM,
        Some(false) if abs >= 0.0 => th::OK,
        Some(false) => th::BAD,
    }
}

fn on_create(hwnd: HWND) -> App {
    on_create_with(hwnd, Host::production())
}

fn on_create_with(hwnd: HWND, host: Host) -> App {
    let scale = f64::from(window_dpi(hwnd).max(96)) / 96.0;
    let mutex = mbench_sweep::spawn::acquire(LAUNCHER_LOCK_NAME).ok();
    let sst0 = setup_status::state_with(&host.env, &mbench_detect::scan::ScanResult::default());
    let default_state_dir = host.state_dir.clone();
    let rt_default = default_state_dir.as_deref().and_then(mbench_detect::runtimes::read_default);
    let prefs = default_state_dir.as_deref().map(crate::prefs::load_from).unwrap_or_default();
    // Opens on Setup until setup is complete (a first run, or partly done).
    let open_setup = setup_status::opens_on_setup(&sst0, rt_default.is_some());
    let mut app = App {
        hwnd,
        scale,
        monitor_px: monitor_px_of(hwnd),
        canvas: RefCell::new(None),
        dest: if open_setup { Dest::Setup } else { Dest::Benchmark },
        results_tab: ResultsTab::Summary,
        system_tab: SystemTab::ThisPc,
        card: CARD_V02,
        setup: Setup::default(),
        pm: true,
        hud: prefs.hud,
        fx: true,
        variant: Choice::Standard,
        offered: Vec::new(),
        consent: None,
        consent_slot: Arc::new(Mutex::new(None)),
        chain_choice: Choice::Standard,
        bench_plan: None,
        run: None,
        chain: Vec::new(),
        session: Vec::new(),
        chain_i: 0,
        chain_started: None,
        chain_wait: None,
        ranges: Vec::new(),
        results: Vec::new(),
        sel_part: 0,
        parts_plan: Vec::new(),
        session_scope: SessionScope::default(),
        exited_at: None,
        gate: Gate::new(),
        overlay: None,
        timeline: crate::timelinelog::TimelineLog::new(default_state_dir.as_deref()),
        tracker: None,
        view: None,
        progress_smooth: view::Smooth::new(),
        eta: eta::Eta::new(),
        scene_timing: SceneTiming::new(),
        error: None,
        first_start_error: None,
        tool_tail: None,
        stop_asked: false,
        stop_slot: Arc::new(Mutex::new(None)),
        taskbar: None,
        taskbar_tried: false,
        recovering: false,
        recover_slot: Arc::new(Mutex::new(None)),
        sst: sst0,
        pm_perm: mbench_sweep::pm_permission(),
        #[cfg(test)]
        pm_perm_override: None,
        state_slot: Arc::new(Mutex::new(None)),
        pm_answer: None,
        pm_slot: Arc::new(Mutex::new(None)),
        pm_busy: false,
        verify_busy: false,
        setup_busy: None,
        setup_scan_busy: false,
        setup_slot: Arc::new(Mutex::new(None)),
        first_start_line: Arc::new(Mutex::new(None)),
        first_start_slot: Arc::new(Mutex::new(None)),
        setup_msgs: [None, None, None, None],
        setup_codes: std::array::from_fn(|_| String::new()),
        pm_fetch_busy: false,
        pm_fetch_msg: None,
        pm_fetch_slot: Arc::new(Mutex::new(None)),
        pm_helper_present_override: None,
        update_checking: false,
        update_answer: None,
        update_check_slot: Arc::new(Mutex::new(None)),
        update_last_check: None,
        update_preparing: false,
        update_prepare_slot: Arc::new(Mutex::new(None)),
        update_restart_when_ready: false,
        update_ready: None,
        update_failed: None,
        update_done: None,
        update_restarting: false,
        update_note: String::new(),
        #[cfg(test)]
        update_switch_seam: None,
        setup_note: String::new(),
        custom_roots: host.state_dir.as_deref().map(mbench_detect::scan::read_custom_roots).unwrap_or_default(),
        runtime_pick: RuntimePicker::default(),
        runtime_user_picked: false,
        rt_default,
        rt_msg: String::new(),
        pins: mbench_runtime::exe_pins::pins(),
        vc: ViewCache::default(),
        scroll_to_data: std::cell::Cell::new(false),
        painting: std::cell::Cell::new(false),
        #[cfg(test)]
        vc_hold: false,
        host,
        #[cfg(test)]
        copy_start_seam: None,
        #[cfg(test)]
        import_save_seam: None,
        wiz: Wiz::default(),
        wiz_slot: Arc::new(Mutex::new(Vec::new())),
        wiz_again: false,
        message: String::new(),
        pre_block: false,
        log_filter: Filter::All,
        log_lines: Vec::new(),
        diag_msg: String::new(),
        diag_busy: false,
        diag_slot: Arc::new(Mutex::new(None)),
        sys: None,
        sys_slot: Arc::new(Mutex::new(None)),
        setup_skipped: false,
        onboarding_forced: open_setup,
        manage_open: false,
        share_open: false,
        share_msg: String::new(),
        share_path: None,
        saved_path: None,
        save_cancelled: false,
        save_busy: false,
        save_slot: Arc::new(Mutex::new(None)),
        #[cfg(test)]
        save_seam: None,
        upload_stage: UploadStage::Idle,
        upload_run: None,
        upload_view: crate::upload::Progress::default(),
        upload_note: String::new(),
        upload_exit_at: None,
        #[cfg(test)]
        upload_seam: None,
        #[cfg(test)]
        upload_argv_seen: Vec::new(),
        #[cfg(test)]
        upload_off_override: None,
        upload_dirs: Vec::new(),
        upload_links: 0,
        online_cache: RefCell::new(None),
        takedown_stage: RemoveStage::Idle,
        takedown_run: None,
        takedown_view: crate::online::RemoveProgress::default(),
        takedown_dirs: Vec::new(),
        takedown_ids: Vec::new(),
        takedown_applied: false,
        takedown_gone_url: None,
        #[cfg(test)]
        takedown_seam: None,
        #[cfg(test)]
        takedown_argv_seen: Vec::new(),
        result_note: String::new(),
        rows: Vec::new(),
        entries: Vec::new(),
        hist_loading: false,
        hist_skipped: 0,
        hist_sel: Vec::new(),
        hist_expanded: None,
        hist_filter: 0,
        pending_part: 0,
        scroll: 0,
        hist_slot: Arc::new(Mutex::new(None)),
        load_slot: Arc::new(Mutex::new(Vec::new())),
        view_gen: 0,
        pick_gen: [0, 0],
        finished: None,
        shown: None,
        loading: false,
        pick: [None, None],
        pick_rep: [None, None],
        pics: false,
        sweep_rep: 0,
        pic_scene: 0,
        pic_split: std::cell::Cell::new(0.5),
        pic_drag: std::cell::Cell::new(false),
        pic_rect: std::cell::Cell::new((0, 0, 0, 0)),
        pic_cache: RefCell::new(None),
        pic_comp: RefCell::new(None),
        sweep_q: sweep::Queue::default(),
        sweep: None,
        sweep_last: Vec::new(),
        sweep_msg: String::new(),
        sweep_stop: false,
        gs: None,
        gs_msg: String::new(),
        pre_slot: Arc::new(Mutex::new(None)),
        pre_busy: false,
        pre_ok: false,
        pre_warn: Vec::new(),
        pre_blocker: None,
        ignore_cargo: false,
        #[cfg(test)]
        pre_facts_seam: None,
        #[cfg(test)]
        consent_runs: Vec::new(),
        save_state: mbench_score::save::SaveState::default(),
        warm: false,
        warm_lead: false,
        warm_done: false,
        warm_ranges: Vec::new(),
        closing: false,
        ticks: 0,
        _mutex: mutex,
        launcher_lock_name: LAUNCHER_LOCK_NAME.to_string(),
        ui_state: RefCell::new(UiState::new()),
        frame_input: RefCell::new(FrameInput::default()),
        last_frame: RefCell::new(FrameOutput::default()),
        pending_acts: RefCell::new(Vec::new()),
        shift: false,
    };
    HOST_STATE_DIR.with(|s| *s.borrow_mut() = app.host.state_dir.clone());
    if app._mutex.is_none() {
        app.message = ANOTHER_OPEN.into();
    }
    app.fill_picker();
    if app.offered.is_empty() {
        app.message = "No pack is available in this build yet.".into();
    }
    if !mbench_sweep::paths::repo_root_ok(&app.host.repo_root) {
        app.message = "The benchmark files are missing: MedusaBench.exe only uses the app folder right beside it (with mbench.exe, packs and tools), and it is missing or incomplete. Extract the whole Medusa Bench zip again into a new, empty folder, keep the app folder beside MedusaBench.exe, and start MedusaBench.exe from there.".into();
    }
    if !cfg!(test) {
        app.refresh_save();
        app.refresh_setup();
        app.load_history(Vec::new());
        let startup = spawn::update_startup(&app.host);
        app.apply_update_startup(startup);
        app.kick_update_check();
    }
    // SAFETY: timer on this window.
    unsafe { SetTimer(Some(hwnd), TIMER, TICK_MS, None) };
    app
}

const ANOTHER_OPEN: &str = "Another launcher is already open.";

/// uiwire item 2: the launches one press of Start makes, in order (the pure
/// part of `start_inner`, shared with the golden command-line test). Only the
/// warm-up launch (the first in `chain` when `warm` is set) gets `--quick`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct StartPlan {
    /// Every launch in order (the warm-up first, when there is one).
    chain: Vec<Pack>,
    /// The parts of the last launch when it is one OL1 session, else empty.
    session: Vec<Pack>,
    warm: Option<Pack>,
}

/// The plan of one Start: `choice` is the picker's choice, `avail` the packs on disk.
/// Only launchable (v0.2) packs ever enter it, and every part of the choice must be on disk.
fn plan_start(choice: Choice, fx: bool, wants_warm: bool, avail: &[Pack]) -> Result<StartPlan, &'static str> {
    const MISSING: &str = "A part of that test is not available in this build.";
    let want = choice.parts(fx);
    let chain: Vec<Pack> = want.iter().copied().filter(|p| avail.contains(p)).collect();
    if chain.is_empty() || chain.len() != want.len() || !chain.iter().all(|p| p.launchable()) {
        return Err(MISSING);
    }
    let session = if args::one_launch(&chain) { chain.clone() } else { Vec::new() };
    let mut chain = if session.is_empty() { chain } else { vec![chain[0]] };
    let bench_parts: Vec<Pack> = if session.is_empty() { chain.clone() } else { session.clone() };
    let warm = if wants_warm { warmup::pick_pack(&bench_parts, avail).filter(|w| w.launchable()) } else { None };
    if let Some(w) = warm {
        chain.insert(0, w);
    }
    Ok(StartPlan { chain, session, warm })
}

#[allow(clippy::too_many_arguments)]
fn launch_one(host: &Host, pack: Pack, parts: &[Pack], pm: bool, fx: bool, setup: Setup, ovl: bool, quick: bool, rt: Option<&std::path::Path>, bench: Option<&args::Bench>) -> std::io::Result<spawn::Run> {
    if parts.is_empty() {
        spawn::launch(host, pack, pm, fx, setup, ovl, quick, rt, bench)
    } else {
        spawn::launch_session(host, parts, pm, fx, setup, ovl, quick, rt, bench)
    }
}

/// 0.1.4: the benchmark launch `i` of `chain` belongs to: none for the unmeasured warm-up
/// (the first launch when `warm`); the chained parts of the one-launch `session` (the last
/// launch) number themselves; a benchmark run one launch per part (no one-launch session,
/// or the fallback after SESSION_CHAIN) gives each launch its place. `id` is the same for
/// every launch of one Start.
#[cfg(test)]
fn bench_at(choice: Choice, id: &str, chain: &[Pack], session: &[Pack], warm: bool, i: usize) -> Option<args::Bench> {
    BenchPlan::new(choice, id, chain, session, warm).at(chain.len(), !session.is_empty(), i)
}

/// 0.1.5: the facts of one benchmark, fixed when Start is pressed: its flags (no place),
/// the warm-up lead (0 or 1 launch before the parts) and its part count.
#[derive(Debug, Clone, PartialEq, Eq)]
struct BenchPlan {
    bench: args::Bench,
    lead: usize,
    of: usize,
}

/// 0.1.5: the "Part x/y" numbers of what runs now, on every path, from the benchmark fixed at
/// Start: in the one-launch session (`session_len` parts, the current one `part_in_session`)
/// part `part_in_session + 1` of the plan's count; in a chain of launches the plan's number of
/// launch `chain_i`; one launch alone is part 1 of 1. `None` for the warm-up launch. Without a
/// plan (an older state) the counts fall back to the chain and the warm-up flag.
fn part_numbers(plan: Option<&BenchPlan>, warm_lead: bool, chain_len: usize, chain_i: usize, session_len: usize, part_in_session: usize) -> Option<(usize, usize)> {
    if session_len > 0 {
        return Some((part_in_session + 1, plan.map_or(session_len, |b| b.of)));
    }
    if chain_len > 1 {
        return match plan {
            Some(b) => b.part_label(chain_i),
            None => {
                let lead = usize::from(warm_lead);
                (chain_i >= lead).then(|| (chain_i + 1 - lead, chain_len - lead))
            }
        };
    }
    Some((1, plan.map_or(1, |b| b.of.max(1))))
}

impl BenchPlan {
    /// The plan of one Start: `chain` and `session` as [`plan_start`] gives them.
    fn new(choice: Choice, id: &str, chain: &[Pack], session: &[Pack], warm: bool) -> BenchPlan {
        let lead = usize::from(warm);
        let parts: &[Pack] = if session.is_empty() { chain.get(lead..).unwrap_or(&[]) } else { session };
        BenchPlan { bench: args::Bench { id: id.to_string(), test: choice.test_word(), explosions: parts.iter().any(|p| p.is_fx()), part: None }, lead, of: parts.len() }
    }

    /// The flags of launch `i` of a chain of `chain_len` launches (the last one is the
    /// one-launch session when `one_session`). After the SESSION_CHAIN fallback the chain
    /// holds one launch per part, so launch `i` is part `i - lead + 1` of the same count.
    fn at(&self, chain_len: usize, one_session: bool, i: usize) -> Option<args::Bench> {
        if i < self.lead || i >= chain_len {
            return None;
        }
        let one_launch = one_session && i + 1 == chain_len;
        let part = (!one_launch && self.of > 1).then(|| (u8::try_from(i - self.lead + 1).unwrap_or(u8::MAX), u8::try_from(self.of).unwrap_or(u8::MAX)));
        Some(args::Bench { part, ..self.bench.clone() })
    }

    /// The "Part x/y" numbers of launch `i` (`None` for the warm-up).
    fn part_label(&self, i: usize) -> Option<(usize, usize)> {
        (i >= self.lead).then(|| (i - self.lead + 1, self.of))
    }
}

/// A11: the Start card after a successful reinstall from the tools refusal.
const TOOLS_REINSTALLED: &str = "Tools reinstalled. Press Start to run.";

fn start_refusal(has_lock: bool) -> Option<&'static str> {
    (!has_lock).then_some(ANOTHER_OPEN)
}

fn epoch_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

fn overlay_wanted(gate: &mut Gate, stage: Option<Stage>, exited: bool, checked: bool) -> bool {
    let open = if exited { false } else { gate.update(stage.unwrap_or(Stage::StartingGame)) };
    open && checked
}

fn taskbar_created_msg() -> u32 {
    static MSG: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    // SAFETY: registers a system-wide message name; plain call.
    *MSG.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarButtonCreated")) })
}

/// The launcher's current state folder (set when the App is created on this thread).
fn app_state_dir() -> Option<PathBuf> {
    HOST_STATE_DIR.with(|s| s.borrow().clone())
}

fn save_place(h: HWND) {
    let Some(dir) = app_state_dir() else { return };
    let mut wp = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
    // SAFETY: valid window of this process; correctly sized struct.
    if unsafe { GetWindowPlacement(h, &mut wp) }.is_ok() {
        let r = wp.rcNormalPosition;
        crate::winstate::save_to(&dir, &crate::winstate::Place { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top });
    }
}

fn restore_place(h: HWND) {
    let Some(dir) = app_state_dir() else { return };
    let Some(saved) = crate::winstate::load_from(&dir) else { return };
    // e1/e5: the restored minimum is measured at the destination monitor's DPI
    // and work area, not at the window's pre-move DPI.
    let mons: Vec<crate::winstate::MonitorDpi> = crate::winstate::monitors().into_iter().map(|r| (r, monitor_dpi_for_work(r))).collect();
    if let Some(p) = crate::winstate::clamp_restored_with_dpi(&saved, &mons, |dpi, ww, wh| min_window_size_for(dpi, Some((ww, wh)))) {
        // SAFETY: moves and resizes this process's own window; no activation, no z-order change.
        let _ = unsafe { SetWindowPos(h, None, p.x, p.y, p.w, p.h, SWP_NOZORDER | SWP_NOACTIVATE) };
        refresh_monitor_metrics(h);
    }
}

/// Refresh the cached monitor resolution the preset check reads: the window
/// can move between same-DPI monitors of different resolution without a
/// `WM_DPICHANGED` (e5).
fn refresh_monitor_metrics(h: HWND) {
    let px = monitor_px_of(h);
    APP.with(|a| {
        if let Ok(mut a) = a.try_borrow_mut() {
            if let Some(app) = a.as_mut() {
                app.monitor_px = px;
            }
        }
    });
}

const WIN_STYLE: u32 = WS_OVERLAPPED.0 | WS_CAPTION.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0 | WS_THICKFRAME.0 | WS_MAXIMIZEBOX.0 | WS_CLIPCHILDREN.0 | WS_VISIBLE.0;

fn system_dpi() -> u32 {
    // SAFETY: query on the screen device context, released at once.
    unsafe {
        let dc = GetDC(None);
        let d = GetDeviceCaps(Some(dc), LOGPIXELSX);
        ReleaseDC(None, dc);
        d.max(96) as u32
    }
}

fn window_dpi(h: HWND) -> u32 {
    // SAFETY: query on this process's window; fall back to the DC when unknown.
    let d = unsafe { GetDpiForWindow(h) };
    if d >= 96 {
        d
    } else {
        system_dpi()
    }
}

fn monitor_size(m: windows::Win32::Graphics::Gdi::HMONITOR) -> Option<(u32, u32)> {
    if m.is_invalid() {
        return None;
    }
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: valid monitor handle and correctly sized struct.
    if unsafe { GetMonitorInfoW(m, &mut info) }.as_bool() {
        let w = (info.rcMonitor.right - info.rcMonitor.left).max(1) as u32;
        let h = (info.rcMonitor.bottom - info.rcMonitor.top).max(1) as u32;
        Some((w, h))
    } else {
        None
    }
}

fn monitor_px_of(h: HWND) -> Option<(u32, u32)> {
    // SAFETY: query on this process's window.
    let m = unsafe { MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST) };
    monitor_size(m)
}

fn monitor_work_and_dpi(pt: POINT, flags: MONITOR_FROM_FLAGS) -> Option<(i32, i32, u32)> {
    // SAFETY: query-only calls on a point and monitor handle.
    let m = unsafe { MonitorFromPoint(pt, flags) };
    if m.is_invalid() {
        return None;
    }
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    if !unsafe { GetMonitorInfoW(m, &mut info) }.as_bool() {
        return None;
    }
    let w = (info.rcWork.right - info.rcWork.left).max(1);
    let h = (info.rcWork.bottom - info.rcWork.top).max(1);
    Some((w, h, monitor_dpi(m)))
}

/// The effective DPI of an `HMONITOR` (the system DPI when unavailable).
fn monitor_dpi(m: windows::Win32::Graphics::Gdi::HMONITOR) -> u32 {
    if m.is_invalid() {
        return system_dpi();
    }
    let (mut dx, mut dy) = (0u32, 0u32);
    // SAFETY: valid monitor handle and out-pointers.
    if unsafe { GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) }.is_ok() && dx >= 96 {
        dx
    } else {
        system_dpi()
    }
}

/// The effective DPI of the monitor whose work area is `work`.
fn monitor_dpi_for_work(work: (i32, i32, i32, i32)) -> u32 {
    let pt = POINT { x: work.0 + (work.2 - work.0) / 2, y: work.1 + (work.3 - work.1) / 2 };
    // SAFETY: query-only call on a point.
    monitor_dpi(unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) })
}

/// The monitor under the cursor, else the primary monitor: work area size and DPI.
fn initial_work_area() -> Option<(i32, i32, u32)> {
    let mut pt = POINT::default();
    // SAFETY: out-pointer for the cursor position.
    if unsafe { GetCursorPos(&mut pt) }.is_ok() {
        if let Some(v) = monitor_work_and_dpi(pt, MONITOR_DEFAULTTONEAREST) {
            return Some(v);
        }
    }
    monitor_work_and_dpi(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY)
}

fn make_dpi_aware() {
    // e2: per-monitor v2 awareness before any window is created; fall back to
    // the old system-DPI call when the context call is unavailable.
    // SAFETY: plain process-wide call with a constant context.
    let ok = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) }.is_ok();
    if !ok {
        // SAFETY: legacy system-DPI fallback.
        unsafe {
            let _ = SetProcessDPIAware();
        }
    }
}

fn min_window_size_for(dpi: u32, work: Option<(i32, i32)>) -> (i32, i32) {
    let scale = f64::from(dpi.max(96)) / 96.0;
    let style = WINDOW_STYLE(WIN_STYLE & !WS_VISIBLE.0);
    let mut fr = RECT::default();
    // SAFETY: plain client-to-window size calculation for the fixed style.
    let _ = unsafe { AdjustWindowRect(&mut fr, style, false) };
    let frame = (fr.right - fr.left, fr.bottom - fr.top);
    let (cw, ch) = match work {
        Some((ww, wh)) => crate::shell::min_client_size(scale, ww, wh, frame),
        None => ((f64::from(crate::shell::MIN_W) * scale).round() as i32, (f64::from(crate::shell::MIN_H) * scale).round() as i32),
    };
    let mut r = RECT { left: 0, top: 0, right: cw.max(1), bottom: ch.max(1) };
    // SAFETY: plain client-to-window size calculation.
    let _ = unsafe { AdjustWindowRect(&mut r, style, false) };
    (r.right - r.left, r.bottom - r.top)
}

fn min_window_size(h: HWND) -> (i32, i32) {
    let work = {
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        // SAFETY: query on this process's own window.
        let m = unsafe { MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST) };
        if !m.is_invalid() && unsafe { GetMonitorInfoW(m, &mut mi) }.as_bool() {
            Some(((mi.rcWork.right - mi.rcWork.left).max(1), (mi.rcWork.bottom - mi.rcWork.top).max(1)))
        } else {
            None
        }
    };
    min_window_size_for(window_dpi(h), work)
}

/// True for an auto-repeated Enter/Space keydown (`lParam` bit 30 is the
/// previous key state). Those must not activate a focused button or toggle
/// again while the key is held; other keys (arrows, Tab) may repeat.
fn key_repeat_is_activation(vk: u32, lparam: isize) -> bool {
    matches!(vk, 13 | 32) && (lparam & (1 << 30)) != 0
}

fn wndproc_inner(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if m == taskbar_created_msg() {
        APP.with(|a| {
            if let Ok(mut a) = a.try_borrow_mut() {
                if let Some(t) = a.as_mut().and_then(|a| a.taskbar.as_mut()) {
                    t.reset();
                }
            }
        });
        return LRESULT(0);
    }
    match m {
        WM_MOVE => refresh_monitor_metrics(h),
        WM_EXITSIZEMOVE => {
            refresh_monitor_metrics(h);
            save_place(h);
        }
        WM_DPICHANGED => {
            let dpi = (w.0 & 0xffff) as u32;
            if dpi >= 96 {
                APP.with(|a| {
                    if let Ok(mut a) = a.try_borrow_mut() {
                        if let Some(app) = a.as_mut() {
                            app.scale = f64::from(dpi) / 96.0;
                            app.monitor_px = monitor_px_of(h);
                        }
                    }
                });
            }
            if l.0 != 0 {
                // SAFETY: the system passes a valid suggested RECT for WM_DPICHANGED.
                let r = unsafe { *(l.0 as *const RECT) };
                // SAFETY: applies the suggested rect to this process's own window without activation.
                let _ = unsafe { SetWindowPos(h, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE) };
            }
            // SAFETY: repaints this window at its new DPI scale.
            let _ = unsafe { InvalidateRect(Some(h), None, false) };
            return LRESULT(0);
        }
        WM_GETMINMAXINFO => {
            let info = l.0 as *mut MINMAXINFO;
            if !info.is_null() {
                let (mw, mh) = min_window_size(h);
                // SAFETY: the system passes a valid MINMAXINFO pointer for this message.
                unsafe {
                    (*info).ptMinTrackSize.x = mw;
                    (*info).ptMinTrackSize.y = mh;
                }
            }
            return LRESULT(0);
        }
        WM_CREATE => {
            let app = on_create(h);
            APP.with(|a| *a.borrow_mut() = Some(app));
            return LRESULT(0);
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_SIZE => {
            // SAFETY: repaints this window at its new size.
            let _ = unsafe { InvalidateRect(Some(h), None, false) };
            return LRESULT(0);
        }
        WM_PAINT => {
            // SAFETY: standard paint of the client area from the Direct2D DIB canvas.
            unsafe {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(h, &mut ps);
                let mut rc = RECT::default();
                let _ = GetClientRect(h, &mut rc);
                let (cw, ch) = (rc.right, rc.bottom);
                if cw > 0 && ch > 0 {
                    let mut changed = false;
                    APP.with(|a| {
                        if let Ok(mut a) = a.try_borrow_mut() {
                            if let Some(app) = a.as_mut() {
                                changed = app.render_to_canvas(cw as u32, ch as u32);
                                if let Ok(slot) = app.canvas.try_borrow() {
                                    if let Some(cv) = slot.as_ref() {
                                        cv.present(dc, cw, ch);
                                    }
                                }
                            }
                        }
                    });
                    if changed {
                        let _ = InvalidateRect(Some(h), None, false);
                    }
                }
                let _ = EndPaint(h, &ps);
            }
            return LRESULT(0);
        }
        WM_TIMER => {
            APP.with(|a| {
                if let Ok(mut a) = a.try_borrow_mut() {
                    if let Some(a) = a.as_mut() {
                        a.tick();
                    }
                }
            });
            return LRESULT(0);
        }
        WM_MOUSEMOVE => {
            let (x, y) = ((l.0 & 0xffff) as i16 as i32, ((l.0 >> 16) & 0xffff) as i16 as i32);
            APP.with(|a| {
                if let Ok(a) = a.try_borrow() {
                    if let Some(a) = a.as_ref() {
                        if a.mouse_move(x, y) {
                            // SAFETY: repaints this window.
                            let _ = unsafe { InvalidateRect(Some(a.hwnd), None, false) };
                        }
                    }
                }
            });
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            let (x, y) = ((l.0 & 0xffff) as i16 as i32, ((l.0 >> 16) & 0xffff) as i16 as i32);
            APP.with(|a| {
                if let Ok(a) = a.try_borrow() {
                    if let Some(a) = a.as_ref() {
                        a.mouse_click(x, y);
                        // SAFETY: repaints this window.
                        let _ = unsafe { InvalidateRect(Some(a.hwnd), None, false) };
                    }
                }
            });
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            APP.with(|a| {
                if let Ok(a) = a.try_borrow() {
                    if let Some(a) = a.as_ref() {
                        a.mouse_up();
                        // SAFETY: repaints this window.
                        let _ = unsafe { InvalidateRect(Some(a.hwnd), None, false) };
                    }
                }
            });
            return LRESULT(0);
        }
        WM_MOUSEWHEEL => {
            // Scroll lag: keep the fractional step (touchpads and smooth-scroll mice send
            // less than one notch at a time); a zero step changes nothing and is not repainted.
            let step = wheel_step(((w.0 >> 16) & 0xffff) as i16);
            if step == 0.0 {
                return LRESULT(0);
            }
            let (sx, sy) = ((l.0 & 0xffff) as i16 as i32, ((l.0 >> 16) & 0xffff) as i16 as i32);
            let mut pt = POINT { x: sx, y: sy };
            // SAFETY: converts this window's screen coordinates to client coordinates.
            let _ = unsafe { ScreenToClient(h, &mut pt) };
            let (cx, cy) = (pt.x, pt.y);
            APP.with(|a| {
                if let Ok(a) = a.try_borrow() {
                    if let Some(a) = a.as_ref() {
                        a.mouse_wheel(cx, cy, step);
                        // SAFETY: repaints this window.
                        let _ = unsafe { InvalidateRect(Some(a.hwnd), None, false) };
                    }
                }
            });
            return LRESULT(0);
        }
        WM_KEYDOWN | WM_KEYUP => {
            let vk = w.0 as u32;
            if vk == 16 {
                APP.with(|a| {
                    if let Ok(mut a) = a.try_borrow_mut() {
                        if let Some(a) = a.as_mut() {
                            a.shift = m == WM_KEYDOWN;
                        }
                    }
                });
                return LRESULT(0);
            }
            if m == WM_KEYDOWN {
                if key_repeat_is_activation(vk, l.0) {
                    return LRESULT(0);
                }
                let used = APP.with(|a| {
                    let Ok(mut a) = a.try_borrow_mut() else { return false };
                    let Some(a) = a.as_mut() else { return false };
                    let used = a.key(vk);
                    if used {
                        // SAFETY: repaints this window.
                        let _ = unsafe { InvalidateRect(Some(a.hwnd), None, false) };
                    }
                    used
                });
                if used {
                    return LRESULT(0);
                }
            }
        }
        WM_CLOSE => {
            // SECUI-1/SECUI-11: closing never ends the run. While it lives the
            // windows are hidden and the process waits for it to finish.
            // An approved upload (saving its delete key) or a remove is left to finish,
            // bounded, before the launcher exits.
            let keep = APP.with(|a| {
                let Ok(mut a) = a.try_borrow_mut() else { return false };
                a.as_mut().is_some_and(|a| a.close_keep(Instant::now()))
            });
            if keep {
                // SAFETY: hides this process's own window.
                let _ = unsafe { ShowWindow(h, SW_HIDE) };
                return LRESULT(0);
            }
        }
        WM_DESTROY => {
            save_place(h);
            // SAFETY: ends this window's timer and the message loop.
            unsafe {
                let _ = KillTimer(Some(h), TIMER);
                PostQuitMessage(0);
            }
            APP.with(|a| {
                if let Ok(mut a) = a.try_borrow_mut() {
                    *a = None;
                }
            });
            return LRESULT(0);
        }
        _ => {}
    }
    // SAFETY: default handling.
    unsafe { DefWindowProcW(h, m, w, l) }
}

/// Create the window and run the message loop. Refuses to run elevated.
pub fn run() {
    use mbench_sweep::spawn::{Principal, ProcessToken};
    if ProcessToken.elevated() != Some(false) {
        return;
    }
    // e2: per-monitor-v2 DPI awareness before any window exists.
    make_dpi_aware();
    // SAFETY: standard window class registration and message loop; the only
    // handles are this process's own.
    unsafe {
        let Ok(inst) = GetModuleHandleW(None) else { return };
        let class = w!("MedusaBenchLauncher");
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: inst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: class,
            hIcon: make_icon(32),
            hIconSm: make_icon(16),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let style = WINDOW_STYLE(WIN_STYLE);
        let mut fr = RECT::default();
        let _ = AdjustWindowRect(&mut fr, style, false);
        let frame = (fr.right - fr.left, fr.bottom - fr.top);
        // e1: initial client size fit to the work area of the monitor under the
        // cursor (else primary); without monitor info the old base size remains.
        let (cw, ch) = match initial_work_area() {
            Some((work_w, work_h, dpi)) => crate::shell::initial_client_size(f64::from(dpi.max(96)) / 96.0, work_w, work_h, frame),
            None => {
                let s = f64::from(system_dpi().max(96)) / 96.0;
                ((f64::from(crate::shell::BASE_W) * s).round() as i32, (f64::from(crate::shell::BASE_H) * s).round() as i32)
            }
        };
        let mut r = RECT { left: 0, top: 0, right: cw.max(1), bottom: ch.max(1) };
        let _ = AdjustWindowRect(&mut r, style, false);
        let Ok(hwnd) = CreateWindowExW(WINDOW_EX_STYLE(0), class, w!("Medusa Bench"), style, CW_USEDEFAULT, CW_USEDEFAULT, r.right - r.left, r.bottom - r.top, None, None, Some(inst.into()), None) else {
            return;
        };
        restore_place(hwnd);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = hwnd;
    }
    release_ui_thread();
}

/// Drops everything the UI thread keeps in thread-local storage that holds
/// Direct2D or Direct3D objects: the App (when WM_DESTROY came from inside a
/// tick it could not take it) and the overlay's off-screen canvas.
///
/// Every way out of the launcher (window closed, closed after a run or an
/// upload, the update hand-over, a panic in the window procedure) leaves the
/// message loop and passes here before `main` returns. Left to the
/// thread-local destructors, the release would run inside `ExitProcess`, where
/// DXGI raises exception 0x87a and Windows logs an application crash.
pub(crate) fn release_ui_thread() {
    let app = APP.try_with(|a| a.try_borrow_mut().ok().and_then(|mut a| a.take())).ok().flatten();
    drop(app);
    crate::overlaywin::release_thread_canvas();
}

unsafe extern "system" fn wndproc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match std::panic::catch_unwind(|| wndproc_inner(h, m, w, l)) {
        Ok(r) => r,
        Err(e) => {
            let msg = e.downcast_ref::<&str>().map(|s| (*s).to_string()).or_else(|| e.downcast_ref::<String>().cloned()).unwrap_or_default();
            let name = format!("lbench-launcher-panic-{}.log", std::process::id());
            let _ = mbench_detect::out::write_new_file_in(&std::env::temp_dir(), &name, format!("panic in wndproc (msg {m:#x}): {msg}\n").as_bytes());
            // SAFETY: ends this thread's message loop.
            unsafe { PostQuitMessage(1) };
            LRESULT(0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gfx::{Font, TextOpts};
    use crate::kit as k;
    use crate::profile::Console;
    use crate::setup_status::{CopyState, PlayInstallState, PresentmonState, RuntimeState, ToolsState};
    use mbench_detect::runtimes::{DefaultRuntime, RuntimeInfo};

    fn ensure_output_dir(dir: &std::path::Path) -> bool {
        if mbench_detect::fsread::is_plain_dir(dir) {
            return true;
        }
        let mut missing: Vec<String> = Vec::new();
        let mut cur = dir.to_path_buf();
        loop {
            if mbench_detect::fsread::is_plain_dir(&cur) {
                break;
            }
            let Some(n) = cur.file_name().and_then(|s| s.to_str()).map(str::to_string) else { return false };
            missing.push(n);
            if !cur.pop() {
                return false;
            }
        }
        for n in missing.into_iter().rev() {
            if mbench_detect::out::ensure_dir_in(&cur, &n).is_err() {
                return false;
            }
            cur.push(n);
        }
        true
    }

    fn write_shot(dir: &std::path::Path, name: &str, bytes: &[u8]) -> bool {
        let _ = mbench_detect::out::discard_loose_file_in(dir, name);
        mbench_detect::out::write_new_loose_in(dir, name, bytes).is_ok()
    }

    fn ready_sst() -> SetupState {
        SetupState {
            first_run: false,
            config_present: true,
            config_error: None,
            benchmark_copy: CopyState { status: CopyStatus::Ready, path: Some(PathBuf::from(r"C:\LBenchTest\copy")), reason: "The benchmark copy is ready.".into() },
            tools: ToolsState { status: ToolsStatus::Installed, verified: true, reason: "The benchmark tools are installed and match their pins.".into(), problems: vec![] },
            presentmon: PresentmonState { status: PresentmonStatus::Ok, path: PathBuf::from(r"C:\LBenchTest\PresentMon.exe"), reason: "PresentMon is in place and matches the pinned build.".into() },
            play_install: PlayInstallState { chosen: None, detected: vec![] },
            runtime: RuntimeState { runtimes: vec![], default: DefaultRuntime::Missing },
        }
    }

    fn rt_info(id: &str, display: &str, exe: &str, launch: &str, status: &str) -> RuntimeInfo {
        RuntimeInfo {
            id: id.into(),
            display: display.into(),
            exe: PathBuf::from(exe),
            version: Some("1.0.0".into()),
            game_build: None,
            status: status.into(),
            launch: launch.into(),
            mods_dir: PathBuf::from("mods"),
            portable: false,
            data_root: None,
            vicehook: "untested".into(),
        }
    }

    /// A portable VODKA runner under the fake profile, pinned for this test (returns the RuntimeInfo
    /// and sets `app.pins` to the fixture's hash). `exe_name` must be a "run" profile's exe.
    fn fake_runner_for(app: &mut App, id: &str, display: &str, bytes: &[u8]) -> RuntimeInfo {
        let la = app.host.env.local_appdata.clone().expect("fake localappdata");
        let dir = la.join(format!("RunnerFixture-{id}"));
        mbench_testkit::put(&dir, "vodka.exe", bytes);
        mbench_testkit::put(&dir, "vodka-portable.txt", b"");
        mbench_testkit::mkdir(&dir, "data");
        let exe = dir.join("vodka.exe");
        let sha = mbench_detect::fsread::sha256_file(&exe, None).expect("fixture hash").0;
        app.pins = vec![mbench_runtime::exe_pins::ExePin { id: id.into(), label: format!("{display} fixture"), sha256: sha }];
        RuntimeInfo {
            id: id.into(),
            display: display.into(),
            exe,
            version: Some("0.7.3".into()),
            game_build: None,
            status: "untested".into(),
            launch: "run".into(),
            mods_dir: dir.join("mods"),
            portable: true,
            data_root: Some(dir),
            vicehook: "untested".into(),
        }
    }

    /// A direct larp package install fixture under the fake profile (copy material, never a runner).
    fn fake_direct_install(app: &App, name: &str) -> RuntimeInfo {
        let la = app.host.env.local_appdata.clone().expect("fake localappdata");
        let dir = la.join(format!("InstallFixture-{name}"));
        mbench_testkit::put(&dir, r"bin\larp.exe", b"MZ-larp");
        mbench_testkit::put(&dir, "BUILD.txt", "LarpCity v1.3.1-amd-rc.1 - Windows AMD\n");
        RuntimeInfo {
            id: "larpcity".into(),
            display: "LarpCity".into(),
            exe: dir.join(r"bin\larp.exe"),
            version: Some("1.3.1".into()),
            game_build: None,
            status: "supported".into(),
            launch: "direct".into(),
            mods_dir: dir.join(r"bin\mods"),
            portable: false,
            data_root: Some(dir),
            vicehook: "supported".into(),
        }
    }

    // The benchmark copy fixture: a marked larp package under the fake profile,
    // which `runtime_pick::source_of` recognises as a benchmark copy.
    fn bench_copy_path(app: &App) -> PathBuf {
        app.host.config.bench_root.clone()
    }

    fn copy_exe(app: &App) -> String {
        format!(r"{}\bin\larp.exe", app.host.config.bench_root.display())
    }

    // The fake app root for a launcher test host: every pack folder exists and
    // a stub mbench.exe stands where the real build would be.
    fn test_host(fake: &mbench_testkit::FakeProfile) -> Host {
        let repo = fake.root().join("repo");
        mbench_testkit::mkdir(&repo, "packs");
        for p in EVERY {
            mbench_testkit::mkdir(&repo, &p.dir_parts().join("/"));
        }
        mbench_testkit::put(&repo, "tools/run-test.ps1", b"# test");
        let exe = mbench_testkit::put(fake.root(), "app/mbench.exe", b"MZ");
        Host::from_env(fake.host_env(), repo, Some(exe))
    }

    fn scene_row(scene: u32, name: &str, fps: f64, low: Option<f64>, hitch: Option<f64>) -> report::SceneRow {
        report::SceneRow {
            scene,
            name: name.into(),
            fps_median: fps,
            fps_min: fps * 0.7,
            cv_pct: Some(1.0),
            noise: "ok".into(),
            low1_fps: low,
            p99_ms: Some(24.0),
            low01_fps: None,
            longest_ms: None,
            rendered_fps: Some(fps),
            displayed_fps: None,
            hitches_per_min: hitch,
            gpu_bound_pct: None,
            crowd: None,
            p50_ms: None,
            p90_ms: None,
            p95_ms: None,
            p999_ms: None,
            min_frame_fps: None,
            pct_gt_33ms: None,
            pct_gt_50ms: None,
            low_1s_fps: None,
            still: None,
            motion: None,
            warnings: vec![],
            vram_headroom: None,
            frame_gen_ratio: None,
        }
    }

    fn valid_report(fps: f64) -> Report {
        Report {
            pack_id: "v02".into(),
            score: Some(72.4),
            overall_fps: Some(fps),
            low1_fps: Some(34.8),
            p99_ms: Some(27.9),
            rendered_fps: Some(fps),
            fps_basis: report::FpsBasis::Rendered,
            scenes: vec![
                scene_row(0, "flight-hwy", 61.2, Some(47.9), Some(0.0)),
                scene_row(1, "flight-city-entry", 48.7, Some(38.2), Some(0.2)),
                scene_row(2, "flight-low-square", 43.0, Some(33.5), Some(0.4)),
                scene_row(3, "drive", 45.1, Some(35.0), Some(0.1)),
                scene_row(4, "combat", 36.7, Some(27.4), Some(0.6)),
            ],
            warnings: vec!["weather could not be verified in two scenes".into()],
            fp: report::Fingerprint { pack: Some("p".into()), game_build: Some("b".into()), driver: Some("32.0.1".into()), frame_gen: Some("off".into()) },
            gpu: Some(report::GpuCard { name: "Test GPU 9000".into(), vendor_id: "0x1002".into(), device_id: "0x0001".into(), driver: Some("32.0.1".into()) }),
            gpu_source: report::GpuSource::Recorded,
            setup: vec![("Graphics".into(), "Test GPU 9000".into()), ("Driver".into(), "32.0.1".into())],
            expected_scenes: 5,
            preset_text: "1440p balanced".into(),
            verdict: mbench_score::Verdict { valid: true, partial: false, codes: vec![], why: None },
            ..Report::empty()
        }
    }

    fn crash_record() -> mbench_detect::crash::Record {
        mbench_detect::crash::classify(&mbench_detect::crash::Evidence { tdr_events: 1, ..Default::default() }).unwrap()
    }

    fn shown_of(test_label: &str, when: &str, report: Report, dir: Option<PathBuf>) -> Shown {
        let mut s = Shown::new(test_label.into(), when.into(), dir);
        s.report = report;
        s.status = Some(HistoryStatus::Valid);
        s.status_text = "All scenes measured".into();
        s
    }

    /// Facts for launcher unit tests: all prechecks clear, independent of what
    /// is really running on this PC (a parallel cargo.exe must not change them).
    fn clear_facts() -> precheck::Facts {
        precheck::Facts {
            elevated: Some(false),
            processes: Some(vec!["explorer.exe".into()]),
            process_table: Some(vec![precheck::Proc::named("explorer.exe", 100)]),
            child_alive: false,
            child_pid: None,
            mbench_exe: true,
            own_mbench: Some(r"C:\TestApp\mbench.exe".into()),
            own_pid: 4242,
            pack_dir: true,
            fx_opt_in: false,
            save: mbench_score::save::SaveState { bucket: Some("30-70"), tutorial: mbench_score::save::Tutorial::Done },
        }
    }

    /// A fresh, unique mutex name per test so parallel launcher tests do not
    /// contend on the production single-instance name.
    fn test_lock_name() -> String {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        format!(r"Local\mbench-launcher-test-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::SeqCst))
    }

    /// Inject a frame-capture permission state (kept across refreshes).
    fn inject_pm_perm(app: &mut App, p: mbench_sweep::PermState) {
        app.pm_perm = p;
        app.pm_perm_override = Some(p);
    }

    fn with_app(f: impl FnOnce(&mut App)) {
        let fake = mbench_testkit::FakeProfile::new();
        fake.make_bench_copy();
        let host = test_host(&fake);
        // SAFETY: a hidden helper window owned by this test.
        let hwnd = unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!(""), WS_POPUP, 0, 0, 10, 10, None, None, None, None).unwrap() };
        let mut app = on_create_with(hwnd, host);
        // Each test owns a unique single-instance mutex so parallel tests never
        // see another test's lock; the mutex is free when the test starts.
        app.launcher_lock_name = test_lock_name();
        app._mutex = None;
        assert!(app.ensure_launcher_lock(), "test launcher lock must be free");
        app.pm_perm = mbench_sweep::PermState::PermittedPerfLogUsers;
        app.pm_perm_override = Some(mbench_sweep::PermState::PermittedPerfLogUsers);
        app.pre_facts_seam = Some(clear_facts());
        app.scale = 1.0;
        app.monitor_px = None;
        app.hud = overlay::HudLevel::Strip;
        app.scene_timing.reset();
        app.dest = Dest::Benchmark;
        app.results_tab = ResultsTab::Summary;
        app.system_tab = SystemTab::ThisPc;
        app.sst = ready_sst();
        app.pm_answer = None;
        app.pm_busy = false;
        app.verify_busy = false;
        app.state_slot = Arc::new(Mutex::new(None));
        app.pm_slot = Arc::new(Mutex::new(None));
        app.setup_slot = Arc::new(Mutex::new(None));
        app.setup_codes = std::array::from_fn(|_| String::new());
        app.pm_fetch_busy = false;
        app.pm_fetch_msg = None;
        app.pm_fetch_slot = Arc::new(Mutex::new(None));
        app.pm_helper_present_override = None;
        app.update_checking = false;
        app.update_answer = None;
        app.update_check_slot = Arc::new(Mutex::new(None));
        app.update_last_check = None;
        app.update_preparing = false;
        app.update_prepare_slot = Arc::new(Mutex::new(None));
        app.update_restart_when_ready = false;
        app.update_ready = None;
        app.update_failed = None;
        app.update_done = None;
        app.update_restarting = false;
        app.update_note.clear();
        app.update_switch_seam = None;
        app.hist_loading = false;
        app.hist_skipped = 0;
        app.view_gen = 0;
        app.pick_gen = [0, 0];
        app.hist_sel.clear();
        app.hist_expanded = None;
        app.hist_filter = 0;
        app.pending_part = 0;
        app.pick = [None, None];
        app.pick_rep = [None, None];
        app.pics = false;
        app.pic_scene = 0;
        app.pic_drag.set(false);
        app.pic_cache = RefCell::new(None);
        app.pic_comp = RefCell::new(None);
        app.sweep_q = sweep::Queue::default();
        app.sweep = None;
        app.sweep_last.clear();
        app.sweep_msg.clear();
        app.sweep_rep = 0;
        app.sweep_stop = false;
        app.gs = None;
        app.gs_msg.clear();
        app.sys = None;
        app.log_lines.clear();
        app.log_filter = Filter::All;
        app.diag_msg.clear();
        app.diag_busy = false;
        app.wiz_slot = Arc::new(Mutex::new(Vec::new()));
        app.load_slot = Arc::new(Mutex::new(Vec::new()));
        app.hist_slot = Arc::new(Mutex::new(None));
        app.sys_slot = Arc::new(Mutex::new(None));
        app.pre_slot = Arc::new(Mutex::new(None));
        app.recover_slot = Arc::new(Mutex::new(None));
        app.diag_slot = Arc::new(Mutex::new(None));
        app.stop_slot = Arc::new(Mutex::new(None));
        app.runtime_pick = RuntimePicker::default();
        app.runtime_user_picked = false;
        app.setup_skipped = false;
        app.onboarding_forced = false;
        app.manage_open = false;
        app.share_open = false;
        app.setup_busy = None;
        app.setup_scan_busy = false;
        app.pre_busy = false;
        app.pre_ok = false;
        app.pre_warn.clear();
        app.pre_blocker = None;
        app.ignore_cargo = false;
        // Deterministic baseline for UI tests: a post-tutorial save (R31).
        app.save_state = mbench_score::save::SaveState { bucket: Some("30-70"), tutorial: mbench_score::save::Tutorial::Done };
        app.message.clear();
        app.error = None;
        app.tool_tail = None;
        app.pre_block = false;
        app.shown = None;
        app.results.clear();
        app.session_scope = SessionScope::default();
        app.rows.clear();
        app.entries.clear();
        app.loading = false;
        app.run = None;
        app.view = None;
        app.finished = None;
        app.share_msg.clear();
        app.result_note.clear();
        app.setup_note.clear();
        app.rt_msg.clear();
        app.wiz = Wiz::default();
        app.wiz_again = false;
        app.shift = false;
        app.offered = args::offered(&app.host.repo_root, app.fx);
        app.card = 0;
        app.ui_state = RefCell::new(UiState::new());
        app.ui_state.borrow_mut().audit = true;
        app.frame_input = RefCell::new(FrameInput::default());
        app.last_frame = RefCell::new(FrameOutput::default());
        app.pending_acts = RefCell::new(Vec::new());
        let _ = app.render_to_canvas(1120, 800);
        f(&mut app);
        // SAFETY: the helper window of this test.
        let _ = unsafe { DestroyWindow(hwnd) };
    }

    fn frame(app: &mut App, w: i32, h: i32) {
        let _ = app.render_to_canvas(w as u32, h as u32);
    }

    // The launcher's way out, in a child process: a painted App sits in `APP` and a painted
    // overlay canvas in this thread's storage, as after a run; then the process ends.
    const EXIT_ROLE_VAR: &str = "MBENCH_UI_TEST_EXIT_ROLE";
    const EXIT_ROLE_TEST: &str = "ui::tests::exit_role";

    /// Entry point of the child; a no-op in a normal test run.
    #[test]
    fn exit_role() {
        let Ok(mode) = std::env::var(EXIT_ROLE_VAR) else { return };
        let fake = mbench_testkit::FakeProfile::new();
        fake.make_bench_copy();
        let host = test_host(&fake);
        // SAFETY: a hidden helper window owned by this child.
        let hwnd = unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!(""), WS_POPUP, 0, 0, 10, 10, None, None, None, None).unwrap() };
        let mut app = on_create_with(hwnd, host);
        app.launcher_lock_name = test_lock_name();
        app._mutex = None;
        app.scale = 1.0;
        let _ = app.render_to_canvas(1120, 800);
        assert!(app.canvas.borrow().as_ref().is_some_and(Canvas::has_backend), "Direct2D is needed for this check");
        APP.with(|a| *a.borrow_mut() = Some(app));
        assert!(crate::overlaywin::fill_thread_canvas_for_test());
        if mode == "release" {
            release_ui_thread();
        }
        // SAFETY: the helper window of this child.
        let _ = unsafe { DestroyWindow(hwnd) };
        // `ExitProcess` runs this thread's thread-local destructors, as it does for the
        // launcher's main thread when `main` returns.
        std::process::exit(0);
    }

    #[test]
    fn leaving_the_launcher_releases_direct2d_before_the_process_ends() {
        // Windows logged exception 0x87a (DXGI_ERROR_INVALID_CALL) for the launcher on close:
        // Direct2D objects left in thread-local storage were released inside ExitProcess.
        let mut c = mbench_testkit::self_test_command(EXIT_ROLE_TEST);
        c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        c.env(EXIT_ROLE_VAR, "release");
        let status = c.status().unwrap();
        assert_eq!(status.code(), Some(0), "the child ended with {status:?} (0x87a = 2170 is the DXGI exception)");
    }

    fn texts(app: &App) -> Vec<String> {
        app.last_frame.borrow().texts.iter().map(|t| t.text.clone()).collect()
    }

    fn has_text(app: &App, needle: &str) -> bool {
        texts(app).iter().any(|t| t.contains(needle))
    }

    fn has_text_exact(app: &App, needle: &str) -> bool {
        texts(app).iter().any(|t| t == needle)
    }

    fn hit_by_id(app: &App, id: k::Id) -> Option<Rc> {
        app.last_frame.borrow().hits.iter().find(|h| h.id == id && h.enabled).map(|h| h.rect)
    }

    /// The texts of the Details tab of the shown result; the Results tab is restored after.
    fn details_texts(app: &mut App, w: i32, h: i32) -> String {
        let tab = app.results_tab;
        app.results_tab = ResultsTab::Details;
        frame(app, w, h);
        let t = texts(app).join("\n");
        app.results_tab = tab;
        frame(app, w, h);
        t
    }

    fn hit_named(app: &App, name: &str) -> Option<Rc> {
        hit_by_id(app, k::id_of(name))
    }

    fn tap_id(app: &mut App, id: k::Id, w: i32, h: i32) -> bool {
        for _ in 0..60 {
            let _ = app.render_to_canvas(w as u32, h as u32);
            if let Some(r) = hit_by_id(app, id) {
                app.frame_input.borrow_mut().pointer = (r.x + r.w / 2, r.y + r.h / 2);
                app.frame_input.borrow_mut().click = true;
                let _ = app.render_to_canvas(w as u32, h as u32);
                return true;
            }
            let off = app.ui_state.borrow().scroll_offset("main");
            app.ui_state.borrow_mut().set_scroll("main", off + 200.0);
        }
        false
    }

    fn tap_named(app: &mut App, name: &str, w: i32, h: i32) -> bool {
        tap_id(app, k::id_of(name), w, h)
    }

    fn tap_child(app: &mut App, base: &str, index: usize, w: i32, h: i32) -> bool {
        tap_id(app, k::child_id(k::id_of(base), index), w, h)
    }

    /// Opens a dropdown field and picks option `option` from its list.
    fn pick_option(app: &mut App, field: &str, option: usize, w: i32, h: i32) {
        assert!(tap_named(app, field, w, h), "open {field}");
        let id = k::child_id(k::id_of(field), option);
        assert!(hit_by_id(app, id).is_some(), "option {option} of {field} should be visible");
        assert!(tap_id(app, id, w, h), "pick option {option} of {field}");
        assert!(app.ui_state.borrow().open_select().is_none(), "choosing closes the list");
    }

    /// A plain click at a logical point in the client.
    fn click_at(app: &mut App, p: (i32, i32), w: i32, h: i32) {
        app.frame_input.borrow_mut().pointer = p;
        app.frame_input.borrow_mut().click = true;
        let _ = app.render_to_canvas(w as u32, h as u32);
    }

    fn violations(app: &App) -> Vec<k::Violation> {
        app.last_frame.borrow().violations.clone()
    }

    #[test]
    fn draw_text_empty_string_does_not_crash() {
        let mut c = Canvas::new(100, 40, 1.0);
        c.begin_frame(th::BG);
        c.draw_text(Rc::new(0, 0, 100, 20), "", Font::regular(14), th::FG, TextOpts::LEFT);
        c.draw_text(Rc::new(0, 0, 100, 20), "x", Font::regular(14), th::FG, TextOpts::LEFT);
        c.end_frame();
    }

    #[test]
    fn embedded_logo_and_icon_are_well_formed() {
        assert_eq!(LOGO_BGR.len(), (LOGO_PX * LOGO_PX * 3) as usize);
        assert!(LOGO_BGR[..3].iter().all(|&b| b < 40), "corner is the dark background");
        assert!(LOGO_BGR.iter().any(|&b| b > 200), "cream line art present");
        for s in [16u8, 32] {
            let p = ico_entry(APP_ICO, s).unwrap();
            assert_eq!(&p[..8], b"\x89PNG\r\n\x1a\n");
        }
        assert!(ico_entry(APP_ICO, 7).is_none());
        assert!(ico_entry(&APP_ICO[..8], 16).is_none());
    }

    #[test]
    fn card_text_has_no_path_and_cards_map_to_offered_packs() {
        with_app(|app| {
            assert_eq!(app.variant, Choice::Standard, "Standard is the default");
            for fx in [false, true] {
                for card in 0..CARD_COUNT {
                    for v in args::BENCH_CHOICES {
                        let pack = card_pack(card);
                        app.fx = fx;
                        app.variant = v;
                        let (n, d, m) = app.card_info(pack);
                        for t in [n.clone(), d.clone(), m.to_string()] {
                            assert!(!t.contains('\\') && !t.contains('/') && !t.contains(":/"), "{t}");
                        }
                        assert!(args::OFFERED.contains(&pack), "{pack:?}");
                        if pack == Pack::V02 {
                            assert_eq!(n, v.title());
                            assert_eq!(d.contains("explosions"), fx && v != Choice::Skyline, "fx={fx} {v:?}: {d}");
                            assert!(m.starts_with("About ") && m.ends_with("minutes"), "{m}");
                        }
                    }
                }
            }
            assert_eq!(card_pack(CARD_V02), Pack::V02, "v0.2 is the first card");
            assert_eq!(card_pack(CARD_FX), Pack::V02Fx, "Explosions only runs the current v02-explosions pack");
            // Only the benchmark card and Explosions are offered; legacy and motion cards are gone.
            app.offered = args::offered_with(true, |_| true);
            assert_eq!(app.offered, vec![Pack::V02, Pack::V02Fx]);
            app.fx = true;
            for (v, title, meta) in [
                (Choice::Standard, "Standard benchmark", "About 12 minutes"),
                (Choice::Extended, "Extended benchmark", "About 15 minutes"),
                (Choice::Night, "Night benchmark", "About 12 minutes"),
                (Choice::Skyline, "City skyline", "About 17 minutes"),
            ] {
                app.variant = v;
                assert_eq!(app.card_info(Pack::V02), (title.to_string(), v.about(true).to_string(), meta));
            }
            app.card = CARD_FX;
            assert_eq!(app.card_info(Pack::V02Fx).0, "Explosions only");
            assert_eq!(app.selected_choice(), Some(Choice::ExplosionsOnly));
            app.card = CARD_V02;
            assert_eq!(app.selected_choice(), Some(Choice::Skyline));
            assert_eq!(change_color(5.0, Some(true)), th::DIM);
            assert_eq!(change_color(5.0, Some(false)), th::OK);
            assert_eq!(change_color(-5.0, Some(false)), th::BAD);
        });
    }

    #[test]
    fn launcher_host_paths_live_in_the_fake_profile() {
        let fake = mbench_testkit::FakeProfile::new();
        let copy = fake.make_bench_copy();
        let host = test_host(&fake);
        for p in [host.state_dir.as_deref().expect("state dir"), host.runs_root(), host.repo_root.as_path(), host.bench_root(), host.mbench_exe.as_deref().expect("tool exe")] {
            fake.assert_under(p);
        }
        assert_eq!(host.bench_root(), copy.as_path());
        assert_eq!(host.runs_root(), fake.runs_root());
        assert_eq!(host.state_dir.as_deref(), Some(fake.store_dir().as_path()));
        let outside = PathBuf::from(concat!("C:\\Games\\", "Larp\\test\\Larp"));
        assert!(std::panic::catch_unwind(|| fake.assert_under(&outside)).is_err(), "a dev path is never under the fake profile");
    }

    #[test]
    fn host_reload_reads_a_new_config_from_the_fake_profile() {
        let fake = mbench_testkit::FakeProfile::new();
        let copy = fake.make_bench_copy();
        let mut host = test_host(&fake);
        assert_eq!(host.bench_root(), copy.as_path());
        let other = fake.root().join("second-copy");
        let cfg = mbench_detect::config::Config {
            play_install: None,
            bench_root: other.clone(),
            runs_root: fake.runs_root(),
            presentmon: fake.store_dir().join("pm.exe"),
        };
        fake.write_config(&cfg);
        host.reload_config();
        assert_eq!(host.bench_root(), other.as_path());
        assert_eq!(host.config.presentmon, cfg.presentmon);
        assert_eq!(host.state_dir.as_deref(), Some(fake.store_dir().as_path()));
        fake.assert_under(host.bench_root());
        fake.assert_under(host.runs_root());
    }

    #[test]
    fn a_real_fixture_run_loads_without_paths() {
        let d = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../mbench-score/tests/fixtures/director-1797090671112");
        let r = report::load(&d, Some(0));
        let mut all = r.warnings.clone();
        all.extend(r.scenes.iter().map(|s| s.name.clone()));
        all.push(r.summary_text("t"));
        for t in all {
            assert!(!t.contains('\\') && !t.contains(":/") && !t.contains("Users"), "{t}");
        }
    }

    #[test]
    fn second_launcher_cannot_start() {
        assert_eq!(start_refusal(false), Some("Another launcher is already open."));
        assert_eq!(start_refusal(true), None);
    }

    #[test]
    fn overlay_shows_in_every_live_stage_while_ticked_and_hides_when_over() {
        for s in [Stage::LoadingScene, Stage::Settling, Stage::Measuring, Stage::CleaningUp, Stage::Working] {
            assert!(overlay_wanted(&mut Gate::new(), Some(s), false, true), "{s:?}");
        }
        let mut g = Gate::new();
        assert!(overlay_wanted(&mut g, None, false, true), "no progress yet counts as starting");
        assert!(!overlay_wanted(&mut g, Some(Stage::LoadingScene), false, false), "unticked");
        assert!(!overlay_wanted(&mut g, Some(Stage::LoadingScene), true, true), "exited");
        for s in [Stage::Done, Stage::Refused] {
            assert!(!overlay_wanted(&mut Gate::new(), Some(s), false, true), "{s:?}");
        }
    }

    #[test]
    fn keyboard_moves_the_focus_presses_and_switches_pages() {
        with_app(|app| {
            let _ = app.render_to_canvas(1120, 800);
            let first = k::id_of("nav-benchmark");
            let second = k::id_of("nav-results");
            assert_eq!(app.ui_state.borrow().focus, None);
            assert!(app.key(9));
            assert_eq!(app.ui_state.borrow().focus, Some(first));
            assert!(app.key(9));
            assert_eq!(app.ui_state.borrow().focus, Some(second));
            app.shift = true;
            assert!(app.key(9));
            assert_eq!(app.ui_state.borrow().focus, Some(first));
            app.shift = false;
            assert!(app.key(9));
            assert_eq!(app.ui_state.borrow().focus, Some(second));
            assert!(app.key(13));
            let _ = app.render_to_canvas(1120, 800);
            assert_eq!(app.dest, Dest::Results);
            assert!(app.key(34));
            assert_eq!(app.dest, Dest::Setup);
            assert!(app.key(33));
            assert_eq!(app.dest, Dest::Results);
            assert!(app.key(33));
            assert_eq!(app.dest, Dest::Benchmark);
            let _ = app.render_to_canvas(1120, 800);
            assert!(app.key(40));
            assert!(app.key(27));
            assert_eq!(app.ui_state.borrow().focus, None);
            assert!(!app.key(27));
        });
    }

    #[test]
    fn before_run_check_refuses_on_low_disk_and_warns_on_a_busy_pc_without_starting() {
        use mbench_detect::preflight::{Facts, Load};
        with_app(|app| {
            let gb = 1024u64 * 1024 * 1024;
            app.pre_busy = true;
            *app.pre_slot.lock().unwrap() = Some(Facts { free_bytes: Some(2 * gb), load: Load::default() });
            app.collect_pre();
            assert!(!app.pre_busy && app.run.is_none() && app.pre_warn.is_empty() && !app.pre_ok);
            assert!(app.message.contains("2.0 GB"), "{}", app.message);
            frame(app, 1120, 1300);
            assert!(has_text(app, "2.0 GB"));
            assert!(hit_named(app, "start-check-again").is_some(), "disk refusal offers Check again");
            app.pre_busy = true;
            *app.pre_slot.lock().unwrap() = Some(Facts { free_bytes: Some(100 * gb), load: Load { cpu_pct: Some(70.0), gpu_pct: Some(5.0) } });
            app.collect_pre();
            assert!(app.run.is_none() && !app.pre_ok);
            assert!(app.pre_warn.iter().any(|w| w.contains("70 %")), "{:?}", app.pre_warn);
            frame(app, 1120, 1300);
            assert!(has_text(app, "Before you start"));
            assert!(hit_named(app, "start-anyway").is_some() && hit_named(app, "start-not-now").is_some());
            assert!(tap_named(app, "start-not-now", 1120, 1300));
            assert!(app.pre_warn.is_empty() && app.run.is_none());
        });
    }

    #[test]
    fn runtimes_page_lists_rows_with_open_default_and_pick_actions() {
        with_app(|app| {
            let a = rt_info("larpcity", "Alpha", &copy_exe(app), "direct", "supported");
            let b = fake_runner_for(app, "vodka", "Beta", b"MZ-beta-vodka");
            app.runtime_pick = RuntimePicker::new(vec![a.clone(), b.clone()]);
            app.runtime_pick.selected = usize::MAX;
            app.sst.runtime.runtimes = vec![a, b];
            app.sst.runtime.default = DefaultRuntime::Missing;
            app.dest = Dest::Setup;
            app.setup_skipped = true;
            app.onboarding_forced = false;
            frame(app, 1120, 1400);
            assert!(hit_named(app, "setup-rt-use-0").is_some());
            assert!(hit_named(app, "setup-rt-use-1").is_some());
            assert!(hit_named(app, "setup-rt-open-0").is_some());
            assert!(hit_named(app, "setup-rt-open-1").is_some());
            assert!(hit_named(app, "setup-rt-row-0").is_some() && hit_named(app, "setup-rt-row-1").is_some());
            assert!(tap_named(app, "setup-rt-row-1", 1120, 1400));
            assert_eq!(app.runtime_pick.selected, 1);
            app.act(Act::SystemTab(SystemTab::GameSettings));
            app.refresh_game_settings();
            assert!(app.gs.as_ref().is_none_or(|g| !g.found));
            app.paint_for_test_hits();
            assert!(has_text(app, "No settings file was found for this install."), "{:?}", texts(app));
            assert!(has_text(app, "Benchmark preset"));
        });
    }

    #[test]
    fn every_tooltip_key_has_plain_ascii_text() {
        for key in ["hero_fps", "score_line", "scene_fps", "scene_delta", "low_stutter", "since_last", "scene", "fps", "change", "noise", "low", "stutters", "score_col"] {
            let t = pages::tip(key);
            assert!(!t.is_empty() && t.is_ascii() && !t.contains('\\'), "{key}");
        }
        assert_eq!(pages::tip("nope"), "");
    }

    #[test]
    fn launcher_never_minimises_itself() {
        let src = include_str!("ui.rs");
        let needle = ["SW_SHOW", "MIN"].concat();
        assert!(!src.lines().filter(|l| !l.trim_start().starts_with("//")).any(|l| l.contains(&needle) && !l.contains("needle")), "ui.rs must not minimise the window");
    }

    #[test]
    fn wizard_answers_drive_the_confirm_screen_and_the_unsupported_banner() {
        with_app(|app| {
            let a = |ok, code: &str, text: &str| spawn::WizAnswer { ok, code: code.into(), text: text.into(), lines: vec![] };
            app.wiz_answer(WizKind::RemoveAsk, a(false, "CONFIRM_NEEDED", "This deletes the benchmark copy and its saves. Run it again with the confirm word ab12cd34 to go ahead."));
            assert_eq!(app.wiz.confirm.as_deref(), Some("ab12cd34"));
            app.act(Act::WizRemoveCancel);
            assert!(app.wiz.confirm.is_none() && app.wiz.remove.as_ref().is_some_and(|r| r.ok));
            app.wiz_answer(WizKind::RemoveAsk, a(false, "DEV_COPY_KEPT", "That is the developer's own copy; it is never deleted by the wizard."));
            assert!(app.wiz.confirm.is_none() && app.wiz.remove.as_ref().is_some_and(|r| r.code == "DEV_COPY_KEPT"));
            app.wiz_answer(WizKind::Adopt, a(false, "UNSUPPORTED_BUILD", "This game build is not one Medusa Bench supports yet."));
            assert!(app.wiz.build.as_ref().is_some_and(|b| b.code == "UNSUPPORTED_BUILD") && !app.wiz_again);
            app.wiz_answer(WizKind::Adopt, a(true, "", "This folder is now your benchmark copy."));
            assert!(app.wiz_again && app.wiz.build.is_none());
            app.wiz.confirm = Some("ab12cd34".into());
            app.wiz_answer(WizKind::RemoveGo, a(true, "", "The benchmark copy was deleted."));
            assert!(app.wiz.confirm.is_none());
        });
    }

    #[test]
    fn setup_step_one_lists_every_install_and_vodka() {
        use mbench_testkit as tk;
        let t = tk::temp();
        let games = tk::mkdir(t.path(), "Games");
        for (d, v) in [("Larp\\main\\Larp", "1.3.1-amd-rc.1"), ("Larp\\old\\Larp", "1.1.8-amd"), ("Larp\\newer\\Larp", "1.2.4-amd"), ("Larp\\test\\Larp", "1.3.1-amd-rc.3")] {
            tk::put(&games, &format!("{d}\\bin\\larp.exe"), b"MZ");
            tk::put(&games, &format!("{d}\\BUILD.txt"), format!("LarpCity v{v} - Windows AMD [Test] (FULL)\n"));
        }
        tk::put(&games, "Larp\\vodka-test\\vodka.exe", b"MZ");
        tk::put(&games, "Larp\\vodka-test\\vodka-portable.txt", b"");
        let env = mbench_detect::scan::HostEnv { local_appdata: Some(tk::mkdir(t.path(), "la")), appdata: Some(tk::mkdir(t.path(), "ad")), ..Default::default() };
        let res = mbench_detect::scan::scan(std::slice::from_ref(&games), mbench_detect::scan::Budget::default());
        let list = mbench_detect::runtimes::list(&env, &res.runner_roots());
        assert_eq!(list.len(), 5, "{list:?}");
        let vodka_i = list.iter().position(|r| r.id == "vodka" && r.exe.ends_with("vodka.exe")).expect("VODKA is listed");
        with_app(|app| {
            app.runtime_pick = RuntimePicker::new(list);
            app.dest = Dest::Setup;
            app.onboarding_forced = true;
            app.setup_skipped = false;
            app.sst.first_run = true;
            app.sst.benchmark_copy.status = CopyStatus::Missing;
            app.sst.tools.status = ToolsStatus::Missing;
            app.sst.tools.verified = false;
            app.pm_answer = Some(spawn::WizAnswer { ok: false, code: "PRESENTMON_MISSING".into(), text: "PresentMon (the frame-time recorder) is not in place.".into(), lines: vec![] });
            frame(app, 1120, 1400);
            // b4: the unpinned / non-portable VODKA row is listed but marked not launchable.
            for k in 0..5 {
                if k == vodka_i {
                    assert!(hit_named(app, &format!("onb-pick-{k}")).is_none(), "blocked VODKA row is not selectable");
                } else {
                    assert!(hit_named(app, &format!("onb-pick-{k}")).is_some(), "pick {k}");
                }
            }
            let all = texts(app).join("\n");
            assert!(all.contains("VODKA") && all.contains("Not launchable"), "{all}");
            assert!(!all.contains("--"), "no command-line flag in the onboarding text");
            let src = include_str!("views_setup.rs");
            assert!(!src.contains("--from") && !src.contains("--runtime") && !src.contains("\"--\""), "no command-line flag in the setup view");
        });
    }

    /// Four installs and a portable (unpinned) VODKA runner whose program file is `vodka_len` bytes.
    fn four_installs_and_vodka(root: &std::path::Path, vodka_len: usize) -> (Vec<mbench_detect::runtimes::RuntimeInfo>, usize) {
        use mbench_testkit as tk;
        let games = tk::mkdir(root, "Games");
        for (d, v) in [("Larp\\main\\Larp", "1.3.1-amd-rc.1"), ("Larp\\old\\Larp", "1.1.8-amd"), ("Larp\\newer\\Larp", "1.2.4-amd"), ("Larp\\test\\Larp", "1.3.1-amd-rc.3")] {
            tk::put(&games, &format!("{d}\\bin\\larp.exe"), b"MZ");
            tk::put(&games, &format!("{d}\\BUILD.txt"), format!("LarpCity v{v} - Windows AMD [Test] (FULL)\n"));
        }
        let mut exe = vec![0u8; vodka_len.max(2)];
        exe[..2].copy_from_slice(b"MZ");
        tk::put(&games, "Larp\\vodka-test\\vodka.exe", &exe);
        tk::put(&games, "Larp\\vodka-test\\vodka-portable.txt", b"");
        let env = mbench_detect::scan::HostEnv { local_appdata: Some(tk::mkdir(root, "la")), appdata: Some(tk::mkdir(root, "ad")), ..Default::default() };
        let res = mbench_detect::scan::scan(std::slice::from_ref(&games), mbench_detect::scan::Budget::default());
        let list = mbench_detect::runtimes::list(&env, &res.runner_roots());
        let vodka_i = list.iter().position(|r| r.id == "vodka" && r.exe.ends_with("vodka.exe")).expect("VODKA is listed");
        (list, vodka_i)
    }

    /// Scroll lag: time 100 frames of the Benchmark view and of the Setup page with
    /// the install list (four installs and a VODKA runner with a full-size program
    /// file). Run with `--ignored --nocapture`; it prints ms per frame.
    #[test]
    #[ignore]
    fn paint_timing_benchmark_and_setup() {
        let t = mbench_testkit::temp();
        let (list, vodka_i) = four_installs_and_vodka(t.path(), 16 << 20);
        with_app(|app| {
            app.runtime_pick = RuntimePicker::new(list);
            app.runtime_pick.selected = vodka_i;
            // As in the window: the cache lives across frames (the timer refreshes it).
            app.vc_hold = true;
            for (name, dest) in [("benchmark", Dest::Benchmark), ("setup", Dest::Setup)] {
                app.dest = dest;
                let _ = app.render_to_canvas(1120, 800);
                let t0 = Instant::now();
                for i in 0..100 {
                    {
                        let mut inp = app.frame_input.borrow_mut();
                        inp.pointer = (600, 400);
                        inp.wheel = if i % 2 == 0 { -1.0 } else { 1.0 };
                    }
                    let _ = app.render_to_canvas(1120, 800);
                }
                eprintln!("TIMING {name}: {:.2} ms per frame (100 frames)", t0.elapsed().as_secs_f64() * 1000.0 / 100.0);
            }
        });
    }

    #[test]
    fn destination_nav_switches_and_running_progress_stays_in_the_footer() {
        with_app(|app| {
            frame(app, 1120, 800);
            assert!(tap_named(app, "nav-results", 1120, 800));
            assert_eq!((app.dest, app.results_tab), (Dest::Results, ResultsTab::Summary));
            frame(app, 1120, 800);
            assert!(tap_named(app, "nav-setup", 1120, 800));
            assert_eq!(app.dest, Dest::Setup);
            frame(app, 1120, 800);
            assert!(tap_named(app, "nav-system", 1120, 800));
            assert_eq!(app.dest, Dest::System);
            frame(app, 1120, 800);
            assert!(has_text(app, "Read automatically from this PC. Nothing is sent anywhere."));
            assert!(has_text(app, "Check again"));
            assert!(tap_named(app, "nav-benchmark", 1120, 800));
            assert_eq!(app.dest, Dest::Benchmark);
            // Running progress stays visible on another destination.
            let stub = std::path::Path::new(r"C:\Windows\System32\ping.exe");
            let run = spawn::test_spawn(stub, &["-n", "2", "127.0.0.1"], Pack::V01Full).unwrap();
            let p = crate::parse::progress_line("[4:12] launch 1/1 scene 2/5 Measuring 62%", &crate::parse::Sensitive::default()).unwrap();
            app.view = Some(view::derive(Some(&p), Pack::V01Full, 252, 12_000));
            app.chain = vec![Pack::V01Full];
            app.chain_i = 0;
            app.run = Some(run);
            app.dest = Dest::Results;
            app.results_tab = ResultsTab::Summary;
            frame(app, 1120, 800);
            assert!(has_text(app, "Measuring"));
            assert!(has_text(app, "62%"));
            assert!(has_text(app, "ETA"));
            app.run = None;
            app.view = None;
        });
    }

    #[test]
    fn apply_state_honors_an_explicit_saved_runner_default_and_skips_runners_for_auto_preselection() {
        with_app(|app| {
            let tip = rt_info("larpcity", "larp-amd", r"C:\LBenchTest\main\Larp\bin\larp.exe", "direct", "supported");
            let copy = rt_info("larpcity", "larp-amd", &copy_exe(app), "direct", "supported");
            // b7: a launchable saved runner default is an explicit user choice and is honored on reload.
            let vodka = fake_runner_for(app, "vodka", "VODKA", b"MZ-vodka-fixture");
            let mut st = ready_sst();
            st.benchmark_copy.path = Some(bench_copy_path(app));
            st.runtime.runtimes = vec![tip.clone(), copy.clone(), vodka.clone()];
            st.runtime.default = DefaultRuntime::Valid { exe: vodka.exe.clone(), index: 2 };
            app.apply_state(st.clone());
            assert_eq!(app.runtime_pick.selected, 2, "an explicitly saved runner default is honored on reload");
            assert!(app.selected_is_runner());
            assert!(app.pm, "PresentMon stays ticked for a runner");
            // First-run auto-preselection (no saved default): a benchmark copy first, never a runner.
            st.runtime.default = DefaultRuntime::Missing;
            app.runtime_user_picked = false;
            app.apply_state(st.clone());
            assert_eq!(app.runtime_pick.selected, 1, "benchmark copy chosen without a saved default");
            assert!(!app.selected_is_runner());
            // A stale default: the play install is next.
            st.benchmark_copy.path = Some(PathBuf::from(r"C:\LBenchTest\main\Larp"));
            st.runtime.runtimes = vec![vodka.clone(), tip.clone()];
            st.runtime.default = DefaultRuntime::Stale { exe: PathBuf::from(r"D:\gone\vodka.exe") };
            app.runtime_user_picked = false;
            app.apply_state(st);
            assert_eq!(app.runtime_pick.selected, 1, "play install, never the runner");
            // Only a runner and no saved default: nothing is selected.
            let mut st2 = ready_sst();
            st2.runtime.runtimes = vec![vodka.clone()];
            st2.runtime.default = DefaultRuntime::Missing;
            app.runtime_user_picked = false;
            app.apply_state(st2);
            assert!(app.runtime_pick.current().is_none(), "never auto-preselect a runner");
            // A saved default pointing at a blocked runner (non-portable fixture) is not honored.
            let mut blocked = vodka.clone();
            blocked.portable = false;
            blocked.data_root = Some(app.host.config.bench_root.clone());
            let mut st3 = ready_sst();
            st3.benchmark_copy.path = Some(bench_copy_path(app));
            st3.runtime.runtimes = vec![copy, blocked.clone()];
            st3.runtime.default = DefaultRuntime::Valid { exe: blocked.exe.clone(), index: 1 };
            app.runtime_user_picked = false;
            app.apply_state(st3);
            assert_eq!(app.runtime_pick.selected, 0, "a blocked runner default falls back to the copy");
        });
    }

    #[test]
    fn setup_runtime_rows_follow_the_selected_runtime_and_a_saved_runner_default() {
        with_app(|app| {
            let copy = rt_info("larpcity", "larp-amd", &copy_exe(app), "direct", "supported");
            let vodka = fake_runner_for(app, "vodka", "VODKA", b"MZ-vodka-fixture");
            // (a) A saved launchable runner default is honored and is the active row (b7).
            let mut st = ready_sst();
            st.benchmark_copy.path = Some(bench_copy_path(app));
            st.runtime.runtimes = vec![copy.clone(), vodka.clone()];
            st.runtime.default = DefaultRuntime::Valid { exe: vodka.exe.clone(), index: 1 };
            app.apply_state(st);
            assert_eq!(app.runtime_pick.selected, 1, "saved runner default honored");
            assert!(app.selected_is_runner());
            app.dest = Dest::Setup;
            app.setup_skipped = true;
            app.onboarding_forced = false;
            frame(app, 1120, 1400);
            let all = texts(app).join("\n");
            assert_eq!(texts(app).iter().filter(|t| t.as_str() == "Default").count(), 1, "{all}");
            assert_eq!(texts(app).iter().filter(|t| t.as_str() == "In use").count(), 1, "{all}");
            assert!(hit_named(app, "setup-rt-use-1").is_none(), "active runner row is shown as In use and disabled");
            assert!(hit_named(app, "setup-rt-use-0").is_some(), "benchmark copy row keeps its action enabled: {all}");
            assert!(all.contains("Use for runs"), "{all}");
            assert!(tap_named(app, "setup-rt-use-0", 1120, 1400));
            assert_eq!(app.runtime_pick.selected, 0, "clicking the benchmark copy row makes it the selection");
            assert!(!app.selected_is_runner());

            // (b) Only a runner, with a saved Valid runner default: select it.
            let mut only = ready_sst();
            only.runtime.runtimes = vec![vodka.clone()];
            only.runtime.default = DefaultRuntime::Valid { exe: vodka.exe.clone(), index: 0 };
            app.runtime_user_picked = false;
            app.apply_state(only);
            assert_eq!(app.runtime_pick.selected, 0);
            assert!(app.selected_is_runner());

            // (c) Only a runner and no saved default: nothing selected; the row is activatable and not Default.
            let mut none = ready_sst();
            none.runtime.runtimes = vec![vodka];
            none.runtime.default = DefaultRuntime::Missing;
            app.runtime_user_picked = false;
            app.apply_state(none);
            assert!(app.runtime_pick.current().is_none());
            app.dest = Dest::Setup;
            app.setup_skipped = true;
            frame(app, 1120, 1400);
            assert!(!texts(app).iter().any(|t| t == "Default"), "no runtime is active");
            assert!(!texts(app).iter().any(|t| t == "In use"), "no runtime is active");
            assert!(hit_named(app, "setup-rt-use-0").is_some());
            assert!(hit_named(app, "setup-rt-row-0").is_some());
        });
    }

    #[test]
    fn apply_state_matches_the_play_install_by_package_folder() {
        use mbench_testkit as tk;
        let tmp = tk::temp();
        let mk = |rel: &str| {
            tk::put(tmp.path(), &format!(r"{rel}\bin\larp.exe"), b"MZ");
            tk::put(tmp.path(), &format!(r"{rel}\BUILD.txt"), "LarpCity v1.3.1-amd-rc.1 - Windows AMD [Test] (FULL)\n");
            tmp.path().join(rel)
        };
        let a_root = mk("a/Larp");
        let b_root = mk("b/Larp");
        let a_exe = a_root.join(r"bin\larp.exe").to_string_lossy().into_owned();
        let b_exe = b_root.join(r"bin\larp.exe").to_string_lossy().into_owned();
        let a = rt_info("larpcity", "larp-amd", &a_exe, "direct", "supported");
        let b = rt_info("larpcity", "larp-amd", &b_exe, "direct", "supported");
        with_app(|app| {
            let mut st = ready_sst();
            st.benchmark_copy.path = Some(tmp.path().join("bench"));
            st.runtime.runtimes = vec![b, a.clone()];
            st.runtime.default = DefaultRuntime::Missing;
            st.play_install.chosen = Some(PathBuf::from(a_root.to_string_lossy().to_uppercase()));
            st.play_install.detected = vec![a_root, b_root];
            app.apply_state(st);
            assert_eq!(app.runtime_pick.selected, 1, "the configured play install is selected by its package folder");
            assert_eq!(app.runtime_pick.current().map(|r| r.exe.clone()), Some(a.exe));
        });
    }

    #[test]
    fn onboarding_state_transitions_follow_the_selected_game() {
        use mbench_testkit as tk;
        let tmp = tk::temp();
        tk::put(tmp.path(), "main/Larp/bin/larp.exe", b"MZ");
        tk::put(tmp.path(), "main/Larp/BUILD.txt", "LarpCity v1.3.1-amd-rc.1 - Windows AMD [Test] (FULL)\n");
        let install_exe = tmp.path().join("main").join("Larp").join("bin").join("larp.exe").to_string_lossy().into_owned();
        with_app(|app| {
            let install = rt_info("larpcity", "larp-amd", &install_exe, "direct", "supported");
            let copy = rt_info("larpcity", "larp-amd", &copy_exe(app), "direct", "supported");
            let vodka = fake_runner_for(app, "vodka", "VODKA", b"MZ-vodka-fixture");
            app.runtime_pick = RuntimePicker::new(vec![install, copy, vodka]);
            app.dest = Dest::Setup;
            app.onboarding_forced = true;
            app.setup_skipped = false;
            app.sst = ready_sst();
            app.sst.first_run = true;
            app.sst.benchmark_copy.status = CopyStatus::Missing;
            app.sst.benchmark_copy.path = None;
            app.sst.benchmark_copy.reason = "No benchmark copy has been made yet.".into();
            app.sst.tools.status = ToolsStatus::Missing;
            app.sst.tools.verified = false;
            app.sst.tools.reason = "The benchmark tools have not been added yet.".into();
            app.pm_answer = Some(spawn::WizAnswer { ok: false, code: "PRESENTMON_MISSING".into(), text: "PresentMon (the frame-time recorder) is not in place.".into(), lines: vec![] });
            frame(app, 1120, 1400);
            // Plain install: make the copy; not ready to start yet.
            assert!(has_text(app, "Make the benchmark copy"));
            assert!(has_text(app, "Takes a few minutes."), "copy hint belongs to the copy action");
            assert!(hit_named(app, "onb-copy").is_some());
            assert!(has_text(app, "To do"));
            assert!(hit_named(app, "onb-start").is_none(), "start disabled while setup is incomplete");
            assert!(has_text(app, "Still needed"));
            assert!(hit_named(app, "onb-install").is_some());
            // Existing benchmark copy: ready + Use this copy.
            assert!(tap_named(app, "onb-pick-1", 1120, 1400));
            assert_eq!(app.runtime_pick.selected, 1);
            frame(app, 1120, 1400);
            assert!(has_text(app, "Ready"));
            assert!(has_text(app, "already a benchmark copy"));
            assert!(hit_named(app, "onb-copy").is_some());
            assert!(has_text_exact(app, "Use this copy"));
            assert!(!has_text(app, "Takes a few minutes."), "no copy-time hint for an existing copy");
            // Runner (VODKA): no copy needed, never an error.
            assert!(tap_named(app, "onb-pick-2", 1120, 1400));
            frame(app, 1120, 1400);
            assert!(has_text(app, "Not needed"));
            assert!(has_text(app, "starts the game itself, so no copy is needed"));
            assert!(hit_named(app, "onb-copy").is_none(), "VODKA needs no copy action");
            assert!(!has_text(app, "cannot be copied"));
            // Tools statuses.
            app.sst.tools.status = ToolsStatus::Tampered;
            app.sst.tools.verified = false;
            app.sst.tools.reason = "A benchmark tool file does not match its setup record or pin; add the tools again.".into();
            app.pm_answer = Some(spawn::WizAnswer { ok: false, code: "PRESENTMON_WRONG".into(), text: "The PresentMon file is not the pinned version, so it will not be used.".into(), lines: vec![] });
            frame(app, 1120, 1400);
            // small item 3: one state chip for the step (the tools' "Changed"); the PresentMon
            // problem is said on its own line below.
            assert!(has_text(app, "Changed"));
            assert!(!has_text(app, "Wrong file"), "one state per step");
            assert!(has_text(app, "not the pinned version"));
            // Everything verified: start becomes enabled.
            app.sst.tools.status = ToolsStatus::Installed;
            app.sst.tools.verified = true;
            app.sst.tools.reason = "The benchmark tools are installed and match their pins.".into();
            app.pm_answer = Some(spawn::WizAnswer { ok: true, code: String::new(), text: "PresentMon is in place.".into(), lines: vec![] });
            frame(app, 1120, 1400);
            assert!(has_text(app, "Installed and verified."));
            assert!(hit_named(app, "onb-install").is_none());
            assert!(hit_named(app, "onb-start").is_some(), "runner + tools + PresentMon ready");
            assert!(tap_named(app, "onb-start", 1120, 1400));
            assert_eq!(app.dest, Dest::Benchmark);
            assert!(app.setup_skipped);
        });
    }

    #[test]
    fn onboarding_skip_goes_to_benchmark_and_bench_copy_copy_action_is_adopt() {
        with_app(|app| {
            let copy = rt_info("larpcity", "larp-amd", &copy_exe(app), "direct", "supported");
            app.runtime_pick = RuntimePicker::new(vec![copy]);
            app.dest = Dest::Setup;
            app.onboarding_forced = true;
            app.setup_skipped = false;
            app.sst.first_run = true;
            frame(app, 1120, 1300);
            assert!(tap_named(app, "onb-skip", 1120, 1300));
            assert_eq!(app.dest, Dest::Benchmark);
            assert!(app.setup_skipped && !app.onboarding_forced);
        });
    }

    /// R31: a valid ASAV play-save header for the launcher's save folder tests.
    fn save_header(t: u64, pct: f32) -> Vec<u8> {
        fn joaat(data: &[u8]) -> u32 {
            let mut h = 0x4BF6_72EDu32;
            for &b in data {
                h = h.wrapping_add(b as i8 as i32 as u32);
                h = h.wrapping_add(h << 10);
                h ^= h >> 6;
            }
            h = h.wrapping_add(h << 3);
            h ^= h >> 11;
            h.wrapping_add(h << 15)
        }
        let mut h = vec![0u8; 0x170];
        h[..4].copy_from_slice(b"ASAV");
        h[4..8].copy_from_slice(&2u32.to_le_bytes());
        h[8..12].copy_from_slice(&1u32.to_le_bytes());
        h[0x20..0x28].copy_from_slice(&t.to_le_bytes());
        h[0x158..0x15C].copy_from_slice(&pct.to_le_bytes());
        let ck = joaat(&h);
        h[0x160..0x164].copy_from_slice(&ck.to_le_bytes());
        h
    }

    /// R31: the start screen shows the save warning/banner with the bucket and
    /// the shared tutorial message; done saves show no warning; NotDone also
    /// blocks Start through the RB5 Check again card.
    #[test]
    fn save_prerequisite_banner_and_block_follow_the_save_state() {
        use mbench_score::save::{SaveState, Tutorial};
        with_app(|app| {
            app.save_state = SaveState { bucket: Some("70-100"), tutorial: Tutorial::Done };
            assert!(app.save_gate(), "done passes the gate");
            frame(app, 1120, 1300);
            assert!(!has_text(app, "Save check"));
            assert!(has_text(app, "Save completion: 70-100 % (after the tutorial)."), "{:?}", texts(app));
            audit_sizes(app, "start save done");
            // Unknown: visible warning, but the gate stays open (fail-open).
            app.save_state = SaveState::default();
            assert!(app.save_gate(), "unknown save fails open");
            frame(app, 1120, 1300);
            assert!(has_text(app, "Save check"));
            assert!(has_text(app, "Save completion: unknown."), "{:?}", texts(app));
            assert!(has_text(app, "the run goes on anyway"));
            audit_sizes(app, "start save unknown");
            // NotDone: warning with bucket and next step.
            app.save_state = SaveState { bucket: Some("<30"), tutorial: Tutorial::NotDone };
            frame(app, 1120, 1300);
            assert!(has_text(app, "Save check"));
            assert!(has_text(app, "Save completion: <30 %."), "{:?}", texts(app));
            assert!(has_text(app, "Next step:") && has_text(app, "reach free roam"));
            audit_sizes(app, "start save not done");
            // Pressing Start blocks through the precheck (RB5 pattern: message + Check again).
            assert!(!app.save_gate(), "NotDone blocks");
            frame(app, 1120, 1300);
            assert!(app.pre_block);
            assert!(has_text(app, "Finish the opening tutorial first"));
            assert!(has_text(app, "Check again"));
            assert!(hit_named(app, "start-check-again").is_some());
            audit_sizes(app, "start save blocked");
        });
    }

    /// R31: the App's own save gate reads the selected copy's saves; a NotDone
    /// save blocks with zero launches (RB5 Check again card) and clears once
    /// the save is past the tutorial.
    #[test]
    fn start_gate_blocks_an_opening_tutorial_save_and_clears_after_the_tutorial() {
        use mbench_score::save::Tutorial;
        with_app(|app| {
            let tmp = mbench_testkit::temp();
            mbench_testkit::put(tmp.path(), r"data\7952987A\saves\slot~a\v1\0", save_header(5, 0.2));
            app.sst.benchmark_copy.path = Some(tmp.path().to_path_buf());
            app.refresh_save();
            assert_eq!((app.save_state.bucket, app.save_state.tutorial), (Some("<30"), Tutorial::NotDone));
            assert!(!app.save_gate(), "NotDone blocks the start");
            assert!(app.pre_block && app.run.is_none());
            assert!(app.message.contains("tutorial") && app.message.contains("Check again"), "{}", app.message);
            frame(app, 1120, 1300);
            assert!(hit_named(app, "start-check-again").is_some());
            // The tutorial is finished and saved: a fresh read passes the gate and updates the banner.
            mbench_testkit::put(tmp.path(), r"data\7952987A\saves\slot~a\v2\0", save_header(9, 12.0));
            app.refresh_save();
            assert_eq!((app.save_state.bucket, app.save_state.tutorial), (Some("<30"), Tutorial::Done));
            assert!(app.save_gate(), "a post-tutorial save passes the gate");
            app.message.clear();
            app.pre_block = false;
            frame(app, 1120, 1300);
            assert!(!has_text(app, "Save check"));
            assert!(has_text(app, "Save completion: <30 % (after the tutorial)."), "{:?}", texts(app));
        });
    }

    #[test]
    fn rb5_precheck_block_names_the_process_and_offers_check_again() {
        with_app(|app| {
            app.note_block(precheck::Blocker { refusal: precheck::Refusal::CargoRunning, proc: Some(precheck::Proc::named("cargo.exe", 4242)) });
            frame(app, 1120, 1300);
            assert!(app.pre_block);
            assert!(has_text(app, "cargo.exe"), "{:?}", texts(app));
            assert!(has_text(app, "4242"));
            assert!(has_text(app, "Check again"));
            assert!(has_text(app, "Run anyway"), "cargo block offers the Run anyway override");
            assert!(hit_named(app, "start-check-again").is_some());
            assert!(hit_named(app, "start-cargo-anyway").is_some());
            assert!(tap_named(app, "start-check-again", 1120, 1300));
            assert!(!app.message.contains("cargo.exe"), "Check again re-runs the check instead of keeping the old block");
            assert!(!app.pre_block);
            // The preflight worker would finish on its own; clear the busy state
            // the test harness does not tick through.
            app.pre_busy = false;
            // Another launcher: Start is disabled with a plain reason; the lock
            // is re-tried on the next frame and Start works again once it is free.
            app.message.clear();
            app._mutex = None;
            frame(app, 1120, 1300);
            assert!(app._mutex.is_some(), "the lock is re-acquired when it is free");
            assert!(hit_named(app, "start-run").is_some(), "Start enabled once the lock is free again");
            // While another thread holds the lock, Start is disabled with the plain reason.
            let name = app.launcher_lock_name.clone();
            app._mutex = None;
            let (got_tx, got_rx) = std::sync::mpsc::channel::<()>();
            let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
            let holder = std::thread::spawn(move || {
                let lock = mbench_sweep::spawn::acquire(&name).expect("holder acquires the test lock");
                let _ = got_tx.send(());
                let _ = go_rx.recv();
                drop(lock);
            });
            got_rx.recv().expect("holder signaled");
            frame(app, 1120, 1300);
            assert!(app._mutex.is_none());
            assert!(hit_named(app, "start-run").is_none(), "Start disabled when another launcher holds the lock");
            assert!(has_text(app, "Another launcher is already open."));
            let _ = go_tx.send(());
            holder.join().expect("holder exits");
        });
    }

    #[test]
    fn running_view_shows_stage_scene_list_and_stop_state() {
        with_app(|app| {
            let stub = std::path::Path::new(r"C:\Windows\System32\ping.exe");
            let run = spawn::test_spawn(stub, &["-n", "2", "127.0.0.1"], Pack::V01Full).unwrap();
            let p = crate::parse::progress_line("[4:12] launch 1/1 scene 4/5 Measuring 70% | stall 5 ms (scene 4)", &crate::parse::Sensitive::default()).unwrap();
            run.shared.lock().unwrap().progress = Some(p.clone());
            app.view = Some(view::derive(Some(&p), Pack::V01Full, 252, 12_000));
            app.chain = vec![Pack::V01Full];
            app.chain_i = 0;
            app.run = Some(run);
            app.dest = Dest::Benchmark;
            frame(app, 1120, 1000);
            let all = texts(app).join("\n");
            assert!(all.contains("Benchmark running"), "{all}");
            assert!(all.contains("Measuring scene 4 of 5: Road"), "{all}");
            assert!(all.contains("Elapsed") && all.contains("4:12"));
            assert!(all.contains("Done") && all.contains("Waiting") && all.contains("Measuring"));
            assert!(all.contains("50%"), "scene percent of the active scene");
            assert!(all.contains("A slim strip over the game shows fps, the 1% low, the scene and percent."));
            assert!(hit_named(app, "run-stop-scene").is_some());
            app.stop_asked = true;
            frame(app, 1120, 1000);
            assert!(has_text(app, "Stopping after this scene..."));
            assert!(hit_named(app, "run-stop-scene").is_none(), "stop button disabled once asked");
            app.run = None;
            app.view = None;
        });
    }

    #[test]
    fn results_summary_valid_and_actions() {
        with_app(|app| {
            let tmp = mbench_testkit::temp();
            let dir = tmp.path().to_path_buf();
            app.shown = Some(shown_of("Quick check", "2026-12-15 10:33", valid_report(43.6), Some(dir)));
            app.results_tab = ResultsTab::Summary;
            app.dest = Dest::Results;
            frame(app, 1120, 1200);
            let all = texts(app).join("\n");
            assert!(all.contains("Valid run"), "{all}");
            assert!(all.contains("Rendered frames per second"));
            assert!(all.contains("Real game frames, without frame generation."));
            assert!(all.contains("Test GPU 9000") && all.contains("32.0.1"));
            assert!(all.contains("Since your last run"));
            assert!(all.contains("No earlier comparable run."));
            assert!(all.contains("1% low") && all.contains("34.8 fps"));
            // The scene picture cards live on the Details tab.
            assert!(!all.contains("Close explosions"), "{all}");
            let det = details_texts(app, 1120, 1200);
            assert!(det.contains("Flight 1") && det.contains("Drive") && det.contains("Close explosions"), "{det}");
            assert!(det.contains("1% low 47.9"), "{det}");
            assert!(hit_named(app, "res-primary").is_some());
            assert!(hit_named(app, "res-share").is_some());
            assert!(hit_named(app, "res-copy").is_some());
            assert!(hit_named(app, "res-open-folder").is_some());
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            // Share modal opens and closes.
            assert!(tap_named(app, "res-share", 1120, 1200));
            assert!(app.share_open);
            frame(app, 1120, 1200);
            let modal = texts(app).join("\n");
            assert!(modal.contains("Share a result"), "{modal}");
            assert!(modal.contains("Save share file"));
            assert!(modal.contains("Sharing: "), "{modal}");
            assert!(hit_named(app, "share-export").is_some());
            // After a save the modal shows the full path the user chose and the three follow-up buttons.
            app.saved_path = Some(PathBuf::from(r"C:\Users\x\Downloads\MedusaBench-2026-12-19-1431-Standard.lbshare"));
            frame(app, 1120, 1200);
            let modal = texts(app).join("\n");
            assert!(modal.contains(r"\MedusaBench-2026-12-19-1431-Standard.lbshare"), "{modal}");
            assert!(modal.contains("paste the path into the file name box"), "{modal}");
            for id in ["share-copy-path", "share-open-folder", "share-open-upload"] {
                assert!(hit_named(app, id).is_some(), "{id}");
            }
            assert!(violations(app).is_empty(), "share modal violations: {:?}", violations(app));
            app.saved_path = None;
            assert!(violations(app).is_empty(), "share modal violations: {:?}", violations(app));
            assert!(tap_named(app, "share-close", 1120, 1200));
            assert!(!app.share_open);
            frame(app, 1120, 1200);
            // Open details goes to the Details tab with the per-scene charts.
            assert!(tap_named(app, "res-primary", 1120, 1200));
            assert_eq!(app.results_tab, ResultsTab::Details);
            frame(app, 1120, 1200);
            assert!(has_text(app, "Frames per second by scene"));
            assert!(has_text(app, "Frame time over the run"));
            assert!(has_text(app, "Hardware and settings"));
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    #[test]
    fn new_metrics_show_on_summary_and_details_and_old_reports_stay_clean() {
        use mbench_score::metrics::{LightDelta, MotionMeta, VramHeadroom};
        use mbench_score::still::StillStats;
        with_app(|app| {
            // Old report: neither the Summary card nor the Details card appears.
            app.shown = Some(shown_of("Old check", "2026-12-15 10:33", valid_report(43.6), None));
            app.dest = Dest::Results;
            app.results_tab = ResultsTab::Summary;
            frame(app, 1120, 1200);
            let old_summary = texts(app).join("\n");
            assert!(!old_summary.contains("Run metrics"), "{old_summary}");
            app.results_tab = ResultsTab::Details;
            frame(app, 1120, 1200);
            let old_details = texts(app).join("\n");
            assert!(!old_details.contains("Detailed metrics"), "{old_details}");
            assert!(!old_details.contains("Frame times:"), "{old_details}");

            let mut r = valid_report(43.6);
            {
                let s = &mut r.scenes[0];
                s.p50_ms = Some(12.34);
                s.p90_ms = Some(18.44);
                s.p95_ms = Some(21.04);
                s.p999_ms = Some(40.24);
                s.min_frame_fps = Some(21.3);
                s.pct_gt_33ms = Some(2.1);
                s.pct_gt_50ms = Some(0.4);
                s.low_1s_fps = Some(28.4);
                s.still = Some(StillStats { mean_luma: 42.26, frac_lt8: 0.125, frac_gt250: 0.008, frac_saturated_bright: 0.031, frame_gen_on: Some(true) });
                s.motion = Some(MotionMeta { yaw_span_deg: 180.0, angular_rate_mean_deg_s: 12.3, angular_rate_max_deg_s: 45.0, translation_mean_mps: 3.2, translation_max_mps: 8.9, fov_min_deg: 75.0, fov_max_deg: 110.0, path_s: 30.0, window_s: 30 });
                s.warnings = vec!["NIGHT_BLIND".into(), "CROWD_HIGH".into()];
                s.vram_headroom = Some(VramHeadroom { peak_used_mb: 12400, min_budget_mb: 16384, peak_pct: 88.5, over_90_pct: 17.3, above_90_s: 5.2, total_s: 30.0, drops: 1, samples: 120 });
                s.frame_gen_ratio = Some(1.42);
            }
            r.scenes[1].warnings = vec!["CROWD_IN_BAND".into()];
            r.frame_gen_ratio = Some(1.42);
            r.vram_headroom = Some(VramHeadroom { peak_used_mb: 10000, min_budget_mb: 16384, peak_pct: 61.0, over_90_pct: 0.0, above_90_s: 0.0, total_s: 60.0, drops: 0, samples: 200 });
            r.light_deltas = vec![LightDelta { pair: "abcd1234".into(), night_scene: 1, day_scene: 0, night_mean_luma: 18.0, day_mean_luma: 42.3, mean_luma_ratio: 0.426, bright_pixel_delta: -0.0123 }];
            app.shown = Some(shown_of("New check", "2026-12-15 10:33", r, None));
            app.results_tab = ResultsTab::Summary;
            frame(app, 1120, 1400);
            let sum = texts(app).join("\n");
            assert!(sum.contains("Run metrics"), "{sum}");
            assert!(sum.contains("Scene 1 (Flight 1): NIGHT_BLIND, CROWD_HIGH"), "{sum}");
            assert!(sum.contains("Scene 2 (Flight 2): CROWD_IN_BAND"), "{sum}");
            assert!(sum.contains("VRAM headroom: peak 61.0 % of budget, 0.0 % of time above 90 % (0.0 s), budget drops 0"), "{sum}");
            assert!(sum.contains("Frame generation ratio (displayed / rendered): 1.42x"), "{sum}");
            assert!(sum.contains("Day/night pair abcd1234: night scene 2 luma 18.0 vs day scene 1 luma 42.3"), "{sum}");
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            audit_sizes(app, "results summary new metrics");
            app.results_tab = ResultsTab::Details;
            frame(app, 1120, 1600);
            let det = texts(app).join("\n");
            assert!(det.contains("Detailed metrics"), "{det}");
            for want in [
                "Scene 1 (Flight 1)",
                "Frame times: p50 12.34 ms, p90 18.44 ms, p95 21.04 ms, p99.9 40.24 ms, min frame 21.3 fps, over 33 ms 2.1 %, over 50 ms 0.4 %, worst 1 s 28.4 fps",
                "Still luma: mean 42.3, dark <8 12.5 %, bright >250 0.8 %, saturated-bright 3.1 %, frame generation tag on",
                "Camera motion: yaw span 180.0 deg, angular rate 12.30 deg/s mean, 45.00 deg/s max, translation 3.20 m/s mean, 8.90 m/s max, FOV 75.0-110.0 deg, path 30.0 s in a 30 s measured stretch",
                "VRAM headroom: peak 88.5 % of budget (12400 of 16384 MB), 5.2 s above 90 % (17.3 % of 30.0 s), budget drops 1",
                "Frame generation ratio (displayed / rendered): 1.42x",
                "Warnings: NIGHT_BLIND (night still is nearly black), CROWD_HIGH (crowd is above the expected band)",
                "Across the run",
                "Day/night pair abcd1234",
                "VRAM headroom across the run: peak 61.0 % of budget",
            ] {
                assert!(det.contains(want), "missing {want:?} in:\n{det}");
            }
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            audit_sizes(app, "results details new metrics");
        });
    }

    #[test]
    fn results_summary_ended_early_shows_why_card_not_reached_scenes_and_open_logs() {
        with_app(|app| {
            let mut r = valid_report(33.8);
            r.scenes.truncate(2);
            r.expected_scenes = 5;
            r.missing_scenes = vec![2, 3, 4];
            r.crash = Some(crash_record());
            r.gpu_source = report::GpuSource::Unknown;
            r.gpu = None;
            r.setup.clear();
            r.warnings = vec!["weather could not be verified in two scenes. This note is deliberately long so that it has to wrap onto more than one line inside the warning card instead of being cut off at the edge of the panel.".into()];
            let mut s = shown_of("Full benchmark", "2026-12-15 09:05", r, None);
            s.status = Some(HistoryStatus::EndedEarly);
            s.status_text = "Ended early: Graphics device removed".into();
            app.shown = Some(s);
            app.dest = Dest::Results;
            app.results_tab = ResultsTab::Summary;
            frame(app, 1120, 1300);
            let all = texts(app).join("\n");
            assert!(all.contains("The run ended early: Graphics device removed"), "{all}");
            assert!(all.contains("Why it ended"));
            assert!(all.contains("Graphics device removed"));
            assert!(all.contains("Open logs"));
            assert!(!all.contains("Valid run"));
            // The summary shows the note as one line; Details has it in full and the muted scene cards.
            assert!(app.last_frame.borrow().texts.iter().any(|t| t.text.contains("deliberately long") && !t.wrap));
            app.results_tab = ResultsTab::Details;
            frame(app, 1120, 1300);
            assert_eq!(texts(app).iter().filter(|t| t.as_str() == "not reached").count(), 3, "three unmeasured scenes are muted placeholders");
            let w = app.last_frame.borrow().texts.iter().find(|t| t.text.contains("deliberately long")).cloned().expect("warning text");
            assert!(w.wrap && !w.ellipsis);
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            app.results_tab = ResultsTab::Summary;
            frame(app, 1120, 1300);
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            assert!(hit_named(app, "res-primary").is_some());
            assert!(hit_named(app, "res-share").is_none(), "Share needs a folder");
            assert!(tap_named(app, "res-primary", 1120, 1300));
            assert_eq!((app.dest, app.system_tab), (Dest::System, SystemTab::Logs));
            frame(app, 1120, 1300);
            assert!(has_text(app, "Copy diagnostics"));
            assert!(has_text(app, "Why it ended"));
            assert!(has_text(app, "Graphics device removed"));
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    #[test]
    fn results_summary_partial_state_and_chained_parts() {
        with_app(|app| {
            let mut r = valid_report(40.0);
            r.scenes.truncate(2);
            r.partial = true;
            r.expected_scenes = 3;
            r.missing_scenes = vec![2];
            let mut s = shown_of("Quick check", "2026-12-15 11:00", r, None);
            s.status = Some(HistoryStatus::Partial);
            s.status_text = "Partial: scene 3 not reached".into();
            app.shown = Some(s);
            app.dest = Dest::Results;
            frame(app, 1120, 1200);
            let all = texts(app).join("\n");
            assert!(all.contains("Partial result: scene 3 not reached"), "{all}");
            assert!(!all.contains("run ended early"));
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            // Chained one-launch parts: one tab per test.
            let mut r1 = valid_report(43.6);
            r1.pack_id = "v02".into();
            let mut r2 = valid_report(45.1);
            r2.pack_id = "v02-drive".into();
            r2.scenes = vec![scene_row(0, "drive", 45.1, Some(35.0), Some(0.1))];
            r2.expected_scenes = 1;
            let mut r3 = valid_report(36.7);
            r3.pack_id = "v02-combat".into();
            r3.scenes = vec![scene_row(0, "combat", 36.7, Some(27.4), Some(0.6))];
            r3.expected_scenes = 1;
            let a = shown_of("v0.2 Flights", "2026-12-15 10:00", r1, None);
            let b = shown_of("v0.2 Driving", "2026-12-15 10:00", r2, None);
            let c = shown_of("v0.2 Explosions", "2026-12-15 10:00", r3, None);
            app.results = vec![a.clone(), b, c];
            app.shown = Some(a);
            app.sel_part = 0;
            app.dest = Dest::Results;
            app.results_tab = ResultsTab::Summary;
            frame(app, 1120, 1200);
            let all = texts(app).join("\n");
            assert!(all.contains("Flights") && all.contains("Driving") && all.contains("Explosions"), "{all}");
            assert!(hit_named(app, "result-parts").is_none(), "the part tabs are gone from the summary");
            assert!(tap_named(app, "res-part-row-1", 1120, 1200));
            assert_eq!(app.sel_part, 1);
            assert!(app.shown.as_ref().is_some_and(|s| s.test_label == "v0.2 Driving"));
            frame(app, 1120, 1200);
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    /// smallfix item 12: the combined card shows the 0.1 % low (geometric mean over
    /// every scene) and the longest frame of any part; item 7: a run without a
    /// comparability key says why on the Summary.
    #[test]
    fn smallfix_combined_card_low01_longest_and_key_reason() {
        with_app(|app| {
            let mk = |pack: &str, label: &str, scenes: &[(&str, f64, f64, f64)]| -> Shown {
                let mut r = valid_report(50.0);
                r.pack_id = pack.into();
                r.rendered_fps = Some(50.0);
                r.fps_basis = report::FpsBasis::Rendered;
                r.expected_scenes = scenes.len() as u32;
                r.missing_scenes.clear();
                r.partial = false;
                r.scenes = scenes
                    .iter()
                    .enumerate()
                    .map(|(i, (name, f, low01, longest))| {
                        let mut s = scene_row(i as u32, name, *f, Some(*f), None);
                        s.low01_fps = Some(*low01);
                        s.longest_ms = Some(*longest);
                        s
                    })
                    .collect();
                shown_of(label, "2026-12-15 10:00", r, None)
            };
            // 0.1 % lows 20 and 45 -> geometric mean 30.0; longest 61.5 ms.
            let flights = mk("v02", "v0.2 Flights", &[("flight-hwy", 40.0, 20.0, 61.5)]);
            let driving = mk("v02-drive", "v0.2 Driving", &[("drive", 90.0, 45.0, 33.3)]);
            app.results = vec![flights.clone(), driving];
            app.shown = Some(flights);
            app.sel_part = 0;
            app.dest = Dest::Results;
            app.results_tab = ResultsTab::Summary;
            frame(app, 1120, 1600);
            let all = texts(app).join("\n");
            assert!(all.contains("0.1% low") && all.contains("Longest frame"), "{all}");
            assert!(texts(app).iter().any(|t| t == "30.0 fps"), "combined 0.1% low in {all}");
            assert!(all.contains("61.5"), "combined longest frame in {all}");
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            // A single run without a key: the reason on the Summary.
            let mut r = valid_report(43.6);
            r.key_na = Some("measured render config does not match the preset: not in the Fixed comparability class".into());
            app.results.clear();
            app.shown = Some(shown_of("Standard benchmark", "2026-12-15 10:33", r, None));
            frame(app, 1120, 1300);
            assert!(has_text(app, "This run has no comparability key, so it is compared with nothing: measured render config does not match the preset"), "{}", texts(app).join("\n"));
        });
    }

    #[test]
    fn results_summary_combines_all_parts_into_one_headline() {
        with_app(|app| {
            // Single part: the summary is exactly the report's own headline, no combined card.
            app.shown = Some(shown_of("Standard benchmark", "2026-12-15 10:33", valid_report(43.6), None));
            app.dest = Dest::Results;
            frame(app, 1120, 1300);
            assert!(has_text(app, "Rendered frames per second"));
            assert!(has_text(app, "43.6"));
            assert!(!has_text(app, "Combined"), "single-part summary is unchanged");
            assert!(hit_named(app, "res-part-row-0").is_none());

            let mk = |pack: &str, label: &str, fps: f64, score: f64, scenes: &[(&str, f64, f64)]| -> Shown {
                let mut r = valid_report(fps);
                r.pack_id = pack.into();
                r.score = Some(score);
                r.overall_fps = Some(fps);
                r.rendered_fps = Some(fps);
                r.fps_basis = report::FpsBasis::Rendered;
                r.expected_scenes = scenes.len() as u32;
                r.missing_scenes.clear();
                r.partial = false;
                r.scenes = scenes.iter().enumerate().map(|(i, (name, f, low))| scene_row(i as u32, name, *f, Some(*low), None)).collect();
                shown_of(label, "2026-12-15 10:00", r, None)
            };
            // Parts whose own headlines differ from the combined value:
            // scenes 40, 90 and 60 fps -> geometric mean 60.0 fps -> score 100.0.
            let flights = mk("v02", "v0.2 Flights", 41.5, 70.1, &[("flight-hwy", 40.0, 40.0), ("flight-city-entry", 90.0, 90.0)]);
            let driving = mk("v02-drive", "v0.2 Driving", 45.1, 74.2, &[("drive", 60.0, 60.0)]);
            let explosions = mk("v02-combat", "v0.2 Explosions", 36.7, 61.2, &[("combat", 60.0, 60.0)]);
            app.results = vec![flights.clone(), driving.clone(), explosions.clone()];
            app.shown = Some(flights.clone());
            app.sel_part = 0;
            frame(app, 1120, 1500);
            let all = texts(app).join("\n");
            assert!(all.contains("Whole run: rendered frames per second over all parts"), "{all}");
            assert!(all.contains("All 3 parts combined: Flights, Driving, Explosions (4 scenes)."), "{all}");
            assert!(all.contains("Score: geometric mean across every scene, 100 = 60 fps."), "{all}");
            let lines = texts(app);
            assert!(lines.iter().any(|t| t == "60.0"), "combined fps 60.0 in {all}");
            assert!(lines.iter().any(|t| t == "100.0"), "combined score 100.0 in {all}");
            // Every part's row is visible by default, with its own numbers.
            assert!(has_text(app, "Flights") && has_text(app, "Driving") && has_text(app, "Explosions"));
            for needle in ["41.5", "45.1", "36.7", "60.0 fps"] {
                assert!(all.contains(needle), "missing {needle} in {all}");
            }
            assert!(hit_named(app, "res-part-row-0").is_some());
            assert!(hit_named(app, "res-part-row-1").is_some());
            assert!(hit_named(app, "res-part-row-2").is_some());
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            // Clicking a part row switches the detail without needing the tabs.
            assert!(tap_named(app, "res-part-row-1", 1120, 1500));
            assert_eq!(app.sel_part, 1);
            assert!(app.shown.as_ref().is_some_and(|s| s.test_label == "v0.2 Driving"));
            frame(app, 1120, 1500);
            assert!(violations(app).is_empty(), "{:?}", violations(app));

            // Meter fallback: one part without a rendered cut makes the combined value meter-based.
            let mut meter = driving.report.clone();
            meter.pack_id = "v02-drive".into();
            meter.fps_basis = report::FpsBasis::Meter;
            meter.rendered_fps = None;
            meter.scenes[0].rendered_fps = None;
            meter.overall_fps = Some(60.0);
            meter.score = Some(100.0);
            let m = shown_of("v0.2 Driving", "2026-12-15 10:00", meter, None);
            let mut flights2 = flights.clone();
            flights2.report.scenes[0].rendered_fps = Some(999.0); // meter fallback must use fps_median (40.0)
            app.results = vec![flights2, m];
            app.shown = Some(app.results[0].clone());
            app.sel_part = 0;
            frame(app, 1120, 1500);
            let all = texts(app).join("\n");
            assert!(all.contains("Whole run: frames per second over all parts (game meter)"), "{all}");
            assert!(all.contains("All 2 parts combined: Flights, Driving (3 scenes)."), "{all}");
            let lines = texts(app);
            assert!(lines.iter().any(|x| x == "60.0"), "meter combined fps 60.0 in {all}");
            assert!(lines.iter().any(|x| x == "100.0"), "meter combined score 100.0 in {all}");
            assert!(!all.contains("999.0"), "render value ignored on the meter path: {all}");
            // Partial multi-part note.
            app.results[1].report.partial = true;
            app.results[1].report.missing_scenes = vec![1];
            frame(app, 1120, 1500);
            assert!(has_text(app, "Only the scenes measured so far are included."));
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    #[test]
    fn results_combined_guard_flags_mismatched_parts_and_personal() {
        let mk = |pack: &str, label: &str, fps: f64, score: f64, scenes: &[(&str, f64)]| -> Shown {
            let mut r = valid_report(fps);
            r.pack_id = pack.into();
            r.score = Some(score);
            r.overall_fps = Some(fps);
            r.rendered_fps = Some(fps);
            r.scenes = scenes.iter().enumerate().map(|(i, (name, f))| scene_row(i as u32, name, *f, Some(*f), None)).collect();
            r.expected_scenes = scenes.len() as u32;
            r.missing_scenes.clear();
            r.partial = false;
            shown_of(label, "2026-12-15 10:00", r, None)
        };
        // Direct combine guard: differing comparability key, preset, quick flag
        // or score basis withholds the pooled numbers and records clear reasons.
        let mut a = valid_report(40.0);
        a.comparability = Some("key-one".into());
        a.preset = Some("preset-one".into());
        a.preset_text = "Preset one".into();
        let mut b = valid_report(60.0);
        b.comparability = Some("key-two".into());
        b.preset = Some("preset-two".into());
        b.preset_text = "Preset two".into();
        let c = super::views_results::combine_reports(&[&a, &b]);
        assert_eq!(c.parts, 2);
        assert_eq!((c.fps, c.score, c.low1, c.p99), (None, None, None, None), "pooled numbers withheld");
        assert!(c.issues.iter().any(|s| s.contains("comparability keys")), "{:?}", c.issues);
        assert!(c.issues.iter().any(|s| s.contains("settings presets")), "{:?}", c.issues);
        let mut q = valid_report(40.0);
        q.quick = true;
        let c = super::views_results::combine_reports(&[&q, &valid_report(60.0)]);
        assert!(c.issues.iter().any(|s| s.contains("shortened and full-length")), "{:?}", c.issues);
        assert!(c.score.is_none());
        let mut sb = valid_report(60.0);
        sb.score_basis = "rendered";
        let c = super::views_results::combine_reports(&[&valid_report(40.0), &sb]);
        assert!(c.issues.iter().any(|s| s.contains("score bases")), "{:?}", c.issues);
        assert!(c.score.is_none());
        // Personal handling: all personal keeps its pooled score and note; a mix
        // of personal and fixed-preset parts withholds the pooled numbers.
        let mut p1 = valid_report(40.0);
        p1.personal = true;
        let mut p2 = valid_report(60.0);
        p2.personal = true;
        let c = super::views_results::combine_reports(&[&p1, &p2]);
        assert!(c.personal && c.issues.is_empty() && c.score.is_some());
        let c = super::views_results::combine_reports(&[&p1, &valid_report(60.0)]);
        assert!(c.personal && !c.issues.is_empty() && c.score.is_none());
        assert!(c.issues.iter().any(|s| s.contains("My settings")), "{:?}", c.issues);
        // Review fix 4: the key rule is mbench_score::parts_key_mismatch, shared with the CLI.
        let mut k1 = valid_report(40.0);
        k1.comparability = Some("key-one".into());
        let k1b = k1.clone();
        let c = super::views_results::combine_reports(&[&k1, &k1b]);
        assert!(c.issues.is_empty() && c.score.is_some(), "equal keys: {:?}", c.issues);
        let mut nk = valid_report(60.0);
        nk.comparability = None;
        nk.key_na = Some("no render config".into());
        let c = super::views_results::combine_reports(&[&k1, &nk]);
        assert!(c.score.is_none() && c.issues.iter().any(|s| s == "a part has no comparability key"), "{:?}", c.issues);
        let c = super::views_results::combine_reports(&[&nk, &nk.clone()]);
        assert!(c.issues.is_empty() && c.score.is_some(), "no key on any part, same reason: {:?}", c.issues);
        let mut nk2 = nk.clone();
        nk2.key_na = Some("another reason".into());
        let c = super::views_results::combine_reports(&[&nk, &nk2]);
        assert!(c.score.is_none() && c.issues.iter().any(|s| s.contains("different reasons")), "{:?}", c.issues);

        // The Combined card renders the guard note, keeps the per-part rows and
        // does not present a pooled score.
        with_app(|app| {
            let mut flights = mk("v02", "v0.2 Flights", 41.5, 72.4, &[("flight-hwy", 40.0)]);
            let mut driving = mk("v02-drive", "v0.2 Driving", 45.1, 61.2, &[("drive", 60.0)]);
            flights.report.comparability = Some("key-one".into());
            flights.report.preset = Some("preset-one".into());
            flights.report.preset_text = "Preset one".into();
            driving.report.comparability = Some("key-two".into());
            driving.report.preset = Some("preset-two".into());
            driving.report.preset_text = "Preset two".into();
            app.results = vec![flights.clone(), driving.clone()];
            app.shown = Some(flights);
            app.sel_part = 0;
            app.dest = Dest::Results;
            frame(app, 1120, 1500);
            let all = texts(app).join("\n");
            assert!(all.contains("Whole run: parts are not directly comparable"), "{all}");
            assert!(all.contains("different settings presets were used"), "{all}");
            assert!(all.contains("different comparability keys"), "{all}");
            assert!(all.contains("so the combined score is not shown"), "{all}");
            assert!(!all.contains("Score: geometric mean across every scene"), "{all}");
            assert!(!all.contains("All 2 parts combined"), "{all}");
            assert!(all.contains("72.4") && all.contains("61.2"), "per-part numbers stay visible: {all}");
            assert!(hit_named(app, "res-part-row-0").is_some() && hit_named(app, "res-part-row-1").is_some());
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    #[test]
    fn history_session_missing_declared_part_stays_partial_in_combined_card() {
        use mbench_testkit as tk;
        let t = tk::temp();
        let ms = 1_797_090_671_112u64;
        let base = "2026-12-12/director-1797090671112";
        let session = r#"{
          "schema": "mbench-session/1",
          "parts": [
            {"folder": "director-1797090671112-p1", "pack_id": "v02", "first_scene": 0, "scenes": 2},
            {"folder": "director-1797090671112-p2", "pack_id": "v02-drive", "first_scene": 2, "scenes": 1},
            {"folder": "director-1797090671112-p3", "pack_id": "v02-combat", "first_scene": 3, "scenes": 1}
          ]
        }"#;
        tk::put(t.path(), &format!("{base}/session.json"), session);
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../mbench-score/tests/fixtures/director-1797090671112");
        // Only parts 1 and 2 exist; declared part 3 is missing.
        for (i, pack) in ["v02", "v02-drive"].into_iter().enumerate() {
            let rel = format!("{base}-p{}", i + 1);
            for (from, to) in [("director.txt", "vh/lbench-director.log"), ("vicehook.txt", "vh/ViceHook.log"), ("meter.txt", "logs/play.log")] {
                let b = std::fs::read(src.join(from)).unwrap();
                tk::put(t.path(), &format!("{rel}/{to}"), b);
            }
            let rec = mbench_score::record::PackRunRecord::new(pack, &"a".repeat(64), ms, Some(0));
            tk::put(t.path(), &format!("{rel}/pack-run.json"), rec.to_json().as_bytes());
        }
        let entries = crate::history::list_entries(t.path());
        assert_eq!(entries.len(), 1);
        let e = &entries[0];
        assert!(e.chained);
        assert_eq!(e.declared_parts, vec!["v02".to_string(), "v02-drive".to_string(), "v02-combat".to_string()]);
        assert_eq!(e.parts.len(), 2);
        assert_eq!(e.status, HistoryStatus::Partial);
        assert_eq!(e.status_text, "2 of 3 parts measured");
        let entries_clone = entries.clone();
        with_app(|app| {
            app.entries = entries_clone;
            app.open_entry(0, 0);
            assert!(app.loading);
            // Feed the two present parts deterministically instead of waiting on the worker.
            app.load_slot = Arc::new(Mutex::new(Vec::new()));
            let mut r1 = valid_report(43.6);
            r1.pack_id = "v02".into();
            let mut r2 = valid_report(45.1);
            r2.pack_id = "v02-drive".into();
            let gen = app.view_gen;
            let key = app.parts_plan.first().map(|p| p.dir.clone()).unwrap_or_default();
            app.load_slot.lock().unwrap().push(LoadAnswer { tag: Tag::Parts, gen, key, reps: vec![Some(r1), Some(r2)] });
            app.collect();
            assert!(!app.loading);
            assert_eq!(app.results.len(), 2);
            assert_eq!(app.session_scope.missing, vec!["v02-combat".to_string()]);
            assert!(app.session_scope.partial());
            frame(app, 1120, 1500);
            let all = texts(app).join("\n");
            assert!(all.contains("Partial: 2 of 3 parts combined"), "{all}");
            assert!(all.contains("Not measured: Explosions"), "{all}");
            assert!(all.contains("Only the parts and scenes measured so far are included."), "{all}");
            assert!(all.contains("Explosions (not measured)"), "{all}");
            assert!(!all.contains("All 2 parts combined"), "must not claim all present parts were all declared: {all}");
            assert!(!all.contains("All 3 parts combined"), "{all}");
            assert!(!all.contains("Valid run"), "the verdict must not claim the session is valid: {all}");
            assert!(all.contains("Partial run: ") && all.contains("Explosions not run"), "{all}");
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    /// small item 2: a multi-part run's Results header names the test the user started,
    /// not the first part; a single run keeps its own label.
    #[test]
    fn results_header_names_the_test_not_the_first_part() {
        with_app(|app| {
            let (d1, d2) = (PathBuf::from("C:/fx/run-p1"), PathBuf::from("C:/fx/run-p2"));
            app.shown = Some(Shown::new("Standard benchmark".into(), "2026-12-19 14:31".into(), Some(d1.clone())));
            app.parts_plan = vec![
                PartPlan { test_label: "Flights".into(), when: "2026-12-19 14:31".into(), dir: d1.clone(), prev_label: None, status: None, status_text: String::new() },
                PartPlan { test_label: "Driving".into(), when: "2026-12-19 14:31".into(), dir: d2, prev_label: None, status: None, status_text: String::new() },
            ];
            app.dest = Dest::Results;
            app.results_tab = ResultsTab::Summary;
            app.loading = true;
            app.load_slot = Arc::new(Mutex::new(Vec::new()));
            let mut r1 = valid_report(43.6);
            r1.check_scenes = 1;
            let gen = app.view_gen;
            app.load_slot.lock().unwrap().push(LoadAnswer { tag: Tag::Parts, gen, key: d1, reps: vec![Some(r1), Some(valid_report(45.1))] });
            app.collect();
            assert_eq!(app.results.len(), 2);
            frame(app, 1120, 1500);
            let all = texts(app).join("\n");
            assert!(all.contains("Standard benchmark - 2026-12-19 14:31"), "{all}");
            // small item 4: the banner counts the unscored check scene apart.
            assert!(all.contains(" and 1 check scene measured."), "{all}");
            assert!(!all.contains("Flights - 2026-12-19"), "{all}");
            // A single run keeps its own label.
            app.shown = Some(Shown::new("Flights".into(), "2026-12-19 15:00".into(), None));
            app.results.clear();
            frame(app, 1120, 1500);
            let all = texts(app).join("\n");
            assert!(all.contains("Flights - 2026-12-19 15:00"), "{all}");
        });
    }

    #[test]
    fn results_since_last_run_uses_only_comparable_runs_and_recorded_hardware() {
        with_app(|app| {
            let cur = valid_report(43.6);
            let mut old = valid_report(41.5);
            old.setup = cur.setup.clone();
            let cmp = compare::compare_detailed(&cur, &old);
            assert!(compare::comparable(&cur, &old));
            let mut s = shown_of("Quick check", "2026-12-15 10:33", cur.clone(), None);
            s.cmp = Some(cmp.clone());
            s.prev_when = Some("2026-12-14 20:00".into());
            app.shown = Some(s);
            app.dest = Dest::Results;
            frame(app, 1120, 1200);
            let all = texts(app).join("\n");
            let head = compare::headline_ab(&cmp, "This run", "2026-12-14 20:00");
            assert!(all.contains(&head), "missing headline {head} in {all}");
            assert!(all.contains(&compare::delta_text(cmp.overall.as_ref().unwrap())));
            assert!(all.contains("Test GPU 9000"));
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            // CurrentMachine GPU is never shown as the run's hardware.
            let mut r = valid_report(43.6);
            r.gpu_source = report::GpuSource::CurrentMachine;
            r.gpu = Some(report::GpuCard { name: "CURRENT PNG GPU".into(), vendor_id: "0x10de".into(), device_id: "0x0001".into(), driver: Some("99.99".into()) });
            r.setup.clear();
            let mut s2 = shown_of("Quick check", "2026-12-15 10:33", r, None);
            s2.cmp = Some(compare::compare_detailed(&s2.report, &old));
            app.shown = Some(s2);
            frame(app, 1120, 1200);
            let all = texts(app).join("\n");
            assert!(!all.contains("CURRENT PNG GPU"), "unrecorded hardware must not be shown: {all}");
            assert!(all.contains("not recorded in this run"));
        });
    }

    #[test]
    fn results_empty_and_loading_states_and_share_without_result() {
        with_app(|app| {
            app.dest = Dest::Results;
            app.results_tab = ResultsTab::Summary;
            app.shown = None;
            frame(app, 1120, 800);
            assert!(has_text(app, "No run selected"));
            assert!(hit_named(app, "res-empty-history").is_some());
            assert!(hit_named(app, "res-empty-start").is_some());
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            app.act(Act::OpenShare);
            app.act(Act::ShareExport);
            assert_eq!(app.share_msg, "Open a result first.");
            frame(app, 1120, 800);
            let all = texts(app).join("\n");
            assert!(all.contains("Share a result") && all.contains("Open a result first."));
            assert!(hit_named(app, "share-export").is_none(), "export disabled without a result folder");
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            assert!(tap_named(app, "share-close", 1120, 800));
            assert!(!app.share_open);
            app.loading = true;
            app.shown = Some(Shown::new("Quick check".into(), "2026-12-15 10:33".into(), None));
            frame(app, 1120, 800);
            assert!(has_text(app, "Reading the run..."));
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    #[test]
    fn setup_management_shows_status_rows_and_advanced_tools() {
        with_app(|app| {
            let tmp = mbench_testkit::temp();
            let copy_dir = tmp.path().to_path_buf();
            let a = rt_info("larpcity", "larp-amd", r"C:\LBenchTest\main\Larp\bin\larp.exe", "direct", "supported");
            let b = rt_info("larpcity", "larp-amd", &copy_exe(app), "direct", "supported");
            let v = fake_runner_for(app, "vodka", "VODKA", b"MZ-vodka-fixture");
            app.runtime_pick = RuntimePicker::new(vec![a.clone(), b.clone(), v.clone()]);
            app.runtime_pick.selected = 2;
            app.sst = ready_sst();
            app.sst.benchmark_copy.path = Some(copy_dir);
            app.sst.runtime.runtimes = vec![a.clone(), b, v.clone()];
            app.sst.runtime.default = DefaultRuntime::Valid { exe: v.exe.clone(), index: 2 };
            app.dest = Dest::Setup;
            app.setup_skipped = true;
            app.onboarding_forced = false;
            frame(app, 1120, 1400);
            let all = texts(app).join("\n");
            assert!(all.contains("Setup") && all.contains("Benchmark copy") && all.contains("ready to use."));
            assert!(all.contains("Benchmark tools") && all.contains("Frame-time recorder (PresentMon 2.6.1)"));
            assert!(all.contains("Game installs and runners"));
            assert!(all.contains("Pinned") && all.contains("Runner") && all.contains("Default"));
            assert!(hit_named(app, "setup-copy-open").is_some());
            assert!(hit_named(app, "setup-copy-remove").is_some());
            assert!(hit_named(app, "setup-tools-verify").is_some());
            assert!(hit_named(app, "setup-rt-open-0").is_some());
            assert!(hit_named(app, "setup-rt-use-1").is_some());
            assert!(hit_named(app, "setup-rt-use-2").is_none(), "active runner row is In use and disabled");
            assert!(hit_named(app, "setup-rt-use-0").is_none(), "direct install is copy material, not a run target");
            assert!(hit_named(app, "setup-manage-toggle").is_some());
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            assert!(tap_named(app, "setup-manage-toggle", 1120, 1400));
            assert!(app.manage_open);
            frame(app, 1120, 1600);
            let all = texts(app).join("\n");
            for needle in ["Use a folder I already have", "Game build of the benchmark copy", "PresentMon check", "Ready check", "Remove the benchmark copy"] {
                assert!(all.contains(needle), "missing {needle}");
            }
            for name in ["adv-wiz-pick", "adv-wiz-check", "adv-wiz-pm", "adv-wiz-ready", "adv-wiz-remove"] {
                assert!(hit_named(app, name).is_some(), "missing action {name}");
            }
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            // Stale saved default offers the benchmark copy instead (RB7).
            app.sst.runtime.default = DefaultRuntime::Stale { exe: PathBuf::from(r"D:\gone\vodka.exe") };
            frame(app, 1120, 1700);
            assert!(has_text(app, "saved default runtime is no longer available"));
            assert!(hit_named(app, "setup-use-bench-default").is_some());
            // Confirm flow for removing the copy.
            app.wiz.confirm = Some("ab12cd34".into());
            frame(app, 1120, 1700);
            assert!(has_text(app, "code ab12cd34"));
            assert!(hit_named(app, "setup-remove-go").is_some() && hit_named(app, "setup-remove-cancel").is_some());
            assert!(tap_named(app, "setup-remove-cancel", 1120, 1700));
            assert!(app.wiz.confirm.is_none());
            frame(app, 1120, 1700);
            assert!(has_text(app, "Cancelled. Nothing was deleted."));
            // Missing tools and wrong PresentMon show plain states and install actions.
            app.sst.tools.status = ToolsStatus::Tampered;
            app.sst.tools.verified = false;
            app.sst.tools.reason = "A benchmark tool file does not match its setup record or pin; add the tools again.".into();
            app.pm_answer = Some(spawn::WizAnswer { ok: false, code: "PRESENTMON_WRONG".into(), text: "The PresentMon file is not the pinned version, so it will not be used.".into(), lines: vec![] });
            frame(app, 1120, 1700);
            let all = texts(app).join("\n");
            assert!(all.contains("Changed") && all.contains("Wrong file"));
            assert!(hit_named(app, "setup-tools-install").is_some() && hit_named(app, "setup-pm-install").is_some());
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    fn audit_sizes(app: &mut App, label: &str) {
        for (w, h) in [(1120, 800), (980, 680), (1440, 900)] {
            app.ui_state.borrow_mut().audit = true;
            app.ui_state.borrow_mut().set_scroll("main", 0.0);
            let _ = app.render_to_canvas(w as u32, h as u32);
            let v = app.last_frame.borrow().violations.clone();
            assert!(v.is_empty(), "{label} at {w}x{h}: {:#?}", v);
        }
    }

    #[test]
    fn every_new_screen_and_state_has_zero_audit_violations_at_three_sizes() {
        with_app(|app| {
            let install = rt_info("larpcity", "larp-amd", r"C:\LBenchTest\main\Larp\bin\larp.exe", "direct", "supported");
            let copy = rt_info("larpcity", "larp-amd", &copy_exe(app), "direct", "supported");
            let vodka = rt_info("vodka", "VODKA", r"C:\Games\DemoGame\vodka-test\vodka.exe", "run", "untested");
            let long_name = rt_info("unknown-family", "A very long launcher name that will need trimming", r"C:\Games\Some\Long\Path\To\A\Runner\exe.exe", "direct", "untested");
            // Onboarding.
            app.dest = Dest::Setup;
            app.onboarding_forced = true;
            app.setup_skipped = false;
            app.sst = ready_sst();
            app.sst.first_run = true;
            app.sst.benchmark_copy.status = CopyStatus::Missing;
            app.sst.benchmark_copy.path = None;
            app.sst.benchmark_copy.reason = "No benchmark copy has been made yet.".into();
            app.sst.tools.status = ToolsStatus::Missing;
            app.sst.tools.verified = false;
            app.sst.tools.reason = "The benchmark tools have not been added yet.".into();
            app.pm_answer = Some(spawn::WizAnswer { ok: false, code: "PRESENTMON_MISSING".into(), text: "PresentMon (the frame-time recorder) is not in place.".into(), lines: vec![] });
            app.runtime_pick = RuntimePicker::default();
            audit_sizes(app, "onboarding empty");
            app.runtime_pick = RuntimePicker::new(vec![install.clone(), copy.clone(), vodka.clone(), long_name.clone()]);
            audit_sizes(app, "onboarding installs");
            for sel in 0..4 {
                app.runtime_pick.selected = sel;
                audit_sizes(app, &format!("onboarding selected {sel}"));
            }
            app.sst.tools.status = ToolsStatus::Tampered;
            app.sst.tools.verified = false;
            app.sst.tools.reason = "A benchmark tool file does not match its setup record or pin; add the tools again.".into();
            app.pm_answer = Some(spawn::WizAnswer { ok: false, code: "PRESENTMON_WRONG".into(), text: "The PresentMon file is not the pinned version, so it will not be used.".into(), lines: vec![] });
            audit_sizes(app, "onboarding tampered");
            app.setup_msgs[0] = Some((false, "That folder is not a plain path on a local drive.".into()));
            app.setup_msgs[1] = Some((true, "This benchmark copy is ready to use. Your own game install was not changed.".into()));
            app.setup_msgs[2] = Some((false, "The tools folder is missing ViceHook.dll or lbench-director.asi.".into()));
            audit_sizes(app, "onboarding messages");
            app.setup_msgs = [None, None, None, None];
            app.setup_scan_busy = true;
            audit_sizes(app, "onboarding scanning");
            app.setup_scan_busy = false;
            app.runtime_pick.selected = 2;
            app.sst.tools.status = ToolsStatus::Installed;
            app.sst.tools.verified = true;
            app.sst.tools.reason = "The benchmark tools are installed and match their pins.".into();
            app.pm_answer = Some(spawn::WizAnswer { ok: true, code: String::new(), text: "PresentMon is in place.".into(), lines: vec![] });
            audit_sizes(app, "onboarding runner ready");

            // Benchmark start.
            app.dest = Dest::Benchmark;
            app.setup = Setup::default();
            app.variant = Choice::Standard;
            app.fx = true;
            app.pm = true;
            app.hud = overlay::HudLevel::Strip;
            app.card = 0;
            app.offered = args::offered(&app.host.repo_root, app.fx);
            audit_sizes(app, "start default standard");
            for v in [Choice::Extended, Choice::Night, Choice::Skyline] {
                app.variant = v;
                audit_sizes(app, &format!("start {}", v.name()));
            }
            app.variant = Choice::Standard;
            app.fx = false;
            app.card = 0;
            app.offered = args::offered(&app.host.repo_root, app.fx);
            audit_sizes(app, "start standard no explosions");
            app.fx = true;
            app.offered = args::offered(&app.host.repo_root, app.fx);
            app.setup = Setup { my_settings: true, profile: profile::Profile { console: Console::SeriesS, res: profile::Res::P1440 }, upscaler: profile::Upscaler::Quality };
            audit_sizes(app, "start my settings series s");
            app.setup = Setup::default();
            // Every dropdown open, at all three sizes.
            for (idn, label) in [("setup-console", "console"), ("setup-resolution", "resolution"), ("setup-upscaler", "upscaler")] {
                app.ui_state.borrow_mut().close_select();
                app.ui_state.borrow_mut().set_scroll("main", 0.0);
                let _ = app.render_to_canvas(1120, 800);
                assert!(tap_named(app, idn, 1120, 800), "open {idn}");
                assert!(app.ui_state.borrow().open_select().is_some(), "{idn} dropdown open");
                audit_sizes(app, &format!("start {label} dropdown open"));
                app.ui_state.borrow_mut().close_select();
            }
            app.pre_warn = vec!["Other programs are working: the processor is 62 % busy and the graphics card is 41 % busy. Close them for a cleaner result.".into(), "Only 11.4 GB is free on the drive for results. A long run with recording can use several GB.".into()];
            app.pm = false;
            audit_sizes(app, "start warnings");
            app.pre_warn.clear();
            app.pm = true;
            app.error = Some("TOOL_EXIT".into());
            app.tool_tail = Some("Error: the launch tool stopped at <path> because the game did not reach the world before the time limit".into());
            audit_sizes(app, "start tool error");
            app.error = None;
            app.tool_tail = None;
            app.message = "A build (cargo) is running (cargo.exe, PID 4242). Wait for it to finish.".into();
            audit_sizes(app, "start check again");
            app.message.clear();

            // Running.
            let stub = std::path::Path::new(r"C:\Windows\System32\ping.exe");
            let run = spawn::test_spawn(stub, &["-n", "2", "127.0.0.1"], Pack::V01Full).unwrap();
            app.run = Some(run);
            app.chain = vec![Pack::V01Full];
            app.chain_i = 0;
            app.view = None;
            audit_sizes(app, "running starting");
            let p = crate::parse::progress_line("[4:12] launch 1/1 scene 4/5 Measuring 70% | stall 5 ms (scene 4)", &crate::parse::Sensitive::default()).unwrap();
            app.run.as_ref().unwrap().shared.lock().unwrap().progress = Some(p.clone());
            app.view = Some(view::derive(Some(&p), Pack::V01Full, 252, 12_000));
            audit_sizes(app, "running measuring");
            app.stop_asked = true;
            audit_sizes(app, "running stopping");
            app.run = None;
            app.view = None;
            app.stop_asked = false;

            // Results.
            app.dest = Dest::Results;
            app.results_tab = ResultsTab::Summary;
            app.shown = None;
            app.results.clear();
            audit_sizes(app, "results empty");
            app.shown = Some(shown_of("Quick check", "2026-12-15 10:33", valid_report(43.6), None));
            audit_sizes(app, "results valid");
            let mut long_warn = valid_report(43.6);
            long_warn.warnings = vec!["A very long warning that has to wrap across multiple lines inside the warning card without ever being trimmed at the right edge, because warnings must stay readable in full.".into(), "weather could not be verified".into()];
            app.shown = Some(shown_of("Quick check", "2026-12-15 10:33", long_warn, None));
            audit_sizes(app, "results long warnings");
            let mut ended = valid_report(33.8);
            ended.scenes.truncate(2);
            ended.expected_scenes = 5;
            ended.missing_scenes = vec![2, 3, 4];
            ended.crash = Some(crash_record());
            ended.warnings.clear();
            let mut es = shown_of("Full benchmark", "2026-12-15 09:05", ended, None);
            es.status = Some(HistoryStatus::EndedEarly);
            es.status_text = "Ended early: Graphics device removed".into();
            app.shown = Some(es);
            audit_sizes(app, "results ended early");
            let mut partial = valid_report(40.0);
            partial.partial = true;
            partial.expected_scenes = 3;
            partial.scenes.truncate(2);
            partial.missing_scenes = vec![2];
            partial.warnings.clear();
            let mut ps = shown_of("Quick check", "2026-12-15 11:00", partial, None);
            ps.status = Some(HistoryStatus::Partial);
            ps.status_text = "Partial: scene 3 not reached".into();
            app.shown = Some(ps);
            audit_sizes(app, "results partial");
            let cur = valid_report(43.6);
            let mut old = valid_report(41.5);
            old.setup = cur.setup.clone();
            let mut ws = shown_of("Quick check", "2026-12-15 10:33", cur.clone(), Some(app.host.repo_root.clone()));
            ws.cmp = Some(compare::compare_detailed(&cur, &old));
            ws.prev_when = Some("2026-12-14 20:00".into());
            app.shown = Some(ws);
            audit_sizes(app, "results since last run");
            let mut r2 = valid_report(45.1);
            r2.pack_id = "v02-drive".into();
            r2.scenes = vec![scene_row(0, "drive", 45.1, Some(35.0), Some(0.1))];
            r2.expected_scenes = 1;
            let a = shown_of("v0.2 Flights", "2026-12-15 10:00", valid_report(43.6), None);
            let b = shown_of("v0.2 Driving", "2026-12-15 10:00", r2, None);
            app.results = vec![a.clone(), b];
            app.shown = Some(a);
            app.sel_part = 0;
            audit_sizes(app, "results chained");
            for tab in [ResultsTab::Details, ResultsTab::History, ResultsTab::Compare, ResultsTab::Sweep] {
                app.results_tab = tab;
                audit_sizes(app, &format!("results tab {}", tab.label()));
            }
            app.results_tab = ResultsTab::Summary;
            app.share_open = true;
            app.share_msg = "Saved result.lbshare in the run's results folder. Nothing was sent anywhere.".into();
            audit_sizes(app, "results share modal");
            app.share_open = false;
            app.share_msg.clear();

            // Setup management.
            app.results.clear();
            app.shown = None;
            let tmp = mbench_testkit::temp();
            let copy_dir = tmp.path().to_path_buf();
            app.sst = ready_sst();
            app.sst.benchmark_copy.path = Some(copy_dir.clone());
            app.sst.runtime.runtimes = vec![install.clone(), copy.clone(), vodka.clone(), long_name.clone()];
            app.sst.runtime.default = DefaultRuntime::Valid { exe: install.exe.clone(), index: 0 };
            app.runtime_pick = RuntimePicker::new(app.sst.runtime.runtimes.clone());
            app.dest = Dest::Setup;
            app.setup_skipped = true;
            app.onboarding_forced = false;
            app.manage_open = false;
            app.wiz = Wiz::default();
            audit_sizes(app, "setup management ready");
            app.manage_open = true;
            app.wiz.adopt = Some(spawn::WizAnswer { ok: false, code: "UNSUPPORTED_BUILD".into(), text: "This game build is not one Medusa Bench supports yet, so it cannot be benchmarked.".into(), lines: vec![] });
            app.wiz.build = app.wiz.adopt.clone();
            app.wiz.ready = Some(spawn::WizAnswer { ok: true, code: String::new(), text: "Ready check done.".into(), lines: vec!["GPU: Test GPU - 16304 MB - AMD (tested)".into(), "Driver: 32.0.0".into(), "Preset: default".into()] });
            app.pm_answer = Some(spawn::WizAnswer { ok: false, code: "PRESENTMON_WRONG".into(), text: "The PresentMon file is not the pinned version, so it will not be used.".into(), lines: vec![] });
            audit_sizes(app, "setup advanced open");
            app.wiz.confirm = Some("ab12cd34".into());
            app.wiz.remove = Some(spawn::WizAnswer { ok: false, code: "DEV_COPY_KEPT".into(), text: "That is the developer's own copy; it is never deleted by the wizard.".into(), lines: vec![] });
            app.sst.runtime.default = DefaultRuntime::Stale { exe: PathBuf::from(r"D:\gone\vodka.exe") };
            audit_sizes(app, "setup stale confirm");
            app.wiz = Wiz::default();
            app.sst.tools.status = ToolsStatus::Foreign;
            app.sst.tools.verified = false;
            app.sst.tools.reason = "Tool files are present that setup did not add.".into();
            app.sst.benchmark_copy.status = CopyStatus::Missing;
            app.sst.benchmark_copy.path = None;
            app.sst.benchmark_copy.reason = "No benchmark copy has been made yet.".into();
            audit_sizes(app, "setup missing copy tools");

            // System placeholder tabs, including every update card state.
            app.dest = Dest::System;
            app.system_tab = SystemTab::ThisPc;
            audit_sizes(app, "system update not checked");
            app.update_checking = true;
            audit_sizes(app, "system update checking");
            app.update_checking = false;
            app.update_answer = Some(spawn::UpdateCheck { ok: true, current: "v0.1.0-rc1".into(), latest: "v0.1.0-rc1".into(), ..Default::default() });
            audit_sizes(app, "system update up to date");
            app.update_answer = Some(spawn::UpdateCheck { ok: true, current: "v0.1.0-rc1".into(), latest: "v0.2.0".into(), available: true, manual: false, ..Default::default() });
            audit_sizes(app, "system update available");
            app.update_answer = Some(spawn::UpdateCheck { ok: true, current: "v0.1.0-rc1".into(), latest: "v0.2.0".into(), available: true, manual: true, ..Default::default() });
            audit_sizes(app, "system update manual");
            app.update_answer = Some(spawn::UpdateCheck { ok: true, current: "v0.1.0-rc1".into(), latest: "v0.2.0".into(), available: true, manual: false, ..Default::default() });
            app.update_preparing = true;
            audit_sizes(app, "system update downloading");
            app.update_preparing = false;
            app.update_ready = Some("0.2.0".into());
            audit_sizes(app, "system update ready");
            app.update_ready = None;
            app.update_failed = Some(update_notice::failure("UPDATE_ZIP_MISMATCH"));
            audit_sizes(app, "system update failed");
            app.update_failed = None;
            app.update_done = Some("0.2.0".into());
            audit_sizes(app, "system update installed");
            app.update_done = None;
            app.update_answer = Some(spawn::UpdateCheck { ok: false, code: "FETCH_HTTP_FAILED".into(), ..Default::default() });
            audit_sizes(app, "system update check failed");
            app.update_answer = None;
            for tab in SystemTab::ALL {
                app.system_tab = tab;
                audit_sizes(app, &format!("system {}", tab.label()));
            }
        });
    }

    #[test]
    fn resize_layout_stays_inside_client_and_nav_moves() {
        with_app(|app| {
            for (w, h) in [(1120, 800), (980, 680), (1440, 900)] {
                app.ui_state.borrow_mut().audit = true;
                app.ui_state.borrow_mut().set_scroll("main", 0.0);
                let _ = app.render_to_canvas(w as u32, h as u32);
                let client = Rc::new(0, 0, w, h);
                let hits = app.last_frame.borrow().hits.clone();
                assert!(!hits.is_empty(), "hits at {w}x{h}");
                for hit in &hits {
                    assert!(hit.rect.within(&client), "hit outside client at {w}x{h}: {:?}", hit.rect);
                }
                let last = hits.iter().filter(|x| x.id == k::id_of("nav-system")).map(|x| x.rect).next().expect("system nav");
                assert_eq!(last.right(), w - 24, "nav stays right aligned at {w}");
            }
            // Wide window keeps the content column capped and centred.
            let _ = app.render_to_canvas(1440, 900);
            let containers = app.last_frame.borrow().containers.clone();
            // Start screen has no container; paint Setup management which has cards.
            app.dest = Dest::Setup;
            app.setup_skipped = true;
            app.onboarding_forced = false;
            let _ = app.render_to_canvas(1440, 900);
            let cards = app.last_frame.borrow().containers.clone();
            assert!(cards.is_empty() || cards.iter().all(|c| c.rect.x >= (1440 - 1064) / 2 && c.rect.right() <= (1440 + 1064) / 2), "cards stay in the centred column");
            let _ = containers;
        });
    }

    #[test]
    fn results_tabs_and_system_tabs_switch() {
        with_app(|app| {
            app.dest = Dest::Results;
            app.results_tab = ResultsTab::Summary;
            app.shown = None;
            frame(app, 1120, 800);
            assert!(tap_child(app, "results-tabs", 3, 1120, 800));
            assert_eq!(app.results_tab, ResultsTab::Compare);
            frame(app, 1120, 800);
            assert!(has_text(app, "No finished runs yet"));
            assert!(has_text(app, "Put two runs of the same test side by side."));
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            app.dest = Dest::System;
            app.system_tab = SystemTab::ThisPc;
            frame(app, 1120, 800);
            assert!(tap_child(app, "system-tabs", 2, 1120, 800));
            assert_eq!(app.system_tab, SystemTab::Logs);
            frame(app, 1120, 800);
            assert!(has_text(app, "No log lines yet"));
            assert!(hit_named(app, "logs-copy-diag").is_some());
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    #[test]
    fn share_export_reports_plain_status_without_a_result() {
        with_app(|app| {
            app.act(Act::OpenShare);
            app.act(Act::ShareExport);
            assert_eq!(app.share_msg, "Open a result first.");
            app.act(Act::CloseShare);
            assert!(!app.share_open);
            app.act(Act::OpenShare);
            app.ui_state.borrow_mut().focus = Some(k::id_of("share-export"));
            assert!(app.key(27), "Esc closes the share dialog");
            assert!(!app.share_open);
            // Copy inside the open share modal reports there too.
            app.act(Act::OpenShare);
            app.act(Act::Copy);
            assert_eq!(app.share_msg, "Nothing to copy yet.");
            frame(app, 1120, 800);
            assert!(has_text(app, "Nothing to copy yet."));
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    /// 0.1.1 tidy-up: at 1120x800 and no scrolling, the "3. Options" row of the Start screen
    /// sits fully above the status bar for every choice (no extra line under the selector).
    #[test]
    fn start_options_row_is_visible_without_scrolling_at_1120x800() {
        with_app(|app| {
            app.dest = Dest::Benchmark;
            app.fx = true;
            app.offered = args::offered(&app.host.repo_root, app.fx);
            let footer = crate::shell::Layout::new(Rc::new(0, 0, 1120, 800)).footer;
            for c in args::CHOICES {
                if c == Choice::ExplosionsOnly {
                    app.card = CARD_FX;
                } else {
                    app.card = CARD_V02;
                    app.variant = c;
                }
                app.ui_state.borrow_mut().set_scroll("main", 0.0);
                let _ = app.render_to_canvas(1120, 800);
                let _ = app.render_to_canvas(1120, 800);
                for id in ["opt-pm", "opt-hud", "opt-warm"] {
                    let r = hit_by_id(app, k::id_of(id)).unwrap_or_else(|| panic!("{id} not drawn for {c:?}"));
                    assert!(r.y >= 0 && r.y + r.h <= footer.y, "{id} for {c:?}: {r:?} is not above the status bar at {}", footer.y);
                }
            }
        });
    }

    /// Dev aid, not a gate: with `MBENCH_UI_SHOTS_DIR=<folder>` set, paints the
    /// P2a screens and states into the off-screen canvas and writes `<name>.bmp`
    /// files there. `cargo test -p mbench-ui render_screens -- --ignored`.
    #[test]
    #[ignore]
    fn render_screens_to_bmp() {
        let shots_dir = mbench_detect::sys::env_knob("MBENCH_UI_SHOTS_DIR");
        let shots = mbench_detect::sys::env_knob("MBENCH_UI_SHOTS");
        if shots_dir.is_none() && shots.is_none() {
            return;
        }
        let dir = match shots_dir {
            Some(v) if !v.is_empty() => PathBuf::from(v),
            _ => match shots {
                Some(v) if v != "1" && !v.is_empty() => PathBuf::from(v),
                _ => PathBuf::from("."),
            },
        };
        assert!(ensure_output_dir(&dir), "cannot create screenshot folder {}", dir.display());
        let fake = mbench_testkit::FakeProfile::new();
        fake.make_bench_copy();
        let host = test_host(&fake);
        // SAFETY: a hidden helper window owned by this test.
        let hwnd = unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!(""), WS_POPUP, 0, 0, 10, 10, None, None, None, None).unwrap() };
        let mut app = on_create_with(hwnd, host);
        app.scale = 1.0;
        app.monitor_px = None;
        app.hud = overlay::HudLevel::Strip;
        app.scene_timing.reset();
        app.dest = Dest::Benchmark;
        app.results_tab = ResultsTab::Summary;
        app.system_tab = SystemTab::ThisPc;
        app.sst = ready_sst();
        app.save_state = mbench_score::save::SaveState { bucket: Some("30-70"), tutorial: mbench_score::save::Tutorial::Done };
        app.runtime_pick = RuntimePicker::default();
        app.runtime_user_picked = false;
        app.offered = args::offered(&app.host.repo_root, app.fx);
        app.card = 0;
        app.pre_warn.clear();
        app.message.clear();
        app.error = None;
        app.tool_tail = None;
        app.wiz = Wiz::default();
        app.shown = None;
        app.results.clear();
        app.loading = false;
        app.share_open = false;
        app.manage_open = false;
        app.setup_skipped = false;
        app.onboarding_forced = false;
        app.ui_state = RefCell::new(UiState::new());
        app.frame_input = RefCell::new(FrameInput::default());
        app.last_frame = RefCell::new(FrameOutput::default());
        app.pending_acts = RefCell::new(Vec::new());
        app.setup_codes = std::array::from_fn(|_| String::new());
        app.setup_msgs = [None, None, None, None];
        app.pm_fetch_busy = false;
        app.pm_fetch_msg = None;
        app.pm_helper_present_override = None;
        app.entries.clear();
        app.rows.clear();
        app.hist_loading = false;
        app.hist_skipped = 0;
        app.view_gen = 0;
        app.pick_gen = [0, 0];
        app.hist_sel.clear();
        app.hist_expanded = None;
        app.hist_filter = 0;
        app.pick = [None, None];
        app.pick_rep = [None, None];
        app.pics = false;
        app.pic_scene = 0;
        app.pic_cache = RefCell::new(None);
        app.pic_comp = RefCell::new(None);
        app.sweep_q = sweep::Queue::default();
        app.sweep = None;
        app.sweep_last.clear();
        app.sweep_msg.clear();
        app.sweep_rep = 0;
        app.sweep_stop = false;
        app.gs = None;
        app.gs_msg.clear();
        app.sys = None;
        app.log_lines.clear();
        app.log_filter = Filter::All;
        app.diag_msg.clear();
        app.diag_busy = false;
        let shot = |app: &mut App, name: &str| {
            app.ui_state.borrow_mut().set_scroll("main", 0.0);
            let _ = app.render_to_canvas(1120, 800);
            let bmp = app.snapshot_bmp();
            assert!(bmp.len() > 54, "renderer produced no pixels for {name}");
            assert!(write_shot(&dir, &format!("{name}.bmp"), &bmp), "write {name}");
        };
        let shot_scrolled = |app: &mut App, name: &str, scroll: f32| {
            app.ui_state.borrow_mut().set_scroll("main", scroll);
            let _ = app.render_to_canvas(1120, 800);
            let bmp = app.snapshot_bmp();
            assert!(bmp.len() > 54, "renderer produced no pixels for {name}");
            assert!(write_shot(&dir, &format!("{name}.bmp"), &bmp), "write {name}");
        };

        let install = rt_info("larpcity", "larp-amd", r"C:\LBenchTest\main\Larp\bin\larp.exe", "direct", "supported");
        let copy = rt_info("larpcity", "larp-amd", &copy_exe(&app), "direct", "supported");
        let vodka = rt_info("vodka", "VODKA", r"C:\Games\DemoGame\vodka-test\vodka.exe", "run", "untested");

        // Onboarding.
        app.dest = Dest::Setup;
        app.onboarding_forced = true;
        app.setup_skipped = false;
        app.sst = ready_sst();
        app.sst.first_run = true;
        app.sst.benchmark_copy.status = CopyStatus::Missing;
        app.sst.benchmark_copy.path = None;
        app.sst.benchmark_copy.reason = "No benchmark copy has been made yet.".into();
        app.sst.tools.status = ToolsStatus::Missing;
        app.sst.tools.verified = false;
        app.sst.tools.reason = "The benchmark tools have not been added yet.".into();
        app.pm_answer = Some(spawn::WizAnswer { ok: false, code: "PRESENTMON_MISSING".into(), text: "PresentMon (the frame-time recorder) is not in place.".into(), lines: vec![] });
        app.runtime_pick = RuntimePicker::new(vec![copy.clone(), install.clone(), vodka.clone()]);
        app.runtime_pick.selected = 0;
        shot(&mut app, "ui-p2a-onboarding");
        app.runtime_pick.selected = 2;
        app.sst.tools.status = ToolsStatus::Installed;
        app.sst.tools.verified = true;
        app.sst.tools.reason = "The benchmark tools are installed and match their pins.".into();
        app.pm_answer = Some(spawn::WizAnswer { ok: true, code: String::new(), text: "PresentMon is in place.".into(), lines: vec![] });
        shot(&mut app, "ui-p2a-onboarding-runner");
        shot_scrolled(&mut app, "ui-firstrun-bottom", 10000.0);
        // Setup partly done (a setup file and a ready copy, tools still missing): "Finish setup".
        app.sst = ready_sst();
        app.sst.benchmark_copy.path = Some(app.host.config.bench_root.clone());
        app.sst.tools.status = ToolsStatus::Missing;
        app.sst.tools.verified = false;
        app.sst.tools.reason = "The benchmark tools have not been added yet.".into();
        app.pm_answer = Some(spawn::WizAnswer { ok: false, code: "PRESENTMON_MISSING".into(), text: "PresentMon (the frame-time recorder) is not in place.".into(), lines: vec![] });
        app.runtime_pick = RuntimePicker::new(vec![copy.clone(), install.clone(), vodka.clone()]);
        app.runtime_pick.selected = 0;
        shot(&mut app, "ui-setup-finish");
        shot_scrolled(&mut app, "ui-setup-finish-steps", 260.0);
        // The normal Setup page: the copy card says what the benchmark copy is.
        app.setup_skipped = true;
        shot(&mut app, "ui-setup-copy-card");
        app.setup_skipped = false;
        app.sst = ready_sst();
        app.pm_answer = None;

        // Benchmark start (runs on the benchmark copy).
        app.runtime_pick = RuntimePicker::new(vec![install.clone(), copy.clone()]);
        app.runtime_pick.selected = 1;
        app.dest = Dest::Benchmark;
        app.setup = Setup::default();
        app.variant = Choice::Extended;
        app.fx = true;
        app.pm = true;
        app.hud = overlay::HudLevel::Strip;
        app.card = 0;
        app.offered = args::offered(&app.host.repo_root, app.fx);
        shot(&mut app, "ui-p2a-start");
        app.variant = Choice::Standard;
        shot(&mut app, "ui-p2a-start-quick");
        // 0.1.1: the Start screen for each of the five choices (Include Explosions ticked).
        for (i, c) in args::CHOICES.into_iter().enumerate() {
            if c == Choice::ExplosionsOnly {
                app.card = CARD_FX;
            } else {
                app.card = CARD_V02;
                app.variant = c;
            }
            shot(&mut app, &format!("ui-start-choice-{}-{}", i + 1, c.name().to_ascii_lowercase().replace(' ', "-")));
        }
        app.card = CARD_V02;
        app.variant = Choice::Standard;
        app.update_answer = Some(spawn::UpdateCheck { ok: true, current: "v0.1.0-rc5".into(), latest: "v0.1.0".into(), available: true, manual: false, ..Default::default() });
        shot(&mut app, "ui-start-update-notice");
        app.update_answer = None;
        app.variant = Choice::Extended;
        app.setup = Setup { my_settings: true, profile: profile::Profile { console: Console::SeriesS, res: profile::Res::P1440 }, upscaler: profile::Upscaler::Quality };
        shot(&mut app, "ui-p2a-start-my-settings");
        app.setup = Setup::default();
        app.pre_warn = vec!["Other programs are working: the processor is 62 % busy and the graphics card is 41 % busy. Close them for a cleaner result.".into(), "Only 11.4 GB is free on the drive for results. A long run with recording can use several GB.".into()];
        shot(&mut app, "ui-p2a-start-warnings");
        app.pre_warn.clear();
        app.error = Some("TOOL_EXIT".into());
        app.tool_tail = Some("Error: the launch tool stopped at <path> because the game did not reach the world before the time limit".into());
        shot(&mut app, "ui-p2a-start-error-tool");
        app.error = None;
        app.tool_tail = None;

        // Current launcher states: Standard with the advanced overlay ticked,
        // the strip off (advanced toggle disabled with it), Explosions only.
        app.setup = Setup::default();
        app.pre_warn.clear();
        app.error = None;
        app.tool_tail = None;
        app.fx = true;
        app.offered = args::offered(&app.host.repo_root, app.fx);
        app.variant = Choice::Standard;
        app.hud = overlay::HudLevel::Strip;
        app.hud = overlay::HudLevel::Advanced;
        app.card = 0;
        shot(&mut app, "ui-start-standard-advanced-overlay");
        app.hud = overlay::HudLevel::Strip;
        app.hud = overlay::HudLevel::Off;
        shot(&mut app, "ui-start-strip-off");
        app.hud = overlay::HudLevel::Strip;
        app.card = 1;
        shot(&mut app, "ui-start-explosions-only");
        app.card = 0;

        // Running.
        let stub = std::path::Path::new(r"C:\Windows\System32\ping.exe");
        let run = spawn::test_spawn(stub, &["-n", "2", "127.0.0.1"], Pack::V01Full).unwrap();
        let p = crate::parse::progress_line("[4:12] launch 1/1 scene 4/5 Measuring 70% | stall 5 ms (scene 4)", &crate::parse::Sensitive::default()).unwrap();
        run.shared.lock().unwrap().progress = Some(p.clone());
        app.view = Some(view::derive(Some(&p), Pack::V01Full, 252, 12_000));
        app.chain = vec![Pack::V01Full];
        app.chain_i = 0;
        app.run = Some(run);
        app.dest = Dest::Benchmark;
        shot(&mut app, "ui-p2a-running");
        app.stop_asked = true;
        shot(&mut app, "ui-p2a-running-stop");
        app.stop_asked = false;
        app.run = None;
        app.view = None;

        // Results.
        app.dest = Dest::Results;
        app.results_tab = ResultsTab::Summary;
        let cur = valid_report(43.6);
        let mut old = valid_report(41.5);
        old.setup = cur.setup.clone();
        let mut s = shown_of("Quick check", "2026-12-15 10:33", cur.clone(), Some(PathBuf::from(r"C:\Larp\runs\run")));
        s.cmp = Some(compare::compare_detailed(&cur, &old));
        s.prev_when = Some("2026-12-14 20:00".into());
        app.shown = Some(s);
        shot(&mut app, "ui-p2a-results-valid");
        app.shown = Some(shown_of("Quick check", "2026-12-15 10:33", cur.clone(), Some(PathBuf::from(r"C:\Larp\runs\run"))));
        shot(&mut app, "ui-p2a-results-no-prev");
        let mut ended = valid_report(33.8);
        ended.scenes.truncate(2);
        ended.expected_scenes = 5;
        ended.missing_scenes = vec![2, 3, 4];
        ended.crash = Some(crash_record());
        ended.warnings.clear();
        let mut es = shown_of("Full benchmark", "2026-12-15 09:05", ended, Some(PathBuf::from(r"C:\Larp\runs\run")));
        es.status = Some(HistoryStatus::EndedEarly);
        es.status_text = "Ended early: Graphics device removed".into();
        app.shown = Some(es);
        shot(&mut app, "ui-p2a-results-ended-early");
        let mut partial = valid_report(40.0);
        partial.partial = true;
        partial.expected_scenes = 3;
        partial.scenes.truncate(2);
        partial.missing_scenes = vec![2];
        partial.warnings.clear();
        let mut ps = shown_of("Quick check", "2026-12-15 11:00", partial, Some(PathBuf::from(r"C:\Larp\runs\run")));
        ps.status = Some(HistoryStatus::Partial);
        ps.status_text = "Partial: scene 3 not reached".into();
        app.shown = Some(ps);
        shot(&mut app, "ui-p2a-results-partial");
        let mut r2 = valid_report(45.1);
        r2.pack_id = "v02-drive".into();
        r2.scenes = vec![scene_row(0, "drive", 45.1, Some(35.0), Some(0.1))];
        r2.expected_scenes = 1;
        let mut r3 = valid_report(36.7);
        r3.pack_id = "v02-combat".into();
        r3.scenes = vec![scene_row(0, "combat", 36.7, Some(27.4), Some(0.6))];
        r3.expected_scenes = 1;
        let a = shown_of("v0.2 Flights", "2026-12-15 10:00", valid_report(43.6), Some(PathBuf::from(r"C:\Larp\runs\run")));
        let b = shown_of("v0.2 Driving", "2026-12-15 10:00", r2, Some(PathBuf::from(r"C:\Larp\runs\run")));
        let c = shown_of("v0.2 Explosions", "2026-12-15 10:00", r3, Some(PathBuf::from(r"C:\Larp\runs\run")));
        app.results = vec![a.clone(), b, c];
        app.shown = Some(a);
        app.sel_part = 0;
        shot(&mut app, "ui-p2a-results-chained");
        app.results.clear();
        app.shown = Some(shown_of("Quick check", "2026-12-15 10:33", cur.clone(), Some(PathBuf::from(r"C:\Larp\runs\run"))));
        app.share_open = true;
        shot(&mut app, "ui-p2a-results-share");
        app.share_msg = r"Saved to C:\Users\you\Downloads\MedusaBench-2026-12-15-1033-Quick-check.lbshare. Nothing was sent anywhere.".into();
        app.saved_path = Some(PathBuf::from(r"C:\Users\you\Downloads\MedusaBench-2026-12-15-1033-Quick-check.lbshare"));
        shot(&mut app, "ui-p2a-results-share-saved");
        app.share_msg.clear();
        app.saved_path = None;
        // Result upload states (stand-in progress; no helper is started).
        {
            use crate::upload::progress_of;
            let url = "https://medusabench.com/r/abcdefghijklmnopqrstuvwxyz";
            let r_new = format!("RESULT 1 new {url}");
            let r_old = format!("RESULT 1 existing {url}");
            app.upload_off_override = Some(false);
            app.upload_stage = UploadStage::Idle;
            shot(&mut app, "ui-upload-0-idle");
            app.upload_stage = UploadStage::Consent;
            shot(&mut app, "ui-upload-1-consent");
            app.upload_stage = UploadStage::Active;
            let states: Vec<(&str, crate::upload::Progress)> = vec![
                ("ui-upload-2-starting", progress_of(&[], None)),
                ("ui-upload-3-code", progress_of(&["CODE k7m2qx4d 600"], None)),
                ("ui-upload-4-approved", progress_of(&["CODE k7m2qx4d 600", "APPROVED"], None)),
                ("ui-upload-5-uploaded", progress_of(&["CODE k7m2qx4d 600", "APPROVED", &r_new, "OK: 1 result is shared on medusabench.com."], Some(0))),
                ("ui-upload-6-existing", progress_of(&["CODE k7m2qx4d 600", "APPROVED", &r_old, "OK: 1 result is shared on medusabench.com."], Some(0))),
                ("ui-upload-7-refused", progress_of(&["CODE k7m2qx4d 600", "REFUSED UPLOAD_EXPIRED: x."], Some(3))),
                ("ui-upload-8-refused-after-link", progress_of(&["CODE k7m2qx4d 600", "APPROVED", &r_new, "REFUSED UPLOAD_TOKEN_NOT_SAVED: x."], Some(3))),
                ("ui-upload-9-broken", progress_of(&["hello"], Some(0))),
            ];
            for (name, p) in states {
                app.upload_view = p;
                shot(&mut app, name);
            }
            app.upload_stage = UploadStage::Idle;
            app.upload_view = crate::upload::Progress::default();
            app.upload_off_override = Some(true);
            shot(&mut app, "ui-upload-a-opted-out");
            app.upload_off_override = None;
        }
        app.share_open = false;
        for tab in [ResultsTab::Details, ResultsTab::History, ResultsTab::Compare, ResultsTab::Sweep] {
            app.results_tab = tab;
            shot(&mut app, &format!("ui-p2a-results-{}", tab.label().to_lowercase()));
        }
        app.results_tab = ResultsTab::Summary;

        // Current run metrics (R32): Summary "Run metrics" card and Details
        // "Detailed metrics" card on a Standard run with recorded metrics.
        {
            use mbench_score::metrics::{MotionMeta, VramHeadroom};
            use mbench_score::still::StillStats;
            let mut m = valid_report(43.6);
            m.quick = true;
            m.preset_text = "1440p balanced".into();
            for (i, sc) in m.scenes.iter_mut().enumerate() {
                let f = 62.0 - i as f64 * 6.0;
                sc.p50_ms = Some((1000.0 / f * 100.0).round() / 100.0);
                sc.p90_ms = Some((1000.0 / f * 100.0).round() / 100.0 + 3.1);
                sc.p95_ms = Some((1000.0 / f * 100.0).round() / 100.0 + 4.6);
                sc.p999_ms = Some((1000.0 / f * 100.0).round() / 100.0 + 11.8);
                sc.min_frame_fps = Some((f - 9.4).max(12.0));
                sc.pct_gt_33ms = Some(1.1);
                sc.pct_gt_50ms = Some(0.2);
                sc.low_1s_fps = Some((f - 8.2).max(12.0));
                sc.still = Some(StillStats { mean_luma: 46.0, frac_lt8: 0.11, frac_gt250: 0.01, frac_saturated_bright: 0.02, frame_gen_on: Some(false) });
                sc.motion = Some(MotionMeta { yaw_span_deg: 180.0, angular_rate_mean_deg_s: 12.3, angular_rate_max_deg_s: 45.0, translation_mean_mps: 3.2, translation_max_mps: 8.9, fov_min_deg: 60.0, fov_max_deg: 110.0, path_s: 30.0, window_s: 30 });
                sc.warnings = Vec::new();
            }
            m.scenes[1].warnings = vec!["CROWD_IN_BAND".into()];
            m.scenes[3].warnings = vec!["CROWD_LOW".into()];
            m.vram_headroom = Some(VramHeadroom { peak_used_mb: 10000, min_budget_mb: 16384, peak_pct: 61.0, over_90_pct: 0.0, above_90_s: 0.0, total_s: 60.0, drops: 0, samples: 200 });
            m.frame_gen_ratio = Some(1.0);
            app.results.clear();
            app.shown = Some(shown_of("Standard benchmark", "2026-12-16 06:40", m, Some(PathBuf::from(r"C:\Larp\runs\run"))));
            app.results_tab = ResultsTab::Summary;
            shot(&mut app, "ui-results-metrics-summary");
            app.results_tab = ResultsTab::Details;
            shot(&mut app, "ui-results-metrics-details-top");
            shot_scrolled(&mut app, "ui-results-metrics-details", 430.0);
            app.results_tab = ResultsTab::Summary;
            app.shown = None;
        }

        // Setup management.
        app.dest = Dest::Setup;
        app.shown = None;
        app.setup_skipped = true;
        app.onboarding_forced = false;
        app.sst = ready_sst();
        app.sst.benchmark_copy.path = Some(bench_copy_path(&app));
        app.sst.runtime.runtimes = vec![install.clone(), copy.clone(), vodka.clone()];
        app.sst.runtime.default = DefaultRuntime::Valid { exe: install.exe.clone(), index: 0 };
        app.runtime_pick = RuntimePicker::new(app.sst.runtime.runtimes.clone());
        app.manage_open = false;
        shot(&mut app, "ui-p2a-setup");
        app.manage_open = true;
        app.wiz.adopt = Some(spawn::WizAnswer { ok: true, code: String::new(), text: "This folder is now your benchmark copy. Your own game install was not changed.".into(), lines: vec![] });
        app.wiz.build = Some(spawn::WizAnswer { ok: true, code: String::new(), text: "This game build is supported.".into(), lines: vec![] });
        app.wiz.ready = Some(spawn::WizAnswer { ok: true, code: String::new(), text: "Ready check done.".into(), lines: vec!["GPU: Test GPU - 16304 MB - AMD (tested)".into(), "Driver: 32.0.21025.1024".into(), "Preset: default".into()] });
        app.pm_answer = Some(spawn::WizAnswer { ok: true, code: String::new(), text: "PresentMon is in place.".into(), lines: vec![] });
        shot(&mut app, "ui-p2a-setup-manage");
        app.wiz = Wiz::default();
        app.manage_open = false;
        app.sst.runtime.default = DefaultRuntime::Stale { exe: PathBuf::from(r"D:\gone\vodka.exe") };
        app.wiz.confirm = Some("ab12cd34".into());
        shot(&mut app, "ui-p2a-setup-stale-confirm");
        app.wiz = Wiz::default();

        // System placeholders.
        app.dest = Dest::System;
        for tab in SystemTab::ALL {
            app.system_tab = tab;
            shot(&mut app, &format!("ui-p2a-system-{}", tab.label().to_lowercase().replace(' ', "-")));
        }

        // P2b screens: Details, History, Compare, Sweep and System tabs.
        {
            use mbench_testkit as tk;
            let tmp = tk::temp();
            let red = tiny_png([220, 30, 30]);
            let blue = tiny_png([30, 30, 220]);
            tk::put(tmp.path(), "a/scene-0.png", &red);
            tk::put(tmp.path(), "a/scene-1.png", &red);
            tk::put(tmp.path(), "b/scene-0.png", &blue);
            tk::put(tmp.path(), "b/scene-1.png", &blue);
            tk::put(tmp.path(), "c/scene-9.png", &blue);
            let da = tmp.path().join("a");
            let db = tmp.path().join("b");
            let dc = tmp.path().join("c");
            let ini = "[Graphics]\nresolution=1920x1080\nupscaler_mode=quality\nframe_generation=2x\nray_tracing=on\npreset=high\nframe_rate=60\nreflex=on\nvsync=off\n";
            tk::put(tmp.path(), "runtime/data/1/settings.ini", ini);
            let mut rt = rt_info("larpcity", "larp-amd", &copy_exe(&app), "direct", "supported");
            rt.data_root = Some(tmp.path().join("runtime"));
            let vodka = rt_info("vodka", "VODKA", r"C:\Games\DemoGame\vodka-test\vodka.exe", "run", "untested");

            // Setup: PresentMon online fallback states.
            app.dest = Dest::Setup;
            app.setup_skipped = true;
            app.onboarding_forced = false;
            app.sst = ready_sst();
            app.sst.runtime.runtimes = vec![rt.clone(), copy.clone(), vodka.clone()];
            app.runtime_pick = RuntimePicker::new(app.sst.runtime.runtimes.clone());
            app.pm_answer = Some(spawn::WizAnswer { ok: false, code: "PRESENTMON_MISSING".into(), text: "PresentMon (the frame-time recorder) is not in place.".into(), lines: vec![] });
            app.pm_helper_present_override = Some(true);
            shot(&mut app, "ui-p2b-setup-pm-online");
            app.pm_helper_present_override = Some(false);
            shot(&mut app, "ui-p2b-setup-pm-no-helper");
            app.pm_helper_present_override = Some(true);
            app.pm_fetch_msg = Some((false, "The download failed. Check your connection and try again later. Nothing was changed on this PC.".into()));
            shot(&mut app, "ui-p2b-setup-pm-refused");
            app.pm_fetch_msg = None;
            app.onboarding_forced = true;
            app.setup_skipped = false;
            app.sst.first_run = true;
            app.sst.tools.status = ToolsStatus::Missing;
            app.sst.tools.verified = false;
            app.runtime_pick = RuntimePicker::new(vec![vodka.clone()]);
            app.runtime_pick.selected = 0;
            shot(&mut app, "ui-p2b-onboarding-pm-online");
            app.onboarding_forced = false;
            app.setup_skipped = true;
            app.pm_helper_present_override = None;
            app.sst = ready_sst();
            app.pm_answer = None;

            // Results -> Details.
            app.dest = Dest::Results;
            app.results_tab = ResultsTab::Details;
            let mut full = valid_report(43.6);
            full.series = vec![(0, 24.0, 20.0), (1, 28.0, 26.0), (2, 31.0, 29.0), (3, 33.5, 30.0)];
            full.windows = vec![report::WinRow { scene: 0, secs: 10.0, hitches: 2 }, report::WinRow { scene: 1, secs: 12.5, hitches: 4 }, report::WinRow { scene: 2, secs: 9.0, hitches: 0 }];
            full.setup.push(("CPU".into(), "Test CPU 16 threads".into()));
            full.setup.push(("Memory".into(), "32 GB".into()));
            full.setup.push(("Windows build".into(), "26200".into()));
            full.setup.push(("Game build".into(), "1.0.2.1".into()));
            full.setup.push(("Runtime".into(), "larp-amd".into()));
            full.setup.push(("Preset".into(), "Series X 1440p Balanced".into()));
            app.shown = Some(shown_of("Quick check", "2026-12-15 10:33", full.clone(), Some(PathBuf::from(r"C:\Larp\runs\run"))));
            shot(&mut app, "ui-p2b-details");
            let mut one = full.clone();
            one.series = vec![(0, 25.0, 20.0)];
            one.windows = vec![report::WinRow { scene: 0, secs: 10.0, hitches: 1 }];
            app.shown = Some(shown_of("Quick check", "2026-12-15 10:33", one, Some(PathBuf::from(r"C:\Larp\runs\run"))));
            shot(&mut app, "ui-p2b-details-single-window");
            let mut unr = valid_report(43.6);
            unr.gpu_source = report::GpuSource::CurrentMachine;
            unr.gpu = Some(report::GpuCard { name: "CURRENT PNG GPU".into(), vendor_id: "0x10de".into(), device_id: "0x0001".into(), driver: Some("99.99".into()) });
            unr.setup.clear();
            app.shown = Some(shown_of("Quick check", "2026-12-15 10:33", unr, Some(PathBuf::from(r"C:\Larp\runs\run"))));
            shot(&mut app, "ui-p2b-details-unrecorded-gpu");

            // History.
            let mut e0 = hentry("2026-12-15 10:33", "Quick check", "v02", da.clone(), HistoryStatus::Valid, Some(72.4), Some(43.6), Some(34.8));
            e0.parts = vec![hpart(da.clone(), "v02", "Quick check", Some(72.4), Some(43.6), Some(34.8), HistoryStatus::Valid)];
            let mut e1 = hentry("2026-12-15 09:05", "Quick check", "v02", db.clone(), HistoryStatus::Valid, Some(70.3), Some(41.5), Some(33.1));
            e1.settings_label = "Series X, 1440p, Quality".into();
            let mut e2 = hentry("2026-12-14 20:00", "Full benchmark", "v02+v02-drive", dc.clone(), HistoryStatus::Valid, None, None, None);
            e2.chained = true;
            e2.parts = vec![
                hpart(da.clone(), "v02", "v0.2 Flights", Some(72.4), Some(43.6), Some(34.8), HistoryStatus::Valid),
                hpart(db.clone(), "v02-drive", "v0.2 Driving", Some(70.1), Some(45.1), Some(35.0), HistoryStatus::Partial),
                hpart(dc.clone(), "v02-combat", "v0.2 Explosions", Some(66.1), Some(36.7), Some(27.4), HistoryStatus::Valid),
            ];
            let mut e3 = hentry("2026-12-14 19:18", "Quick check", "v02", db.clone(), HistoryStatus::EndedEarly, Some(55.9), Some(33.8), Some(27.1));
            e3.status_text = "Ended early: Graphics device removed".into();
            let mut e4 = hentry("2026-12-14 17:52", "Quick check", "v02", da.clone(), HistoryStatus::Valid, Some(68.0), Some(40.9), Some(32.0));
            e4.personal = true;
            app.entries = vec![e0, e1, e2, e3, e4];
            app.results_tab = ResultsTab::History;
            app.hist_expanded = None;
            app.hist_sel = vec![0, 1];
            shot(&mut app, "ui-p2b-history");
            app.hist_expanded = Some(2);
            shot(&mut app, "ui-p2b-history-chained");
            app.hist_expanded = None;
            app.hist_sel.clear();
            let saved_entries = app.entries.clone();
            app.entries.clear();
            shot(&mut app, "ui-p2b-history-empty");
            app.entries = saved_entries;

            // Compare.
            let good_a = valid_report(43.6);
            let mut good_b = valid_report(41.5);
            good_b.setup = good_a.setup.clone();
            good_b.overall_fps = Some(41.5);
            good_b.rendered_fps = Some(41.5);
            good_b.low1_fps = Some(33.1);
            good_b.score = Some(70.3);
            app.results_tab = ResultsTab::Compare;
            app.pick = [Some(0), Some(1)];
            app.pick_rep = [Some(good_a.clone()), Some(good_b.clone())];
            app.pics = false;
            shot(&mut app, "ui-p2b-compare");
            let mut inc = good_a.clone();
            inc.pack_id = "v02-drive".into();
            inc.gpu_source = report::GpuSource::Unknown;
            inc.gpu = None;
            inc.setup.clear();
            app.pick_rep = [Some(good_a.clone()), Some(inc)];
            shot(&mut app, "ui-p2b-compare-incomparable");
            app.pick = [Some(0), Some(1)];
            app.pick_rep = [Some(good_a.clone()), Some(good_b.clone())];
            app.pics = true;
            shot(&mut app, "ui-p2b-compare-pictures");
            app.pics = false;

            // Sweep.
            let s1 = Setup::default();
            let s2 = Setup { upscaler: profile::Upscaler::Quality, ..Setup::default() };
            let s3 = Setup { upscaler: profile::Upscaler::Native, ..Setup::default() };
            let s4 = Setup { upscaler: profile::Upscaler::Performance, ..Setup::default() };
            app.results_tab = ResultsTab::Sweep;
            app.sweep_q.items = vec![s3, s2, s1, s4];
            app.sweep_last = vec![
                sweep::Row { setup: s3, fps: Some(41.2), low1_fps: Some(32.6), stutters_per_min: Some(0.4), score: Some(69.1) },
                sweep::Row { setup: s2, fps: Some(42.8), low1_fps: Some(34.0), stutters_per_min: Some(0.3), score: Some(71.3) },
                sweep::Row { setup: s1, fps: Some(43.6), low1_fps: Some(34.8), stutters_per_min: Some(0.2), score: Some(72.4) },
                sweep::Row { setup: s4, fps: Some(44.9), low1_fps: Some(34.1), stutters_per_min: Some(0.5), score: Some(73.0) },
            ];
            shot(&mut app, "ui-p2b-sweep");
            app.sweep_last.clear();
            app.sweep_q.items.clear();
            shot(&mut app, "ui-p2b-sweep-empty");
            app.sweep = Some(sweep::Sweep { queue: vec![s1, s2], next: 1, rows: vec![sweep::Row { setup: s1, fps: Some(43.6), low1_fps: Some(34.8), stutters_per_min: Some(0.2), score: Some(72.4) }] });
            let p = crate::parse::progress_line("[1:02] launch 1/1 scene 2/5 Measuring 40%", &crate::parse::Sensitive::default()).unwrap();
            app.view = Some(view::derive(Some(&p), Pack::V01Full, 62, 12_000));
            app.sweep_q.items = vec![s1, s2];
            shot(&mut app, "ui-p2b-sweep-active");
            app.sweep = None;
            app.view = None;
            app.sweep_q.items.clear();

            // System tabs.
            app.dest = Dest::System;
            app.system_tab = SystemTab::ThisPc;
            app.runtime_pick = RuntimePicker::new(vec![rt.clone(), vodka.clone()]);
            app.sst = ready_sst();
            app.sst.runtime.runtimes = vec![rt.clone(), copy.clone(), vodka.clone()];
            app.sst.runtime.default = DefaultRuntime::Valid { exe: rt.exe.clone(), index: 0 };
            app.sst.benchmark_copy.path = Some(bench_copy_path(&app));
            app.sys = Some(pages::SysInfo {
                gpus: vec![
                    pages::GpuLine { name: "AMD Radeon RX 9070".into(), vram_mb: 16304, driver: "32.0.21025.1024".into(), vendor_id: 0x1002, shared_mb: 8192 },
                    pages::GpuLine { name: "AMD Radeon(TM) Graphics".into(), vram_mb: 512, driver: "32.0.0".into(), vendor_id: 0x1002, shared_mb: 8192 },
                ],
                cpu: "AMD Ryzen 7 7800X3D 8-Core Processor".into(),
                ram_mb: Some(32768),
                os: "Windows 11, build 26200".into(),
                free_bytes: Some(139 * 1024 * 1024 * 1024),
            });
            shot(&mut app, "ui-p2b-system-this-pc");
            app.sys.as_mut().unwrap().free_bytes = Some(2 * 1024 * 1024 * 1024);
            shot(&mut app, "ui-p2b-system-this-pc-low-disk");
            app.sys.as_mut().unwrap().free_bytes = Some(139 * 1024 * 1024 * 1024);
            app.system_tab = SystemTab::GameSettings;
            app.runtime_pick = RuntimePicker::new(vec![rt.clone(), vodka.clone()]);
            app.setup = Setup::default();
            app.gs = Some(mbench_detect::gamesettings::parse("resolution=1920x1080\nupscaler_mode=quality\nframe_generation=2x\nray_tracing=on\npreset=high\nframe_rate=60\nreflex=on\nvsync=off\n"));
            shot(&mut app, "ui-p2b-system-game-settings");
            app.system_tab = SystemTab::Logs;
            app.shown = None;
            app.error = None;
            app.tool_tail = None;
            app.diag_msg.clear();
            app.log_lines = vec![
                pages::LogLine { t_ms: 61_802_000, level: "INFO".into(), src: "game".into(), code: String::new(), detail: "Run started. Test: Quick check, preset: Series X 1440p Balanced.".into() },
                pages::LogLine { t_ms: 61_834_000, level: "INFO".into(), src: "game".into(), code: String::new(), detail: "Saves backed up.".into() },
                pages::LogLine { t_ms: 61_840_000, level: "INFO".into(), src: "game".into(), code: String::new(), detail: "Game window in front. Recording frame times.".into() },
                pages::LogLine { t_ms: 61_900_000, level: "WARN".into(), src: "director".into(), code: "WEATHER".into(), detail: "Weather could not be verified in this scene.".into() },
                pages::LogLine { t_ms: 61_930_000, level: "INFO".into(), src: "game".into(), code: String::new(), detail: "Scene 4 of 5: Drive. Settling.".into() },
                pages::LogLine { t_ms: 61_940_000, level: "WARN".into(), src: "director".into(), code: "STALL".into(), detail: "Slow frame step at the start of the drive (54 ms).".into() },
            ];
            app.log_filter = pages::Filter::All;
            shot(&mut app, "ui-p2b-system-logs");
            let mut r = valid_report(33.8);
            r.crash = Some(crash_record());
            let mut s = shown_of("Full benchmark", "2026-12-15 09:05", r, None);
            s.status = Some(HistoryStatus::EndedEarly);
            s.status_text = "Ended early: Graphics device removed".into();
            app.shown = Some(s);
            app.tool_tail = Some("the launch tool stopped at <path> because the game did not reach the world before the time limit".into());
            app.diag_msg = "Diagnostics bundle saved. Its path is copied: attach that file to your report.".into();
            shot(&mut app, "ui-p2b-system-logs-crash");
            app.shown = None;
            app.tool_tail = None;
            app.diag_msg.clear();
            app.entries.clear();
        }

        // Kit demo screens (audited: must report zero layout violations).
        for (name, pointer, click, focus) in [("kit-demo", (-1, -1), false, None), ("kit-demo-focus", (80, 170), true, Some(crate::kit::id_of("btn-primary")))] {
            let mut cv = Canvas::new(th::BASE_W as u32, th::BASE_H as u32, 1.0);
            let mut st = UiState::new();
            st.audit = true;
            st.set_focus(focus);
            let input = FrameInput { pointer, click, ..Default::default() };
            cv.begin_frame(th::BG);
            let _ = {
                let mut ui = Ui::new(&mut cv, &mut st, input);
                kit::demo_screen(&mut ui);
                ui.finish()
            };
            let out = {
                let mut ui = Ui::new(&mut cv, &mut st, input);
                kit::demo_screen(&mut ui);
                ui.finish()
            };
            cv.end_frame();
            assert!(out.violations.is_empty(), "kit demo violations for {name}: {:?}", out.violations);
            assert!(write_shot(&dir, &format!("{name}.bmp"), &cv.snapshot_bmp()), "write {name}");
        }
        // Advanced overlay panel (the opt-in richer strip).
        let od = overlay::detail(&overlay::DetailInput {
            line: "Part 1/2   Scene 1/2   Measuring   42%   ETA ~4:30   elapsed 7:12",
            pct: 42,
            stage: Stage::Measuring,
            in_stage_ms: 12_000,
            launch: (1, 1),
            scene: (Some(1), Some(2)),
            scene_label: "Flight 1",
            scene_pct: Some(42),
            overall_pct: 37,
            part: "Part 1/2: v0.2 Flights",
            event: Some("scene 1 measured"),
            timing: overlay::SceneTimingView { current_s: Some(41), last_s: Some(65), avg_s: Some(62), done: 2 },
        });
        assert!(write_shot(&dir, "ui-overlay-advanced.bmp", &crate::hud::render_bmp(overlay::HudLevel::Advanced, &crate::hud::HudData::live(&od, None, false, Vec::new(), 432), 1.0)), "write ui-overlay-advanced");
        // SAFETY: the helper window of this test.
        let _ = unsafe { DestroyWindow(hwnd) };
    }

    


    #[test]
    fn start_controls_respect_profile_and_options() {
        with_app(|app| {
            assert_eq!(app.variant, Choice::Standard, "Standard is the default");
            frame(app, 1120, 1400);
            assert!(hit_named(app, "test-card-0").is_some());
            assert!(hit_named(app, "test-card-1").is_some());
            assert!(hit_named(app, "test-card-2").is_none(), "legacy cards are gone");
            assert!(hit_named(app, "test-card-3").is_none(), "motion/extra cards are gone");
            assert!(has_text(app, "Standard benchmark"));
            assert!(has_text(app, "About 12 minutes"));
            assert!(has_text(app, "Warm up shaders first (runs the first part once, not scored)"));
            assert!(!has_text(app, "adds about 10 minutes"), "the warm-up length varies with the benchmark's first part");
            assert!(tap_named(app, "test-card-1", 1120, 1400));
            assert_eq!(app.card, 1);
            frame(app, 1120, 1400);
            assert!(has_text(app, "Explosions only"));
            assert!(tap_named(app, "test-card-0", 1120, 1400));
            assert_eq!(app.card, 0);
            // One selector: Standard, Extended, Night, City skyline (Explosions only is its own card).
            frame(app, 1120, 1400);
            assert!(hit_named(app, "opt-quick").is_none(), "Quick mode checkbox is gone");
            for (i, (v, title, meta)) in [
                (Choice::Extended, "Extended benchmark", "About 15 minutes"),
                (Choice::Night, "Night benchmark", "About 12 minutes"),
                (Choice::Skyline, "City skyline", "About 17 minutes"),
            ]
            .into_iter()
            .enumerate()
            {
                assert!(tap_child(app, "run-length", i + 1, 1120, 1400), "{v:?}");
                assert_eq!(app.variant, v);
                frame(app, 1120, 1400);
                assert!(has_text(app, title) && has_text(app, meta), "{v:?}");
                assert!(violations(app).is_empty(), "{:?}", violations(app));
            }
            assert!(hit_by_id(app, k::child_id(k::id_of("run-length"), 4)).is_none(), "four entries on the benchmark card");
            // The selector sits in "1. Choose a test", right under the cards it changes and above
            // "2. Setup"; at 1120x800 it is on screen without scrolling.
            for (w, h) in [(1120, 1400), (1120, 800)] {
                frame(app, w, h);
                let card = hit_named(app, "test-card-0").expect("card");
                let sel = hit_by_id(app, k::child_id(k::id_of("run-length"), 3)).expect("selector");
                let setup = hit_by_id(app, k::child_id(k::id_of("setup-mode"), 0)).expect("setup mode");
                assert!(card.y + card.h <= sel.y && sel.y + sel.h < setup.y, "{card:?} {sel:?} {setup:?}");
                assert!(sel.y + sel.h <= h, "selector visible at {w}x{h}: {sel:?}");
                let toggle = hit_named(app, "opt-pm").expect("options");
                assert!(toggle.y > setup.y, "the checkboxes stay in 3. Options");
            }
            assert!(tap_child(app, "run-length", 0, 1120, 1400));
            assert_eq!(app.variant, Choice::Standard);
            frame(app, 1120, 1400);
            assert!(has_text(app, "Standard benchmark"));
            // Turning Explosions off hides its card; the active Standard card stays offered and selected.
            assert!(tap_named(app, "opt-fx", 1120, 1400));
            assert!(!app.fx && app.card == 0);
            assert!(app.offered.contains(&Pack::V02), "active v0.2 card stays offered: {:?}", app.offered);
            frame(app, 1120, 1400);
            assert!(hit_named(app, "test-card-0").is_some());
            assert!(hit_named(app, "test-card-1").is_none());
            // Ticking it back on keeps the v0.2 card active and offered too.
            assert!(tap_named(app, "opt-fx", 1120, 1400));
            assert!(app.fx && app.card == 0 && app.offered.contains(&Pack::V02));
            frame(app, 1120, 1400);
            assert!(hit_named(app, "test-card-0").is_some() && hit_named(app, "test-card-1").is_some());
            assert!(tap_named(app, "opt-fx", 1120, 1400));
            assert!(!app.fx && app.card == 0);
            // Console dropdown picks the exact option (not cycling).
            assert_eq!(app.setup.profile.console, Console::SeriesX);
            pick_option(app, "setup-console", 0, 1120, 1400);
            assert_eq!(app.setup.profile.console, Console::SeriesS);
            frame(app, 1120, 1400);
            // Resolution list for Series S has no 4K; exact selection 1080p then 1440p.
            assert!(tap_named(app, "setup-resolution", 1120, 1400));
            assert!(hit_by_id(app, k::child_id(k::id_of("setup-resolution"), 2)).is_none(), "Series S has no 4K option");
            let r1080 = k::child_id(k::id_of("setup-resolution"), 0);
            assert!(tap_id(app, r1080, 1120, 1400));
            assert_eq!(app.setup.profile.res, profile::Res::P1080);
            assert!(app.ui_state.borrow().open_select().is_none());
            frame(app, 1120, 1400);
            pick_option(app, "setup-resolution", 1, 1120, 1400);
            assert_eq!(app.setup.profile.res, profile::Res::P1440);
            frame(app, 1120, 1400);
            // Upscaler picks exactly Native (cycling from Balanced would have picked Performance).
            assert_eq!(app.setup.upscaler, profile::Upscaler::Balanced);
            pick_option(app, "setup-upscaler", 0, 1120, 1400);
            assert_eq!(app.setup.upscaler, profile::Upscaler::Native);
            frame(app, 1120, 1400);
            assert!(tap_named(app, "opt-pm", 1120, 1400));
            assert!(!app.pm);
            frame(app, 1120, 1400);
            for _ in 0..3 {
                assert!(tap_named(app, "opt-hud", 1120, 1400));
                frame(app, 1120, 1400);
            }
            assert!(!app.hud.on(), "Strip, Advanced, Full, then Off");
            // My settings: resolution and upscaler are disabled, console stays available, plain warning shown.
            frame(app, 1120, 1400);
            assert!(tap_child(app, "setup-mode", 1, 1120, 1400));
            assert!(app.setup.my_settings);
            frame(app, 1120, 1400);
            assert!(hit_named(app, "setup-resolution").is_none());
            assert!(hit_named(app, "setup-upscaler").is_none());
            assert!(hit_named(app, "setup-console").is_some());
            assert!(has_text(app, "not comparable"));
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    #[test]
    fn setup_warns_when_the_fixed_preset_exceeds_the_monitor() {
        with_app(|app| {
            // Default Setup = Series X 1440p on a 1920x1080 monitor: warning suggesting 1080p.
            app.monitor_px = Some((1920, 1080));
            frame(app, 1120, 1400);
            let all = texts(app).join("\n");
            assert!(all.contains("1440p (2K) is larger than this monitor (1920x1080)"), "{all}");
            assert!(all.contains("Choose 1080p or My settings"), "{all}");
            // 4K on a 1440p monitor: warning suggesting 1440p.
            app.setup = app.setup.with_res(profile::Res::P2160);
            app.monitor_px = Some((2560, 1440));
            frame(app, 1120, 1400);
            let all = texts(app).join("\n");
            assert!(all.contains("4K is larger than this monitor (2560x1440)"), "{all}");
            assert!(all.contains("Choose 1440p (2K) or My settings"), "{all}");
            // My settings override: no preset warning.
            app.setup.my_settings = true;
            frame(app, 1120, 1400);
            let all = texts(app).join("\n");
            assert!(!all.contains("is larger than this monitor"), "{all}");
            assert!(all.contains("not comparable"));
            // A fitting preset does not warn, nor does an unknown monitor.
            app.setup.my_settings = false;
            app.setup = app.setup.with_res(profile::Res::P1080);
            frame(app, 1120, 1400);
            assert!(!texts(app).join("\n").contains("is larger than this monitor"));
            app.monitor_px = None;
            app.setup = app.setup.with_res(profile::Res::P1440);
            frame(app, 1120, 1400);
            assert!(!texts(app).join("\n").contains("is larger than this monitor"));
        });
    }

    #[test]
    fn window_init_is_per_monitor_v2_aware_and_fits_the_work_area() {
        let src = include_str!("ui.rs");
        let aware = src.find("SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)").expect("per-monitor v2 awareness");
        let create = src.find("CreateWindowExW(WINDOW_EX_STYLE(0), class, w!(\"Medusa Bench\")").expect("launcher window creation");
        assert!(aware < create, "DPI awareness is set before any window exists");
        assert!(src.contains("WM_DPICHANGED"));
        assert!(src.contains("WM_MOVE => refresh_monitor_metrics(h)"));
        assert!(src.contains("initial_client_size(") && src.contains("min_client_size(") && src.contains("clamp_restored_with_dpi("));
        assert_eq!(window_dpi(HWND::default()), system_dpi(), "unknown window DPI falls back to the system DPI");
    }

    /// e5/e1: a same-DPI move between monitors of different resolution updates
    /// the cached monitor size; the restored minimum uses the destination
    /// monitor's DPI and work area.
    #[test]
    fn monitor_change_same_dpi_and_restore_min_use_the_destination() {
        let small = min_window_size_for(96, Some((1024, 600)));
        let big = min_window_size_for(96, Some((2560, 1440)));
        assert_ne!(small, big, "same DPI, different resolution: minimum differs");
        assert!(small.1 < big.1, "smaller work area gives a smaller minimum height");
        let mons = [((0, 0, 1920, 1040), 96u32), ((1920, 0, 4480, 1440), 192u32)];
        let saved = crate::winstate::Place { x: 2000, y: 100, w: 400, h: 300 };
        let p = crate::winstate::clamp_restored_with_dpi(&saved, &mons, |dpi, ww, wh| min_window_size_for(dpi, Some((ww, wh)))).expect("restored");
        let at192 = min_window_size_for(192, Some((2560, 1440)));
        assert_eq!((p.w, p.h), at192, "minimum computed at the destination monitor's DPI");
        assert!(p.h > big.1, "the 192 DPI destination minimum is larger than the 96 DPI one");
        assert_eq!(crate::winstate::monitor_index(&saved, &[mons[0].0, mons[1].0]), Some(1));
    }

    #[test]
    fn explosions_only_hides_the_standard_extended_control() {
        with_app(|app| {
            app.fx = true;
            app.fill_picker();
            app.variant = Choice::Extended; // Extended chosen on the v0.2 card
            app.card = 1; // Explosions only
            frame(app, 1120, 1400);
            assert!(hit_by_id(app, k::child_id(k::id_of("run-length"), 0)).is_none(), "Standard/Extended hidden for Explosions only");
            assert!(hit_by_id(app, k::child_id(k::id_of("run-length"), 1)).is_none());
            assert!(hit_named(app, "opt-fx").is_none(), "Include Explosions hidden for Explosions only");
            assert!(!has_text(app, "Include Explosions"), "toggle label hidden with its control");
            let all = texts(app).join("\n");
            assert!(all.contains("one fixed scene"), "neutral hint shown: {all}");
            assert!(!all.contains("Extended: every flight"), "{all}");
            assert!(!all.contains("Standard: every flight"), "{all}");
            assert!(has_text(app, "Explosions only"));
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            // Unticking cannot hide the active Explosions only card even if the action is reached directly.
            app.act(Act::ToggleFx);
            assert!(app.fx && app.card == 1 && app.offered.contains(&Pack::V02Fx));
            // Back on the v0.2 card the choice and the Include Explosions toggle return.
            app.card = 0;
            frame(app, 1120, 1400);
            assert!(hit_by_id(app, k::child_id(k::id_of("run-length"), 1)).is_some());
            assert!(has_text(app, Choice::Extended.title()));
            assert!(hit_named(app, "opt-fx").is_some(), "Include Explosions shown on the v0.2 card");
            assert!(has_text(app, "Include Explosions"));
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    #[test]
    fn dropdown_keyboard_reaches_rows_hidden_past_eight() {
        with_app(|app| {
            let mut entries = Vec::new();
            for n in 0..12 {
                entries.push(hentry(&format!("2026-12-{n:02} 10:00"), &format!("Test {n:02}"), "v02", PathBuf::from(format!("runs/r{n}")), HistoryStatus::Valid, Some(70.0), Some(40.0), Some(30.0)));
            }
            app.entries = entries;
            app.dest = Dest::Results;
            app.results_tab = ResultsTab::History;
            app.hist_loading = false;
            frame(app, 1120, 1400);
            assert!(tap_named(app, "hist-filter", 1120, 1400));
            let id = k::id_of("hist-filter");
            assert_eq!(app.ui_state.borrow().open_select(), Some(id));
            frame(app, 1120, 1400);
            // 13 options (All tests + 12 labels); only 8 rows are visible at once.
            assert!(hit_by_id(app, k::child_id(id, 0)).is_some());
            assert!(hit_by_id(app, k::child_id(id, 12)).is_none(), "last option starts hidden");
            assert_eq!(app.ui_state.borrow().focus, Some(k::child_id(id, 0)));
            for step in 1..=12usize {
                assert!(app.key(40), "Down moves to option {step}");
                frame(app, 1120, 1400);
                assert_eq!(app.ui_state.borrow().focus, Some(k::child_id(id, step)), "focus option {step}");
                assert!(hit_by_id(app, k::child_id(id, step)).is_some(), "option {step} scrolled into view");
                assert_eq!(app.ui_state.borrow().open_select(), Some(id), "list stays open");
            }
            // The hidden last row is now focused and visible; Enter chooses it.
            assert!(app.key(13), "Enter chooses the focused option");
            frame(app, 1120, 1400);
            assert_eq!(app.hist_filter, 12);
            assert!(app.ui_state.borrow().open_select().is_none());
            // Up also wraps from the first row to the hidden last row and back.
            assert!(tap_named(app, "hist-filter", 1120, 1400));
            frame(app, 1120, 1400);
            assert_eq!(app.ui_state.borrow().focus, Some(k::child_id(id, 12)), "opened on the selected last option");
            assert!(hit_by_id(app, k::child_id(id, 12)).is_some());
            assert!(app.key(38), "Up wraps to the previous option");
            frame(app, 1120, 1400);
            assert_eq!(app.ui_state.borrow().focus, Some(k::child_id(id, 11)));
            assert!(hit_by_id(app, k::child_id(id, 11)).is_some());
            for _ in 0..11 {
                assert!(app.key(38));
            }
            frame(app, 1120, 1400);
            assert_eq!(app.ui_state.borrow().focus, Some(k::child_id(id, 0)));
            assert!(hit_by_id(app, k::child_id(id, 0)).is_some(), "first row scrolled back into view");
            assert!(app.key(38), "Up from the first option wraps to the last");
            frame(app, 1120, 1400);
            assert_eq!(app.ui_state.borrow().focus, Some(k::child_id(id, 12)));
            assert!(hit_by_id(app, k::child_id(id, 12)).is_some());
            assert_eq!(app.ui_state.borrow().open_select(), Some(id));
            assert!(app.key(27));
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    #[test]
    fn dropdowns_close_on_esc_outside_and_keyboard_selects_exactly() {
        with_app(|app| {
            frame(app, 1120, 1400);
            // Esc closes an open dropdown without changing the value.
            assert!(tap_named(app, "setup-console", 1120, 1400));
            assert!(app.ui_state.borrow().open_select().is_some());
            assert!(hit_by_id(app, k::child_id(k::id_of("setup-console"), 0)).is_some());
            assert!(app.key(27), "Esc closes the open list");
            assert!(app.ui_state.borrow().open_select().is_none());
            frame(app, 1120, 1400);
            assert!(hit_by_id(app, k::child_id(k::id_of("setup-console"), 0)).is_none());
            assert_eq!(app.setup.profile.console, Console::SeriesX);
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            // Outside click closes without changing.
            assert!(tap_named(app, "setup-upscaler", 1120, 1400));
            assert!(app.ui_state.borrow().open_select().is_some());
            click_at(app, (4, 4), 1120, 1400);
            assert!(app.ui_state.borrow().open_select().is_none());
            assert_eq!(app.setup.upscaler, profile::Upscaler::Balanced);
            frame(app, 1120, 1400);
            // Opening a second dropdown: the first click closes the first list and opens nothing.
            assert!(tap_named(app, "setup-console", 1120, 1400));
            assert_eq!(app.ui_state.borrow().open_select(), Some(k::id_of("setup-console")));
            let res_hit = hit_named(app, "setup-resolution").expect("resolution field");
            click_at(app, (res_hit.x + res_hit.w / 2, res_hit.y + res_hit.h / 2), 1120, 1400);
            assert!(app.ui_state.borrow().open_select().is_none(), "clicking another field only closes the open list");
            assert_eq!(app.setup.profile.console, Console::SeriesX);
            frame(app, 1120, 1400);
            pick_option(app, "setup-resolution", 2, 1120, 1400);
            assert_eq!(app.setup.profile.res, profile::Res::P2160);
            // Keyboard: open console, move the focus to Series S and press Enter.
            frame(app, 1120, 1400);
            assert!(tap_named(app, "setup-console", 1120, 1400));
            assert_eq!(app.ui_state.borrow().focus, Some(k::child_id(k::id_of("setup-console"), 1)));
            assert!(app.key(38), "Up moves to the other option");
            assert_eq!(app.ui_state.borrow().focus, Some(k::child_id(k::id_of("setup-console"), 0)));
            assert!(app.key(13), "Enter chooses the focused option");
            let _ = app.render_to_canvas(1120, 1400);
            assert_eq!(app.setup.profile.console, Console::SeriesS);
            assert!(app.ui_state.borrow().open_select().is_none());
            frame(app, 1120, 1400);
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    #[test]
    fn tool_error_tail_is_shown_in_the_notice_panel() {
        with_app(|app| {
            app.error = Some("TOOL_EXIT".into());
            app.tool_tail = Some("Error: the launch tool stopped at <path> (exit 3)".into());
            frame(app, 1120, 1300);
            let all = texts(app).join("\n");
            assert!(all.contains("Last tool output: Error: the launch tool stopped at <path> (exit 3)"), "{all}");
            assert!(hit_named(app, "notice-recover").is_some());
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    #[test]
    fn ended_early_why_card_also_shows_a_tool_error_tail() {
        with_app(|app| {
            let mut r = valid_report(33.8);
            r.scenes.truncate(2);
            r.expected_scenes = 5;
            r.missing_scenes = vec![2, 3, 4];
            r.crash = Some(crash_record());
            let mut s = shown_of("Full benchmark", "2026-12-15 09:05", r, None);
            s.status = Some(HistoryStatus::EndedEarly);
            s.status_text = "Ended early: Graphics device removed".into();
            app.shown = Some(s);
            app.error = Some("TOOL_EXIT".into());
            app.tool_tail = Some("tool failed at <path>".into());
            app.dest = Dest::Results;
            app.results_tab = ResultsTab::Summary;
            frame(app, 1120, 1300);
            assert!(has_text(app, "Last tool output: tool failed at <path>"));
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    #[test]
    fn export_lbshare_writes_a_file_for_a_real_fixture_run() {
        use mbench_testkit as tk;
        fn copy_into(src: &std::path::Path, rel_parent: &str, root: &std::path::Path) {
            for e in std::fs::read_dir(src).unwrap().flatten() {
                let p = e.path();
                let rel = format!("{rel_parent}/{}", e.file_name().to_string_lossy());
                if p.is_dir() {
                    tk::mkdir(root, &rel);
                    copy_into(&p, &rel, root);
                } else {
                    let dst = tk::put(root, &rel, b"");
                    tk::copy(&p, &dst);
                }
            }
        }
        let tmp = tk::temp();
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../mbench-score/tests/fixtures/director-1797090671112");
        tk::mkdir(tmp.path(), "run");
        let run = tmp.path().join("run");
        copy_into(&src, "run", tmp.path());
        let fake = mbench_testkit::FakeProfile::new();
        match export_lbshare(&fake.host_env(), &run) {
            Ok((path, reused)) => {
                assert!(!reused);
                assert_eq!(path, run.join("result.lbshare"));
                assert!(path.is_file());
                assert!(run.join("result.png").is_file());
                let first = std::fs::read(&path).unwrap();
                // A second export reuses the first file: same bytes, same submission id, no copy.
                let (again, reused) = export_lbshare(&fake.host_env(), &run).unwrap();
                assert!(reused);
                assert_eq!(again, path);
                assert_eq!(std::fs::read(&again).unwrap(), first);
                assert!(!run.join("result-1.lbshare").exists());
            }
            Err(e) => assert!(!e.is_empty() && !e.contains('\\') && !e.contains('/'), "{e}"),
        }
        // A share file already in the folder is reused as it is: same bytes (same submission
        // id), no `result-1` copy, whatever the second export would have built.
        // The fixture records no adapter, so any GPU in the file is kept.
        let card = mbench_score::build_card(&[mbench_score::load::load_run(&run, None)], None);
        let doc = mbench_score::share::to_json(&mbench_score::share::from_card(&card, &mbench_score::share::new_submission_id()));
        tk::overwrite(&run.join("result.lbshare"), &doc);
        for _ in 0..2 {
            let (path, reused) = export_lbshare(&fake.host_env(), &run).expect("reuse");
            assert!(reused);
            assert_eq!(path, run.join("result.lbshare"));
            assert_eq!(std::fs::read_to_string(&path).unwrap(), doc);
        }
        assert!(!run.join("result-1.lbshare").exists());
        // An unreadable file is never replaced silently.
        tk::overwrite(&run.join("result.lbshare"), b"not a share file");
        assert!(export_lbshare(&fake.host_env(), &run).unwrap_err().contains("could not be read"));
        assert!(!run.join("result-1.lbshare").exists());
    }


    /// 0.1.4: a part of a benchmark saved before 0.1.4 (no id anywhere) exports as
    /// `mbench-share/4`: one id is minted once for the whole benchmark, in its
    /// `session.json`, and every part's file carries it with its own place; a part's
    /// older /3 file is rebuilt once with the same submission id, then reused.
    #[test]
    fn export_writes_one_benchmark_id_for_all_parts_and_rebuilds_an_older_file_once() {
        use mbench_testkit as tk;
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../mbench-score/tests/fixtures/director-1797090671112");
        let tmp = tk::temp();
        let day = tmp.path();
        let launch = "director-1797090671112";
        tk::put(day, &format!("{launch}/session.json"), format!(r#"{{"schema": "mbench-session/1", "parts": [{{"folder": "{launch}-p1", "pack_id": "v02", "first_scene": 0, "scenes": 2}}, {{"folder": "{launch}-p2", "pack_id": "v02-drive", "first_scene": 2, "scenes": 1}}]}}"#));
        let parts: Vec<PathBuf> = (1..=2)
            .map(|k| {
                let d = format!("{launch}-p{k}");
                // The scored run-folder layout of the fixture (as mbench-score's tests lay it out).
                for (from, to) in [("director.txt", "vh/lbench-director.log"), ("vicehook.txt", "vh/ViceHook.log"), ("meter.txt", "logs/play.log"), ("summary.json", "summary.json")] {
                    tk::put(day, &format!("{d}/{to}"), std::fs::read(fixture.join(from)).unwrap());
                }
                tk::put(day, &format!("{d}/session-part.json"), format!(r#"{{"schema":"mbench-session-part/1","launch_folder":"{launch}","part":{k},"of":2}}"#));
                let rec = mbench_score::record::PackRunRecord::new(if k == 1 { "v02" } else { "v02-drive" }, &"a".repeat(64), 1797090671112, Some(0));
                tk::put(day, &format!("{d}/pack-run.json"), rec.to_json());
                day.join(d)
            })
            .collect();
        // Part 1 already has a share file from 0.1.3 (`mbench-share/3`, no session).
        let card = mbench_score::build_card(&[mbench_score::load::load_run(&parts[0], None)], None);
        assert!(card.score.is_some() && !card.partial, "the fixture scores in this layout");
        let mut v3 = mbench_score::share::from_card(&card, "fedcba9876543210fedcba9876543210");
        v3.schema = mbench_score::share::SCHEMA_V3.into();
        tk::put(&parts[0], "result.lbshare", mbench_score::share::to_json(&v3));
        assert!(mbench_score::share::parse(&std::fs::read_to_string(parts[0].join("result.lbshare")).unwrap()).is_some(), "a valid /3 file");
        let fake = mbench_testkit::FakeProfile::new();
        let read = |d: &std::path::Path| mbench_score::share::parse(&std::fs::read_to_string(d.join("result.lbshare")).unwrap()).expect("parses");
        if let Err(e) = share_doc_of(&fake.host_env(), &parts[0], crate::report::gpu_for_dir(&parts[0]).0, "fedcba9876543210fedcba9876543210", None) {
            panic!("the part can be shared: {e}");
        }
        let (_, kept) = export_lbshare(&fake.host_env(), &parts[0]).expect("export part 1");
        assert!(!kept, "the /3 file is rebuilt");
        let d1 = read(&parts[0]);
        assert_eq!((d1.schema.as_str(), d1.submission_id.as_str()), (mbench_score::share::SCHEMA, "fedcba9876543210fedcba9876543210"), "same submission id");
        let s1 = d1.session.clone().expect("a session");
        assert_eq!((s1.test.as_str(), s1.explosions, s1.part, s1.of), ("standard", false, 1, 2));
        let index = std::fs::read_to_string(day.join(launch).join("session.json")).unwrap();
        assert!(index.contains(&format!("\"session_id\": \"{}\"", s1.id)) && index.contains("\"folder\": \"director-1797090671112-p2\""), "the id is kept for the whole benchmark: {index}");
        let (_, kept2) = export_lbshare(&fake.host_env(), &parts[1]).expect("export part 2");
        assert!(!kept2);
        let s2 = read(&parts[1]).session.expect("a session");
        assert_eq!((s2.id.as_str(), s2.part, s2.of), (s1.id.as_str(), 2, 2), "one id for every part");
        assert_ne!(read(&parts[1]).submission_id, d1.submission_id);
        // Once rebuilt, the file is reused as it is.
        let before = std::fs::read(parts[0].join("result.lbshare")).unwrap();
        assert!(export_lbshare(&fake.host_env(), &parts[0]).unwrap().1);
        assert_eq!(std::fs::read(parts[0].join("result.lbshare")).unwrap(), before);
        // A plain run folder (no benchmark) writes `session: null`.
        let plain = tk::mkdir(day, "director-1797090671199");
        for (from, to) in [("director.txt", "vh/lbench-director.log"), ("vicehook.txt", "vh/ViceHook.log"), ("meter.txt", "logs/play.log"), ("summary.json", "summary.json")] {
            tk::put(&plain, to, std::fs::read(fixture.join(from)).unwrap());
        }
        tk::put(&plain, "pack-run.json", mbench_score::record::PackRunRecord::new("v02", &"a".repeat(64), 1797090671199, Some(0)).to_json());
        export_lbshare(&fake.host_env(), &plain).expect("export plain");
        assert!(std::fs::read_to_string(plain.join("result.lbshare")).unwrap().contains("\"session\": null"));
    }

    #[test]
    fn export_lbshare_rebuilds_an_older_file_once_when_the_recorded_gpu_differs() {
        use mbench_testkit as tk;
        const ADAPTER: &str = r#"{"attrs":{"adapter":{"device_id":30032,"name":"AMD Radeon RX 9070","umd_version":"32.0.21025.1024","vendor_id":4098,"vram_mb":16191},"comparable":true,"schema":"mbench-log/1"},"code":"RUN_START","level":"INFO"}"#;
        let fake = mbench_testkit::FakeProfile::new();
        let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../mbench-score/tests/fixtures");
        for name in ["clancy-1797509522856", "director-1797090671112", "director-1797091714343", "director-1797092210777"] {
            let tmp = tk::temp();
            let run = tk::mkdir(tmp.path(), "run");
            for e in std::fs::read_dir(fixtures.join(name)).unwrap().flatten() {
                let dst = tk::put(&run, &e.file_name().to_string_lossy(), b"");
                tk::copy(&e.path(), &dst);
            }
            tk::put(&run, "lbench.log.jsonl", ADAPTER);
            // A file from an older build that took another PC's card and driver.
            let card = mbench_score::build_card(&[mbench_score::load::load_run(&run, None)], Some(mbench_score::GpuInfo { name: "Old PC GPU".into(), vendor_id: "0x10de".into(), device_id: "0x0001".into(), driver: Some("1.0".into()) }));
            let mut old = mbench_score::share::from_card(&card, &mbench_score::share::new_submission_id());
            old.hw.gpu_name = Some("Old PC GPU".into());
            old.hw.driver = Some("1.0".into());
            tk::put(&run, "result.lbshare", mbench_score::share::to_json(&old));
            let recorded = report::gpu_for_dir(&run).0;
            assert_eq!(recorded.as_ref().map(|g| g.name.as_str()), Some("AMD Radeon RX 9070"));
            assert!(share_gpu_outdated(&old, recorded.as_ref()), "{name}");
            let before = std::fs::read(run.join("result.lbshare")).unwrap();
            let (path, kept) = export_lbshare(&fake.host_env(), &run).expect("export");
            let doc = mbench_score::share::parse(&std::fs::read_to_string(&path).unwrap()).unwrap();
            assert_eq!(doc.submission_id, old.submission_id, "{name}: the id is kept");
            if kept {
                // The run cannot be rebuilt (these fixtures do not score): the older file stays as it was.
                assert_eq!(std::fs::read(&path).unwrap(), before, "{name}");
            } else {
                assert_eq!(doc.hw.gpu_name.as_deref(), Some("AMD Radeon RX 9070"), "{name}");
                assert_eq!(doc.hw.driver.as_deref(), Some("32.0.21025.1024"), "{name}");
                assert!(export_lbshare(&fake.host_env(), &run).unwrap().1, "{name}: reused once rebuilt");
            }
            assert!(!run.join("result-1.lbshare").exists());
            // A file that already matches the recorded card and driver is not outdated.
            let mut fixed = old.clone();
            fixed.hw.gpu_name = Some("AMD Radeon RX 9070".into());
            fixed.hw.driver = Some("32.0.21025.1024".into());
            assert!(!share_gpu_outdated(&fixed, recorded.as_ref()));
            assert!(!share_gpu_outdated(&old, None), "no recorded adapter: keep the file");
        }
    }

    fn hpart(dir: PathBuf, pack_id: &str, label: &str, score: Option<f64>, fps: Option<f64>, low: Option<f64>, status: HistoryStatus) -> crate::history::HistoryPart {
        crate::history::HistoryPart {
            dir,
            pack_id: pack_id.into(),
            test_label: label.into(),
            score,
            rendered_fps: fps,
            overall_fps: fps,
            low1_fps: low,
            p99_ms: Some(27.9),
            partial: status == HistoryStatus::Partial,
            valid: status != HistoryStatus::Invalid,
            status,
            status_text: "All scenes measured".into(),
            quick: false,
            personal: false,
            fps_basis: report::FpsBasis::Rendered,
            comparability: Some("k".into()),
            settings_label: "Series X, 1440p, Balanced".into(),
            runtime_label: "larp v1.3.1-amd-rc.3".into(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn hentry(when: &str, test_label: &str, pack_id: &str, dir: PathBuf, status: HistoryStatus, score: Option<f64>, fps: Option<f64>, low: Option<f64>) -> HistoryEntry {
        let score_text = score.map_or_else(|| "-".to_string(), |v| format!("{v:.1}"));
        let fps_text = fps.map_or_else(|| "-".to_string(), crate::chart::fps_label);
        let low1_text = low.map_or_else(|| "-".to_string(), crate::chart::fps_label);
        HistoryEntry {
            when: when.into(),
            launch_ms: 0,
            tz_min: None,
            test_label: test_label.into(),
            pack_id: pack_id.into(),
            quick: false,
            personal: false,
            status,
            status_text: "All scenes measured".into(),
            dir,
            parts: Vec::new(),
            declared_parts: Vec::new(),
            chained: false,
            score,
            rendered_fps: fps,
            overall_fps: fps,
            low1_fps: low,
            p99_ms: Some(27.9),
            score_text,
            fps_text,
            low1_text,
            settings_label: "Series X, 1440p, Balanced".into(),
            runtime_label: "larp v1.3.1-amd-rc.3".into(),
            comparability: Some("k".into()),
            fps_basis: Some(report::FpsBasis::Rendered),
            online: crate::online::Online::default(),
        }
    }

    #[test]
    fn previous_for_a_single_run_finds_a_comparable_part_in_an_older_chained_entry() {
        let single_dir = PathBuf::from(r"C:\Larp\runs\single");
        let part_dir = PathBuf::from(r"C:\Larp\runs\full\p0");
        let other_dir = PathBuf::from(r"C:\Larp\runs\old-single");
        let single = hentry("2026-12-15 10:33", "Quick check", "v02", single_dir, HistoryStatus::Valid, Some(72.4), Some(43.6), Some(34.8));
        let mut chained = hentry("2026-12-14 20:00", "Full benchmark", "v02+v02-drive", PathBuf::from(r"C:\Larp\runs\full"), HistoryStatus::Valid, None, None, None);
        chained.chained = true;
        chained.tz_min = Some(120);
        chained.parts = vec![
            hpart(part_dir.clone(), "v02", "v0.2 Flights", Some(72.4), Some(43.6), Some(34.8), HistoryStatus::Valid),
            hpart(PathBuf::from(r"C:\Larp\runs\full\p1"), "v02-drive", "v0.2 Driving", Some(70.1), Some(45.1), Some(35.0), HistoryStatus::Valid),
        ];
        let older = hentry("2026-12-13 08:00", "Quick check", "v02", other_dir.clone(), HistoryStatus::Valid, Some(71.0), Some(42.0), Some(33.0));
        let entries = vec![single, chained, older];
        assert_eq!(previous_for(&entries, 0, "v02", false, Some("k"), false), Some((part_dir, Some(120), "2026-12-14 20:00".to_string())), "single run matches the v02 part in the older chained entry");
        // Without a matching part, the next older single run with the same pack is used.
        let mut entries2 = entries;
        entries2[1].parts.clear();
        assert_eq!(previous_for(&entries2, 0, "v02", false, Some("k"), false), Some((other_dir, None, "2026-12-13 08:00".to_string())));
        // A personal run does not match.
        entries2[2].personal = true;
        assert_eq!(previous_for(&entries2, 0, "v02", false, Some("k"), false), None);
    }

    #[test]
    fn details_shows_scenes_chart_stutter_and_all_setup_rows() {
        with_app(|app| {
            let mut r = valid_report(43.6);
            r.series = vec![(0, 24.0, 20.0), (1, 28.0, 26.0), (2, 31.0, 29.0)];
            r.windows = vec![report::WinRow { scene: 0, secs: 10.0, hitches: 2 }, report::WinRow { scene: 1, secs: 12.5, hitches: 4 }];
            for n in 0..22 {
                r.setup.push((format!("Setting {n}"), format!("value {n}")));
            }
            app.shown = Some(shown_of("Quick check", "2026-12-15 10:33", r, None));
            app.dest = Dest::Results;
            app.results_tab = ResultsTab::Details;
            frame(app, 1120, 1400);
            let all = texts(app).join("\n");
            for needle in ["Frames per second by scene", "white tick: 1% low", "Flight 1", "61.2 fps", "Frame time over the run", "Each point is one measured stretch of play.", "Dashed line: p99 frame time", "Stutters over the run", "6 frames over 50 ms in 2 measured stretches. The worst are in Flight 2.", "Hardware and settings", "Setting 0", "Setting 21", "Test GPU 9000", "Driver"] {
                assert!(all.contains(needle), "missing {needle:?} in {all}");
            }
            assert!(violations(app).is_empty(), "{:?}", violations(app));

            let mut one = valid_report(40.0);
            one.series = vec![(0, 25.0, 20.0)];
            one.windows = vec![report::WinRow { scene: 0, secs: 10.0, hitches: 1 }];
            app.shown = Some(shown_of("Quick check", "2026-12-15 10:33", one, None));
            frame(app, 1120, 1400);
            assert!(has_text(app, "Only one stretch was measured, so the line is flat."));
            assert!(violations(app).is_empty(), "{:?}", violations(app));

            app.shown = Some(shown_of("Quick check", "2026-12-15 10:33", Report::empty(), None));
            frame(app, 1120, 1200);
            let empty = texts(app).join("\n");
            assert!(empty.contains("No scene results were recorded in this run."), "{empty}");
            assert!(empty.contains("No frame times were recorded for this run."), "{empty}");
            assert!(empty.contains("No stutter data was recorded for this run."), "{empty}");
            assert!(empty.contains("not recorded in this run"), "{empty}");
            assert!(violations(app).is_empty(), "{:?}", violations(app));

            let mut cur = valid_report(43.6);
            cur.gpu_source = report::GpuSource::CurrentMachine;
            cur.gpu = Some(report::GpuCard { name: "CURRENT PNG GPU".into(), vendor_id: "0x10de".into(), device_id: "0x0001".into(), driver: Some("99.99".into()) });
            cur.setup.clear();
            app.shown = Some(shown_of("Quick check", "2026-12-15 10:33", cur, None));
            frame(app, 1120, 1200);
            let all = texts(app).join("\n");
            assert!(!all.contains("CURRENT PNG GPU"), "{all}");
            assert!(all.contains("not recorded in this run"), "{all}");
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    /// 0.1.3 fault: "Include Explosions" stayed active for City skyline, which has
    /// no explosions part. It is shown disabled and unticked in the same place.
    #[test]
    fn include_explosions_is_disabled_in_place_for_city_skyline() {
        with_app(|app| {
            app.offered = args::offered_with(true, |_| true);
            app.card = CARD_V02;
            app.fx = true;
            app.variant = Choice::Standard;
            let label_at = |app: &App| app.last_frame.borrow().texts.iter().find(|t| t.text == "Include Explosions").map(|t| t.rect);
            frame(app, 1120, 1400);
            assert!(hit_named(app, "opt-fx").is_some(), "active on Standard");
            let on = label_at(app).expect("label on Standard");
            app.variant = Choice::Skyline;
            frame(app, 1120, 1400);
            assert!(hit_named(app, "opt-fx").is_none(), "not clickable for City skyline");
            let sky = label_at(app).expect("label kept for City skyline");
            assert_eq!(on, sky, "no layout jump");
            let t = app.toggles().into_iter().find(|t| t.0 == "opt-fx").unwrap();
            assert!(!t.2 && !t.5, "unticked and disabled: {:?}", (t.2, t.5));
            let _ = tap_named(app, "opt-fx", 1120, 1400);
            assert!(app.fx, "a click changes nothing; the choice for the other tests is kept");
            app.variant = Choice::Night;
            let t = app.toggles().into_iter().find(|t| t.0 == "opt-fx").unwrap();
            assert!(t.2 && t.5);
        });
    }

    /// 0.1.3 fault: the running screen's "Run:" showed the first part's name for
    /// Night and City skyline but the test name for Extended. Always the test name.
    #[test]
    fn running_run_fact_is_always_the_test_name() {
        with_app(|app| {
            for c in [Choice::Standard, Choice::Extended, Choice::Night, Choice::Skyline, Choice::ExplosionsOnly] {
                for fx in [false, true] {
                    let parts = c.parts(fx);
                    app.chain_choice = c;
                    app.session = if parts.len() > 1 { parts.clone() } else { Vec::new() };
                    app.chain = if parts.len() > 1 { vec![parts[0]] } else { parts.clone() };
                    app.chain_i = 0;
                    assert_eq!(app.run_test_label(), c.title(), "{c:?} {fx}");
                }
            }
            app.session.clear();
            app.chain.clear();
        });
    }

    #[test]
    fn details_render_config_block_shows_for_new_runs_and_old_runs_stay_clean() {
        with_app(|app| {
            let old = valid_report(43.6);
            app.shown = Some(shown_of("Quick check", "2026-12-15 10:33", old, None));
            app.dest = Dest::Results;
            app.results_tab = ResultsTab::Details;
            frame(app, 1120, 1400);
            let all = texts(app).join("\n");
            assert!(!all.contains("Render config"), "{all}");
            assert!(violations(app).is_empty(), "{:?}", violations(app));

            let mut new = valid_report(43.6);
            new.render_config = Some(mbench_score::render::RenderConfig {
                rt: Some("on".into()),
                upscaler: Some("fsr31".into()),
                upscaler_version: Some("4.1.2".into()),
                optiscaler_version: Some("0.9.5-final".into()),
                mode: Some("balanced".into()),
                ratio: None,
                internal: None,
                output: Some("2560x1440".into()),
                frame_gen_on: Some(true),
                frame_gen_factor: Some("2x".into()),
                frame_gen_generator: Some("xefg".into()),
                anti_lag: Some("off".into()),
            });
            app.shown = Some(shown_of("Quick check", "2026-12-15 10:33", new, None));
            frame(app, 1120, 1600);
            let all = texts(app).join("\n");
            for want in [
                "Render config",
                "Ray tracing",
                "Upscaler",
                "FSR 3.1 4.1.2 (OptiScaler 0.9.5-final)",
                "Upscaler mode",
                "Balanced",
                "Render resolution",
                "2560x1440 output; render size not reported",
                "Frame generation",
                "On (2x, XeFG)",
                "Anti-Lag 2",
            ] {
                assert!(all.contains(want), "missing {want:?} in {all}");
            }
            // 0.1.3: no raw "- >" or comma-joined token lists.
            assert!(!all.contains("- > ") && !all.contains("on, 2x, xefg"), "{all}");
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    #[test]
    fn details_render_config_shows_the_fixed_preset_mismatch_warning() {
        with_app(|app| {
            let mut new = valid_report(43.6);
            new.preset = Some("1440p-balanced-fg-off".into());
            new.render_config = Some(mbench_score::render::RenderConfig {
                rt: None,
                upscaler: Some("fsr31".into()),
                upscaler_version: Some("4.1.2".into()),
                optiscaler_version: None,
                mode: Some("balanced".into()),
                ratio: None,
                internal: None,
                output: Some("2560x1440".into()),
                frame_gen_on: Some(true),
                frame_gen_factor: Some("2x".into()),
                frame_gen_generator: Some("xefg".into()),
                anti_lag: None,
            });
            app.shown = Some(shown_of("Quick check", "2026-12-15 10:33", new, None));
            app.dest = Dest::Results;
            app.results_tab = ResultsTab::Details;
            frame(app, 1120, 1700);
            let all = texts(app).join("\n");
            assert!(all.contains("PRESET_RENDER_MISMATCH"), "missing mismatch warning in details: {all}");
            assert!(all.contains("frame generation on (preset says off)"), "{all}");
            assert!(all.contains("not counted in the Fixed comparability class"), "{all}");
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    #[test]
    fn history_rows_chained_parts_filter_open_and_compare_selection() {
        use mbench_testkit as tk;
        let tmp = tk::temp();
        let d0 = tk::mkdir(tmp.path(), "runs/a");
        let d1 = tk::mkdir(tmp.path(), "runs/b");
        let d2 = tk::mkdir(tmp.path(), "runs/c");
        let d3 = tk::mkdir(tmp.path(), "runs/d");
        with_app(|app| {
            let mut e0 = hentry("2026-12-15 10:33", "Quick check", "v02", d0.clone(), HistoryStatus::Valid, Some(72.4), Some(43.6), Some(34.8));
            e0.parts = vec![hpart(d0.clone(), "v02", "Quick check", Some(72.4), Some(43.6), Some(34.8), HistoryStatus::Valid)];
            let e1 = hentry("2026-12-15 09:05", "Quick check", "v02", d1.clone(), HistoryStatus::EndedEarly, Some(55.9), Some(33.8), Some(27.1));
            let mut e2 = hentry("2026-12-14 20:00", "Full benchmark", "v02+v02-drive", d2.clone(), HistoryStatus::Valid, None, None, None);
            e2.chained = true;
            // 0.1.5: a benchmark of several parts shows its combined score, as `list_entries` builds it.
            (e2.score_text, e2.fps_text, e2.low1_text) = ("71.3 (partial)".into(), "44.4".into(), "34.9".into());
            e2.parts = vec![
                hpart(d2.clone(), "v02", "v0.2 Flights", Some(72.4), Some(43.6), Some(34.8), HistoryStatus::Valid),
                hpart(d3.clone(), "v02-drive", "v0.2 Driving", Some(70.1), Some(45.1), Some(35.0), HistoryStatus::Partial),
            ];
            let mut e3 = hentry("2026-12-14 17:52", "Quick check", "v02", d3.clone(), HistoryStatus::Valid, Some(68.0), Some(40.9), Some(32.0));
            e3.personal = true;
            e3.status_text = "My settings".into();
            app.entries = vec![e0, e1, e2, e3];
            app.dest = Dest::Results;
            app.results_tab = ResultsTab::History;
            frame(app, 1120, 1200);
            let all = texts(app).join("\n");
            for needle in ["When", "Test", "Score", "FPS", "1% low", "Settings", "Status", "Quick check", "Ended early", "Full benchmark", "71.3 (partial)", "44.4", "34.9", "Personal", "4 runs, last 50 kept"] {
                assert!(all.contains(needle), "missing {needle:?} in {all}");
            }
            assert!(hit_named(app, "hist-row-0").is_some());
            assert!(hit_named(app, "hist-exp-2").is_some(), "chained row has a parts toggle");

            assert!(tap_named(app, "hist-exp-2", 1120, 1200));
            frame(app, 1120, 1200);
            assert!(app.hist_expanded == Some(2));
            let all = texts(app).join("\n");
            assert!(all.contains("Part: v0.2 Flights") && all.contains("Part: v0.2 Driving"), "{all}");
            assert!(all.contains("Partial"), "{all}");
            assert!(violations(app).is_empty(), "{:?}", violations(app));

            assert!(tap_named(app, "hist-part-2-1", 1120, 1200));
            assert_eq!((app.dest, app.results_tab), (Dest::Results, ResultsTab::Summary));
            assert!(app.loading);
            assert_eq!(app.pending_part, 1);
            assert!(app.shown.as_ref().is_some_and(|s| s.test_label == "Full benchmark"));
            app.load_slot = Arc::new(Mutex::new(Vec::new()));
            let gen = app.view_gen;
            let key = app.parts_plan.first().map(|p| p.dir.clone()).unwrap_or_default();
            app.load_slot.lock().unwrap().push(LoadAnswer { tag: Tag::Parts, gen, key, reps: vec![Some(valid_report(43.6)), Some(valid_report(45.1))] });
            app.collect();
            assert!(!app.loading && app.results.len() == 2 && app.sel_part == 1, "sel {} len {}", app.sel_part, app.results.len());
            assert_eq!(app.shown.as_ref().unwrap().test_label, "v0.2 Driving");

            app.act(Act::ResultsTab(ResultsTab::History));
            frame(app, 1120, 1200);
            assert!(tap_named(app, "hist-row-0", 1120, 1200));
            assert_eq!((app.dest, app.results_tab), (Dest::Results, ResultsTab::Summary));
            assert!(app.loading);
            assert_eq!(app.shown.as_ref().unwrap().test_label, "Quick check");
            app.load_slot = Arc::new(Mutex::new(Vec::new()));
            let gen = app.view_gen;
            let key = app.shown.as_ref().and_then(|s| s.dir.clone()).unwrap_or_default();
            app.load_slot.lock().unwrap().push(LoadAnswer { tag: Tag::Show, gen, key, reps: vec![Some(valid_report(43.6)), None] });
            app.collect();
            assert!(!app.loading && app.shown.as_ref().is_some_and(|s| s.report.scenes.len() == 5));

            app.act(Act::ResultsTab(ResultsTab::History));
            app.act(Act::HistFilter(1));
            frame(app, 1120, 1200);
            assert!(!has_text_exact(app, "Full benchmark"), "{:?}", texts(app));
            assert!(has_text(app, "4 runs, last 50 kept"));

            app.act(Act::HistFilter(0));
            app.hist_expanded = None;
            frame(app, 1120, 1200);
            assert!(tap_named(app, "hist-sel-0", 1120, 1200));
            assert!(tap_named(app, "hist-sel-2", 1120, 1200));
            assert_eq!(app.hist_sel, vec![0, 2]);
            frame(app, 1120, 1200);
            assert!(tap_named(app, "hist-compare", 1120, 1200));
            assert_eq!(app.results_tab, ResultsTab::Compare);
            assert_eq!(app.pick, [Some(0), Some(2)]);
            assert!(app.pick_rep[0].is_none() && app.pick_rep[1].is_none());
            app.load_slot = Arc::new(Mutex::new(Vec::new()));
            app.pick_rep = [Some(valid_report(43.6)), Some(valid_report(43.6))];
            frame(app, 1120, 1200);
            assert!(has_text(app, "Run A (newer)") && has_text(app, "Run B (older)"));
            assert!(violations(app).is_empty(), "{:?}", violations(app));

            app.entries.clear();
            app.results_tab = ResultsTab::History;
            app.hist_loading = true;
            frame(app, 1120, 800);
            assert!(has_text(app, "Reading finished runs..."));
            app.hist_loading = false;
            frame(app, 1120, 800);
            assert!(has_text(app, "No finished runs yet."));
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    #[test]
    fn history_selection_clears_on_filter_reload_and_hidden_compare() {
        with_app(|app| {
            let e0 = hentry("2026-12-15 10:33", "Quick check", "v02", PathBuf::from(r"C:\Larp\runs\a"), HistoryStatus::Valid, Some(72.4), Some(43.6), Some(34.8));
            let e1 = hentry("2026-12-15 09:05", "Full benchmark", "v02", PathBuf::from(r"C:\Larp\runs\b"), HistoryStatus::Valid, Some(70.3), Some(41.5), Some(33.1));
            let e2 = hentry("2026-12-14 20:00", "Quick check", "v02", PathBuf::from(r"C:\Larp\runs\c"), HistoryStatus::Valid, Some(71.0), Some(42.0), Some(32.0));
            app.entries = vec![e0, e1, e2];
            app.dest = Dest::Results;
            app.results_tab = ResultsTab::History;
            // Filtering clears the selection.
            app.hist_sel = vec![0, 2];
            app.act(Act::HistFilter(1));
            assert!(app.hist_sel.is_empty(), "filter change clears the compare selection");
            // Only visible rows can be compared (index 1 is hidden by the Quick check filter).
            app.hist_sel = vec![0, 1];
            app.act(Act::HistCompare);
            assert_eq!(app.results_tab, ResultsTab::History);
            assert_eq!(app.pick, [None, None]);
            assert!(app.hist_sel.is_empty(), "a hidden selection is cleared, never compared");
            // Two visible rows compare normally.
            app.hist_sel = vec![0, 2];
            app.act(Act::HistCompare);
            assert_eq!(app.results_tab, ResultsTab::Compare);
            assert_eq!(app.pick, [Some(0), Some(2)]);
            // A history reload clears the selection too.
            app.results_tab = ResultsTab::History;
            app.hist_sel = vec![0, 2];
            app.hist_slot = Arc::new(Mutex::new(Some(Loaded { rows: Vec::new(), entries: app.entries.clone(), dirs: Vec::new(), skipped: 0 })));
            app.collect();
            assert!(app.hist_sel.is_empty(), "history reload clears the compare selection");
        });
    }

    #[test]
    fn history_filter_is_a_dropdown_with_exact_options() {
        with_app(|app| {
            let d = PathBuf::from(r"C:\Larp\runs\a");
            let e0 = hentry("2026-12-15 10:33", "Quick check", "v02", d.clone(), HistoryStatus::Valid, Some(72.4), Some(43.6), Some(34.8));
            let e1 = hentry("2026-12-15 09:05", "Full benchmark", "v02", d.clone(), HistoryStatus::Valid, Some(70.3), Some(41.5), Some(33.1));
            let e2 = hentry("2026-12-14 20:00", "Quick check", "v02", d, HistoryStatus::Valid, Some(68.0), Some(40.0), Some(32.0));
            app.entries = vec![e0, e1, e2];
            app.dest = Dest::Results;
            app.results_tab = ResultsTab::History;
            frame(app, 1120, 1200);
            assert!(has_text_exact(app, "Full benchmark"));
            assert!(tap_named(app, "hist-filter", 1120, 1200));
            for i in 0..3 {
                assert!(hit_by_id(app, k::child_id(k::id_of("hist-filter"), i)).is_some(), "filter option {i}");
            }
            assert!(hit_by_id(app, k::child_id(k::id_of("hist-filter"), 3)).is_none());
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            // Choose Full benchmark (option 2) exactly.
            assert!(tap_id(app, k::child_id(k::id_of("hist-filter"), 2), 1120, 1200));
            assert_eq!(app.hist_filter, 2);
            frame(app, 1120, 1200);
            assert!(has_text_exact(app, "Full benchmark"));
            assert!(!texts(app).iter().any(|t| t == "Quick check"), "only Full benchmark rows remain");
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            // Esc closes without changing, then choose All tests (option 0).
            assert!(tap_named(app, "hist-filter", 1120, 1200));
            assert!(app.key(27));
            assert_eq!(app.hist_filter, 2);
            frame(app, 1120, 1200);
            pick_option(app, "hist-filter", 0, 1120, 1200);
            assert_eq!(app.hist_filter, 0);
            frame(app, 1120, 1200);
            assert!(texts(app).iter().any(|t| t == "Quick check"));
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    #[test]
    fn compare_table_incomparable_notes_and_picker_switch() {
        use mbench_testkit as tk;
        let tmp = tk::temp();
        let d0 = tk::mkdir(tmp.path(), "runs/a");
        let d1 = tk::mkdir(tmp.path(), "runs/b");
        let d2 = tk::mkdir(tmp.path(), "runs/c");
        with_app(|app| {
            let entries = vec![
                hentry("2026-12-15 10:33", "Quick check", "v02", d0.clone(), HistoryStatus::Valid, Some(72.4), Some(43.6), Some(34.8)),
                hentry("2026-12-15 09:05", "Quick check", "v02", d1.clone(), HistoryStatus::Valid, Some(70.3), Some(41.5), Some(33.1)),
                hentry("2026-12-14 20:00", "Quick check", "v02", d2.clone(), HistoryStatus::Valid, Some(68.0), Some(40.0), Some(32.0)),
            ];
            app.entries = entries;
            let a = valid_report(43.6);
            let mut b = valid_report(41.5);
            b.setup = a.setup.clone();
            b.overall_fps = Some(41.5);
            b.rendered_fps = Some(41.5);
            b.low1_fps = Some(33.1);
            b.score = Some(70.3);
            app.pick = [Some(0), Some(1)];
            app.pick_rep = [Some(a.clone()), Some(b.clone())];
            app.dest = Dest::Results;
            app.results_tab = ResultsTab::Compare;
            frame(app, 1120, 1400);
            let all = texts(app).join("\n");
            for needle in ["Run A (newer)", "Run B (older)", "Overall", "Flight 1", "The gap is real", "A is faster", "Real gap", "Same pack, game build, driver, hardware and settings. 1% low is shown in fps."] {
                assert!(all.contains(needle), "missing {needle:?} in {all}");
            }
            assert!(violations(app).is_empty(), "{:?}", violations(app));

            assert!(tap_named(app, "cmp-pick-0-2", 1120, 1400));
            assert_eq!(app.pick[0], Some(2));
            assert!(app.pick_rep[0].is_none());
            app.load_slot = Arc::new(Mutex::new(Vec::new()));
            app.pick_rep = [Some(a.clone()), Some(b.clone())];
            frame(app, 1120, 1400);
            assert!(has_text(app, "2026-12-14 20:00 - Quick check"));

            app.pick_rep[1] = None;
            frame(app, 1120, 1400);
            assert!(has_text(app, "Reading the selected runs..."));
            assert!(violations(app).is_empty(), "{:?}", violations(app));

            let mut q = valid_report(43.6);
            q.pack_id = "v02-drive".into();
            q.gpu_source = report::GpuSource::Unknown;
            q.gpu = None;
            q.setup.clear();
            app.pick_rep = [Some(a.clone()), Some(q)];
            frame(app, 1120, 1400);
            let all = texts(app).join("\n");
            assert!(all.contains("These runs are not directly comparable."), "{all}");
            assert!(all.contains("different test packs"), "{all}");
            assert!(all.contains("Graphics card and driver were not recorded"), "{all}");
            assert!(!all.contains("The gap is real"), "{all}");
            assert!(!all.contains("Same pack, game build, driver, hardware and settings."), "{all}");
            assert!(hit_named(app, "cmp-pic").is_none());
            assert!(!has_text(app, "Verdict"), "no misleading table when incomparable");
            assert!(violations(app).is_empty(), "{:?}", violations(app));

            let mut pa = a.clone();
            let mut pb = a.clone();
            pa.personal = true;
            pb.personal = true;
            app.pick_rep = [Some(pa), Some(pb)];
            frame(app, 1120, 1400);
            let all = texts(app).join("\n");
            assert!(all.contains("My settings runs are personal and are not compared with other runs."), "{all}");
            assert!(!all.contains("The gap is real"), "{all}");
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    fn tiny_png(c: [u8; 3]) -> Vec<u8> {
        let px: Vec<u8> = (0..4 * 4).flat_map(|_| c).collect();
        use mbench_sweep::shot::{encode_png, Rgb};
        encode_png(&Rgb { w: 4, h: 4, px })
    }

    #[test]
    fn compare_pictures_drag_clamp_and_no_shared_scenes() {
        use mbench_testkit as tk;
        let tmp = tk::temp();
        let red = tiny_png([220, 30, 30]);
        let blue = tiny_png([30, 30, 220]);
        tk::put(tmp.path(), "a/scene-0.png", &red);
        tk::put(tmp.path(), "a/scene-1.png", &red);
        tk::put(tmp.path(), "b/scene-0.png", &blue);
        tk::put(tmp.path(), "b/scene-1.png", &blue);
        tk::put(tmp.path(), "c/scene-9.png", &blue);
        let da = tmp.path().join("a");
        let db = tmp.path().join("b");
        let dc = tmp.path().join("c");
        with_app(|app| {
            app.entries = vec![
                hentry("2026-12-15 10:33", "Quick check", "v02", da.clone(), HistoryStatus::Valid, Some(72.4), Some(43.6), Some(34.8)),
                hentry("2026-12-15 09:05", "Quick check", "v02", db.clone(), HistoryStatus::Valid, Some(70.3), Some(41.5), Some(33.1)),
                hentry("2026-12-14 20:00", "Quick check", "v02", dc.clone(), HistoryStatus::Valid, Some(68.0), Some(40.0), Some(32.0)),
            ];
            let a = valid_report(43.6);
            let mut b = valid_report(41.5);
            b.setup = a.setup.clone();
            b.overall_fps = Some(41.5);
            b.rendered_fps = Some(41.5);
            app.pick = [Some(0), Some(1)];
            app.pick_rep = [Some(a.clone()), Some(b.clone())];
            app.dest = Dest::Results;
            app.results_tab = ResultsTab::Compare;
            app.pics = true;
            frame(app, 1120, 1500);
            assert!(has_text(app, "Compare pictures"));
            assert!(has_text(app, "Scene 1 of 2"));
            assert!(hit_named(app, "cmp-prev").is_none(), "prev disabled on the first scene");
            assert!(hit_named(app, "cmp-next").is_some());
            let pr = hit_named(app, "cmp-pic").expect("picture hit");
            app.frame_input.borrow_mut().pointer = (pr.x + pr.w / 4, pr.y + pr.h / 2);
            app.frame_input.borrow_mut().click = true;
            frame(app, 1120, 1500);
            assert!((app.pic_split.get() - 0.25).abs() < 0.03, "split {}", app.pic_split.get());
            assert!(app.pic_drag.get());
            app.frame_input.borrow_mut().pointer = (pr.right() + 80, pr.y + pr.h / 2);
            app.frame_input.borrow_mut().click = false;
            frame(app, 1120, 1500);
            assert_eq!(app.pic_split.get(), 1.0);
            app.frame_input.borrow_mut().pointer = (pr.x - 80, pr.y + pr.h / 2);
            frame(app, 1120, 1500);
            assert_eq!(app.pic_split.get(), 0.0);
            app.mouse_up();
            assert!(!app.pic_drag.get());
            app.frame_input.borrow_mut().pointer = (pr.x + pr.w / 2, pr.y + pr.h / 2);
            frame(app, 1120, 1500);
            assert_eq!(app.pic_split.get(), 0.0);
            assert!(tap_named(app, "cmp-next", 1120, 1500));
            assert_eq!(app.pic_scene, 1);
            frame(app, 1120, 1500);
            assert!(has_text(app, "Scene 2 of 2"));
            assert!(hit_named(app, "cmp-next").is_none(), "next disabled on the last scene");
            assert!(hit_named(app, "cmp-prev").is_some());
            app.act(Act::CmpScene(-1));
            app.act(Act::CmpScene(-1));
            assert_eq!(app.pic_scene, 0);
            assert!(violations(app).is_empty(), "{:?}", violations(app));

            app.pick = [Some(0), Some(2)];
            frame(app, 1120, 1500);
            assert!(has_text(app, "No shared scene pictures in these two runs."));
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    #[test]
    fn sweep_queue_actions_results_and_progress() {
        with_app(|app| {
            app.dest = Dest::Results;
            app.results_tab = ResultsTab::Sweep;
            frame(app, 1120, 1000);
            assert!(has_text(app, "The queue is empty."));
            assert!(hit_named(app, "sweep-add").is_some());
            assert!(tap_named(app, "sweep-add", 1120, 1000));
            assert_eq!(app.sweep_q.items.len(), 1);
            frame(app, 1120, 1000);
            assert!(tap_named(app, "sweep-ups", 1120, 1000));
            assert_eq!(app.sweep_q.items.len(), 4, "all four upscaler modes (base Balanced is a duplicate)");
            frame(app, 1120, 1000);
            assert!(tap_named(app, "sweep-res", 1120, 1000));
            assert_eq!(app.sweep_q.items.len(), 6, "three resolutions at Balanced (one duplicate)");
            app.act(Act::SweepAdd);
            frame(app, 1120, 1000);
            assert!(has_text(app, "That setup is already in the queue."));
            assert!(violations(app).is_empty(), "{:?}", violations(app));

            app.sweep_q.items = [profile::Upscaler::Native, profile::Upscaler::Performance].into_iter().flat_map(|u| profile::CONSOLES.into_iter().flat_map(move |c| profile::RESOLUTIONS.into_iter().filter_map(move |r| profile::Profile::new(c, r).map(|p| Setup { profile: p, upscaler: u, my_settings: false })))).take(8).collect();
            assert_eq!(app.sweep_q.items.len(), 8);
            assert!(!app.sweep_q.items.contains(&Setup::default()));
            app.act(Act::SweepAdd);
            assert!(app.sweep_msg.contains("holds at most"), "{}", app.sweep_msg);
            assert_eq!(app.sweep_q.items.len(), 8);

            frame(app, 1120, 1200);
            assert!(tap_named(app, "sweep-del-0", 1120, 1200));
            assert_eq!(app.sweep_q.items.len(), 7);
            frame(app, 1120, 1200);
            assert!(tap_named(app, "sweep-clear", 1120, 1200));
            assert!(app.sweep_q.items.is_empty());

            let before = app.sweep_rep;
            frame(app, 1120, 1000);
            assert!(tap_named(app, "sweep-repeat", 1120, 1000));
            assert_eq!(app.sweep_rep, (before + 1) % sweep::REPEATS.len());
            frame(app, 1120, 1000);
            assert!(has_text(app, "Twice, A A B B"), "repeat label: {:?}", texts(app));

            let s1 = Setup::default();
            let s2 = Setup { upscaler: profile::Upscaler::Quality, ..Setup::default() };
            let s3 = Setup { upscaler: profile::Upscaler::Native, ..Setup::default() };
            app.sweep_last = vec![
                sweep::Row { setup: s1, fps: Some(43.6), low1_fps: Some(34.8), stutters_per_min: Some(0.2), score: Some(72.4) },
                sweep::Row { setup: s2, fps: Some(42.8), low1_fps: Some(32.0), stutters_per_min: Some(0.3), score: Some(71.3) },
                sweep::Row { setup: s3, fps: Some(41.2), low1_fps: Some(31.5), stutters_per_min: Some(0.4), score: Some(69.1) },
            ];
            frame(app, 1120, 1200);
            let all = texts(app).join("\n");
            assert!(all.contains("Sweep results"), "{all}");
            assert!(all.contains("best 1% low"), "{all}");
            assert!(all.contains("Green: the best 1% low of the sweep (smoothest)."), "{all}");
            assert!(all.contains("72.4") && all.contains("41.2"), "{all}");
            assert!(violations(app).is_empty(), "{:?}", violations(app));

            app.sweep = Some(sweep::Sweep { queue: vec![s1, s2], next: 1, rows: vec![sweep::Row { setup: s1, fps: Some(43.6), low1_fps: Some(34.8), stutters_per_min: Some(0.2), score: Some(72.4) }] });
            let p = crate::parse::progress_line("[1:02] launch 1/1 scene 2/5 Measuring 40%", &crate::parse::Sensitive::default()).unwrap();
            app.view = Some(view::derive(Some(&p), Pack::V01Full, 62, 12_000));
            app.sweep_stop = false;
            frame(app, 1120, 1200);
            assert!(has_text(app, "Measuring 1 of 2 done"), "{:?}", texts(app));
            assert!(hit_named(app, "sweep-stop").is_some());
            assert!(tap_named(app, "sweep-stop", 1120, 1200));
            assert!(app.sweep_stop);
            frame(app, 1120, 1200);
            assert!(has_text(app, "Stopping after this run..."));
            assert!(hit_named(app, "sweep-stop").is_none(), "stop disabled once asked");
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            app.sweep = None;
            app.view = None;
        });
    }

    #[test]
    fn system_links_row_has_its_buttons_and_hides_an_unset_kofi() {
        with_app(|app| {
            app.sst = ready_sst();
            app.dest = Dest::System;
            app.system_tab = SystemTab::ThisPc;
            app.ui_state.borrow_mut().set_scroll("main", 100_000.0);
            frame(app, 1120, 900);
            frame(app, 1120, 900);
            let all = texts(app).join("\n");
            assert!(all.contains("Community and links"), "{all}");
            let mut last: Option<Rc> = None;
            for name in ["sys-link-community", "sys-link-site", "sys-link-repo"] {
                let r = hit_named(app, name).unwrap_or_else(|| panic!("{name} has a hit target"));
                assert!(r.w >= 90 && r.h >= 32, "{name} {r:?}");
                if let Some(p) = last {
                    assert!(r.x >= p.x + p.w && r.y == p.y, "{name} sits right of the one before");
                }
                last = Some(r);
            }
            let entries = App::link_entries();
            assert_eq!(entries.iter().any(|e| e.0 == "sys-link-kofi"), !crate::weblink::KOFI.is_empty());
            if crate::weblink::KOFI.is_empty() {
                assert!(hit_named(app, "sys-link-kofi").is_none(), "an unset Ko-fi draws nothing");
                assert!(!all.contains("Ko-fi"), "{all}");
            }
            assert_eq!(entries[0].2, Act::OpenLink(crate::weblink::Link::Community));
        });
    }

    #[test]
    fn system_update_card_shows_states_and_actions() {
        with_app(|app| {
            app.sst = ready_sst();
            app.dest = Dest::System;
            app.system_tab = SystemTab::ThisPc;
            frame(app, 1120, 1400);
            let all = texts(app).join("\n");
            assert!(all.contains("Not checked yet."), "{all}");
            assert!(hit_named(app, "sys-update-check").is_some());
            assert!(hit_named(app, "sys-update-now").is_none());
            // The worker answer arrives through the slot and collect path.
            *app.update_check_slot.lock().unwrap() = Some(spawn::UpdateCheck { ok: true, text: "Update 0.2.0 is available.".into(), current: "0.1.1".into(), latest: "0.2.0".into(), available: true, manual: false, ..Default::default() });
            app.collect();
            assert!(!app.update_checking);
            frame(app, 1120, 1400);
            let all = texts(app).join("\n");
            assert!(all.contains("Update available: 0.2.0"), "{all}");
            assert!(hit_named(app, "sys-update-check").is_some());
            assert!(hit_named(app, "sys-update-now").is_some());
            assert!(hit_named(app, "foot-update-now").is_some(), "the same action at the bottom left");
            // Manual only (folder not writable): the releases page, never Update now.
            app.update_answer = Some(spawn::UpdateCheck { ok: true, current: "0.1.1".into(), latest: "0.2.0".into(), available: true, manual: true, manual_reason: "UPDATE_NOT_WRITABLE".into(), ..Default::default() });
            frame(app, 1120, 1400);
            assert!(texts(app).iter().any(|t| t.contains("releases page")), "{:?}", texts(app));
            assert!(hit_named(app, "sys-update-now").is_none() && hit_named(app, "sys-update-releases").is_some());
            // A finished download-and-check arrives through its slot: ready to restart.
            app.update_answer = Some(spawn::UpdateCheck { ok: true, current: "0.1.1".into(), latest: "0.2.0".into(), available: true, manual: false, ..Default::default() });
            *app.update_prepare_slot.lock().unwrap() = Some(spawn::UpdatePrepare { ok: true, version: "0.2.0".into(), ..Default::default() });
            app.collect();
            assert!(!app.update_preparing && app.update_ready.as_deref() == Some("0.2.0"));
            frame(app, 1120, 1400);
            assert!(hit_named(app, "sys-update-restart").is_some() && hit_named(app, "foot-update-restart").is_some());
            app.update_ready = None;
            // A failed check shows the launcher's own sentence, not the helper text.
            app.update_answer = Some(spawn::UpdateCheck { ok: false, code: "FETCH_HTTP_FAILED".into(), text: "child text must not be shown".into(), ..Default::default() });
            frame(app, 1120, 1400);
            let all = texts(app).join("\n");
            assert!(all.contains("Could not check for updates."));
            assert!(!all.contains("child text must not be shown"));
            assert!(hit_named(app, "sys-update-check").is_some());
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    #[test]
    fn system_this_pc_game_settings_and_logs_actions() {
        use mbench_testkit as tk;
        with_app(|app| {
            let mut rt = rt_info("larpcity", "larp-amd", &copy_exe(app), "direct", "supported");
            let tmp = tk::temp();
            rt.data_root = Some(tmp.path().to_path_buf());
            let vodka = rt_info("vodka", "VODKA", r"C:\Games\DemoGame\vodka-test\vodka.exe", "run", "untested");
            app.runtime_pick = RuntimePicker::new(vec![rt.clone(), vodka]);
            app.sst = ready_sst();
            app.sst.benchmark_copy.path = Some(tmp.path().to_path_buf());
            app.sst.runtime.default = DefaultRuntime::Stale { exe: PathBuf::from(r"D:\gone\vodka.exe") };
            app.pm_answer = Some(spawn::WizAnswer { ok: true, code: String::new(), text: "PresentMon is in place and matches the pinned build.".into(), lines: vec![] });
            app.sys = Some(pages::SysInfo {
                gpus: vec![
                    pages::GpuLine { name: "AMD Radeon RX 9070".into(), vram_mb: 16304, driver: "32.0.21025.1024".into(), vendor_id: 0x1002, shared_mb: 8192 },
                    pages::GpuLine { name: "AMD Radeon(TM) Graphics".into(), vram_mb: 512, driver: "32.0.0".into(), vendor_id: 0x1002, shared_mb: 8192 },
                ],
                cpu: "Test CPU".into(),
                ram_mb: Some(32768),
                os: "Windows 11, build 26200".into(),
                free_bytes: Some(139 * 1024 * 1024 * 1024),
            });
            app.dest = Dest::System;
            app.system_tab = SystemTab::ThisPc;
            frame(app, 1120, 1400);
            let all = texts(app).join("\n");
            for needle in ["Read automatically from this PC. Nothing is sent anywhere.", "graphics cards found", "AMD Radeon RX 9070", "16 GB", "driver 32.0.21025.1024", "Other device", "(integrated)", "Test CPU", "32 GB memory", "Windows 11, build 26200", "139.0 GB free for results", "Frame-time recorder", "Benchmark copy", "Run with", "saved default runtime is no longer available", "Results folder", "Medusa Bench v"] {
                assert!(all.contains(needle), "missing {needle:?} in {all}");
            }
            assert!(hit_named(app, "sys-check-again").is_some());
            assert!(hit_named(app, "sys-use-bench-default").is_some());
            assert!(hit_named(app, "sys-change-runtime").is_some());
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            assert!(tap_named(app, "sys-check-again", 1120, 1400));
            assert!(app.sys.is_none());
            app.sys_slot = Arc::new(Mutex::new(None));
            frame(app, 1120, 1400);
            assert!(has_text(app, "Reading this PC..."));
            assert!(violations(app).is_empty(), "{:?}", violations(app));

            let ini = "[Graphics]\nresolution=1920x1080\nupscaler_mode=quality\nframe_generation=2x\nray_tracing=on\npreset=high\nframe_rate=60\nreflex=on\nvsync=off\n";
            tk::put(tmp.path(), "data/123/settings.ini", ini);
            app.gs = Some(mbench_detect::gamesettings::parse("resolution=1920x1080\nupscaler_mode=quality\nframe_generation=2x\nray_tracing=on\npreset=high\nframe_rate=60\nreflex=on\nvsync=off\n"));
            app.setup = Setup::default();
            app.dest = Dest::System;
            app.system_tab = SystemTab::GameSettings;
            frame(app, 1120, 1400);
            let all = texts(app).join("\n");
            for needle in ["Current settings - larp-amd 1.0.0, read only", "Resolution", "1920x1080", "Upscaler", "Quality", "Frame generation", "2x", "Ray tracing", "On", "Quality preset", "High", "Frame cap", "60", "Reflex", "V-sync", "Benchmark preset", "Series X, 1440p (2K), Balanced", "Differs from the preset", "Resolution: 1920x1080, preset 2560x1440", "Upscaler: quality, preset balanced", "Frame generation: 2x, preset off", "Use the benchmark preset", "This page never changes your game files. Presets apply to the benchmark copy only, for the run."] {
                assert!(all.contains(needle), "missing {needle:?} in {all}");
            }
            assert!(hit_named(app, "gs-use-preset").is_none(), "use preset disabled while fixed preset is on");
            app.setup.my_settings = true;
            frame(app, 1120, 1400);
            assert!(has_text(app, "My settings mode is on. Your own settings are used and the result is not comparable."));
            assert!(hit_named(app, "gs-use-preset").is_some());
            assert!(tap_named(app, "gs-use-preset", 1120, 1400));
            assert!(!app.setup.my_settings);
            assert!(app.gs_msg.contains("fixed benchmark preset is on"));
            frame(app, 1120, 1400);
            assert!(has_text(app, "fixed benchmark preset is on"));
            app.gs = None;
            frame(app, 1120, 1400);
            assert!(has_text(app, "Reading the game settings..."));
            assert!(tap_named(app, "gs-read", 1120, 1400));
            assert!(app.gs.as_ref().is_some_and(|g| g.found && g.get("Resolution") == Some("1920x1080")));
            frame(app, 1120, 1400);
            assert!(has_text(app, "1920x1080"));
            assert!(violations(app).is_empty(), "{:?}", violations(app));

            app.log_lines = vec![
                pages::LogLine { t_ms: 61_802_000, level: "INFO".into(), src: "game".into(), code: String::new(), detail: "Run started. Test: Quick check".into() },
                pages::LogLine { t_ms: 61_834_000, level: "WARN".into(), src: "director".into(), code: "WEATHER".into(), detail: "Weather could not be verified".into() },
                pages::LogLine { t_ms: 61_840_000, level: "ERROR".into(), src: "game".into(), code: "X".into(), detail: "Something failed".into() },
            ];
            app.system_tab = SystemTab::Logs;
            app.log_filter = pages::Filter::All;
            app.shown = None;
            app.error = None;
            app.tool_tail = None;
            app.diag_msg.clear();
            frame(app, 1120, 1200);
            assert!(has_text(app, "Showing 3 of 3 lines."));
            assert!(has_text(app, "Run started. Test: Quick check"));
            assert!(has_text(app, "Weather could not be verified"));
            assert!(has_text(app, "Something failed"));
            assert!(hit_named(app, "logs-copy-diag").is_some());
            assert!(hit_named(app, "logs-open-folder").is_some());
            assert!(hit_named(app, "logs-copy-report").is_some());
            assert!(tap_child(app, "logs-filter", 3, 1120, 1200));
            assert_eq!(app.log_filter, pages::Filter::Problems);
            frame(app, 1120, 1200);
            assert!(has_text(app, "Showing 2 of 3 lines."));
            assert!(has_text(app, "Weather could not be verified"));
            assert!(!texts(app).iter().any(|t| t.contains("Run started")), "game line filtered out");
            assert!(tap_child(app, "logs-filter", 1, 1120, 1200));
            assert_eq!(app.log_filter, pages::Filter::Game);
            frame(app, 1120, 1200);
            assert!(has_text(app, "Showing 1 of 3 lines."));
            assert!(violations(app).is_empty(), "{:?}", violations(app));

            let mut r = valid_report(33.8);
            r.crash = Some(crash_record());
            let mut s = shown_of("Full benchmark", "2026-12-15 09:05", r, None);
            s.status = Some(HistoryStatus::EndedEarly);
            s.status_text = "Ended early: Graphics device removed".into();
            app.shown = Some(s);
            app.error = Some("TOOL_EXIT".into());
            app.tool_tail = Some("tool failed at <path>".into());
            let long_note = "Diagnostics bundle saved. Its path is copied: attach that file to your report. This sentence is deliberately long so that the status note has to wrap onto a second line instead of being cut off at the right edge.";
            app.diag_msg = long_note.into();
            frame(app, 1120, 1400);
            let all = texts(app).join("\n");
            assert!(all.contains("Why it ended"), "{all}");
            assert!(all.contains("Graphics device removed"), "{all}");
            assert!(all.contains("Last tool output: tool failed at <path>"), "{all}");
            let note = app.last_frame.borrow().texts.iter().find(|t| t.text.contains("deliberately long")).cloned().expect("status note draw");
            assert!(note.wrap && !note.ellipsis, "status note wrapped, not trimmed");
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            assert!(tap_named(app, "logs-copy-diag", 1120, 1400));
            assert!(app.diag_busy);
            assert_eq!(app.diag_msg, "Building the diagnostics bundle...");
            app.diag_slot = Arc::new(Mutex::new(None));
            frame(app, 1120, 1400);
            assert!(has_text(app, "Building bundle..."));
        });
    }

    #[test]
    fn presentmon_online_fallback_decision_and_fake_runner() {
        use super::views_setup::{pm_offer_for, PmOffer};
        assert_eq!(pm_offer_for(PresentmonStatus::Ok, false, true), PmOffer::Hidden);
        assert_eq!(pm_offer_for(PresentmonStatus::Unknown, false, true), PmOffer::Hidden);
        assert_eq!(pm_offer_for(PresentmonStatus::Missing, false, true), PmOffer::Offer);
        assert_eq!(pm_offer_for(PresentmonStatus::Wrong, false, true), PmOffer::Offer);
        assert_eq!(pm_offer_for(PresentmonStatus::Ok, true, true), PmOffer::Offer, "bundle refusal offers the online path");
        assert_eq!(pm_offer_for(PresentmonStatus::Missing, false, false), PmOffer::NoHelper);
        assert_eq!(pm_offer_for(PresentmonStatus::Ok, true, false), PmOffer::NoHelper);

        let called = std::cell::Cell::new(false);
        let a = spawn::run_fetch_with(None, &|_, _| {
            called.set(true);
            Some("OK: downloaded".into())
        });
        assert!(!called.get(), "no runner without the helper");
        assert!(!a.ok && a.code == "FETCH_HELPER_MISSING");
        assert_eq!(a.text, spawn::FETCH_NO_HELPER);
        assert!(a.text.contains("mbench-fetch.exe"));

        let seen = std::cell::RefCell::new((String::new(), Vec::<String>::new()));
        let helper = PathBuf::from("fake-helper.exe");
        let ok = spawn::run_fetch_with(Some(&helper), &|p, args| {
            *seen.borrow_mut() = (p.display().to_string(), args.iter().map(|s| s.to_string()).collect());
            Some("asset: presentmon\nOK: PresentMon 2.6.1 is in place and matches the pinned build.\n".into())
        });
        assert!(ok.ok);
        assert!(ok.text.contains("PresentMon 2.6.1 is in place"));
        assert_eq!(seen.borrow().0, "fake-helper.exe");
        assert_eq!(seen.borrow().1, vec!["presentmon".to_string()]);
        let refused = spawn::run_fetch_with(Some(&helper), &|_, _| Some("REFUSED FETCH_HTTP_FAILED: The download failed. Check your connection.\n".into()));
        assert!(!refused.ok && refused.code == "FETCH_HTTP_FAILED");
        assert_eq!(refused.text, "The download failed. Check your connection.");
        let not_started = spawn::run_fetch_with(Some(&helper), &|_, _| None);
        assert!(!not_started.ok && not_started.code == "FETCH_NOT_STARTED");

        with_app(|app| {
            app.dest = Dest::Setup;
            app.setup_skipped = true;
            app.onboarding_forced = false;
            app.sst = ready_sst();
            app.pm_answer = Some(spawn::WizAnswer { ok: false, code: "PRESENTMON_MISSING".into(), text: "PresentMon (the frame-time recorder) is not in place.".into(), lines: vec![] });
            app.pm_helper_present_override = Some(true);
            frame(app, 1120, 1400);
            assert!(hit_named(app, "setup-pm-online").is_some(), "online install offered with the helper");
            assert!(has_text(app, "Download PresentMon online"));
            app.pm_helper_present_override = Some(false);
            frame(app, 1120, 1400);
            assert!(hit_named(app, "setup-pm-online").is_none());
            assert!(has_text(app, "online helper (mbench-fetch.exe) is not next to the benchmark tool"));
            app.pm_answer = Some(spawn::WizAnswer { ok: true, code: String::new(), text: "PresentMon is in place.".into(), lines: vec![] });
            app.setup_codes[2] = "BUNDLE_PRESENTMON_MISSING".into();
            app.pm_helper_present_override = Some(true);
            frame(app, 1120, 1400);
            assert!(hit_named(app, "setup-pm-online").is_some());
            app.pm_fetch_busy = true;
            frame(app, 1120, 1400);
            assert!(has_text(app, "Downloading the pinned PresentMon 2.6.1..."));
            assert!(hit_named(app, "setup-pm-online").is_none(), "disabled while downloading");
            app.pm_fetch_busy = false;
            app.pm_fetch_msg = Some((false, "The download failed. Check your connection.".into()));
            frame(app, 1120, 1400);
            assert!(has_text(app, "The download failed. Check your connection."));
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            app.setup_codes[2].clear();
            app.pm_fetch_msg = None;
            app.onboarding_forced = true;
            app.setup_skipped = false;
            app.sst.first_run = true;
            app.sst.tools.status = ToolsStatus::Missing;
            app.sst.tools.verified = false;
            app.runtime_pick = RuntimePicker::new(vec![rt_info("vodka", "VODKA", r"C:\Games\DemoGame\vodka-test\vodka.exe", "run", "untested")]);
            app.pm_answer = Some(spawn::WizAnswer { ok: false, code: "PRESENTMON_MISSING".into(), text: "PresentMon (the frame-time recorder) is not in place.".into(), lines: vec![] });
            app.pm_helper_present_override = Some(true);
            frame(app, 1120, 1500);
            assert!(hit_named(app, "onb-pm-online").is_some());
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            app.setup_busy = Some(2);
            let mut a = spawn::run_fetch_with(Some(&helper), &|_, _| Some("OK: PresentMon 2.6.1 is in place and matches the pinned build.\n".into()));
            app.apply_pm_fetch(a.clone());
            assert!(app.pm_fetch_msg.as_ref().is_some_and(|(ok, t)| *ok && t.contains("Installing the tools")));
            a.ok = false;
            a.text = "The download failed.".into();
            app.apply_pm_fetch(a);
            assert!(app.pm_fetch_msg.as_ref().is_some_and(|(ok, t)| !ok && t == "The download failed."));
        });
    }


    #[test]
    fn every_p2b_screen_and_state_has_zero_audit_violations_at_three_sizes() {
        use mbench_testkit as tk;
        let tmp = tk::temp();
        let red = tiny_png([220, 30, 30]);
        let blue = tiny_png([30, 30, 220]);
        tk::put(tmp.path(), "a/scene-0.png", &red);
        tk::put(tmp.path(), "a/scene-1.png", &red);
        tk::put(tmp.path(), "b/scene-0.png", &blue);
        tk::put(tmp.path(), "b/scene-1.png", &blue);
        tk::put(tmp.path(), "c/scene-9.png", &blue);
        let da = tmp.path().join("a");
        let db = tmp.path().join("b");
        let dc = tmp.path().join("c");
        let ini = "[Graphics]\nresolution=1920x1080\nupscaler_mode=quality\nframe_generation=2x\nray_tracing=on\npreset=high\nframe_rate=60\nreflex=on\nvsync=off\n";
        tk::put(tmp.path(), "runtime/data/1/settings.ini", ini);
        with_app(|app| {
            // Setup: online PresentMon fallback states on the management page and onboarding.
            app.dest = Dest::Setup;
            app.setup_skipped = true;
            app.onboarding_forced = false;
            app.sst = ready_sst();
            app.pm_answer = Some(spawn::WizAnswer { ok: false, code: "PRESENTMON_MISSING".into(), text: "PresentMon (the frame-time recorder) is not in place.".into(), lines: vec![] });
            app.pm_helper_present_override = Some(true);
            audit_sizes(app, "setup pm online offer");
            app.pm_helper_present_override = Some(false);
            audit_sizes(app, "setup pm no helper");
            app.pm_answer = Some(spawn::WizAnswer { ok: true, code: String::new(), text: "PresentMon is in place.".into(), lines: vec![] });
            app.setup_codes[2] = "BUNDLE_PRESENTMON_MISSING".into();
            app.pm_helper_present_override = Some(true);
            audit_sizes(app, "setup pm bundle refusal");
            app.pm_fetch_busy = true;
            audit_sizes(app, "setup pm downloading");
            app.pm_fetch_busy = false;
            app.pm_fetch_msg = Some((false, "The download failed. Check your connection and try again later. Nothing was changed on this PC.".into()));
            audit_sizes(app, "setup pm fetch refused");
            app.pm_fetch_msg = Some((true, "PresentMon 2.6.1 is in place and matches the pinned build. Installing the tools...".into()));
            audit_sizes(app, "setup pm installing");
            app.setup_codes[2].clear();
            app.pm_fetch_msg = None;
            app.onboarding_forced = true;
            app.setup_skipped = false;
            app.sst.first_run = true;
            app.sst.tools.status = ToolsStatus::Missing;
            app.sst.tools.verified = false;
            app.runtime_pick = RuntimePicker::new(vec![rt_info("vodka", "VODKA", r"C:\Games\DemoGame\vodka-test\vodka.exe", "run", "untested")]);
            app.pm_answer = Some(spawn::WizAnswer { ok: false, code: "PRESENTMON_MISSING".into(), text: "PresentMon (the frame-time recorder) is not in place.".into(), lines: vec![] });
            app.pm_helper_present_override = Some(true);
            audit_sizes(app, "onboarding pm online offer");
            app.pm_helper_present_override = Some(false);
            audit_sizes(app, "onboarding pm no helper");
            app.onboarding_forced = false;
            app.setup_skipped = true;
            app.pm_helper_present_override = None;
            app.sst = ready_sst();
            app.pm_answer = None;

            // Results -> Details.
            app.dest = Dest::Results;
            app.results_tab = ResultsTab::Details;
            app.shown = None;
            audit_sizes(app, "details no run");
            app.loading = true;
            app.shown = Some(shown_of("Quick check", "2026-12-15 10:33", valid_report(43.6), None));
            audit_sizes(app, "details loading");
            app.loading = false;
            let mut full = valid_report(43.6);
            full.series = vec![(0, 24.0, 20.0), (1, 28.0, 26.0), (2, 31.0, 29.0), (3, 33.5, 30.0)];
            full.windows = vec![report::WinRow { scene: 0, secs: 10.0, hitches: 2 }, report::WinRow { scene: 1, secs: 12.5, hitches: 4 }, report::WinRow { scene: 2, secs: 9.0, hitches: 0 }];
            for n in 0..20 {
                full.setup.push((format!("Extra setting {n}"), format!("recorded value number {n} that might wrap onto a second line in the value column")));
            }
            app.shown = Some(shown_of("Quick check", "2026-12-15 10:33", full, None));
            audit_sizes(app, "details full");
            app.shown = Some(shown_of("Quick check", "2026-12-15 10:33", Report::empty(), None));
            audit_sizes(app, "details empty report");
            let mut one = valid_report(40.0);
            one.series = vec![(0, 25.0, 20.0)];
            one.windows = vec![report::WinRow { scene: 0, secs: 10.0, hitches: 1 }];
            app.shown = Some(shown_of("Quick check", "2026-12-15 10:33", one, None));
            audit_sizes(app, "details single window");
            let mut cur = valid_report(43.6);
            cur.gpu_source = report::GpuSource::CurrentMachine;
            cur.gpu = Some(report::GpuCard { name: "CURRENT PNG GPU".into(), vendor_id: "0x10de".into(), device_id: "0x0001".into(), driver: Some("99.99".into()) });
            cur.setup.clear();
            app.shown = Some(shown_of("Quick check", "2026-12-15 10:33", cur, None));
            audit_sizes(app, "details unrecorded gpu");
            let mut r2 = valid_report(45.1);
            r2.pack_id = "v02-drive".into();
            r2.scenes = vec![scene_row(0, "drive", 45.1, Some(35.0), Some(0.1))];
            r2.expected_scenes = 1;
            let a = shown_of("v0.2 Flights", "2026-12-15 10:00", valid_report(43.6), None);
            let b = shown_of("v0.2 Driving", "2026-12-15 10:00", r2, None);
            app.results = vec![a.clone(), b];
            app.shown = Some(a);
            app.results_tab = ResultsTab::Details;
            audit_sizes(app, "details chained");
            app.results.clear();

            // Results -> History.
            let mut e0 = hentry("2026-12-15 10:33", "Quick check", "v02", da.clone(), HistoryStatus::Valid, Some(72.4), Some(43.6), Some(34.8));
            e0.parts = vec![hpart(da.clone(), "v02", "Quick check", Some(72.4), Some(43.6), Some(34.8), HistoryStatus::Valid)];
            let e1 = hentry("2026-12-15 09:05", "A very long test name that needs trimming", "v02", db.clone(), HistoryStatus::EndedEarly, Some(55.9), Some(33.8), Some(27.1));
            let mut e2 = hentry("2026-12-14 20:00", "Full benchmark", "v02+v02-drive", dc.clone(), HistoryStatus::Valid, None, None, None);
            e2.chained = true;
            e2.parts = vec![
                hpart(da.clone(), "v02", "v0.2 Flights", Some(72.4), Some(43.6), Some(34.8), HistoryStatus::Valid),
                hpart(db.clone(), "v02-drive", "v0.2 Driving", Some(70.1), Some(45.1), Some(35.0), HistoryStatus::Partial),
            ];
            let mut e3 = hentry("2026-12-14 17:52", "Quick check", "v02", db.clone(), HistoryStatus::Invalid, None, None, None);
            e3.personal = true;
            app.entries = vec![e0, e1, e2, e3];
            app.results_tab = ResultsTab::History;
            app.hist_expanded = None;
            app.hist_sel.clear();
            audit_sizes(app, "history list");
            app.hist_expanded = Some(2);
            audit_sizes(app, "history chained expanded");
            app.hist_sel = vec![0, 2];
            audit_sizes(app, "history selected two");
            app.hist_sel.clear();
            app.ui_state.borrow_mut().close_select();
            app.ui_state.borrow_mut().set_scroll("main", 0.0);
            let _ = app.render_to_canvas(1120, 800);
            assert!(tap_named(app, "hist-filter", 1120, 800));
            assert!(app.ui_state.borrow().open_select().is_some());
            audit_sizes(app, "history filter dropdown open");
            app.ui_state.borrow_mut().close_select();
            app.hist_filter = 1;
            audit_sizes(app, "history filtered");
            app.hist_filter = 0;
            app.hist_expanded = None;
            app.hist_sel.clear();
            app.entries.clear();
            app.hist_loading = true;
            audit_sizes(app, "history loading");
            app.hist_loading = false;
            audit_sizes(app, "history empty");

            // Results -> Compare.
            app.entries = vec![
                hentry("2026-12-15 10:33", "Quick check", "v02", da.clone(), HistoryStatus::Valid, Some(72.4), Some(43.6), Some(34.8)),
                hentry("2026-12-15 09:05", "Quick check", "v02", db.clone(), HistoryStatus::Valid, Some(70.3), Some(41.5), Some(33.1)),
                hentry("2026-12-14 20:00", "Full benchmark", "v02+v02-drive", dc.clone(), HistoryStatus::Valid, None, None, None),
            ];
            let good_a = valid_report(43.6);
            let mut good_b = valid_report(41.5);
            good_b.setup = good_a.setup.clone();
            good_b.overall_fps = Some(41.5);
            good_b.rendered_fps = Some(41.5);
            app.results_tab = ResultsTab::Compare;
            app.pick = [None, None];
            app.pick_rep = [None, None];
            app.pics = false;
            audit_sizes(app, "compare pick none");
            app.pick = [Some(0), Some(1)];
            audit_sizes(app, "compare loading");
            app.pick_rep = [Some(good_a.clone()), Some(good_b.clone())];
            audit_sizes(app, "compare comparable");
            let mut inc = good_a.clone();
            inc.pack_id = "v02-drive".into();
            inc.gpu_source = report::GpuSource::Unknown;
            inc.gpu = None;
            inc.setup.clear();
            inc.scenes = inc.scenes.into_iter().take(2).collect();
            app.pick_rep = [Some(good_a.clone()), Some(inc)];
            audit_sizes(app, "compare incomparable");
            let mut pa = good_a.clone();
            pa.personal = true;
            app.pick_rep = [Some(pa.clone()), Some(pa)];
            audit_sizes(app, "compare personal");
            app.pick = [Some(0), Some(1)];
            app.pick_rep = [Some(good_a.clone()), Some(good_b.clone())];
            app.pics = true;
            audit_sizes(app, "compare pictures");
            app.pick = [Some(0), Some(2)];
            app.pick_rep = [Some(good_a.clone()), Some(good_b.clone())];
            audit_sizes(app, "compare pictures no shared");
            app.pics = false;

            // Results -> Sweep.
            app.results_tab = ResultsTab::Sweep;
            app.sweep_q = sweep::Queue::default();
            app.sweep_msg.clear();
            app.sweep = None;
            app.sweep_last.clear();
            audit_sizes(app, "sweep empty");
            let s1 = Setup::default();
            let s2 = Setup { upscaler: profile::Upscaler::Quality, ..Setup::default() };
            let s3 = Setup { upscaler: profile::Upscaler::Native, ..Setup::default() };
            app.sweep_q.items = vec![s1, s2, s3, Setup { upscaler: profile::Upscaler::Performance, ..Setup::default() }];
            app.sweep_msg = "That setup is already in the queue.".into();
            audit_sizes(app, "sweep queue");
            app.sweep_last = vec![
                sweep::Row { setup: s1, fps: Some(43.6), low1_fps: Some(34.8), stutters_per_min: Some(0.2), score: Some(72.4) },
                sweep::Row { setup: s2, fps: None, low1_fps: None, stutters_per_min: None, score: None },
            ];
            app.sweep_q.items.clear();
            app.sweep_msg.clear();
            audit_sizes(app, "sweep results");
            app.sweep = Some(sweep::Sweep { queue: vec![s1, s2], next: 1, rows: vec![sweep::Row { setup: s1, fps: Some(43.6), low1_fps: Some(34.8), stutters_per_min: Some(0.2), score: Some(72.4) }] });
            let p = crate::parse::progress_line("[1:02] launch 1/1 scene 2/5 Measuring 40%", &crate::parse::Sensitive::default()).unwrap();
            app.view = Some(view::derive(Some(&p), Pack::V01Full, 62, 12_000));
            app.sweep_stop = false;
            audit_sizes(app, "sweep active");
            app.sweep_stop = true;
            audit_sizes(app, "sweep stopping");
            app.sweep = None;
            app.view = None;
            app.sweep_stop = false;
            app.sweep_last.clear();

            // System -> This PC.
            app.dest = Dest::System;
            app.system_tab = SystemTab::ThisPc;
            app.sys = None;
            let mut rt = rt_info("larpcity", "larp-amd", &copy_exe(app), "direct", "supported");
            rt.data_root = Some(tmp.path().join("runtime"));
            let vodka = rt_info("vodka", "VODKA", r"C:\Games\DemoGame\vodka-test\vodka.exe", "run", "untested");
            app.runtime_pick = RuntimePicker::new(vec![rt, vodka]);
            app.sst = ready_sst();
            app.sst.runtime.default = DefaultRuntime::Missing;
            app.sst.benchmark_copy.path = Some(tmp.path().join("runtime"));
            app.pm_answer = None;
            audit_sizes(app, "this pc loading");
            app.sys = Some(pages::SysInfo {
                gpus: vec![
                    pages::GpuLine { name: "AMD Radeon RX 9070".into(), vram_mb: 16304, driver: "32.0.21025.1024".into(), vendor_id: 0x1002, shared_mb: 8192 },
                    pages::GpuLine { name: "AMD Radeon(TM) Graphics".into(), vram_mb: 512, driver: "32.0.0".into(), vendor_id: 0x1002, shared_mb: 8192 },
                ],
                cpu: "A long processor name that still fits the row".into(),
                ram_mb: Some(32768),
                os: "Windows 11, build 26200".into(),
                free_bytes: Some(139 * 1024 * 1024 * 1024),
            });
            audit_sizes(app, "this pc two gpus");
            app.sys.as_mut().unwrap().free_bytes = Some(2 * 1024 * 1024 * 1024);
            audit_sizes(app, "this pc low disk");
            app.sst.runtime.default = DefaultRuntime::Stale { exe: PathBuf::from(r"D:\gone\vodka.exe") };
            app.rt_msg = "Runs will use larp-amd. This is a longer message that may wrap onto a second line inside the Run with card.".into();
            audit_sizes(app, "this pc stale default");
            app.sst.runtime.default = DefaultRuntime::Missing;
            app.rt_msg.clear();

            // System -> Game settings.
            app.system_tab = SystemTab::GameSettings;
            app.runtime_pick.selected = 0;
            app.setup = Setup::default();
            app.gs = Some(mbench_detect::gamesettings::parse("resolution=1920x1080\nupscaler_mode=quality\nframe_generation=2x\nray_tracing=on\npreset=high\nframe_rate=60\nreflex=on\nvsync=off\n"));
            app.gs_msg.clear();
            audit_sizes(app, "game settings diffs");
            app.setup.my_settings = true;
            app.gs_msg = "The fixed benchmark preset is on. It is applied to the test copy only during a run and put back afterwards.".into();
            audit_sizes(app, "game settings my settings");
            app.setup.my_settings = false;
            app.gs_msg.clear();
            app.gs = None;
            audit_sizes(app, "game settings reading");
            app.runtime_pick = RuntimePicker::new(vec![rt_info("larpcity", "larp-amd", r"C:\LBenchTest\main\Larp\bin\larp.exe", "direct", "supported")]);
            app.gs = None;
            audit_sizes(app, "game settings no folder");

            // System -> Logs.
            app.system_tab = SystemTab::Logs;
            app.log_lines.clear();
            app.shown = None;
            app.error = None;
            app.tool_tail = None;
            app.diag_msg.clear();
            app.diag_busy = false;
            app.log_filter = pages::Filter::All;
            audit_sizes(app, "logs empty");
            app.log_lines = vec![
                pages::LogLine { t_ms: 61_802_000, level: "INFO".into(), src: "game".into(), code: String::new(), detail: "Run started. Test: Quick check, preset: Series X 1440p Balanced.".into() },
                pages::LogLine { t_ms: 61_834_000, level: "WARN".into(), src: "director".into(), code: "WEATHER".into(), detail: "A deliberately long log line that is wider than the log box so it must be trimmed with an ellipsis and kept readable in its tooltip instead of overflowing its row.".into() },
                pages::LogLine { t_ms: 61_840_000, level: "ERROR".into(), src: "game".into(), code: "X".into(), detail: "Something failed".into() },
            ];
            audit_sizes(app, "logs lines all");
            app.log_filter = pages::Filter::Problems;
            audit_sizes(app, "logs lines problems");
            app.log_filter = pages::Filter::All;
            let mut r = valid_report(33.8);
            r.crash = Some(crash_record());
            let mut s = shown_of("Full benchmark", "2026-12-15 09:05", r, None);
            s.status = Some(HistoryStatus::EndedEarly);
            s.status_text = "Ended early: Graphics device removed".into();
            app.shown = Some(s);
            app.error = Some("TOOL_EXIT".into());
            app.tool_tail = Some("the launch tool stopped at <path> because the game did not reach the world before the time limit".into());
            app.diag_msg = "Diagnostics bundle saved. Its path is copied: attach that file to your report. This sentence is deliberately long so that the status note wraps onto a second line.".into();
            audit_sizes(app, "logs crash strip");
            app.diag_busy = true;
            app.diag_msg = "Building the diagnostics bundle...".into();
            audit_sizes(app, "logs diagnostics busy");
        });
    }

    #[test]
    fn a_hud_line_on_the_child_stderr_becomes_the_painted_frame() {
        let mut sh = crate::session::Shared::new(crate::parse::Sensitive::default());
        sh.on_stderr_line("[1:02] launch 1/1 scene 2/5 Measuring 40%");
        sh.on_stderr_line("hud/1 src=log fps=92.4 ms=10.82 low1=- gpu=96 vram=12083/16281 ft=5:10.8,11.0");
        sh.on_stderr_line("hud/9 fps=1.0 gpu=1");
        sh.on_stderr_line("error: PLAN_TEMP_LEFTOVER: x");
        // Progress and error lines on the same stream work as before.
        let p = sh.progress.clone().expect("progress kept");
        assert_eq!((p.stage, p.pct), (Stage::Measuring, 40));
        assert_eq!(sh.error.as_deref(), Some("PLAN_TEMP_LEFTOVER"));
        // The hud/1 frame is kept; the unknown hud/9 line changed nothing.
        let f = sh.hud.clone().expect("hud frame kept");
        assert_eq!((f.fps, f.gpu), (Some(92.4), Some(96.0)));
        // The overlay paints exactly that frame.
        let d = overlay::detail(&overlay::DetailInput { line: "Scene 2/5   Measuring   40%", pct: 40, stage: Stage::Measuring, in_stage_ms: 0, launch: (1, 1), scene: (Some(2), Some(5)), scene_label: "", scene_pct: Some(40), overall_pct: 40, part: "", event: None, timing: overlay::SceneTimingView::default() });
        let data = crate::hud::HudData::live(&d, sh.hud.as_ref(), false, Vec::new(), 62);
        assert_eq!((data.fps.as_str(), data.frame_ms.as_str(), data.gpu_busy, data.graph.len()), ("92.4", "10.8", Some(96.0), 2));
        let bmp = crate::hud::render_bmp(overlay::HudLevel::Advanced, &data, 1.0);
        assert!(bmp.len() > 54);
        // A line from another HUD version alone never sets a frame.
        let mut only9 = crate::session::Shared::new(crate::parse::Sensitive::default());
        only9.on_stderr_line("hud/9 fps=1.0");
        assert!(only9.hud.is_none() && only9.progress.is_none() && only9.error.is_none());
    }

    #[test]
    fn hud_level_is_one_control_that_cycles_and_persists() {
        with_app(|app| {
            let dir = app.host.state_dir.clone().expect("fake state folder");
            app.hud = overlay::HudLevel::Strip;
            frame(app, 1120, 1400);
            assert!(has_text(app, "HUD over the game: Strip"));
            assert!(hit_named(app, "opt-ovl-adv").is_none(), "the separate Advanced tick is gone");
            let mut seen = Vec::new();
            for _ in 0..4 {
                assert!(tap_named(app, "opt-hud", 1120, 1400));
                seen.push(app.hud);
                assert_eq!(crate::prefs::load_from(&dir).hud, app.hud, "each step is saved");
            }
            assert_eq!(seen, [overlay::HudLevel::Advanced, overlay::HudLevel::Full, overlay::HudLevel::Off, overlay::HudLevel::Strip]);
            app.hud = overlay::HudLevel::Off;
            assert!(app.running_note_text().starts_with("The HUD over the game is off."));
            app.hud = overlay::HudLevel::Full;
            assert!(app.running_note_text().contains("Full HUD"));
            frame(app, 1120, 1400);
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    /// The child command lines one Start makes, in order (warm-up first): the
    /// same plan and per-launch argument builder `start_inner` and `next_part` use
    /// (only the warm-up launch is shortened).
    #[allow(clippy::too_many_arguments)]
    fn start_lines(host: &Host, choice: Choice, fx: bool, warm: bool, setup: Setup, hud: overlay::HudLevel, pm: bool, avail: &[Pack]) -> Vec<String> {
        let plan = plan_start(choice, fx, warm, avail).expect("every offered choice plans");
        let mut lines = Vec::new();
        for (i, p) in plan.chain.iter().enumerate() {
            let parts: &[Pack] = if !plan.session.is_empty() && i + 1 == plan.chain.len() { &plan.session } else { &[] };
            let q = plan.warm.is_some() && i == 0;
            // 0.1.4: the benchmark flags with a fixed id (the real one is random per Start).
            let bench = bench_at(choice, "0123456789abcdef0123456789abcdef", &plan.chain, &plan.session, plan.warm.is_some(), i);
            let lp = spawn::launch_plan(host, *p, parts, pm, fx, setup, hud.on(), q, None, bench.as_ref()).expect("launch plan");
            assert!(p.launchable() && parts.iter().all(|q| q.launchable()), "a legacy pack in the chain");
            let line: Vec<String> = lp.argv.iter().map(|a| a.to_string_lossy().into_owned()).collect();
            assert!(!line.iter().any(|a| a.ends_with(r"\v01") || a.ends_with(r"\v01-fx") || a.ends_with(r"\v01-quick") || a.contains(r"\test\")), "{line:?}");
            lines.push(line.join(" "));
        }
        lines
    }

    /// uiwire item 2 (smallfix item 1): the exact child command lines of every
    /// Start choice, in order (warm-up first), compared with
    /// `testdata\start-commands.golden.txt`. The first block is a first click on
    /// Start in a fresh window: every option at the window's real default
    /// (frame capture on, so `--presentmon`); one extra row turns capture off.
    /// The matrix keeps capture at that default. No runner. On a mismatch the
    /// actual text is written to `%TEMP%\mbench-uiwire\start-commands.actual.txt`.
    #[test]
    fn start_command_lines_golden() {
        let host = Host { env: mbench_detect::scan::HostEnv::default(), state_dir: None, config: mbench_detect::config::Config::default(), repo_root: PathBuf::from(r"C:\mbench"), mbench_exe: None };
        let avail = EVERY.to_vec();
        // The window's own start-up state (with_app changes none of these fields).
        let mut d: Option<(Choice, bool, bool, Setup, bool)> = None;
        with_app(|app| {
            d = Some((app.selected_choice().expect("a card is selected"), app.fx, app.warm, app.setup, app.pm));
        });
        let (dchoice, dfx, dwarm, dsetup, dpm) = d.expect("default state");
        assert_eq!(dchoice, Choice::Standard, "Standard is the default");
        let dhud = crate::prefs::Prefs::default().hud;
        assert!(dpm, "frame capture is on by default");
        let mut out = String::from("# Medusa Bench launcher: every Start choice and its child command lines (mbench.exe <args>).\n# Generated by mbench-ui ui::tests::start_command_lines_golden; frame capture as on a first start (on), no runner.\n");
        let mut block = |title: &str, lines: Vec<String>| {
            out.push_str(&format!("\n[{title}]\n"));
            for (i, l) in lines.iter().enumerate() {
                out.push_str(&format!("  {}: {l}\n", i + 1));
            }
        };
        block("First click on Start: launcher defaults (frame capture on)", start_lines(&host, dchoice, dfx, dwarm, dsetup, dhud, dpm, &avail));
        block("Launcher defaults, frame capture off", start_lines(&host, dchoice, dfx, dwarm, dsetup, dhud, false, &avail));
        // Every choice with Include Explosions on and off (Explosions only exists only with it on;
        // City skyline has no explosions part, so both of its rows are the same).
        let mut choices: Vec<(String, Choice, bool)> = Vec::new();
        for c in args::CHOICES {
            for fx in [true, false] {
                if c == Choice::ExplosionsOnly && !fx {
                    continue;
                }
                let name = if c == Choice::ExplosionsOnly { c.name().to_string() } else { format!("{}, Include Explosions {}", c.name(), if fx { "on" } else { "off" }) };
                choices.push((name, c, fx));
            }
        }
        for (name, choice, fx) in choices {
            for warm in [false, true] {
                for hud in [overlay::HudLevel::Off, overlay::HudLevel::Strip] {
                    for personal in [false, true] {
                        let setup = Setup { my_settings: personal, ..Setup::default() };
                        let title = format!("{name} | warm-up {} | HUD {} | personal settings {}", if warm { "on" } else { "off" }, hud.label(), if personal { "on" } else { "off" });
                        block(&title, start_lines(&host, choice, fx, warm, setup, hud, dpm, &avail));
                    }
                }
            }
        }
        let golden = include_str!("../testdata/start-commands.golden.txt").replace("\r\n", "\n");
        if out != golden {
            let d = std::env::temp_dir().join("mbench-uiwire");
            let _ = ensure_output_dir(&d) && write_shot(&d, "start-commands.actual.txt", out.as_bytes());
            panic!("the Start command lines changed; actual written to {}", d.join("start-commands.actual.txt").display());
        }
        let first = golden.split("\n[").nth(1).expect("first block");
        // The Explosions-only card runs v02-explosions, never the 0.1.0 v02-combat or the legacy v01-fx.
        assert!(golden.contains(r"--pack C:\mbench\packs\v02-explosions --probe vs-combat"));
        assert!(!golden.contains("v01-fx") && !golden.contains("v02-combat"));
        // A: no scored launch is shortened; only a warm-up line (the first of a warm-up block) has --quick.
        for blk in golden.split("\n[").skip(1) {
            let warm = blk.contains("| warm-up on");
            for (i, l) in blk.lines().skip(1).enumerate() {
                assert_eq!(l.ends_with("--quick"), warm && i == 0, "{blk}");
            }
        }
        // The default Standard is one launch of the full flights, the drive and v02-explosions.
        assert!(first.contains(r"--session C:\mbench\packs\v02 C:\mbench\packs\v02-drive C:\mbench\packs\v02-explosions --probe vs-full"), "{first}");
        // The first-click block runs with frame capture; the capture-off row does not.
        assert!(first.starts_with("First click on Start") && first.contains("--presentmon"), "{first}");
        let off = golden.split("\n[").nth(2).expect("capture-off block");
        assert!(off.starts_with("Launcher defaults, frame capture off") && !off.contains("--presentmon"), "{off}");
        // smallfix item 8 (A3): an Explosions-only warm-up is a shortened run, then the full one.
        let ex = golden.split("\n[").find(|b| b.starts_with("Explosions only | warm-up on | HUD Off | personal settings off")).expect("explosions warm-up block");
        let ex_lines: Vec<&str> = ex.lines().skip(1).collect();
        assert_eq!(ex_lines.len(), 2, "{ex}");
        assert!(ex_lines[0].ends_with("--quick") && !ex_lines[1].ends_with("--quick"), "{ex}");
    }

    /// smallfix item 2 (A11): tools left over from before an update refuse Start
    /// before anything runs, with a plain message (never "tampered") and the
    /// one-click reinstall; a file changed by something else gets its own
    /// message; a successful reinstall clears the refusal.
    #[test]
    fn a11_out_of_date_tools_refuse_start_with_one_click_reinstall() {
        with_app(|app| {
            app.sst.tools.status = ToolsStatus::OutOfDate;
            app.sst.tools.verified = false;
            app.sst.tools.reason = setup_status::TOOLS_OUT_OF_DATE_REASON.into();
            app.start();
            assert!(app.run.is_none(), "nothing started");
            assert_eq!(app.pre_blocker.as_ref().map(|b| b.refusal), Some(precheck::Refusal::ToolsOutOfDate));
            assert!(app.message.contains("These tools are not the version this build uses. Reinstall them.") && !app.message.to_lowercase().contains("updated") && !app.message.to_lowercase().contains("tamper"), "{}", app.message);
            assert!(scroll_to(app, "start-block-reinstall", 1120, 900), "the reinstall action is on the Start card");
            assert!(has_text(app, "Reinstall the tools"));
            assert!(!texts(app).join("\n").to_lowercase().contains("tamper"));
            // The install step answered OK: Start works again.
            *app.setup_slot.lock().unwrap() = Some((2, spawn::WizAnswer { ok: true, code: String::new(), text: "The tools are installed.".into(), lines: vec![] }));
            app.collect();
            assert!(!app.pre_block && app.pre_blocker.is_none());
            assert_eq!(app.message, TOOLS_REINSTALLED);
            // Changed by something else: its own sentence, same action.
            app.message.clear();
            app.sst.tools.status = ToolsStatus::Tampered;
            app.sst.tools.reason = setup_status::TOOLS_CHANGED_REASON.into();
            app.start();
            assert_eq!(app.pre_blocker.as_ref().map(|b| b.refusal), Some(precheck::Refusal::ToolsChanged));
            assert!(app.message.contains("changed by something else"), "{}", app.message);
            // A failed reinstall keeps the refusal and says why.
            *app.setup_slot.lock().unwrap() = Some((2, spawn::WizAnswer { ok: false, code: "TOOLS_NOT_WRITABLE".into(), text: "The tools folder is not writable.".into(), lines: vec![] }));
            app.setup_busy = None;
            app.collect();
            assert!(app.pre_block && app.message == "The tools folder is not writable.");
            assert!(precheck::tools_block(ToolsStatus::Missing).is_none() && precheck::tools_block(ToolsStatus::Installed).is_none());
        });
    }

    /// Scroll the main view from the top until control `name` is on screen.
    fn scroll_to(app: &mut App, name: &str, w: i32, h: i32) -> bool {
        app.ui_state.borrow_mut().set_scroll("main", 0.0);
        for _ in 0..40 {
            frame(app, w, h);
            if hit_named(app, name).is_some_and(|r| r.y >= 0 && r.y + r.h <= h) {
                return true;
            }
            let off = app.ui_state.borrow().scroll_offset("main");
            app.ui_state.borrow_mut().set_scroll("main", off + 120.0);
        }
        false
    }

    fn consent_out(code: &str, accepted: bool) -> consent::Answer {
        let tail = if accepted { "OK: This runtime is recorded and accepted. Runs on it are labelled untested runtime." } else { "OK: This runtime is recorded but not accepted yet." };
        consent::parse(&format!("runtime record: {code}\n{tail}\n"))
    }

    /// S-TESTER-UI item 1: a run refusal opens the card and runs only the record
    /// step; nothing accepts until the click, the click sends exactly the code
    /// shown, a stale code is refused and refreshed, and Start works afterwards
    /// without a restart.
    #[test]
    fn consent_card_flow_in_the_window() {
        with_app(|app| {
            app.consent_runs.clear();
            app.finish_error_for_test("COPY_CONSENT_MISSING");
            assert_eq!(app.consent_runs, vec![args::RecordCmd::Check], "only the record step runs on its own");
            assert!(app.start_block_reason().is_some(), "Start waits while the copy is checked");
            frame(app, 1120, 800);
            assert!(hit_named(app, "consent-use").is_none() && has_text(app, "Checking this copy"));
            app.on_consent_answer(false, consent_out("3f9a1c2b7d10", false));
            frame(app, 1120, 800);
            assert!(has_text_exact(app, "Runtime code: 3f9a1c2b7d10") && has_text(app, "untested runtime"));
            assert!(!has_text(app, "Code: COPY_CONSENT_MISSING"), "the consent card replaces the catalogue card");
            assert_eq!(app.consent_runs.len(), 1, "showing the code never accepts");
            // The click: exactly the code on the card.
            assert!(tap_named(app, "consent-use", 1120, 800));
            assert_eq!(app.consent_runs.last(), Some(&args::RecordCmd::Accept(consent::RuntimeCode::for_test("3f9a1c2b7d10"))));
            assert_eq!(args::RecordCmd::Accept(consent::RuntimeCode::for_test("3f9a1c2b7d10")).argv(), ["setup", "record-copy", "--accept", "3f9a1c2b7d10"].map(std::ffi::OsString::from).to_vec());
            // The copy changed in between: refused, the old code dropped, the record step runs again.
            app.ui_state.borrow_mut().set_focus(Some(kit::id_of("consent-use")));
            app.on_consent_answer(true, consent::parse("REFUSED COPY_CONSENT_PREFIX: Those characters do not match this copy as it is now.\n"));
            assert_eq!(app.consent_runs.last(), Some(&args::RecordCmd::Check));
            // uiwire2 A2: keyboard focus is no longer on the accept button.
            assert!(!app.ui_state.borrow().is_focused(kit::id_of("consent-use")) && app.ui_state.borrow().is_focused(kit::id_of("consent-check")));
            frame(app, 1120, 800);
            assert!(has_text(app, "The copy changed after the code was shown") && hit_named(app, "consent-use").is_none());
            app.on_consent_answer(false, consent_out("0123456789ab", false));
            frame(app, 1120, 800);
            assert!(has_text_exact(app, "Runtime code: 0123456789ab") && !has_text(app, "3f9a1c2b7d10"));
            assert!(tap_named(app, "consent-use", 1120, 800));
            assert_eq!(app.consent_runs.last(), Some(&args::RecordCmd::Accept(consent::RuntimeCode::for_test("0123456789ab"))), "the new code, never the old one");
            app.on_consent_answer(true, consent_out("0123456789ab", true));
            assert!(app.error.is_none() && app.start_block_reason().is_none(), "Start works without a restart");
            frame(app, 1120, 800);
            assert!(has_text(app, "Accepted. Press Start") && hit_named(app, "consent-use").is_none());
            let n = app.consent_runs.len();
            app.start();
            assert!(app.consent.is_none(), "Start closes the accepted card");
            assert_eq!(app.consent_runs.len(), n, "Start never runs a consent step");
        });
    }

    /// Item 4: a setup step that answers COPY_RECORD_MISSING, COPY_CONSENT_MISSING
    /// or COPY_RECORD_CHANGED shows the consent card on the Setup page itself
    /// (onboarding and manage), with the same actions as on Start, and the
    /// page's height counts the card (its last control is still reachable).
    #[test]
    fn consent_card_on_the_setup_page_after_a_setup_step() {
        with_app(|app| {
            for (onb, code, last) in [(false, "COPY_RECORD_MISSING", "setup-manage-toggle"), (false, "COPY_CONSENT_MISSING", "setup-manage-toggle"), (true, "COPY_RECORD_CHANGED", "onb-skip"), (true, "COPY_CONSENT_MISSING", "onb-skip")] {
                app.consent = None;
                app.consent_runs.clear();
                app.dest = Dest::Setup;
                app.setup_skipped = !onb;
                app.onboarding_forced = onb;
                app.sst.first_run = false;
                assert_eq!(app.onboarding_visible(), onb);
                // Before: the card is not on the page.
                frame(app, 1120, 700);
                assert!(!has_text(app, "Checking this copy") && hit_named(app, "consent-check").is_none(), "{code}");
                *app.setup_slot.lock().unwrap() = Some((0, spawn::WizAnswer { ok: false, code: code.into(), text: "This copy needs your OK.".into(), lines: vec![] }));
                app.setup_busy = None;
                app.collect();
                assert_eq!(app.consent_runs, vec![args::RecordCmd::Check], "{code}: only the record step runs");
                app.ui_state.borrow_mut().set_scroll("main", 0.0);
                frame(app, 1120, 700);
                assert!(has_text(app, "Checking this copy") && hit_named(app, "consent-use").is_none(), "{code}: the card is on the Setup page");
                app.on_consent_answer(false, consent_out("3f9a1c2b7d10", false));
                assert!(scroll_to(app, "consent-use", 1120, 700), "{code}");
                assert!(has_text_exact(app, "Runtime code: 3f9a1c2b7d10"), "{code}");
                assert!(matches!(app.dest, Dest::Setup), "{code}: still on Setup");
                // Height accounting: the page's last control is fully reachable, also narrow.
                for (w, h) in [(1120, 700), (760, 600)] {
                    assert!(scroll_to(app, last, w, h), "{code}: {last} reachable at {w}x{h}");
                    assert!(scroll_to(app, "consent-use", w, h), "{code}: card reachable at {w}x{h}");
                }
                // The same action as on Start: exactly the code shown.
                assert!(scroll_to(app, "consent-use", 1120, 700) && tap_named(app, "consent-use", 1120, 700), "{code}");
                assert_eq!(app.consent_runs.last(), Some(&args::RecordCmd::Accept(consent::RuntimeCode::for_test("3f9a1c2b7d10"))), "{code}");
            }
        });
    }

    /// The forbidden codes never open the card and never run a record or accept step.
    #[test]
    fn consent_card_never_opens_for_forbidden_codes() {
        with_app(|app| {
            for c in ["GAME_BUILD_DIFFERS", "COPY_RECORD_UNTRUSTED", "RECORD_NOT_CLEAN", "RECORD_OPTI_POLICY", "ARM_GATE_REFUSED"] {
                app.consent = None;
                app.consent_runs.clear();
                app.finish_error_for_test(c);
                assert!(app.consent.is_none() && app.consent_runs.is_empty(), "{c}");
                frame(app, 1120, 800);
                assert!(hit_named(app, "consent-use").is_none() && has_text(app, errors::lookup(c).title), "{c}");
            }
        });
    }

    /// Off-screen renders of the consent card (wide and narrow), written to
    /// `%TEMP%\mbench-uiwire\` for a look.
    #[test]
    fn consent_card_renders_wide_and_narrow() {
        with_app(|app| {
            let dir = std::env::temp_dir().join("mbench-uiwire");
            assert!(ensure_output_dir(&dir));
            app.finish_error_for_test("COPY_RECORD_CHANGED");
            app.on_consent_answer(false, consent::parse("runtime record: aa00bb11cc22\n  extra: bin\\new.dll\n  changed: OptiScaler.ini\nOK: This copy changed since it was recorded.\n"));
            for (name, w, h) in [("consent-changed-wide", 1120, 800), ("consent-changed-narrow", 760, 900)] {
                assert!(scroll_to(app, "consent-use", w, h), "{name}: the card is reachable");
                assert!(has_text(app, "New file: bin\\new.dll") && hit_named(app, "consent-use").is_some(), "{name}");
                let r = hit_named(app, "consent-use").unwrap();
                assert!(r.x >= 0 && r.x + r.w <= w, "{name}: the button fits");
                assert!(write_shot(&dir, &format!("{name}.bmp"), &app.snapshot_bmp()), "{name}");
            }
            let mut card = consent::Card::open("COPY_RECORD_MISSING").unwrap();
            card.on_check(consent::Answer::Refused { code: "RECORD_NOT_CLEAN".into() });
            app.consent = Some(card);
            for (name, w, h) in [("consent-refused-wide", 1120, 800), ("consent-refused-narrow", 760, 900)] {
                assert!(scroll_to(app, "consent-check", w, h), "{name}: the card is reachable");
                assert!(hit_named(app, "consent-use").is_none() && hit_named(app, "consent-check").is_some(), "{name}");
                assert!(write_shot(&dir, &format!("{name}.bmp"), &app.snapshot_bmp()), "{name}");
            }
        });
    }

    #[test]
    fn warm_up_is_off_by_default_and_uses_the_benchmark_family_never_v01_quick() {
        with_app(|app| {
            assert!(!app.warm, "warm-up is opt-in");
        });
        let avail = crate::args::EVERY.to_vec();
        for next in args::CHOICES.map(|c| c.parts(true)) {
            let w = warmup::pick_pack(&next, &avail).expect("a warm-up pack");
            assert_eq!(w, next[0], "the benchmark's own first part");
            let chain = warmup::chain_with(w, &next);
            assert_eq!(chain.first(), Some(&next[0]));
            assert!(!chain.contains(&Pack::V01Quick));
        }
        assert_eq!(warmup::pick_pack(&[Pack::V02], &[Pack::V01Quick, Pack::MotionPan]), None, "no same-family pack: skip, never v01-quick");
        assert_eq!(warmup::pick_pack(&[Pack::V01Quick], &crate::args::EVERY), None);
    }

    /// P1-2 / b4 / b5 / S2b: selecting a runner in setup keeps Record frame times ticked and
    /// usable (no disabling note); the Start argv (single and one-launch session OL1) has
    /// --runtime and --presentmon together with the PresentMon env; a direct install is never
    /// forwarded as --runtime and the screen says so.
    #[test]
    fn p1_2_runner_start_argv_sends_presentmon_and_direct_installs_are_not_forwarded() {
        with_app(|app| {
            let copy = rt_info("larpcity", "larp-amd", &copy_exe(app), "direct", "supported");
            let runner = fake_runner_for(app, "vodka", "VODKA", b"MZ-vodka-fixture");
            app.pm = true;
            app.sst = ready_sst();
            app.sst.benchmark_copy.path = Some(bench_copy_path(app));
            app.runtime_pick = RuntimePicker::new(vec![copy.clone(), runner.clone()]);
            app.runtime_pick.selected = 0;
            app.dest = Dest::Benchmark;
            app.setup_skipped = true;
            app.onboarding_forced = false;
            // Full setup-pick action.
            app.act(Act::SetupPick(1));
            assert_eq!(app.runtime_pick.selected, 1);
            assert!(app.selected_is_runner());
            assert!(app.pm, "PresentMon stays ticked for a runner");
            app.act(Act::TogglePm);
            assert!(!app.pm, "the PresentMon toggle can be turned off with a runner");
            app.act(Act::TogglePm);
            assert!(app.pm, "and back on");
            frame(app, 1120, 1500);
            assert!(!has_text(app, "not available with this runner yet"));
            let flat = |p: &spawn::LaunchPlan| -> Vec<String> { p.argv.iter().map(|a| a.to_string_lossy().into_owned()).collect() };
            let pm_path = app.host.config.presentmon.to_string_lossy().into_owned();
            // Single-pack path.
            let single = app.launch_plan_for(Pack::V02, &[]).expect("single plan");
            let a = flat(&single);
            assert!(a.windows(2).any(|w| w[0] == "--runtime" && w[1] == runner.exe.to_string_lossy()), "{a:?}");
            assert!(a.iter().any(|x| x == "--presentmon") && !a.iter().any(|x| x.contains("allow-unpinned")), "{a:?}");
            assert_eq!(single.pm_env.as_deref(), Some(pm_path.as_str()));
            // One-launch session path (OL1).
            let parts = Choice::Standard.parts(false);
            assert!(args::one_launch(&parts));
            let sess = app.launch_plan_for(Pack::V02, &parts).expect("session plan");
            let sa = flat(&sess);
            assert!(sa.iter().any(|x| x == "--session") && sa.windows(2).any(|w| w[0] == "--runtime" && w[1] == runner.exe.to_string_lossy()), "{sa:?}");
            assert!(sa.iter().any(|x| x == "--presentmon"), "{sa:?}");
            assert_eq!(sess.pm_env.as_deref(), Some(pm_path.as_str()));
            // PresentMon is fully wired for runners: the shared builder emits both when asked.
            let forced = spawn::launch_plan(&app.host, Pack::V02, &[], true, false, app.setup, false, true, Some(&runner.exe), None).unwrap();
            let fa = flat(&forced);
            assert!(fa.iter().any(|x| x == "--runtime") && fa.iter().any(|x| x == "--presentmon") && forced.pm_env.is_some(), "{fa:?}");

            // A direct install (not a benchmark copy) is never forwarded as --runtime; the screen
            // shows the benchmark copy as the run target and PresentMon stays available.
            let direct = fake_direct_install(app, "old");
            assert!(matches!(app.runtime_role(&direct), crate::runtime_pick::Role::Blocked(n) if n.contains("make a benchmark copy")));
            app.pm = true;
            app.runtime_pick = RuntimePicker::new(vec![copy.clone(), direct.clone()]);
            app.runtime_pick.selected = 1;
            app.runtime_user_picked = true;
            app.dest = Dest::Benchmark;
            frame(app, 1120, 1500);
            let dplan = app.launch_plan_for(Pack::V02, &[]).expect("direct plan");
            let da = flat(&dplan);
            assert!(!da.iter().any(|x| x == "--runtime"), "{da:?}");
            assert!(da.iter().any(|x| x == "--presentmon"), "PresentMon stays available without a runner");
            assert!(has_text(app, "benchmark copy"), "the run target is named honestly");
            assert!(!has_text(app, "not available with this runner yet"));
            // On the setup page the direct install is labelled as copy material, not as a runner.
            app.dest = Dest::Setup;
            app.onboarding_forced = false;
            app.setup_skipped = true;
            frame(app, 1120, 1500);
            let all = texts(app).join("\n");
            assert!(all.contains("Game install - make a benchmark copy to run with it"), "{all}");
            assert!(!all.contains("Run with LarpCity"), "{all}");
        });
    }

    /// b4: a non-portable or unpinned runner is labelled not launchable on the picker/setup
    /// screens, never promises "no copy needed", and Start refuses it.
    #[test]
    fn b4_non_portable_and_unpinned_runners_are_not_launchable_in_the_launcher() {
        with_app(|app| {
            let copy = rt_info("larpcity", "larp-amd", &copy_exe(app), "direct", "supported");
            let mut bad = fake_runner_for(app, "vodka", "VODKA", b"MZ-vodka-fixture");
            bad.portable = false;
            bad.data_root = Some(PathBuf::from(r"C:\Games\DemoGame\data"));
            app.sst = ready_sst();
            app.sst.benchmark_copy.path = Some(bench_copy_path(app));
            app.runtime_pick = RuntimePicker::new(vec![copy.clone(), bad.clone()]);
            app.runtime_pick.selected = 1;
            app.runtime_user_picked = true;
            assert!(!app.setup_ready());
            assert!(app.setup_ready_reason().is_some_and(|m| m.contains("no portable data folder")), "{:?}", app.setup_ready_reason());
            app.dest = Dest::Benchmark;
            app.setup_skipped = true;
            app.onboarding_forced = false;
            frame(app, 1120, 1500);
            assert!(has_text(app, "cannot be used for a run"));
            assert!(has_text(app, "VODKA not launchable"));
            assert!(hit_named(app, "start-run").is_none(), "Start is disabled");
            app.act(Act::Run);
            assert!(app.run.is_none() && app.message.contains("cannot be used for a run"), "{}", app.message);
            // Setup page: the row says not launchable and is not selectable.
            app.dest = Dest::Setup;
            frame(app, 1120, 1500);
            let all = texts(app).join("\n");
            assert!(all.contains("no portable data folder"), "{all}");
            assert!(hit_named(app, "setup-rt-use-1").is_none(), "blocked runner action is disabled");
            assert!(hit_named(app, "setup-rt-row-1").is_none(), "blocked runner row is not clickable");
            // Onboarding: choosing the blocked runner is refused with the same plain reason,
            // and the copy step never says "No copy step is needed".
            app.act(Act::SetupPick(1));
            assert!(app.rt_msg.contains("no portable data folder"), "{}", app.rt_msg);
            app.runtime_pick.selected = 1;
            app.dest = Dest::Setup;
            app.onboarding_forced = true;
            app.setup_skipped = false;
            app.sst.first_run = true;
            app.sst.benchmark_copy.status = CopyStatus::Missing;
            frame(app, 1120, 1500);
            let onb = texts(app).join("\n");
            assert!(onb.contains("Not launchable") && onb.contains("no portable data folder"), "{onb}");
            assert!(!onb.contains("No copy step is needed for this runner"), "{onb}");
            // Unpinned build: same refusal with the pin reason.
            let unpinned = fake_runner_for(app, "vodka", "VODKA", b"MZ-unpinned-vodka");
            app.pins = vec![mbench_runtime::exe_pins::ExePin { id: "vodka".into(), label: "other".into(), sha256: "0".repeat(64) }];
            app.runtime_pick = RuntimePicker::new(vec![copy, unpinned]);
            app.runtime_pick.selected = 1;
            app.runtime_user_picked = true;
            assert!(!app.setup_ready());
            assert!(app.setup_ready_reason().is_some_and(|m| m.contains("not a pinned version")), "{:?}", app.setup_ready_reason());
            app.act(Act::SetupPick(1));
            assert!(app.rt_msg.contains("not a pinned version"), "{}", app.rt_msg);
        });
    }

    #[test]
    fn detect_only_runtimes_are_clearly_marked_and_cannot_be_launch_targets() {
        with_app(|app| {
            let detect = rt_info("leila", "Leila", r"C:\Games\Fork\Leila\bin\leila.exe", "detect", "untested");
            let copy = rt_info("larpcity", "larp-amd", &copy_exe(app), "direct", "supported");
            let vodka = rt_info("vodka", "VODKA", r"C:\Games\DemoGame\vodka-test\vodka.exe", "run", "untested");
            // apply_state never preselects a detect-only default or fallback.
            let mut st = ready_sst();
            st.benchmark_copy.path = Some(bench_copy_path(app));
            st.runtime.runtimes = vec![detect.clone(), copy.clone(), vodka.clone()];
            st.runtime.default = DefaultRuntime::Valid { exe: detect.exe.clone(), index: 0 };
            app.apply_state(st);
            assert_eq!(app.runtime_pick.current().map(|r| r.id.as_str()), Some("larpcity"));
            let mut only = ready_sst();
            only.benchmark_copy.path = Some(bench_copy_path(app));
            only.runtime.runtimes = vec![detect.clone()];
            only.runtime.default = DefaultRuntime::Missing;
            app.apply_state(only);
            assert!(app.runtime_pick.current().is_none(), "a detect-only runtime is never auto-selected");
            // A detect-only profile in a runner folder is still never chosen by the
            // last-resort saved-default branch (there is no benchmark copy or play install).
            let detect_runner = rt_info("leila", "Leila", r"C:\Games\Fork\Leila\leila.exe", "detect", "untested");
            assert_eq!(crate::runtime_pick::source_of(&detect_runner, app.host.bench_root()), Source::Runner);
            let mut only_runner_default = ready_sst();
            only_runner_default.benchmark_copy.path = Some(bench_copy_path(app));
            only_runner_default.runtime.runtimes = vec![detect_runner.clone()];
            only_runner_default.runtime.default = DefaultRuntime::Valid { exe: detect_runner.exe.clone(), index: 0 };
            app.runtime_user_picked = false;
            app.apply_state(only_runner_default);
            assert!(app.runtime_pick.current().is_none(), "a saved default pointing at a detect-only runner is refused");
            let mut two_runner_default = ready_sst();
            two_runner_default.benchmark_copy.path = Some(bench_copy_path(app));
            two_runner_default.runtime.runtimes = vec![detect_runner.clone(), vodka.clone()];
            two_runner_default.runtime.default = DefaultRuntime::Valid { exe: detect_runner.exe.clone(), index: 0 };
            app.runtime_user_picked = false;
            app.apply_state(two_runner_default);
            assert!(app.runtime_pick.current().is_none_or(|r| r.id == "vodka"), "the detect-only default never wins; got {:?}", app.runtime_pick.current().map(|r| r.id.clone()));
            // Restore the neutral setup state for the page assertions below.
            app.runtime_user_picked = false;
            // Setup page: row says Detect only / not launchable; its action and row are disabled.
            app.runtime_pick = RuntimePicker::new(vec![copy.clone(), detect.clone(), vodka.clone()]);
            app.runtime_pick.selected = 0;
            app.dest = Dest::Setup;
            app.setup_skipped = true;
            app.onboarding_forced = false;
            app.sst = ready_sst();
            app.sst.benchmark_copy.path = Some(bench_copy_path(app));
            app.sst.runtime.runtimes = vec![copy.clone(), detect.clone(), vodka.clone()];
            frame(app, 1120, 1500);
            let all = texts(app).join("\n");
            assert!(all.contains("Detect only"), "{all}");
            assert!(all.contains("Detected - not launchable with this launcher"), "{all}");
            assert!(has_text(app, "Detect only rows were found on this PC"));
            assert!(hit_named(app, "setup-rt-row-1").is_none(), "detect row is not clickable");
            assert!(hit_named(app, "setup-rt-use-1").is_none(), "detect action is disabled");
            assert!(hit_named(app, "setup-rt-open-1").is_some(), "its folder can still be opened");
            assert!(has_text(app, "Not launchable"));
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            audit_sizes(app, "setup detect-only rows");
            // Direct actions refuse the row with a plain reason.
            app.act(Act::RtPick(1));
            assert_eq!(app.runtime_pick.selected, 0);
            assert!(app.rt_msg.contains("cannot start it yet"), "{}", app.rt_msg);
            app.act(Act::RtDefault(1));
            assert_eq!(app.runtime_pick.selected, 0);
            // Onboarding row: Detect only chip + text, no pick hit, no selection.
            app.dest = Dest::Setup;
            app.onboarding_forced = true;
            app.setup_skipped = false;
            app.sst.first_run = true;
            app.sst.benchmark_copy.status = CopyStatus::Missing;
            app.sst.benchmark_copy.path = None;
            frame(app, 1120, 1500);
            let all = texts(app).join("\n");
            assert!(all.contains("Rows marked Detect only or Not launchable cannot be launched by this launcher."), "{all}");
            assert!(all.contains("Detected - not launchable with this launcher"), "{all}");
            assert!(hit_named(app, "onb-pick-1").is_none(), "detect onboarding row is not selectable");
            app.act(Act::SetupPick(1));
            assert_eq!(app.runtime_pick.selected, 0);
            assert!(app.setup_msgs[0].as_ref().is_some_and(|(ok, m)| !*ok && m.contains("cannot start it yet")), "{:?}", app.setup_msgs[0]);
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            audit_sizes(app, "onboarding detect-only rows");
            // Selected detect-only runtime (e.g. stale/manual): Start is disabled with the reason,
            // the chip says Detect only, and both start paths refuse before spawning anything.
            app.runtime_pick.selected = 1;
            app.dest = Dest::Benchmark;
            app.setup_skipped = true;
            app.onboarding_forced = false;
            frame(app, 1120, 1400);
            let all = texts(app).join("\n");
            assert!(all.contains("Detect only"), "{all}");
            assert!(all.contains("cannot start it yet"), "{all}");
            assert!(hit_named(app, "start-run").is_none(), "Start is disabled for detect-only selection");
            assert!(!app.setup_ready());
            assert!(app.setup_ready_reason().is_some_and(|m| m.contains("cannot start it yet")));
            app.act(Act::Run);
            assert!(app.run.is_none() && app.message.contains("cannot start it yet"), "{}", app.message);
            app.start_inner();
            assert!(app.run.is_none() && app.message.contains("cannot start it yet"));
            // System Run with card shows the same plain reason.
            app.dest = Dest::System;
            app.system_tab = SystemTab::ThisPc;
            app.sst.runtime.runtimes = vec![detect.clone()];
            app.sst.runtime.default = DefaultRuntime::Stale { exe: PathBuf::from(r"D:\gone\x.exe") };
            frame(app, 1120, 1400);
            let all = texts(app).join("\n");
            assert!(all.contains("Detected - not launchable with this launcher"), "{all}");
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            audit_sizes(app, "system detect-only run with");
        });
    }

    #[test]
    fn results_summary_first_screen_has_share_and_parts_at_every_audit_size() {
        with_app(|app| {
            let mut parts = Vec::new();
            for (i, (pack, label)) in [("v02", "v0.2 Flights"), ("v02-drive", "v0.2 Driving"), ("v02-combat", "v0.2 Explosions")].iter().enumerate() {
                let mut r = valid_report(40.0 + i as f64);
                r.pack_id = (*pack).into();
                r.warnings = vec![format!("note of part {}", i + 1)];
                if i == 2 {
                    r.scenes.truncate(1);
                    r.partial = true;
                    r.expected_scenes = 2;
                    r.missing_scenes = vec![1];
                }
                parts.push(shown_of(label, "2026-12-15 10:00", r, Some(PathBuf::from(r"C:\x\run"))));
            }
            app.results = parts.clone();
            app.shown = Some(parts[0].clone());
            app.sel_part = 0;
            app.dest = Dest::Results;
            app.results_tab = ResultsTab::Summary;
            for (w, h) in [(1120, 800), (980, 680), (1440, 900)] {
                app.ui_state.borrow_mut().set_scroll("main", 0.0);
                frame(app, w, h);
                assert!(hit_named(app, "result-parts").is_none(), "{w}x{h}");
                let share = hit_named(app, "res-share").unwrap_or_else(|| panic!("no share button at {w}x{h}"));
                assert!(share.y >= 0 && share.bottom() <= h && share.right() <= w, "share {share:?} outside {w}x{h}");
                if (w, h) == (1120, 800) {
                    for i in 0..3 {
                        let row = hit_named(app, &format!("res-part-row-{i}")).unwrap_or_else(|| panic!("row {i}"));
                        assert!(row.bottom() <= h, "part row {i} {row:?} below the first screen");
                    }
                    let all = texts(app).join("\n");
                    assert!(all.contains("3 notes below."), "{all}");
                    assert!(all.contains("Flights: note of part 1") && all.contains("Explosions: note of part 3"), "notes one line each: {all}");
                    assert!(all.contains("Partial run: 2 of 3 parts valid (Explosions partial)"), "{all}");
                    // The whole summary fits: asking for a far scroll leaves it at 0.
                    app.ui_state.borrow_mut().set_scroll("main", 100_000.0);
                    frame(app, w, h);
                    assert_eq!(app.ui_state.borrow().scroll_offset("main"), 0.0, "the summary scrolls at {w}x{h}");
                }
            }
            audit_sizes(app, "three-part summary");
        });
    }

    #[test]
    fn combined_non_comparable_header_names_the_partial_count() {
        with_app(|app| {
            let mut flights = shown_of("v0.2 Flights", "2026-12-15 10:00", valid_report(41.5), None);
            flights.report.pack_id = "v02".into();
            flights.report.preset = Some("preset-one".into());
            flights.report.preset_text = "Preset one".into();
            let mut r2 = valid_report(45.1);
            r2.pack_id = "v02-drive".into();
            r2.scenes = vec![scene_row(0, "drive", 45.1, Some(35.0), Some(0.1))];
            r2.expected_scenes = 1;
            r2.preset = Some("preset-two".into());
            r2.preset_text = "Preset two".into();
            let driving = shown_of("v0.2 Driving", "2026-12-15 10:00", r2, None);
            app.results = vec![flights.clone(), driving];
            app.shown = Some(flights);
            app.sel_part = 0;
            app.dest = Dest::Results;
            app.results_tab = ResultsTab::Summary;
            app.session_scope = SessionScope { declared: vec!["v02".into(), "v02-drive".into(), "v02-combat".into()], missing: vec!["v02-combat".into()], status: Some(HistoryStatus::Partial), status_text: "2 of 3 parts measured".into() };
            frame(app, 1120, 1500);
            let all = texts(app).join("\n");
            assert!(all.contains("Whole run: parts are not directly comparable - Partial: 2 of 3 parts"), "{all}");
            assert!(all.contains("Not measured: Explosions"), "{all}");
            assert!(!all.contains("Valid run"), "{all}");
            // All parts present, one scene-partial: the count is the incomplete part count.
            app.session_scope = SessionScope { declared: vec!["v02".into(), "v02-drive".into()], missing: vec![], status: Some(HistoryStatus::Partial), status_text: "some scenes were not measured".into() };
            let mut fl = app.results[0].clone();
            fl.report.partial = true;
            fl.report.missing_scenes = vec![1];
            app.results[0] = fl.clone();
            app.shown = Some(fl);
            frame(app, 1120, 1500);
            let all = texts(app).join("\n");
            assert!(all.contains("Whole run: parts are not directly comparable - Partial: 1 of 2 parts"), "{all}");
            // Non-comparable with all parts complete keeps the plain header.
            app.session_scope = SessionScope::default();
            app.results[0].report.partial = false;
            app.results[0].report.missing_scenes.clear();
            let sh = app.results[0].clone();
            app.shown = Some(sh);
            frame(app, 1120, 1500);
            let all = texts(app).join("\n");
            assert!(all.contains("Whole run: parts are not directly comparable"), "{all}");
            assert!(!all.contains("Partial:"), "{all}");
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    #[test]
    fn result_status_banner_is_specific_for_a_scene_partial_part() {
        with_app(|app| {
            let mut r = valid_report(40.0);
            r.pack_id = "v02-drive".into();
            r.scenes.truncate(1);
            r.expected_scenes = 2;
            r.partial = true;
            r.missing_scenes = vec![1];
            let mut s = shown_of("v0.2 Driving", "2026-12-15 11:00", r, None);
            // A stale Valid status must not hide the missing scene.
            s.status = Some(HistoryStatus::Valid);
            s.status_text = "All scenes measured".into();
            app.shown = Some(s.clone());
            app.dest = Dest::Results;
            app.results_tab = ResultsTab::Summary;
            app.session_scope = SessionScope { declared: vec!["v02".into(), "v02-drive".into(), "v02-combat".into()], missing: vec!["v02-combat".into()], status: Some(HistoryStatus::Partial), status_text: "2 of 3 parts measured".into() };
            frame(app, 1120, 1400);
            let all = texts(app).join("\n");
            assert!(all.contains("Partial result: scene 2 not reached"), "{all}");
            assert!(!all.contains("Valid run"), "{all}");
            assert!(!all.contains("Partial result: 2 of 3 parts measured"), "{all}");
            // Generic partial text is sharpened from the report's missing scenes.
            let mut s2 = s.clone();
            s2.status = Some(HistoryStatus::Partial);
            s2.status_text = "Partial: some scenes were not measured".into();
            app.shown = Some(s2.clone());
            frame(app, 1120, 1400);
            let all = texts(app).join("\n");
            assert!(all.contains("Partial result: scene 2 not reached"), "{all}");
            assert!(!all.contains("some scenes were not measured"), "{all}");
            // A complete part in a partial session still reports the session detail.
            let mut ok = valid_report(43.6);
            ok.pack_id = "v02".into();
            let mut s3 = shown_of("v0.2 Flights", "2026-12-15 11:00", ok, None);
            s3.status = Some(HistoryStatus::Valid);
            s3.status_text = "All scenes measured".into();
            app.results = vec![s3.clone(), s2];
            app.shown = Some(s3);
            frame(app, 1120, 1400);
            let all = texts(app).join("\n");
            assert!(all.contains("Partial run: 1 of 3 parts valid"), "{all}");
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    #[test]
    fn held_enter_and_space_do_not_repeat_a_toggle_but_first_press_does() {
        assert!(key_repeat_is_activation(13, 1 << 30));
        assert!(key_repeat_is_activation(32, (1 << 30) | 1));
        assert!(!key_repeat_is_activation(13, 0));
        assert!(!key_repeat_is_activation(32, 1));
        assert!(!key_repeat_is_activation(40, 1 << 30), "arrow keys may still repeat for focus");
        with_app(|app| {
            app.hud = overlay::HudLevel::Strip;
            frame(app, 1120, 1400);
            let id = k::id_of("opt-hud");
            app.ui_state.borrow_mut().focus = Some(id);
            assert!(app.key(13));
            frame(app, 1120, 1400);
            assert_eq!(app.hud, overlay::HudLevel::Advanced, "the first Enter activates the focused control");
            // The repeat keydown is dropped before key() runs; the state stays put.
            frame(app, 1120, 1400);
            assert_eq!(app.hud, overlay::HudLevel::Advanced);
        });
    }

    /// g8 / g9: missing mbench and the path/setup refusal are plain cards with
    /// no Recover button and never the internal tool-bug text.
    #[test]
    fn missing_mbench_and_setup_path_errors_are_plain_without_recover() {
        with_app(|app| {
            app.error = Some("NO_MBENCH".into());
            frame(app, 1120, 800);
            assert!(has_text(app, "mbench.exe is missing"));
            assert!(has_text(app, "Extract"));
            assert!(hit_named(app, "notice-recover").is_none());
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            app.error = Some("SWEEP_PATH_REFUSED".into());
            frame(app, 1120, 800);
            assert!(has_text(app, "missing or damaged"));
            assert!(has_text(app, "first-time setup"));
            assert!(!has_text(app, "Test setup problem"));
            assert!(hit_named(app, "notice-recover").is_none());
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    /// f5: a damaged setup file shows a warn card with its plain text and a
    /// clickable "Open the setup steps" action on Benchmark and Setup.
    #[test]
    fn config_error_card_is_shown_on_benchmark_and_setup_and_opens_setup_steps() {
        with_app(|app| {
            let text = mbench_detect::config::ConfigErr::UnknownKey.plain().to_string();
            app.sst.config_error = Some(setup_status::SetupIssue { code: "CONFIG_UNKNOWN_KEY", text: text.clone() });
            app.dest = Dest::Benchmark;
            frame(app, 1120, 900);
            assert!(has_text(app, "Setup file problem"));
            assert!(has_text(app, "CONFIG_UNKNOWN_KEY"));
            assert!(has_text(app, &text), "{:?}", texts(app));
            assert!(hit_named(app, "start-config-open").is_some());
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            // Setup management page.
            app.dest = Dest::Setup;
            app.setup_skipped = true;
            app.onboarding_forced = false;
            frame(app, 1120, 1000);
            assert!(has_text(app, "Setup file problem"));
            assert!(hit_named(app, "setup-config-open").is_some());
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            // Clicking the action from Benchmark lands on the setup steps (onboarding) with the card.
            app.dest = Dest::Benchmark;
            frame(app, 1120, 900);
            assert!(tap_named(app, "start-config-open", 1120, 900));
            assert_eq!(app.dest, Dest::Setup);
            assert!(app.onboarding_forced && !app.setup_skipped);
            frame(app, 1120, 1000);
            assert!(has_text(app, "Setup file problem"));
            assert!(hit_named(app, "onb-config-open").is_some());
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    /// P1-9: "Start the benchmark copy once" is a to-do (with a clickable
    /// action) whenever the copy is Ready but saves/settings are missing, and
    /// Done when they exist; no game is launched in tests (seam).
    #[test]
    fn first_start_todo_is_shown_and_done_tracks_saves_and_settings() {
        with_app(|app| {
            let copy = app.host.config.bench_root.clone();
            let exe = format!(r"{}\bin\larp.exe", copy.display());
            app.runtime_pick = RuntimePicker::new(vec![rt_info("larpcity", "larp-amd", &exe, "direct", "supported")]);
            app.runtime_pick.selected = 0;
            app.sst.benchmark_copy.status = CopyStatus::Ready;
            app.sst.benchmark_copy.path = Some(copy.clone());
            app.dest = Dest::Setup;
            app.onboarding_forced = true;
            app.setup_skipped = false;
            // The FakeProfile copy holds data/1/saves and settings.ini, plus a save: Done.
            mbench_testkit::put(&copy, r"data\7952987A\saves\slot\0", "a save");
            frame(app, 1120, 1400);
            assert!(has_text(app, "First start: done"), "{:?}", texts(app));
            assert!(hit_named(app, "onb-start-copy").is_none());
            // Without the saves folder: to-do with the clickable action.
            mbench_testkit::rmdir(&copy.join(r"data\1\saves"));
            app.copy_start_seam = Some(|_, _| spawn::WizAnswer { ok: true, text: "The first start is done.".into(), ..Default::default() });
            frame(app, 1120, 1400);
            assert!(has_text(app, "First start: to do"));
            assert!(hit_named(app, "onb-start-copy").is_some());
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            assert!(tap_named(app, "onb-start-copy", 1120, 1400));
            assert!(app.setup_msgs[1].as_ref().is_some_and(|(ok, m)| *ok && m.contains("starting")));
            wait_first_start(app);
            // Setup management page: same to-do, then Done once the files exist.
            app.dest = Dest::Setup;
            app.onboarding_forced = false;
            app.setup_skipped = true;
            app.setup_msgs = [None, None, None, None];
            app.message.clear();
            frame(app, 1120, 1400);
            assert!(has_text(app, "First start: to do"));
            assert!(hit_named(app, "setup-copy-start").is_some());
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            mbench_testkit::mkdir(&copy, r"data\7952987A\saves");
            mbench_testkit::put(&copy, r"data\7952987A\settings.ini", "[Graphics]\r\n");
            frame(app, 1120, 1400);
            assert!(has_text(app, "First start: done"));
            assert!(hit_named(app, "setup-copy-start").is_none());
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    /// Save import: a started copy with no save shows the COPY_NO_SAVE to-do
    /// with one clickable action that runs `setup import-save` (seam: no real
    /// folder is read), on the setup steps and the setup page; once a save is in
    /// place it is Done; the COPY_NO_SAVE error card offers the same action.
    #[test]
    fn no_save_todo_offers_one_click_import() {
        with_app(|app| {
            let copy = app.host.config.bench_root.clone();
            let exe = format!(r"{}\bin\larp.exe", copy.display());
            app.runtime_pick = RuntimePicker::new(vec![rt_info("larpcity", "larp-amd", &exe, "direct", "supported")]);
            app.runtime_pick.selected = 0;
            app.sst.benchmark_copy.status = CopyStatus::Ready;
            app.sst.benchmark_copy.path = Some(copy.clone());
            app.dest = Dest::Setup;
            app.onboarding_forced = true;
            app.setup_skipped = false;
            frame(app, 1120, 1400);
            assert!(has_text(app, "Save: to do"), "{:?}", texts(app));
            assert!(hit_named(app, "onb-import-save").is_some());
            assert!(hit_named(app, "onb-start-copy").is_none(), "the first start is done");
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            app.import_save_seam = Some(|_| spawn::WizAnswer { ok: true, text: "Copied 17 save files into the benchmark copy. Your own save was not changed.".into(), ..Default::default() });
            assert!(tap_named(app, "onb-import-save", 1120, 1400));
            wait_first_start(app);
            assert!(app.setup_msgs[1].as_ref().is_some_and(|(ok, m)| *ok && m.contains("Copied 17")), "{:?}", app.setup_msgs[1]);
            // Setup management page: the same to-do.
            app.dest = Dest::Setup;
            app.onboarding_forced = false;
            app.setup_skipped = true;
            app.setup_msgs = [None, None, None, None];
            frame(app, 1120, 1400);
            assert!(has_text(app, "Save: to do"));
            assert!(hit_named(app, "setup-import-save").is_some());
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            // A save in place: done, no action.
            mbench_testkit::put(&copy, r"data\7952987A\saves\slot\0", "a save");
            frame(app, 1120, 1400);
            assert!(has_text(app, "First start: done") && !has_text(app, "Save: to do"));
            assert!(hit_named(app, "setup-import-save").is_none());
            // The pack run's refusal card offers the same one click.
            mbench_testkit::rmfile(&copy.join(r"data\7952987A\saves\slot\0"));
            app.error = Some("COPY_NO_SAVE".into());
            app.dest = Dest::Benchmark;
            frame(app, 1120, 1400);
            assert!(has_text(app, "This copy has no save yet"), "{:?}", texts(app));
            assert!(hit_named(app, "notice-import-save").is_some());
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            assert!(tap_named(app, "notice-import-save", 1120, 1400));
            wait_first_start(app);
            assert!(app.setup_msgs[1].as_ref().is_some_and(|(ok, _)| *ok));
        });
    }

    /// Item 4: the copy step shows the save import's three running-game
    /// sentences whole, as `mbench setup import-save` prints them (the
    /// longest: a same-named program with a 48-character name).
    #[test]
    fn import_save_running_game_sentences_show_whole() {
        const LINES: [&str; 3] = [
            "REFUSED SAVES_GAME_RUNNING: A program named aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.exe is running and this install holds a program with the same name, so it cannot be told apart from the game. Close it, or move that file out of the install, then try again.\n",
            "REFUSED SAVES_GAME_RUNNING: The install's program folder is too large to check for a running game (its bin folder holds more than 2,000 folders), so nothing was copied. Close the game, then try again.\n",
            "REFUSED SAVES_GAME_RUNNING: A game is running. Close it, then try again.\n",
        ];
        let seams: [fn(&Host) -> spawn::WizAnswer; 3] = [|_| spawn::parse_wizard(LINES[0]), |_| spawn::parse_wizard(LINES[1]), |_| spawn::parse_wizard(LINES[2])];
        for (line, seam) in LINES.iter().zip(seams) {
            with_app(|app| {
                let copy = app.host.config.bench_root.clone();
                let exe = format!(r"{}\bin\larp.exe", copy.display());
                app.runtime_pick = RuntimePicker::new(vec![rt_info("larpcity", "larp-amd", &exe, "direct", "supported")]);
                app.runtime_pick.selected = 0;
                app.sst.benchmark_copy.status = CopyStatus::Ready;
                app.sst.benchmark_copy.path = Some(copy.clone());
                app.dest = Dest::Setup;
                app.onboarding_forced = true;
                app.setup_skipped = false;
                frame(app, 1120, 1400);
                app.import_save_seam = Some(seam);
                assert!(tap_named(app, "onb-import-save", 1120, 1400), "{line}");
                wait_first_start(app);
                let want = line.trim_end().split_once(": ").unwrap().1;
                assert!(app.setup_msgs[1].as_ref().is_some_and(|(ok, m)| !*ok && m == want), "{:?}", app.setup_msgs[1]);
                assert_eq!(app.setup_codes[1], "SAVES_GAME_RUNNING");
                frame(app, 1120, 1400);
                assert!(has_text(app, want), "{:?}", texts(app));
                assert!(violations(app).is_empty(), "{:?}", violations(app));
            });
        }
    }

    /// S-GENERIC order: on a copy whose game program is not larp.exe the
    /// to-do names the order (record and accept first); the first-start
    /// button's refusal COPY_CONSENT_MISSING opens the existing consent card
    /// (record step run, never an accept); no new view.
    #[test]
    fn generic_first_start_todo_names_the_order_and_opens_the_consent_card() {
        with_app(|app| {
            let copy = app.host.config.bench_root.clone();
            app.sst.benchmark_copy.status = CopyStatus::Ready;
            app.sst.benchmark_copy.path = Some(copy.clone());
            app.dest = Dest::Setup;
            app.onboarding_forced = false;
            app.setup_skipped = true;
            mbench_testkit::rmdir(&copy.join(r"data\1\saves"));
            mbench_testkit::rmfile(&copy.join(r"bin\larp.exe"));
            mbench_testkit::put(&copy, r"bin\vespera.exe", "MZ");
            assert!(app.copy_is_generic());
            app.copy_start_seam = Some(|_, _| spawn::WizAnswer { ok: false, code: "COPY_CONSENT_MISSING".into(), text: "This runtime's launch settings are inferred, so it is recorded and accepted before its first start.".into(), ..Default::default() });
            frame(app, 1120, 1400);
            assert!(has_text(app, views_setup::FIRST_START_TODO_GENERIC), "{:?}", texts(app));
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            assert!(tap_named(app, "setup-copy-start", 1120, 1400));
            wait_first_start(app);
            assert!(app.consent.is_some(), "the consent card opens");
            assert!(app.consent_runs.iter().all(|c| matches!(c, args::RecordCmd::Check)) && !app.consent_runs.is_empty());
        });
    }

    /// P1-9: the SAVES_TARGET_REFUSED error card offers the same clickable
    /// first-start action (when the copy is ready) or Open setup, never a dead end.
    #[test]
    fn saves_target_refused_error_card_offers_start_copy_once_or_open_setup() {
        with_app(|app| {
            app.error = Some("SAVES_TARGET_REFUSED".into());
            app.sst.benchmark_copy.status = CopyStatus::Ready;
            app.sst.benchmark_copy.path = Some(app.host.config.bench_root.clone());
            app.dest = Dest::Benchmark;
            frame(app, 1120, 1400);
            assert!(has_text(app, "Not the benchmark copy of the game"));
            assert!(hit_named(app, "notice-start-copy").is_some());
            assert!(hit_named(app, "notice-open-setup").is_some());
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            app.sst.benchmark_copy.status = CopyStatus::Missing;
            frame(app, 1120, 1400);
            assert!(hit_named(app, "notice-start-copy").is_none());
            assert!(hit_named(app, "notice-open-setup").is_some());
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            app.sst.benchmark_copy.status = CopyStatus::Ready;
            app.copy_start_seam = Some(|_, _| spawn::WizAnswer { ok: true, text: "The first start is done.".into(), ..Default::default() });
            frame(app, 1120, 1400);
            assert!(tap_named(app, "notice-start-copy", 1120, 1400));
            assert!(app.error.is_none(), "a successful start clears the stale refusal");
            assert!(app.message.contains("starting"));
        });
    }

    /// P1-6: an account without "Performance Log Users" gets an up-front card
    /// on the Start screen while Record frame times is ticked, a plain Setup
    /// PresentMon note, and clickable actions to untick Record frame times or
    /// start with it off. Permitted accounts see no warning.
    #[test]
    fn p1_6_presentmon_permission_card_and_untick_actions() {
        with_app(|app| {
            inject_pm_perm(app, mbench_sweep::PermState::NeedsPermission);
            app.pm = true;
            frame(app, 1120, 1400);
            assert!(app.pm_needs_permission());
            assert!(has_text(app, "Frame-time capture needs permission"), "{:?}", texts(app));
            assert!(has_text(app, "Performance Log Users"));
            assert!(has_text(app, "Computer Management -> Local Users and Groups -> Groups"));
            assert!(has_text(app, "sign out and back in"));
            assert!(hit_named(app, "start-pm-perm-off").is_some());
            assert!(hit_named(app, "start-pm-perm-start").is_some());
            assert!(hit_named(app, "start-run").is_none(), "Start is blocked while frame capture is not permitted");
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            // Turn off Record frame times: unticked, card gone, Start enabled.
            assert!(tap_named(app, "start-pm-perm-off", 1120, 1400));
            assert!(!app.pm);
            frame(app, 1120, 1400);
            assert!(!has_text(app, "Frame-time capture needs permission"));
            assert!(hit_named(app, "start-run").is_some(), "Start is enabled with frame times off");
            // Ticking it again brings the card back; Start without frame times unticks and continues.
            app.act(Act::TogglePm);
            assert!(app.pm);
            frame(app, 1120, 1400);
            assert!(hit_named(app, "start-pm-perm-start").is_some());
            assert!(tap_named(app, "start-pm-perm-start", 1120, 1400));
            assert!(!app.pm);
            // The preflight worker started by that click would finish on its own;
            // clear the busy state the test harness does not tick through.
            app.pre_busy = false;
            app.message.clear();
            // Setup management PresentMon card carries the same plain permission note.
            inject_pm_perm(app, mbench_sweep::PermState::NeedsPermission);
            app.dest = Dest::Setup;
            app.onboarding_forced = false;
            app.setup_skipped = true;
            frame(app, 1120, 2400);
            assert!(has_text(app, "Performance Log Users"), "{:?}", texts(app));
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            // The first-time setup step 3 carries the same note.
            app.onboarding_forced = true;
            app.setup_skipped = false;
            frame(app, 1120, 2000);
            assert!(has_text(app, "Performance Log Users"), "{:?}", texts(app));
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            // A permitted account sees no warning and Start is offered.
            inject_pm_perm(app, mbench_sweep::PermState::PermittedPerfLogUsers);
            app.pm = true;
            app.dest = Dest::Benchmark;
            frame(app, 1120, 1400);
            assert!(!app.pm_needs_permission());
            assert!(!has_text(app, "Frame-time capture needs permission"));
            assert!(hit_named(app, "start-run").is_some());
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    /// d5: the cargo blocker card offers a clickable "Run anyway" override
    /// (plain warning), and an orphaned own mbench.exe offers Recover beside
    /// Check again. The precheck facts are injected, so a real cargo.exe
    /// running on this PC cannot change the result.
    #[test]
    fn d5_cargo_blocker_offers_run_anyway_and_orphan_mbench_offers_recover() {
        with_app(|app| {
            app.pre_facts_seam = Some(precheck::Facts {
                processes: Some(vec!["cargo.exe".into()]),
                process_table: Some(vec![precheck::Proc::named("cargo.exe", 4242)]),
                mbench_exe: false,
                pack_dir: true,
                ..clear_facts()
            });
            app.pre_ok = true;
            app.start();
            assert!(app.pre_block && app.pre_blocker.as_ref().is_some_and(|b| b.refusal == precheck::Refusal::CargoRunning));
            frame(app, 1120, 1400);
            assert!(has_text(app, "cargo.exe") && has_text(app, "4242"), "{:?}", texts(app));
            assert!(has_text(app, "noisy"), "{:?}", texts(app));
            assert!(hit_named(app, "start-cargo-anyway").is_some());
            assert!(hit_named(app, "start-check-again").is_some());
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            assert!(tap_named(app, "start-cargo-anyway", 1120, 1400));
            // Run anyway skips only the cargo refusal; the next refusal is the missing tool.
            assert!(app.pre_block && app.message.contains("mbench.exe was not found"), "{}", app.message);
            assert!(!app.message.contains("cargo.exe"));
            // An orphaned own mbench.exe blocks and offers Recover + Check again.
            let own = r"C:\TestApp\mbench.exe";
            app.pre_facts_seam = Some(precheck::Facts {
                processes: Some(vec!["mbench.exe".into()]),
                process_table: Some(vec![precheck::Proc { name: "mbench.exe".into(), pid: 777, image: Some(own.into()), parent_pid: 1 }]),
                ..clear_facts()
            });
            app.clear_pre();
            app.message.clear();
            app.pre_ok = true;
            app.start();
            assert!(app.pre_block && app.pre_blocker.as_ref().is_some_and(|b| b.refusal == precheck::Refusal::MbenchRunning));
            frame(app, 1120, 1400);
            assert!(has_text(app, "Recover") && has_text(app, "777"), "{:?}", texts(app));
            assert!(hit_named(app, "start-block-recover").is_some());
            assert!(tap_named(app, "start-block-recover", 1120, 1400));
            assert!(app.recovering);
            assert!(app.message.starts_with("Recovery is still running"), "{}", app.message);
            app.recover_slot = Arc::new(Mutex::new(None));
            app.recovering = false;
            app.clear_pre();
            app.message.clear();
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    /// d6/f6: with a free lock, Start re-acquires the single-instance mutex
    /// and proceeds; while another launcher holds it, every mutating action is
    /// refused with the plain reason and its button is disabled.
    #[test]
    fn d6_lock_is_retried_and_mutating_actions_are_refused_while_locked() {
        with_app(|app| {
            app._mutex = None;
            app.pre_facts_seam = Some(precheck::Facts { mbench_exe: false, ..clear_facts() });
            app.pre_ok = true;
            app.start();
            assert!(app._mutex.is_some(), "the lock is re-acquired when it is free");
            assert!(!app.message.contains("Another launcher"), "{}", app.message);
            assert!(app.pre_block && app.message.contains("mbench.exe was not found"), "Start proceeded past the lock check: {}", app.message);
            // Now another thread holds the lock.
            let name = app.launcher_lock_name.clone();
            app._mutex = None;
            let (got_tx, got_rx) = std::sync::mpsc::channel::<()>();
            let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
            let holder = std::thread::spawn(move || {
                let lock = mbench_sweep::spawn::acquire(&name).expect("holder acquires the test lock");
                let _ = got_tx.send(());
                let _ = go_rx.recv();
                drop(lock);
            });
            got_rx.recv().expect("holder signaled");
            app.clear_pre();
            app.message.clear();
            app.act(Act::SetupStep(1));
            assert!(app.setup_busy.is_none() && app.setup_note.contains("Another launcher"), "{}", app.setup_note);
            app.message.clear();
            app.act(Act::Recover);
            assert!(!app.recovering && app.message.contains("Another launcher"), "{}", app.message);
            app.message.clear();
            app.act(Act::WizPick);
            assert!(!app.wiz.busy && app.wiz.adopt.is_none(), "adopt refused while locked");
            assert!(app.message.contains("Another launcher") && app.setup_note.contains("Another launcher"), "{} / {}", app.message, app.setup_note);
            app.update_answer = Some(spawn::UpdateCheck { ok: true, available: true, manual: false, ..Default::default() });
            app.act(Act::UpdateNow);
            assert!(!app.update_preparing && app.update_note.contains("Another launcher"), "{}", app.update_note);
            // Runtime default writes are refused too.
            let copy = app.host.config.bench_root.clone();
            let exe = format!(r"{}\bin\larp.exe", copy.display());
            let mut st = ready_sst();
            st.benchmark_copy.path = Some(copy);
            st.runtime.runtimes = vec![rt_info("larpcity", "larp-amd", &exe, "direct", "supported")];
            app.apply_state(st);
            app.runtime_pick.selected = usize::MAX;
            app.act(Act::RtPick(0));
            assert!(app.rt_msg.contains("Another launcher"), "{}", app.rt_msg);
            assert!(app.runtime_pick.selected == usize::MAX, "the default was not written");
            // The Setup page shows the plain reason and disables the mutating buttons.
            app.dest = Dest::Setup;
            app.onboarding_forced = false;
            app.setup_skipped = true;
            app.sst.tools.status = ToolsStatus::Missing;
            app.sst.tools.verified = false;
            app.sst.tools.reason = "The benchmark tools have not been added yet.".into();
            app.message.clear();
            app.setup_note.clear();
            frame(app, 1120, 2400);
            assert!(has_text(app, "Another launcher is already open. Close it before changing setup"), "{:?}", texts(app));
            assert!(hit_named(app, "setup-tools-install").is_none(), "install disabled while locked");
            // Onboarding: Make the copy and Install are disabled while locked.
            app.onboarding_forced = true;
            app.setup_skipped = false;
            app.sst.benchmark_copy.status = CopyStatus::Missing;
            app.sst.benchmark_copy.path = None;
            app.sst.first_run = true;
            app.runtime_pick = RuntimePicker::new(vec![rt_info("larpcity", "larp-amd", r"C:\FakeInstall\Larp\bin\larp.exe", "direct", "supported")]);
            app.runtime_pick.selected = 0;
            frame(app, 1120, 1800);
            assert!(hit_named(app, "onb-install").is_none(), "install disabled while locked");
            assert!(hit_named(app, "onb-copy").is_none(), "make-copy disabled while locked");
            let _ = go_tx.send(());
            holder.join().expect("holder exits");
        });
    }

    /// g10 leftover: a first start whose game build crashed by itself before it finished shows
    /// the GAME_CRASHED_BEFORE_START card in plain words with "Start the benchmark copy once"
    /// (the same action as FIRST_START_GAME_CLOSED); a run's card of the same code does not.
    #[test]
    fn first_start_crash_before_start_card_offers_the_first_start() {
        with_app(|app| {
            *app.first_start_slot.lock().unwrap() = Some(spawn::WizAnswer { ok: false, code: "GAME_CRASHED_BEFORE_START".into(), text: "The game build crashed before the benchmark started.".into(), lines: Vec::new() });
            app.collect();
            assert_eq!(app.error.as_deref(), Some("GAME_CRASHED_BEFORE_START"));
            assert!(app.card_offers_first_start("GAME_CRASHED_BEFORE_START"));
            frame(app, 1120, 1200);
            let all = texts(app).join("\n");
            assert!(all.contains("The game build crashed by itself") && all.contains("not the benchmark"), "{all}");
            assert!(all.contains("Start the benchmark copy once"), "{all}");
            // The same code from a run: its own card, no first-start action.
            app.error = None;
            app.collect();
            app.error = Some("GAME_CRASHED_BEFORE_START".into());
            assert!(!app.card_offers_first_start("GAME_CRASHED_BEFORE_START"));
            assert_eq!(app.card_entry("GAME_CRASHED_BEFORE_START"), errors::entry("GAME_CRASHED_BEFORE_START"));
        });
    }

    /// sgv2c F2: a first start that was still preparing shaders at its limit shows its card
    /// with the first-start action (the first start again), not Recover.
    #[test]
    fn sgv2c_still_preparing_card_offers_the_first_start_again() {
        with_app(|app| {
            *app.first_start_slot.lock().unwrap() = Some(spawn::WizAnswer { ok: false, code: "FIRST_START_STILL_PREPARING".into(), text: "The game build was still preparing its shaders.".into(), lines: Vec::new() });
            app.collect();
            assert_eq!(app.error.as_deref(), Some("FIRST_START_STILL_PREPARING"));
            assert!(app.card_offers_first_start("FIRST_START_STILL_PREPARING"));
            frame(app, 1120, 1200);
            let all = texts(app).join("\n");
            assert!(all.contains("Start the benchmark copy once"), "{all}");
        });
    }

    /// N2: the Recover button while a benchmark run (or another clean-up) is in
    /// progress (another launcher or the command line holds it): the card says so in plain words
    /// and offers Recover again; nothing else is claimed.
    #[test]
    fn n2_recover_during_a_run_shows_the_run_active_card() {
        with_app(|app| {
            app.recover();
            app.recover_slot = Arc::new(Mutex::new(Some(Err("RECOVER_RUN_ACTIVE".to_string()))));
            app.collect();
            assert!(!app.recovering);
            assert_eq!(app.error.as_deref(), Some("RECOVER_RUN_ACTIVE"));
            frame(app, 1120, 1200);
            let all = texts(app).join("\n");
            assert!(all.contains("A run or clean-up is in progress"), "{all}");
            assert!(all.contains("A benchmark run or another clean-up is in progress."), "{all}");
            assert!(all.contains("Wait for it to end, then press Recover again."), "{all}");
            assert!(!all.contains("Recovery finished"), "{all}");
        });
    }

    /// f8: while recovery runs the window shows a "recovery is still running"
    /// state, disables Start and Recover, blocks Check again, and ignores a
    /// second trigger; after it finishes Start is offered again.
    #[test]
    fn f8_recovery_running_state_and_double_trigger() {
        with_app(|app| {
            app.recover();
            assert!(app.recovering);
            assert!(app.message.starts_with("Recovery is still running"), "{}", app.message);
            frame(app, 1120, 1200);
            assert!(has_text(app, "Recovery is still running"));
            assert!(hit_named(app, "start-run").is_none(), "Start disabled while recovery runs");
            assert!(hit_named(app, "start-recover").is_none(), "Recover disabled while it runs");
            assert!(hit_named(app, "start-check-again").is_none(), "no Check again while recovery runs");
            let before = app.message.clone();
            app.recover();
            assert!(app.recovering && app.message == before, "a second trigger is ignored");
            // Detach the worker's slot so the finish can be driven deterministically.
            app.recover_slot = Arc::new(Mutex::new(Some(Ok(()))));
            app.collect();
            assert!(!app.recovering);
            assert!(app.message.starts_with("Recovery finished"), "{}", app.message);
            frame(app, 1120, 1200);
            assert!(hit_named(app, "start-run").is_some(), "Start is offered again");
        });
    }

    /// d8: a stale `.partial` folder offers a clickable cleanup action in the
    /// first-time setup step 2 and the Setup copy card.
    #[test]
    fn d8_stale_partial_shows_a_clickable_cleanup_action() {
        with_app(|app| {
            let copy = app.default_copy_target().expect("fake local appdata");
            let mut s = copy.as_os_str().to_os_string();
            s.push(".partial");
            let partial = PathBuf::from(s);
            mbench_testkit::mkdir(&partial, r"bin");
            mbench_testkit::put(&partial, r"bin\larp.exe", b"half");
            app.dest = Dest::Setup;
            app.onboarding_forced = true;
            app.setup_skipped = false;
            frame(app, 1120, 1800);
            assert!(has_text(app, "An earlier benchmark copy did not finish"), "{:?}", texts(app));
            assert!(hit_named(app, "onb-partial-clean").is_some());
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            app.onboarding_forced = false;
            app.setup_skipped = true;
            frame(app, 1120, 2200);
            assert!(hit_named(app, "setup-partial-clean").is_some());
            assert!(tap_named(app, "setup-partial-clean", 1120, 2200));
            assert_eq!(app.setup_busy, Some(1), "the cleanup action started through the tool");
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    /// Scroll lag: paint reads the cached disk facts (a repaint does not see a new
    /// `.partial` folder until the timer refresh), while the checks outside paint
    /// (Start, actions) stay fresh; a tampered cached role never reaches Start.
    #[test]
    fn paint_reads_cached_disk_facts_and_start_checks_stay_fresh() {
        let t = mbench_testkit::temp();
        let (list, vodka_i) = four_installs_and_vodka(t.path(), 2);
        with_app(|app| {
            app.vc_hold = true;
            app.dest = Dest::Setup;
            app.setup_skipped = true;
            frame(app, 1120, 2200);
            assert!(!has_text(app, "An earlier benchmark copy did not finish"));
            let copy = app.default_copy_target().expect("fake local appdata");
            let mut s = copy.as_os_str().to_os_string();
            s.push(".partial");
            mbench_testkit::mkdir(&PathBuf::from(s), "bin");
            frame(app, 1120, 2200);
            assert!(!has_text(app, "An earlier benchmark copy did not finish"), "a repaint reads the cache, not the disk");
            assert!(app.partial_cleanup_needed(), "outside paint the check is fresh");
            app.refresh_view_cache();
            frame(app, 1120, 2200);
            assert!(has_text(app, "An earlier benchmark copy did not finish"), "the refresh shows it");

            // The unpinned VODKA runner is blocked; a (tampered) cached Runner role is
            // only ever read while painting: Start's refusal stays fresh.
            app.runtime_pick = RuntimePicker::new(list);
            app.runtime_pick.selected = vodka_i;
            app.refresh_view_cache();
            assert!(app.runner_block().is_some(), "the unpinned runner is refused");
            for f in app.vc.rt.iter_mut() {
                f.role = crate::runtime_pick::Role::Runner;
            }
            assert!(app.runner_block().is_some() && app.start_block_reason().is_some(), "Start never reads the cache");
            assert!(app.forwarded_runtime().is_none(), "no --runtime from a cached role");
        });
    }

    /// Start view: a launcher made on `fake` the way the window makes it (no scan,
    /// no worker), with the hit/text audit on and its own single-instance lock.
    fn created_app(fake: &mbench_testkit::FakeProfile, f: impl FnOnce(&mut App)) {
        let host = test_host(fake);
        // SAFETY: a hidden helper window owned by this test.
        let hwnd = unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!(""), WS_POPUP, 0, 0, 10, 10, None, None, None, None).unwrap() };
        let mut app = on_create_with(hwnd, host);
        app.launcher_lock_name = test_lock_name();
        app._mutex = None;
        assert!(app.ensure_launcher_lock(), "test launcher lock must be free");
        app.message.clear();
        app.scale = 1.0;
        app.monitor_px = None;
        app.pm_perm = mbench_sweep::PermState::PermittedPerfLogUsers;
        app.pm_perm_override = Some(mbench_sweep::PermState::PermittedPerfLogUsers);
        app.ui_state = RefCell::new(UiState::new());
        app.ui_state.borrow_mut().audit = true;
        f(&mut app);
        // SAFETY: the helper window of this test.
        let _ = unsafe { DestroyWindow(hwnd) };
    }

    /// Task B: a fresh profile opens on the first-time setup steps.
    #[test]
    fn start_view_fresh_profile_opens_first_time_setup() {
        let fake = mbench_testkit::FakeProfile::new();
        created_app(&fake, |app| {
            assert!(app.sst.first_run);
            assert_eq!(app.dest, Dest::Setup);
            assert!(app.onboarding_visible());
            frame(app, 1120, 1600);
            assert!(has_text_exact(app, views_setup::ONB_KICKER_FIRST), "{:?}", texts(app));
            assert!(!has_text_exact(app, views_setup::ONB_KICKER_FINISH));
            assert!(has_text(app, views_setup::COPY_EXPLAIN), "step 2 says what the benchmark copy is");
            assert!(!has_text_exact(app, "Done"), "nothing is finished on a fresh profile");
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    /// Task B: a setup file and a ready copy, but the tools are not installed: the
    /// launcher still opens on Setup ("Finish setup"), with the finished steps marked Done.
    #[test]
    fn start_view_config_present_but_tools_missing_opens_finish_setup() {
        let fake = mbench_testkit::FakeProfile::new();
        let copy = fake.make_bench_copy();
        mbench_testkit::put(&copy, &format!(r"{}\slot.sav", mbench_detect::savepaths::PACKAGE_SAVES_REL), b"save");
        fake.write_config(&mbench_detect::config::defaults_for(&fake.local_appdata()));
        created_app(&fake, |app| {
            assert!(app.sst.config_present && !app.sst.first_run, "{:?}", app.sst);
            assert_eq!(app.sst.benchmark_copy.status, CopyStatus::Ready);
            assert_ne!(app.sst.tools.status, ToolsStatus::Installed);
            assert_eq!(app.dest, Dest::Setup, "setup is not complete");
            assert!(app.onboarding_visible());
            // The scan found the copy and selected it (as the worker does after start).
            app.runtime_pick = RuntimePicker::new(vec![rt_info("larpcity", "larp-amd", &format!(r"{}\bin\larp.exe", copy.display()), "direct", "supported")]);
            app.runtime_pick.selected = 0;
            frame(app, 1120, 1600);
            assert!(has_text_exact(app, views_setup::ONB_KICKER_FINISH), "{:?}", texts(app));
            assert!(!has_text_exact(app, views_setup::ONB_KICKER_FIRST));
            assert!(app.onb_step_done(0) && app.onb_step_done(1) && !app.onb_step_done(2));
            assert_eq!(texts(app).iter().filter(|t| *t == "Done").count(), 2, "steps 1 and 2 are marked Done");
            assert!(has_text(app, views_setup::COPY_EXPLAIN));
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            // The normal Setup page's copy card says it too.
            app.setup_skipped = true;
            frame(app, 1120, 2200);
            assert!(!app.onboarding_visible());
            assert!(has_text(app, views_setup::COPY_EXPLAIN), "{:?}", texts(app));
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    /// Task B: complete setup opens on the Benchmark view; each open item opens Setup.
    #[test]
    fn start_view_complete_setup_opens_benchmark() {
        let done = ready_sst();
        assert!(!setup_status::opens_on_setup(&done, false), "complete setup opens the Benchmark view");
        let with = |f: &dyn Fn(&mut SetupState)| {
            let mut st = ready_sst();
            f(&mut st);
            st
        };
        assert!(setup_status::opens_on_setup(&with(&|s| s.first_run = true), true));
        assert!(setup_status::opens_on_setup(&with(&|s| s.config_error = Some(setup_status::SetupIssue { code: "CONFIG_BAD", text: "bad".into() })), true));
        assert!(setup_status::opens_on_setup(&with(&|s| s.tools.status = ToolsStatus::Missing), true));
        assert!(setup_status::opens_on_setup(&with(&|s| s.tools.verified = false), true));
        assert!(setup_status::opens_on_setup(&with(&|s| s.presentmon.status = PresentmonStatus::Missing), true));
        assert!(setup_status::opens_on_setup(&with(&|s| s.presentmon.status = PresentmonStatus::Wrong), true));
        assert!(!setup_status::opens_on_setup(&with(&|s| s.presentmon.status = PresentmonStatus::Unknown), false), "a PresentMon check in progress does not count");
        assert!(setup_status::opens_on_setup(&with(&|s| s.benchmark_copy.status = CopyStatus::Missing), false), "no copy and no chosen runtime");
        assert!(!setup_status::opens_on_setup(&with(&|s| s.benchmark_copy.status = CopyStatus::Missing), true), "a chosen default runtime (a runner) is enough");
    }

    /// Task C: the startup check's "update available" shows one calm line on the
    /// Benchmark view; its button opens System > This PC scrolled to the Data card.
    #[test]
    fn update_notice_moved_from_the_benchmark_page_to_the_bottom_left() {
        with_app(|app| {
            app.update_answer = Some(spawn::UpdateCheck { ok: true, current: "0.1.1".into(), latest: "0.1.2".into(), available: true, manual: false, ..Default::default() });
            frame(app, 1120, 800);
            assert!(hit_named(app, "start-update").is_none(), "no second notice card on the page");
            assert!(has_text_exact(app, "Update 0.1.2 available"), "{:?}", texts(app));
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            // The older "See update" action still opens the Data card.
            app.act(Act::OpenUpdate);
            assert_eq!((app.dest, app.system_tab), (Dest::System, SystemTab::ThisPc));
            assert!(app.scroll_to_data.get(), "the next This PC frame scrolls to the Data card");
            frame(app, 1120, 800);
            assert!(!app.scroll_to_data.get());
            let data = app.last_frame.borrow().containers.iter().find(|c| c.name == "data-card").map(|c| c.rect).expect("data card painted");
            assert!(data.y < 800 && data.bottom() > 0, "the Data card is in view: {data:?}");
            assert!(hit_named(app, "sys-update-check").is_some() && hit_named(app, "sys-update-now").is_some(), "its buttons are reachable");
            app.update_answer = None;
        });
    }

    #[test]
    fn wheel_step_keeps_fractions() {
        assert_eq!(wheel_step(120), 1.0);
        assert_eq!(wheel_step(-240), -2.0);
        assert_eq!(wheel_step(30), 0.25);
        assert_eq!(wheel_step(0), 0.0);
    }

    /// P1-10: the default copy under the fake store is a runtime row, preselected
    /// (RB3/F8), Step 2 shows Ready with no failing Make-copy action (offers Use
    /// existing copy), and RB7's button is enabled.
    #[test]
    fn default_store_copy_is_a_selectable_runtime_with_ready_step2_and_rb7_enabled() {
        with_app(|app| {
            let copy = app.host.config.bench_root.clone();
            let install_root = app.host.env.desktop.clone().expect("desktop").join("Larp");
            mbench_testkit::put(&install_root, r"bin\larp.exe", b"MZ");
            mbench_testkit::put(&install_root, "BUILD.txt", "LarpCity v1.3.1-amd-rc.1 - Windows AMD\n");
            let install = rt_info("larpcity", "larp-amd", &format!(r"{}\bin\larp.exe", install_root.display()), "direct", "supported");
            let copy_rt = rt_info("larpcity", "larp-amd", &format!(r"{}\bin\larp.exe", copy.display()), "direct", "supported");
            let mut st = ready_sst();
            st.benchmark_copy = CopyState { status: CopyStatus::Ready, path: Some(copy.clone()), reason: "The benchmark copy is ready.".into() };
            st.runtime.runtimes = vec![install, copy_rt];
            st.runtime.default = DefaultRuntime::Missing;
            app.apply_state(st);
            assert_eq!(app.runtime_pick.items.len(), 2);
            assert_eq!(app.runtime_pick.selected, 1, "the benchmark copy is preselected");
            assert_eq!(crate::runtime_pick::source_of(app.runtime_pick.current().unwrap(), &copy), Source::BenchCopy);
            // Selecting the install row in step 1: Step 2 is Ready with "Use existing copy",
            // never the failing "Make the benchmark copy" action.
            app.dest = Dest::Setup;
            app.onboarding_forced = true;
            app.setup_skipped = false;
            app.runtime_pick.selected = 0;
            frame(app, 1120, 1400);
            assert!(has_text(app, "Ready"));
            assert!(has_text(app, "Use existing copy"));
            assert!(!has_text(app, "Takes a few minutes."), "no copy-time hint for Use existing copy");
            assert!(!has_text(app, "Make the benchmark copy"));
            assert!(hit_named(app, "onb-copy").is_some());
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            assert!(tap_named(app, "onb-copy", 1120, 1400));
            assert_eq!(app.runtime_pick.selected, 1, "Use existing copy selects the copy row");
            // RB7: a stale saved default offers the enabled "Use the benchmark copy instead".
            app.dest = Dest::Setup;
            app.onboarding_forced = false;
            app.setup_skipped = true;
            app.sst.runtime.default = DefaultRuntime::Stale { exe: PathBuf::from(r"Z:\gone\vodka.exe") };
            frame(app, 1120, 1400);
            assert!(has_text(app, "saved default runtime is no longer available"));
            assert!(hit_named(app, "setup-use-bench-default").is_some(), "RB7 button is enabled");
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    // ---------------------------------------------------- S6 UI states and polish

    /// P1-8 (g1): a stale error card never hides a later pre-run refusal, and
    /// every Start attempt clears the earlier run's error and tool tail.
    #[test]
    fn start_is_refused_while_own_setup_helper_runs() {
        with_app(|app| {
            app.setup_busy = Some(1);
            assert!(app.start_block_reason().is_some(), "a setup helper blocks Start");
            app.setup_busy = None;
            app.wiz.busy = true;
            assert!(app.start_block_reason().is_some(), "a wizard helper blocks Start");
            app.wiz.busy = false;
            assert!(app.start_block_reason().is_none());
        });
    }

    #[test]
    fn stale_error_card_does_not_hide_later_pre_run_refusal() {
        with_app(|app| {
            app.error = Some("TOOL_EXIT".into());
            app.tool_tail = Some("old tool failure".into());
            app.note_block(precheck::Blocker { refusal: precheck::Refusal::GameRunning, proc: Some(precheck::Proc { name: "larp.exe".into(), pid: 1234, image: None, parent_pid: 0 }) });
            assert!(app.error.is_none() && app.tool_tail.is_none(), "a new refusal clears the stale error");
            frame(app, 1120, 1300);
            let all = texts(app).join("\n");
            assert!(all.contains("game is already running") && all.contains("1234"), "{all}");
            assert!(has_text(app, "Check again"));
            assert!(hit_named(app, "start-check-again").is_some());
            assert!(!all.contains("Last tool output"), "{all}");
            assert!(!all.contains("Code: TOOL_EXIT"), "{all}");
            // Even if an error is left in state, a pre-run refusal message has equal priority.
            app.error = Some("TOOL_EXIT".into());
            app.tool_tail = Some("old tool failure".into());
            app.message = "The game is still open. Close it, then press Check again.".into();
            app.pre_block = true;
            frame(app, 1120, 1300);
            assert!(has_text(app, "The game is still open"));
            assert!(!has_text(app, "Last tool output"));
            // Act::Run clears a stale error even when Start is refused before launching.
            let mut bad = fake_runner_for(app, "vodka", "VODKA", b"MZ-vodka-fixture");
            bad.portable = false;
            bad.data_root = Some(PathBuf::from(r"C:\Games\DemoGame\data"));
            app.runtime_pick = RuntimePicker::new(vec![bad]);
            app.runtime_pick.selected = 0;
            app.error = Some("TOOL_EXIT".into());
            app.tool_tail = Some("old".into());
            app.act(Act::Run);
            assert!(app.error.is_none() && app.tool_tail.is_none());
            assert!(app.message.contains("cannot be used for a run"), "{}", app.message);
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    /// First start: pump frames until the first-start worker answered.
    fn wait_first_start(app: &mut App) {
        for _ in 0..400 {
            if app.setup_busy.is_none() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
            app.collect();
            frame(app, 1120, 1400);
        }
        panic!("the first start did not answer");
    }

    /// First start: "First start: to do" runs the verb, shows its progress
    /// lines while it runs and its answer after; COPY_NOT_STARTED offers the
    /// same button on the Benchmark page.
    #[test]
    fn first_start_todo_runs_the_verb_and_shows_progress() {
        with_app(|app| {
            let copy = app.host.config.bench_root.clone();
            mbench_testkit::rmdir(&copy.join(r"data\1\saves"));
            app.sst.benchmark_copy.status = CopyStatus::Ready;
            app.sst.benchmark_copy.path = Some(copy.clone());
            app.dest = Dest::Setup;
            app.onboarding_forced = false;
            app.setup_skipped = true;
            app.copy_start_seam = Some(|_, on_line| {
                on_line("first start: the game is running; waiting for it to create its saves and settings (30 s of at most 30 minutes)");
                std::thread::sleep(std::time::Duration::from_millis(300));
                spawn::WizAnswer { ok: true, text: "The first start is done: the game created its saves and settings and was closed.".into(), ..Default::default() }
            });
            frame(app, 1120, 1400);
            assert!(has_text(app, "First start: to do"));
            assert!(tap_named(app, "setup-copy-start", 1120, 1400));
            assert_eq!(app.setup_busy, Some(1));
            let mut saw = false;
            for _ in 0..400 {
                std::thread::sleep(std::time::Duration::from_millis(10));
                app.collect();
                frame(app, 1120, 1400);
                saw |= app.setup_msgs[1].as_ref().is_some_and(|(_, m)| m.starts_with("The game is running; waiting"));
                if app.setup_busy.is_none() {
                    break;
                }
            }
            assert!(saw, "a progress line was shown");
            assert!(app.setup_busy.is_none());
            assert!(app.setup_msgs[1].as_ref().is_some_and(|(ok, m)| *ok && m.contains("first start is done")), "{:?}", app.setup_msgs[1]);
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            // The never-started code's card on the Benchmark page offers the same action.
            app.error = Some("COPY_NOT_STARTED".into());
            app.dest = Dest::Benchmark;
            frame(app, 1120, 1400);
            assert!(has_text(app, "This copy has not been started yet"), "{:?}", texts(app));
            assert!(hit_named(app, "notice-start-copy").is_some());
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    /// S1 advisory: a failed first-start of the benchmark copy stays visible on
    /// the Benchmark page (the old SAVES_TARGET_REFUSED card is replaced by the
    /// plain failure message, not hidden under it).
    #[test]
    fn first_start_spawn_failure_is_visible_on_benchmark_page() {
        with_app(|app| {
            app.error = Some("SAVES_TARGET_REFUSED".into());
            app.tool_tail = Some("old".into());
            app.sst.benchmark_copy.status = CopyStatus::Ready;
            app.sst.benchmark_copy.path = Some(app.host.config.bench_root.clone());
            app.copy_start_seam = Some(|_, on_line| {
                on_line("first start: starting the benchmark copy");
                spawn::WizAnswer { ok: false, code: "FIRST_START_FAILED".into(), text: "The game could not be started from the benchmark copy.".into(), lines: Vec::new() }
            });
            app.dest = Dest::Benchmark;
            frame(app, 1120, 1400);
            assert!(hit_named(app, "notice-start-copy").is_some());
            assert!(tap_named(app, "notice-start-copy", 1120, 1400));
            assert!(app.error.is_none() && app.tool_tail.is_none(), "the failed start clears the stale refusal error");
            wait_first_start(app);
            assert!(app.pre_block && app.message.contains("could not be started"), "{}", app.message);
            frame(app, 1120, 1400);
            let all = texts(app).join("\n");
            assert!(all.contains("could not be started"), "{all}");
            assert!(all.contains("Check again"), "a pre-run failure offers Check again: {all}");
            assert!(!all.contains("Not the benchmark copy of the game"), "no stale error card: {all}");
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    /// g2: Results (Summary and Details) and the Logs Why-it-ended card show
    /// the catalogue entry and a clickable Recover action when it offers one.
    #[test]
    fn results_and_logs_show_error_card_with_recover() {
        with_app(|app| {
            app.error = Some("SAVES_NOT_RESTORED".into());
            app.dest = Dest::Results;
            app.results_tab = ResultsTab::Summary;
            app.shown = Some(shown_of("Quick check", "2026-12-15 10:33", valid_report(43.6), None));
            frame(app, 1120, 1400);
            let all = texts(app).join("\n");
            assert!(all.contains("Your test copy's saves were not put back yet"), "{all}");
            assert!(all.contains("What to do:") && all.contains("press Recover"), "{all}");
            assert!(all.contains("SAVES_NOT_RESTORED"), "{all}");
            assert!(hit_named(app, "res-error-recover").is_some());
            audit_sizes(app, "results summary error");
            app.results_tab = ResultsTab::Details;
            frame(app, 1120, 1400);
            assert!(has_text(app, "Your test copy's saves were not put back yet"));
            assert!(hit_named(app, "res-error-recover").is_some());
            audit_sizes(app, "results details error");
            app.error = Some("PACK_IO".into());
            frame(app, 1120, 1400);
            assert!(hit_named(app, "res-error-recover").is_none(), "non-recover entry offers no Recover button");
            // Logs Why it ended card: same Recover button when the error entry offers it.
            app.error = Some("SAVES_NOT_RESTORED".into());
            let mut r = valid_report(33.8);
            r.crash = Some(crash_record());
            let mut sh = shown_of("Full benchmark", "2026-12-15 09:05", r, None);
            sh.status = Some(HistoryStatus::EndedEarly);
            sh.status_text = "Ended early: Graphics device removed".into();
            app.shown = Some(sh);
            app.dest = Dest::System;
            app.system_tab = SystemTab::Logs;
            frame(app, 1120, 1400);
            assert!(has_text(app, "Why it ended"));
            assert!(hit_named(app, "logs-recover").is_some());
            assert!(has_text(app, "Your test copy's saves were not put back yet"));
            audit_sizes(app, "logs error recover");
            app.error = Some("PACK_IO".into());
            frame(app, 1120, 1400);
            assert!(hit_named(app, "logs-recover").is_none());
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    /// g3: only pre-start check refusals offer Check again; transient messages
    /// are cleared on navigation; open-folder and copy failures show on Results.
    #[test]
    fn transient_messages_do_not_offer_check_again_and_folder_failure_shows_on_results() {
        with_app(|app| {
            app.dest = Dest::Benchmark;
            app.message = "Recovery finished. You can press Start again.".into();
            app.pre_block = false;
            frame(app, 1120, 1300);
            assert!(has_text(app, "Recovery finished"));
            assert!(hit_named(app, "start-check-again").is_none(), "transient status never offers Check again");
            // Copy sets a transient message; navigating to the Benchmark page clears it.
            let missing = PathBuf::from(r"C:\definitely\not\here");
            app.shown = Some(shown_of("Quick check", "2026-12-15 10:33", valid_report(43.6), Some(missing)));
            app.dest = Dest::Results;
            app.results_tab = ResultsTab::Summary;
            app.act(Act::Copy);
            assert!(!app.result_note.is_empty());
            app.act(Act::Nav(Dest::Benchmark));
            assert!(app.message.is_empty(), "navigation clears transient status: {}", app.message);
            frame(app, 1120, 1300);
            assert!(hit_named(app, "start-check-again").is_none());
            assert!(!has_text(app, "Results copied."), "transient copy status is not a start notice");
            // open_folder failure is visible on Results Summary and Details.
            app.dest = Dest::Results;
            app.results_tab = ResultsTab::Summary;
            app.result_note.clear();
            app.act(Act::Open);
            assert_eq!(app.result_note, "Could not open the results folder.");
            frame(app, 1120, 1300);
            assert!(has_text(app, "Could not open the results folder."));
            app.results_tab = ResultsTab::Details;
            frame(app, 1120, 1300);
            assert!(has_text(app, "Could not open the results folder."));
            // P4: Act::OpenRuns failure is shown on History and Compare too.
            app.host.config.runs_root = PathBuf::from(r"C:\definitely\not\here");
            app.result_note.clear();
            app.entries = vec![hentry("2026-12-15 10:33", "Quick check", "v02", PathBuf::from(r"C:\Larp\runs\a"), HistoryStatus::Valid, Some(72.4), Some(43.6), Some(34.8))];
            app.pick = [None, None];
            app.hist_loading = false;
            app.hist_skipped = 0;
            app.dest = Dest::Results;
            app.results_tab = ResultsTab::History;
            app.act(Act::OpenRuns);
            assert_eq!(app.result_note, "Could not open the results folder.");
            frame(app, 1120, 1000);
            assert!(has_text(app, "Could not open the results folder."));
            audit_sizes(app, "history open-runs failure");
            app.results_tab = ResultsTab::Compare;
            frame(app, 1120, 1000);
            assert!(has_text(app, "Could not open the results folder."));
            audit_sizes(app, "compare open-runs failure");
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    /// g5/g11: History and Compare show skipped-record notices with a clickable
    /// Open results folder button, and While history is loading they show the
    /// reading state instead of a pristine empty state.
    #[test]
    fn history_and_compare_show_skipped_notice_and_loading_states() {
        with_app(|app| {
            app.dest = Dest::Results;
            app.results_tab = ResultsTab::History;
            app.entries.clear();
            app.hist_skipped = 1;
            app.hist_loading = false;
            frame(app, 1120, 900);
            let all = texts(app).join("\n");
            assert!(all.contains("1 run folder could not be read"), "{all}");
            assert!(hit_named(app, "hist-skipped-open").is_some());
            assert!(!all.contains("No finished runs yet"), "not a pristine empty state: {all}");
            audit_sizes(app, "history skipped empty");
            // Reduced state: a valid entry is listed and the notice stays visible.
            app.entries = vec![hentry("2026-12-15 10:33", "Quick check", "v02", PathBuf::from(r"C:\Larp\runs\a"), HistoryStatus::Valid, Some(72.4), Some(43.6), Some(34.8))];
            app.hist_skipped = 2;
            frame(app, 1120, 1000);
            let all = texts(app).join("\n");
            assert!(all.contains("2 run folders could not be read"), "{all}");
            assert!(hit_named(app, "hist-skipped-open").is_some());
            assert!(all.contains("Quick check"), "{all}");
            audit_sizes(app, "history skipped reduced");
            // Compare: loading and skipped states.
            app.results_tab = ResultsTab::Compare;
            app.pick = [None, None];
            app.pick_rep = [None, None];
            app.entries.clear();
            app.hist_loading = true;
            frame(app, 1120, 900);
            assert!(has_text(app, "Reading finished runs..."));
            assert!(!has_text(app, "No finished runs yet."), "loading compare is not an empty state: {:?}", texts(app));
            app.hist_loading = false;
            frame(app, 1120, 900);
            let all = texts(app).join("\n");
            assert!(all.contains("2 run folders could not be read"), "{all}");
            assert!(hit_named(app, "hist-skipped-open").is_some());
            assert!(!all.contains("No finished runs yet"), "{all}");
            audit_sizes(app, "compare skipped empty");
            // Summary and Details during history loading.
            app.results_tab = ResultsTab::Summary;
            app.shown = None;
            app.hist_loading = true;
            frame(app, 1120, 800);
            assert!(has_text(app, "Reading finished runs..."));
            assert!(!has_text(app, "No run selected"));
            app.results_tab = ResultsTab::Details;
            frame(app, 1120, 800);
            assert!(has_text(app, "Reading finished runs..."));
            assert!(!has_text(app, "No run selected"));
            app.hist_loading = false;
            frame(app, 1120, 800);
            assert!(has_text(app, "No run selected"));
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    /// g5: a finished run whose record could not be read never leaves
    /// "Run finished. Opening the results..." stuck.
    #[test]
    fn finished_run_without_readable_record_does_not_stick_on_opening() {
        with_app(|app| {
            app.dest = Dest::Benchmark;
            app.finished = Some(None);
            app.message = "Run finished. Opening the results...".into();
            app.hist_loading = true;
            app.hist_slot = Arc::new(Mutex::new(Some(Loaded { rows: Vec::new(), entries: Vec::new(), dirs: Vec::new(), skipped: 1 })));
            app.collect();
            assert!(!app.hist_loading);
            assert_eq!(app.hist_skipped, 1);
            assert!(app.finished.is_none(), "the pending open is cleared");
            assert!(!app.message.contains("Opening the results"), "{}", app.message);
            assert!(app.message.contains("could not be read"), "{}", app.message);
            frame(app, 1120, 1300);
            assert!(has_text(app, "could not be read"));
            assert!(hit_named(app, "start-check-again").is_none(), "this is not a precheck refusal");
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    /// g6: a crash with no score is still EndedEarly (banner, Why it ended,
    /// not-reached scenes), with the missing score as an extra note.
    #[test]
    fn crash_without_score_is_ended_early_with_why_card_and_unreached_scenes() {
        with_app(|app| {
            let mut r = valid_report(33.8);
            r.score = None;
            r.no_score = Some("no usable score".into());
            r.scenes.truncate(2);
            r.expected_scenes = 5;
            r.missing_scenes = vec![2, 3, 4];
            r.crash = Some(crash_record());
            r.warnings.clear();
            app.shown = Some(shown_of("Full benchmark", "2026-12-15 09:05", r, None));
            app.dest = Dest::Results;
            app.results_tab = ResultsTab::Summary;
            frame(app, 1120, 1500);
            let all = texts(app).join("\n");
            assert!(all.contains("The run ended early"), "{all}");
            assert!(has_text(app, "Why it ended"));
            assert!(!has_text(app, "No score for this run"), "score absence must not hide the early end: {all}");
            assert!(all.contains("No score was recorded."), "{all}");
            let det = details_texts(app, 1120, 1500);
            assert!(det.contains("not reached"), "expected scenes not reached stay visible: {det}");
            assert!((app.result_status(app.shown.as_ref().unwrap()).1).contains("(no score)"));
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            audit_sizes(app, "results crash no score");
        });
    }

    /// g7: stale async report answers (older generation or another run folder)
    /// never overwrite the currently shown run, for Show and Parts.
    #[test]
    fn stale_report_answers_are_discarded_by_request_identity() {
        with_app(|app| {
            let d1 = PathBuf::from(r"C:\Larp\runs\a");
            let d2 = PathBuf::from(r"C:\Larp\runs\b");
            let mkrow = |dir: &PathBuf, ms: u64| Row { when: "2026-12-15 10:00".into(), pack: "Quick check".into(), score: "-".into(), launch_ms: ms, pack_id: "v02".into(), dir: dir.clone(), tz_min: Some(0) };
            app.rows = vec![mkrow(&d1, 1_000), mkrow(&d2, 2_000)];
            app.dest = Dest::Benchmark;
            app.open_run(0);
            let gen1 = app.view_gen;
            assert!(app.loading && app.shown.as_ref().and_then(|s| s.dir.as_ref()) == Some(&d1));
            app.open_run(1);
            let gen2 = app.view_gen;
            assert!(gen2 > gen1);
            app.load_slot = Arc::new(Mutex::new(Vec::new()));
            // The newer request's answer arrives first.
            app.load_slot.lock().unwrap().push(LoadAnswer { tag: Tag::Show, gen: gen2, key: d2.clone(), reps: vec![Some(valid_report(45.0)), None] });
            app.collect();
            assert!(!app.loading);
            assert_eq!(app.shown.as_ref().unwrap().report.overall_fps, Some(45.0));
            // The slow, older answer arrives later and must be discarded.
            app.load_slot.lock().unwrap().push(LoadAnswer { tag: Tag::Show, gen: gen1, key: d1.clone(), reps: vec![Some(valid_report(30.0)), None] });
            app.collect();
            assert_eq!(app.shown.as_ref().unwrap().report.overall_fps, Some(45.0), "stale answer must not overwrite the current run");
            assert!(!app.loading);
            // Same generation but another run folder is discarded too.
            app.load_slot.lock().unwrap().push(LoadAnswer { tag: Tag::Show, gen: gen2, key: d1.clone(), reps: vec![Some(valid_report(31.0)), None] });
            app.collect();
            assert_eq!(app.shown.as_ref().unwrap().report.overall_fps, Some(45.0));
            // Parts: an older generation answer is ignored; the matching one applies.
            let plan = || PartPlan { test_label: "v0.2 Flights".into(), when: "2026-12-15 10:00".into(), dir: d1.clone(), prev_label: None, status: None, status_text: String::new() };
            app.results.clear();
            app.parts_plan = vec![plan()];
            app.shown = Some(Shown::new("Full benchmark".into(), "2026-12-15 10:00".into(), Some(d1.clone())));
            app.loading = true;
            app.view_gen += 1;
            let parts_gen = app.view_gen;
            app.load_slot.lock().unwrap().push(LoadAnswer { tag: Tag::Parts, gen: parts_gen - 1, key: d1.clone(), reps: vec![Some(valid_report(30.0))] });
            app.collect();
            assert!(app.loading, "stale Parts answer is discarded");
            app.parts_plan = vec![plan()];
            app.load_slot.lock().unwrap().push(LoadAnswer { tag: Tag::Parts, gen: parts_gen, key: d1.clone(), reps: vec![Some(valid_report(46.0))] });
            app.collect();
            assert!(!app.loading);
            assert_eq!(app.shown.as_ref().unwrap().report.overall_fps, Some(46.0));
        });
    }

    /// g12: while the initial setup scan is running, onboarding shows a scanning
    /// state, no "No install found yet / 0 found", and Look again is disabled.
    #[test]
    fn onboarding_shows_scanning_state_and_disables_look_again_until_answer() {
        with_app(|app| {
            app.dest = Dest::Setup;
            app.onboarding_forced = true;
            app.setup_skipped = false;
            app.sst.first_run = true;
            app.sst.benchmark_copy.status = CopyStatus::Missing;
            app.runtime_pick = RuntimePicker::default();
            app.setup_scan_busy = false;
            app.state_slot = Arc::new(Mutex::new(None));
            app.refresh_setup();
            assert!(app.setup_scan_busy, "refresh_setup marks the scan busy until its answer arrives");
            frame(app, 1120, 1300);
            let all = texts(app).join("\n");
            assert!(all.contains("Scanning..."), "{all}");
            assert!(all.contains("Looking for installs"), "{all}");
            assert!(!all.contains("No install found yet"), "{all}");
            assert!(!all.contains("0 found"), "{all}");
            assert!(hit_named(app, "onb-rescan").is_none(), "Look again disabled while scanning");
            assert!(hit_named(app, "onb-pick-folder").is_none(), "folder pick disabled while scanning");
            assert!(violations(app).is_empty(), "{:?}", violations(app));
            // The answer arrives: busy clears and the empty state becomes the normal one.
            app.state_slot = Arc::new(Mutex::new(Some(StateMsg { state: Some(ready_sst()), msg: None, roots: None })));
            app.collect();
            assert!(!app.setup_scan_busy);
            frame(app, 1120, 1300);
            assert!(!has_text(app, "Scanning..."));
            assert!(has_text(app, "No install found yet"));
            assert!(hit_named(app, "onb-rescan").is_some());
        });
    }

    /// S6 P3: a part continuation refuses to fall back to the benchmark copy
    /// when the selected runner becomes blocked mid-chain.
    #[test]
    fn next_part_refuses_a_runner_that_became_blocked_mid_chain() {
        with_app(|app| {
            let copy = rt_info("larpcity", "larp-amd", &copy_exe(app), "direct", "supported");
            let runner = fake_runner_for(app, "vodka", "VODKA", b"MZ-vodka-fixture");
            let exe = runner.exe.clone();
            app.sst = ready_sst();
            app.sst.benchmark_copy.path = Some(bench_copy_path(app));
            app.runtime_pick = RuntimePicker::new(vec![copy, runner]);
            app.runtime_pick.selected = 1;
            app.runtime_user_picked = true;
            assert!(app.selected_is_runner());
            // The runner's exe hash changes between the warm-up and the next part.
            mbench_testkit::overwrite(&exe, b"MZ-changed-vodka");
            assert!(app.forwarded_runtime().is_none(), "the runner is no longer launchable");
            app.chain = vec![Pack::V02Drive];
            app.chain_i = 0;
            app.chain_wait = Some(Instant::now());
            app.next_part();
            assert!(app.chain_wait.is_none(), "continuation refused");
            assert!(app.run.is_none(), "nothing was launched");
            assert!(app.message.starts_with("Stopped before the last part:"), "{}", app.message);
            assert!(app.message.contains("not a pinned version") && app.message.contains("Pick another runner"), "{}", app.message);
        });
    }

    /// OL2: every benchmark choice plans ONE session launch; a session the runner refuses
    /// before the game starts (SESSION_CHAIN) falls back to one launch per part and says so,
    /// and each part then runs as its own `pack run --pack` under its own step.
    /// 0.1.5 fault: a History refresh during a chain cleared `warm_lead`, and the part
    /// numbers were recomputed from it: part k of n became k+1 of n+1. The benchmark's
    /// facts are now fixed at Start and survive that refresh.
    #[test]
    fn part_numbers_survive_a_history_refresh_during_a_warm_chain() {
        with_app(|app| {
            let parts = Choice::Night.parts(true);
            let mut chain = vec![parts[0]];
            chain.extend(parts.iter().copied());
            app.chain = chain.clone();
            app.session = Vec::new();
            app.warm_lead = true;
            app.bench_plan = Some(BenchPlan::new(Choice::Night, "00112233445566778899aabbccddeeff", &chain, &[], true));
            app.load_history(Vec::new());
            assert!(!app.warm_lead, "the refresh clears the warm-up flag");
            let plan = app.bench_plan.clone().unwrap();
            assert_eq!(plan.at(chain.len(), false, 0), None, "the warm-up is not a part");
            for i in 1..chain.len() {
                let b = plan.at(chain.len(), false, i).expect("a part");
                assert_eq!((b.part, b.test, b.explosions), (Some((i as u8, parts.len() as u8)), "night", true));
                assert_eq!(plan.part_label(i), Some((i, parts.len())));
            }
            assert_eq!(plan.part_label(0), None, "the warm-up has no part number");
            // A one-launch session after a warm-up: the session launch numbers its own parts.
            let one = BenchPlan::new(Choice::Night, "00112233445566778899aabbccddeeff", &[parts[0], parts[0]], &parts, true);
            assert_eq!((one.lead, one.of), (1, parts.len()));
            assert_eq!(one.at(2, true, 1).map(|b| b.part), Some(None));
            app.bench_plan = None;
            app.chain.clear();
        });
    }

    /// 0.1.5: the "Part x/y" label of the default one-launch path read the session list, not the
    /// benchmark fixed at Start (only the chain path was fixed). Every path now reads BenchPlan.
    #[test]
    fn part_labels_read_the_benchmark_plan_on_every_path() {
        let parts = Choice::Standard.parts(true);
        let id = "00112233445566778899aabbccddeeff";
        // The default: a warm-up launch, then one launch with every part.
        let one = BenchPlan::new(Choice::Standard, id, &[parts[0], parts[0]], &parts, true);
        for i in 0..parts.len() {
            assert_eq!(part_numbers(Some(&one), false, 2, 1, parts.len(), i), Some((i + 1, parts.len())), "one launch, part {i}");
        }
        // The plan's count wins over the list (it is what the benchmark was started as).
        let fixed = BenchPlan { of: 3, ..one.clone() };
        assert_eq!(part_numbers(Some(&fixed), false, 2, 1, 2, 1), Some((2, 3)));
        // One launch per part after a warm-up: the warm-up has no number, the parts count from 1,
        // also after a History refresh cleared the warm-up flag.
        let chain: Vec<Pack> = std::iter::once(parts[0]).chain(parts.iter().copied()).collect();
        let per = BenchPlan::new(Choice::Standard, id, &chain, &[], true);
        assert_eq!(part_numbers(Some(&per), false, chain.len(), 0, 0, 0), None);
        assert_eq!(part_numbers(Some(&per), false, chain.len(), 2, 0, 0), Some((2, parts.len())));
        // No plan (an older state): the chain and the warm-up flag decide, as before.
        assert_eq!(part_numbers(None, true, chain.len(), 2, 0, 0), Some((2, parts.len())));
        assert_eq!(part_numbers(None, false, 1, 0, 0, 0), Some((1, 1)));
        // The shown text uses the plan's count.
        assert!(view::session_scene_text_of(&parts, Some((5, 6)), 3).starts_with("Part 2/3: "));
    }

    #[test]
    fn ol2_refused_session_falls_back_to_one_launch_per_part() {
        for c in args::BENCH_CHOICES {
            for fx in [false, true] {
                let plan = plan_start(c, fx, false, &EVERY).expect("plans");
                assert_eq!((plan.chain.clone(), plan.session.clone()), (vec![c.parts(fx)[0]], c.parts(fx)), "{c:?} fx={fx}: one launch");
            }
        }
        with_app(|app| {
            let parts = Choice::Night.parts(true);
            let plan = plan_start(Choice::Night, true, false, &EVERY).expect("plans");
            app.chain = plan.chain.clone();
            app.session = plan.session.clone();
            app.chain_i = 0;
            app.chain_choice = Choice::Night;
            let id = "00112233445566778899aabbccddeeff";
            app.bench_plan = Some(BenchPlan::new(app.chain_choice, id, &app.chain, &app.session, false));
            // 0.1.4: the one launch carries the benchmark; its parts number themselves.
            let one = bench_at(app.chain_choice, id, &app.chain, &app.session, false, 0).expect("a benchmark");
            assert_eq!((one.test, one.explosions, one.part), ("night", true, None));
            let stub = std::path::Path::new(r"C:\Windows\System32\ping.exe");
            app.run = Some(spawn::test_spawn(stub, &["-n", "1", "127.0.0.1"], parts[0]).unwrap());
            app.finish(1, Some("SESSION_CHAIN".into()));
            assert_eq!(app.chain, parts, "every part gets its own launch");
            assert!(app.session.is_empty() && app.chain_i == 0 && app.chain_wait.is_some() && app.error.is_none() && app.run.is_none());
            assert_eq!(app.message, "These parts cannot share one launch here. Starting them one by one...");
            for (i, p) in parts.iter().enumerate() {
                // 0.1.4: each launch is part i of n of the same benchmark (one id).
                let bench = app.bench_plan.as_ref().and_then(|b| b.at(app.chain.len(), !app.session.is_empty(), i)).expect("a benchmark");
                assert_eq!((bench.id.as_str(), bench.test, bench.explosions, bench.part), ("00112233445566778899aabbccddeeff", "night", true, Some((i as u8 + 1, parts.len() as u8))));
                let lp = spawn::launch_plan(&app.host, *p, &[], false, true, app.setup, false, false, None, Some(&bench)).expect("launch plan");
                let a: Vec<String> = lp.argv.iter().map(|x| x.to_string_lossy().into_owned()).collect();
                assert!(a.windows(2).any(|w| w[0] == "--probe" && w[1] == p.probe()) && a.contains(&"--pack".to_string()) && !a.contains(&"--session".to_string()), "{a:?}");
                assert!(a.windows(2).any(|w| w[0] == "--bench-part" && w[1] == (i + 1).to_string()) && a.windows(2).any(|w| w[0] == "--bench-of" && w[1] == parts.len().to_string()), "{a:?}");
            }
            // The unmeasured warm-up is never a part of the benchmark; Explosions only is one part.
            assert_eq!(bench_at(Choice::Standard, id, &[Pack::V02, Pack::V02], &[Pack::V02, Pack::V02Drive], true, 0), None);
            let fx_only = bench_at(Choice::ExplosionsOnly, id, &[Pack::V02Fx], &[], false, 0).expect("one part");
            assert_eq!((fx_only.test, fx_only.explosions, fx_only.part), ("explosions", true, None));
            app.chain_wait = None;
        });
    }

    /// Self-update: the bottom-left notice beside the version in every state
    /// (none, available, downloading, ready to restart, restarting, failed,
    /// installed), its one button, and the helper text never shown.
    #[test]
    fn bottom_left_update_notice_shows_every_state_with_one_clear_action() {
        with_app(|app| {
            app.sst = ready_sst();
            let footer_y = crate::shell::Layout::new(Rc::new(0, 0, 1120, 800)).footer.y;
            let in_footer = |app: &mut App, id: &str| hit_named(app, id).is_some_and(|r| r.y >= footer_y);
            // None: not checked, up to date, a failed background check. The summary stays.
            for a in [None, Some(spawn::UpdateCheck { ok: true, current: "0.1.1".into(), latest: "0.1.1".into(), ..Default::default() }), Some(spawn::UpdateCheck { ok: false, code: "FETCH_HTTP_FAILED".into(), text: "child text must not be shown".into(), ..Default::default() })] {
                app.update_answer = a;
                frame(app, 1120, 800);
                assert!(!texts(app).iter().any(|t| t.starts_with("Update ")), "{:?}", texts(app));
                assert!(has_text(app, &app.footer_summary()));
                assert!(!texts(app).iter().any(|t| t.contains("child text")));
            }
            // Available: "Update 0.1.2 available" + Update now, on every page.
            app.update_answer = Some(spawn::UpdateCheck { ok: true, current: "0.1.1".into(), latest: "0.1.2".into(), available: true, ..Default::default() });
            for d in Dest::ALL {
                app.dest = d;
                frame(app, 1120, 800);
                assert!(has_text(app, "Update 0.1.2 available"), "{d:?}");
                assert!(in_footer(app, "foot-update-now"), "{d:?}");
            }
            app.dest = Dest::Benchmark;
            frame(app, 1120, 800);
            // Downloading: no button while the helper works.
            app.update_preparing = true;
            frame(app, 1120, 800);
            assert!(has_text(app, "Downloading update 0.1.2..."));
            assert!(hit_named(app, "foot-update-now").is_none());
            app.update_preparing = false;
            // Ready to restart.
            app.update_ready = Some("0.1.2".into());
            frame(app, 1120, 800);
            assert!(has_text(app, "Update 0.1.2 is ready") && has_text(app, "Restart to update"));
            assert!(in_footer(app, "foot-update-restart"));
            // Pressing it starts the helper (test seam) and shows Restarting.
            app.update_switch_seam = Some(Ok(()));
            assert!(tap_named(app, "foot-update-restart", 1120, 800));
            assert!(app.update_restarting);
            frame(app, 1120, 800);
            assert!(has_text(app, "Restarting to update..."));
            app.update_restarting = false;
            // A refused start: failed, with the plain sentence and a clear next step.
            app.update_switch_seam = Some(Err(("UPDATE_BUSY".into(), "child text must not be shown".into())));
            app.act(Act::UpdateRestart);
            frame(app, 1120, 800);
            assert!(has_text(app, "Update not installed") && in_footer(app, "foot-update-retry"));
            assert!(!texts(app).iter().any(|t| t.contains("child text")));
            // An unwritable folder: the releases page instead of trying again.
            app.update_failed = Some(update_notice::failure("UPDATE_NOT_WRITABLE"));
            frame(app, 1120, 800);
            assert!(in_footer(app, "foot-update-releases") && hit_named(app, "foot-update-retry").is_none());
            // The detail sentence is on the System card too.
            app.dest = Dest::System;
            app.system_tab = SystemTab::ThisPc;
            frame(app, 1120, 1400);
            assert!(texts(app).iter().any(|t| t.contains("cannot change the Medusa Bench folder")), "{:?}", texts(app));
            app.dest = Dest::Benchmark;
            app.update_failed = None;
            app.update_ready = None;
            // Never during a run: Update now is refused while a benchmark runs.
            let stub = std::path::Path::new(r"C:\Windows\System32\ping.exe");
            app.run = Some(spawn::test_spawn(stub, &["-n", "2", "127.0.0.1"], Pack::V01Full).unwrap());
            app.act(Act::UpdateNow);
            assert!(!app.update_preparing && app.update_failed.is_some_and(|f| f.0.contains("benchmark is running")));
            assert!(!app.update_recheck_due(Instant::now() + UPDATE_RECHECK * 2), "no check during a run");
            app.run = None;
            app.update_failed = None;
            // The repeat check is due only after the interval.
            app.update_last_check = Some(Instant::now());
            assert!(!app.update_recheck_due(Instant::now()));
            assert_eq!(app.update_recheck_due(Instant::now() + UPDATE_RECHECK), !spawn::update_check_disabled());
            // Installed (after the restart): shown once, no button.
            app.update_answer = None;
            app.apply_update_startup(spawn::UpdateStartup { recovered: None, last_result: Some("OK 0.1.2".into()), ready: None, urgent: false });
            frame(app, 1120, 800);
            assert!(has_text(app, "Updated to 0.1.2"));
            app.apply_update_startup(spawn::UpdateStartup { recovered: None, last_result: Some("REFUSED UPDATE_SWITCH_FAILED: child text must not be shown".into()), ready: None, urgent: false });
            frame(app, 1120, 800);
            assert!(has_text(app, "Update not installed") && !texts(app).iter().any(|t| t.contains("child text")));
            app.update_failed = None;
            app.update_done = None;
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }

    /// Item 12: light-delta wording/scene numbers are consistent (1-based), the
    /// Summary light-delta line stays neutral, and copied text omits "Warnings: none".
    #[test]
    fn summary_metrics_keep_light_delta_neutral_and_copy_omits_warnings_none() {
        use mbench_score::metrics::LightDelta;
        let mut r = valid_report(43.6);
        r.scenes[0].warnings = vec!["NIGHT_BLIND".into(), "LIGHT_DELTA_LOW".into()];
        r.light_deltas = vec![LightDelta { pair: "abcd1234".into(), night_scene: 1, day_scene: 0, night_mean_luma: 18.0, day_mean_luma: 42.3, mean_luma_ratio: 0.426, bright_pixel_delta: -0.0123 }];
        let lines = App::summary_metric_lines(&r);
        let delta = lines.iter().find(|l| l.text.contains("Day/night pair")).expect("light delta line");
        assert!(!delta.warn, "light delta stays neutral in Summary");
        assert!(delta.text.contains("night scene 2") && delta.text.contains("day scene 1"), "{}", delta.text);
        let warn_line = lines.iter().find(|l| l.text.contains("NIGHT_BLIND")).expect("warning line");
        assert!(warn_line.warn);
        // Copied text: scenes with metrics but no warnings omit the "Warnings: none" noise line.
        let mut r2 = valid_report(43.6);
        for s in &mut r2.scenes {
            s.p50_ms = Some(12.0);
            s.warnings.clear();
        }
        let text = r2.summary_text("Quick check");
        assert!(!text.contains("Warnings: none"), "{text}");
    }

    /// g5 integration: a real runs folder with a missing record folder and a
    /// valid record over the old 4 KiB cap lists the run and shows the notice.
    #[test]
    fn history_lists_a_large_record_and_warns_about_a_missing_one() {
        use mbench_score::metrics::MotionMeta;
        use mbench_score::record::{PackRunRecord, SceneMeta};
        let t = mbench_testkit::temp();
        let motion = MotionMeta { yaw_span_deg: 120.0, angular_rate_mean_deg_s: 10.0, angular_rate_max_deg_s: 30.0, translation_mean_mps: 2.0, translation_max_mps: 5.0, fov_min_deg: 70.0, fov_max_deg: 100.0, path_s: 30.0, window_s: 30 };
        let scenes: Vec<SceneMeta> = (0..40u32).map(|i| SceneMeta { scene: i, time_min: Some(720), population: None, pair: None, motion: Some(motion.clone()) }).collect();
        let big = PackRunRecord::new("v02", &"a".repeat(64), 5_000, Some(0)).with_scene_meta(scenes);
        let json = big.to_json();
        assert!(json.len() > 4096);
        mbench_testkit::put(t.path(), "2026-12-15/director-5000/pack-run.json", json.as_bytes());
        mbench_testkit::put(t.path(), "2026-12-15/director-4000/display.json", "{}");
        let (entries, skipped) = crate::history::list_entries_report(t.path());
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].launch_ms, 5_000);
        assert_eq!(skipped, 1);
        with_app(|app| {
            app.entries = entries;
            app.hist_skipped = skipped;
            app.dest = Dest::Results;
            app.results_tab = ResultsTab::History;
            frame(app, 1120, 1000);
            let all = texts(app).join("\n");
            assert!(all.contains("1 run folder could not be read"), "{all}");
            assert!(hit_named(app, "hist-skipped-open").is_some());
            assert!(has_text_exact(app, "Extended benchmark"), "{all}");
            assert!(!all.contains("No finished runs yet"), "{all}");
            assert!(violations(app).is_empty(), "{:?}", violations(app));
        });
    }


    // ------------------------------------------------------------ result upload

    /// A real fixture run folder (the share file can be exported from it) in `tmp`.
    fn upload_fixture_run(tmp: &std::path::Path) -> PathBuf {
        use mbench_testkit as tk;
        fn copy_into(src: &std::path::Path, rel_parent: &str, root: &std::path::Path) {
            for e in std::fs::read_dir(src).unwrap().flatten() {
                let p = e.path();
                let rel = format!("{rel_parent}/{}", e.file_name().to_string_lossy());
                if p.is_dir() {
                    tk::mkdir(root, &rel);
                    copy_into(&p, &rel, root);
                } else {
                    let dst = tk::put(root, &rel, b"");
                    tk::copy(&p, &dst);
                }
            }
        }
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../mbench-score/tests/fixtures/director-1797090671112");
        tk::mkdir(tmp, "run");
        copy_into(&src, "run", tmp);
        let run = tmp.join("run");
        // The fixture does not score, so its share file is written here and the export reuses it.
        let card = mbench_score::build_card(&[mbench_score::load::load_run(&run, None)], None);
        let doc = mbench_score::share::to_json(&mbench_score::share::from_card(&card, &mbench_score::share::new_submission_id()));
        tk::put(&run, "result.lbshare", doc.as_bytes());
        run
    }

    /// The share window open on a result whose folder can be exported, with
    /// the helper file beside the tool and `script` as the stand-in helper.
    fn upload_ready(app: &mut App, run: &std::path::Path, script: &str) {
        let tool = app.host.mbench_exe.clone().unwrap();
        mbench_testkit::put(tool.parent().unwrap(), "mbench-fetch.exe", b"MZ");
        app.upload_off_override = Some(false);
        app.upload_seam = Some(spawn::tests::stand_in(script));
        app.shown = Some(shown_of("Quick check", "2026-12-15 10:33", valid_report(43.6), Some(run.to_path_buf())));
        app.dest = Dest::Results;
        app.results_tab = ResultsTab::Summary;
        app.act(Act::OpenShare);
        frame(app, 1120, 800);
    }

    fn upload_wait(app: &mut App) {
        let run = app.upload_run.as_ref().expect("an upload helper was started");
        let _ = spawn::tests::wait_upload(run);
        app.collect();
        frame(app, 1120, 800);
    }

    /// Every hit of the share window lies inside the window, and the layout
    /// audit is clean, at every audit size.
    fn upload_audit(app: &mut App, label: &str, need: &[&str]) {
        for (w, h) in [(1120, 800), (980, 680), (1440, 900)] {
            app.ui_state.borrow_mut().audit = true;
            frame(app, w, h);
            let v = violations(app);
            assert!(v.is_empty(), "{label} at {w}x{h}: {v:#?}");
            for id in need {
                let r = hit_named(app, id).unwrap_or_else(|| panic!("{label}: no {id} at {w}x{h}"));
                assert!(r.x >= 0 && r.y >= 0 && r.right() <= w && r.bottom() <= h, "{label}: {id} {r:?} outside {w}x{h}");
            }
            for hit in app.last_frame.borrow().hits.iter() {
                let r = hit.rect;
                assert!(r.x >= 0 && r.y >= 0 && r.right() <= w && r.bottom() <= h, "{label}: a hit {r:?} outside {w}x{h}");
            }
        }
        frame(app, 1120, 800);
    }

    #[test]
    fn upload_needs_the_consent_click_then_runs_the_helper_with_the_documented_command_line() {
        let tmp = mbench_testkit::temp();
        let run = upload_fixture_run(tmp.path());
        with_app(|app| {
            let url = "https://medusabench.com/r/abcdefghijklmnopqrstuvwxyz";
            upload_ready(app, &run, &format!("echo CODE abcd2345 600& echo APPROVED& echo RESULT 1 new {url}& echo OK: 1 result is shared on medusabench.com.& exit /b 0"));
            assert!(has_text_exact(app, "Upload to medusabench.com"));
            upload_audit(app, "idle", &["share-upload", "share-export", "share-copy", "share-close"]);
            // No consent shown: the Upload act starts nothing.
            app.act(Act::UploadConfirm);
            assert!(app.upload_run.is_none() && app.upload_argv_seen.is_empty(), "started without consent");
            assert_eq!(app.upload_stage, UploadStage::Idle);
            // The button only shows the consent; still nothing runs.
            assert!(tap_named(app, "share-upload", 1120, 800));
            assert_eq!(app.upload_stage, UploadStage::Consent);
            assert!(app.upload_run.is_none() && app.upload_argv_seen.is_empty());
            frame(app, 1120, 800);
            let all = texts(app).join("\n");
            assert!(all.contains(&crate::upload::consent_sent_line(&["Flights".into()])), "{all}");
            for line in crate::upload::CONSENT_LINES {
                assert!(all.contains(line), "{all}");
            }
            upload_audit(app, "consent", &["upload-confirm", "upload-cancel"]);
            // Cancel leaves the consent without starting anything; closing and
            // opening the window asks again.
            assert!(tap_named(app, "upload-cancel", 1120, 800));
            assert_eq!(app.upload_stage, UploadStage::Idle);
            app.act(Act::UploadBegin);
            app.act(Act::CloseShare);
            app.act(Act::OpenShare);
            assert_eq!(app.upload_stage, UploadStage::Idle, "consent is per window session");
            app.act(Act::UploadConfirm);
            assert!(app.upload_run.is_none());
            // Consent, then Upload: the share file is saved and the helper starts.
            assert!(tap_named(app, "share-upload", 1120, 800));
            assert!(tap_named(app, "upload-confirm", 1120, 800));
            assert_eq!(app.share_path.as_deref(), Some(run.join("result.lbshare").as_path()), "the share file is saved first");
            assert_eq!(app.upload_argv_seen, vec![std::ffi::OsString::from("upload"), "--file".into(), run.join("result.lbshare").into_os_string()]);
            upload_wait(app);
            assert_eq!(app.upload_view.end, Some(crate::upload::End::Ok));
            let all = texts(app).join("\n");
            assert!(all.contains("Uploaded. The result is public on medusabench.com.") && all.contains(url), "{all}");
            assert!(!all.contains("1 result is shared"), "helper text is not shown: {all}");
            upload_audit(app, "uploaded", &["upload-open-result", "upload-copy-link"]);
            app.act(Act::UploadOpenResult);
            assert!(app.upload_note.is_empty(), "{}", app.upload_note);
        });
    }

    #[test]
    fn upload_shows_existing_results_each_refusal_and_broken_output_plainly() {
        use crate::upload::{progress_of, refusal_text, REFUSAL_CODES};
        let tmp = mbench_testkit::temp();
        let run = upload_fixture_run(tmp.path());
        with_app(|app| {
            let url = "https://medusabench.com/r/abcdefghijklmnopqrstuvwxyz";
            // Existing result through the stand-in helper.
            upload_ready(app, &run, &format!("echo CODE abcd2345 600& echo APPROVED& echo RESULT 1 existing {url}& echo OK: 1 result is shared on medusabench.com.& exit /b 0"));
            app.act(Act::UploadBegin);
            app.act(Act::UploadConfirm);
            upload_wait(app);
            assert!(has_text_exact(app, "Already on the website"), "{:?}", texts(app));
            assert!(has_text_exact(app, url));
            upload_audit(app, "existing", &["upload-open-result", "upload-copy-link"]);
            // Malformed and oversized output through the stand-in helper.
            for (script, text) in [("echo something else& exit /b 0", crate::upload::BROKEN_TEXT), (&*format!("echo {}& exit /b 0", "x".repeat(700)), crate::upload::BROKEN_LONG_TEXT)] {
                upload_ready(app, &run, script);
                app.act(Act::UploadBegin);
                app.act(Act::UploadConfirm);
                upload_wait(app);
                assert!(has_text_exact(app, text), "{script}: {:?}", texts(app));
                assert!(!has_text(app, "something else"));
                upload_audit(app, "broken", &["upload-again"]);
            }
            // Every refusal code: one plain sentence; a published link stays.
            app.upload_run = None;
            app.upload_stage = UploadStage::Active;
            for c in REFUSAL_CODES.iter().chain(["SOMETHING_NEW"].iter()) {
                for with_link in [false, true] {
                    let refused = format!("REFUSED {c}: the helper's own words.");
                    let r1 = format!("RESULT 1 new {url}");
                    let lines: Vec<&str> = if with_link { vec!["CODE abcd2345 600", "APPROVED", &r1, &refused] } else { vec!["CODE abcd2345 600", &refused] };
                    app.upload_view = progress_of(&lines, Some(3));
                    frame(app, 1120, 800);
                    assert!(has_text_exact(app, refusal_text(c)), "{c}: {:?}", texts(app));
                    assert!(!has_text(app, "the helper's own words"), "{c}");
                    assert_eq!(has_text_exact(app, url), with_link, "{c}: the published link stays");
                    upload_audit(app, c, if with_link { &["upload-open-result", "upload-copy-link"] } else { &["upload-again"] });
                }
            }
        });
    }

    /// 0.1.5 fault: part 2 of 3 refused showed a green "Uploading 1 benchmark (3 parts): 1 of 3
    /// parts sent." after the helper had stopped, a refusal sentence with no reason and no button
    /// to go on. Now: the partial state in the warning colour, the reason for that part, and
    /// "Upload the rest", which asks for consent again.
    #[test]
    fn a_partly_uploaded_benchmark_says_what_is_missing_why_and_offers_the_rest() {
        use crate::upload::{published_head, refusal_text, Finish, Progress, UPLOAD_REST_NOTE};
        let tmp = mbench_testkit::temp();
        let run = upload_fixture_run(tmp.path());
        let fixture = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/helper-upload-conflict.txt")).unwrap();
        let block: Vec<&str> = fixture.lines().skip_while(|l| *l != "reason setup").skip(1).take_while(|l| *l != "end").collect();
        assert_eq!(block.len(), 4, "{block:?}");
        with_app(|app| {
            upload_ready(app, &run, "exit /b 0");
            app.upload_run = None;
            app.upload_stage = UploadStage::Active;
            let mut p = Progress::expecting(3);
            for l in &block {
                p.feed(l.as_bytes());
            }
            p.reader_done = true;
            p.finish(Finish::Exited, Some(3));
            app.upload_view = p;
            frame(app, 1120, 800);
            let all = texts(app).join("\n");
            assert!(has_text_exact(app, &published_head(&app.upload_view.clone())), "{all}");
            assert!(all.contains("1 of 3 parts is on medusabench.com. Parts 2 and 3 were not sent"), "{all}");
            assert!(has_text_exact(app, &format!("Part 2: {}", refusal_text("UPLOAD_CONFLICT_SETUP"))), "{all}");
            assert!(has_text_exact(app, UPLOAD_REST_NOTE), "{all}");
            assert!(!all.contains("Uploading") && !all.contains("could not add this part"), "{all}");
            upload_audit(app, "partial", &["upload-rest", "upload-open-result", "upload-copy-link"]);
            assert!(hit_named(app, "upload-again").is_none(), "one way on: Upload the rest");
            assert!(tap_named(app, "upload-rest", 1120, 800));
            assert_eq!(app.upload_stage, UploadStage::Consent, "the rest goes through the consent again");
        });
    }

    #[test]
    fn upload_code_screen_opens_only_the_approval_address_and_cancel_ends_the_helper() {
        let tmp = mbench_testkit::temp();
        let run = upload_fixture_run(tmp.path());
        with_app(|app| {
            upload_ready(app, &run, "echo CODE abcd2345 600& %SystemRoot%\\System32\\ping.exe -n 60 127.0.0.1 >nul");
            app.act(Act::UploadBegin);
            app.act(Act::UploadConfirm);
            let t = Instant::now();
            while app.upload_view.code.is_none() {
                assert!(t.elapsed() < Duration::from_secs(20));
                std::thread::sleep(Duration::from_millis(20));
                app.collect();
            }
            frame(app, 1120, 800);
            let all = texts(app).join("\n");
            assert!(has_text_exact(app, "abcd2345"), "{all}");
            assert!(all.contains("Time left: 10:00") || all.contains("Time left: 9:5"), "{all}");
            assert!(all.contains("https://medusabench.com/device?code=abcd2345"), "{all}");
            upload_audit(app, "code", &["upload-approve", "upload-cancel"]);
            assert!(hit_named(app, "share-upload").is_none(), "no second upload while one runs");
            assert!(tap_named(app, "upload-approve", 1120, 800));
            assert!(app.upload_note.is_empty(), "{}", app.upload_note);
            // A tampered code is never opened.
            app.upload_view.code = Some(("evil.com".into(), 600));
            app.act(Act::UploadApprove);
            assert!(!app.upload_note.is_empty());
            let pid = app.upload_run.as_ref().unwrap().pid;
            // Closing the window keeps the running upload; reopening shows it.
            app.act(Act::CloseShare);
            app.act(Act::OpenShare);
            assert_eq!(app.upload_stage, UploadStage::Active);
            assert!(tap_named(app, "upload-cancel", 1120, 800));
            upload_wait(app);
            assert_eq!(app.upload_view.end, Some(crate::upload::End::Cancelled));
            assert!(has_text_exact(app, "Upload cancelled. The online helper was stopped."), "{:?}", texts(app));
            let gone = Instant::now();
            while spawn::tests::alive_pid(pid) && gone.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(20));
            }
            assert!(!spawn::tests::alive_pid(pid), "cancel ends the helper");
            upload_audit(app, "cancelled", &["upload-again"]);
            // Approved, uploading.
            app.upload_run = None;
            app.upload_view = crate::upload::progress_of(&["CODE abcd2345 600", "APPROVED"], None);
            frame(app, 1120, 800);
            assert!(has_text_exact(app, super::views_results::UPLOADING_TEXT));
            assert!(hit_named(app, "upload-cancel").is_none(), "no Cancel once approved");
            upload_audit(app, "approved", &[]);
        });
    }

    #[test]
    fn upload_after_approval_is_never_ended_by_cancel_close_or_timeout() {
        let tmp = mbench_testkit::temp();
        let run = upload_fixture_run(tmp.path());
        with_app(|app| {
            let url = "https://medusabench.com/r/abcdefghijklmnopqrstuvwxyz";
            upload_ready(app, &run, &format!("echo CODE abcd2345 600& echo APPROVED& %SystemRoot%\\System32\\ping.exe -n 4 127.0.0.1 >nul& echo RESULT 1 new {url}& echo OK: 1 result is shared on medusabench.com.& exit /b 0"));
            app.act(Act::UploadBegin);
            app.act(Act::UploadConfirm);
            let t = Instant::now();
            while !app.upload_view.approved {
                assert!(t.elapsed() < Duration::from_secs(20));
                std::thread::sleep(Duration::from_millis(20));
                app.collect();
            }
            frame(app, 1120, 800);
            assert!(has_text_exact(app, super::views_results::UPLOADING_TEXT), "{:?}", texts(app));
            assert!(hit_named(app, "upload-cancel").is_none(), "no Cancel once approved");
            upload_audit(app, "sending", &[]);
            // Cancel, closing the share window and a close of the launcher leave it running.
            app.act(Act::UploadCancel);
            app.act(Act::CloseShare);
            assert!(app.upload_sending());
            let pid = app.upload_run.as_ref().unwrap().pid;
            assert!(spawn::tests::alive_pid(pid));
            let now = Instant::now();
            app.upload_exit_at = Some(now + spawn::UPLOAD_EXIT_WAIT);
            assert!(!app.upload_exit_due(now), "the launcher waits while the upload sends");
            assert!(app.upload_exit_due(now + spawn::UPLOAD_EXIT_WAIT), "the wait is bounded");
            app.act(Act::OpenShare);
            upload_wait(app);
            assert_eq!(app.upload_view.end, Some(crate::upload::End::Ok), "the helper finished by itself");
            assert!(has_text_exact(app, url));
            assert!(app.upload_exit_due(Instant::now()), "exit once it has ended");
            app.upload_exit_at = None;
            // Past the bound while approved: plain words, nothing ended.
            app.upload_run = None;
            let mut p = crate::upload::progress_of(&["CODE abcd2345 600", "APPROVED"], None);
            p.overdue = true;
            app.upload_view = p;
            frame(app, 1120, 800);
            assert!(has_text_exact(app, super::views_results::OVERDUE_TEXT), "{:?}", texts(app));
            upload_audit(app, "overdue", &[]);
        });
    }

    /// 0.1.2: a one-launch run of three parts. Upload sends every part (one
    /// `--file` per part, in order); a part that cannot be uploaded disables the
    /// button with a plain reason naming the part before any click.
    #[test]
    fn upload_covers_every_part_and_a_part_that_cannot_go_blocks_it_before_the_click() {
        let tmp = mbench_testkit::temp();
        let runs: Vec<PathBuf> = (1..=3)
            .map(|i| {
                upload_fixture_run(&mbench_testkit::mkdir(tmp.path(), &format!("p{i}")))
            })
            .collect();
        let parts = |third: Report| -> Vec<Shown> {
            let mut drive = valid_report(40.0);
            drive.pack_id = "v02-drive".into();
            vec![
                shown_of("Standard", "2026-12-19 14:31", valid_report(45.0), Some(runs[0].clone())),
                shown_of("Standard", "2026-12-19 14:31", drive, Some(runs[1].clone())),
                shown_of("Standard", "2026-12-19 14:31", third, Some(runs[2].clone())),
            ]
        };
        let mut fx = valid_report(50.0);
        fx.pack_id = "v02-fx-close".into();
        let url = |c: char| format!("https://medusabench.com/r/{}", c.to_string().repeat(26));
        with_app(|app| {
            // 0.1.4: the helper prints one RESULT line per file (three here); the window shows one result.
            upload_ready(app, &runs[0], &format!("echo CODE abcd2345 600& echo APPROVED& echo RESULT 1 new {}& echo RESULT 2 new {}& echo RESULT 3 existing {}& echo OK: 3 results are shared on medusabench.com.& exit /b 0", url('a'), url('b'), url('c')));
            app.results = parts(fx.clone());
            app.sel_part = 0;
            app.shown = Some(app.results[0].clone());
            frame(app, 1120, 800);
            assert!(texts(app).join("\n").contains("Upload sends this benchmark as one result, with all 3 parts."), "{:?}", texts(app));
            assert!(tap_named(app, "share-upload", 1120, 800));
            // 0.1.3: the consent states what the upload sends, from the same list.
            frame(app, 1120, 800);
            let all = texts(app).join("\n");
            assert!(all.contains("Upload this benchmark (3 parts) to medusabench.com?"), "{all}");
            assert!(all.contains("What is sent: 1 benchmark with 3 parts (Flights, Driving, Explosions), one file per part"), "{all}");
            assert!(!all.contains("this result file only") && !all.contains("3 result files"), "{all}");
            assert!(tap_named(app, "upload-confirm", 1120, 800));
            let want: Vec<std::ffi::OsString> = std::iter::once("upload".into()).chain(runs.iter().flat_map(|r| [std::ffi::OsString::from("--file"), r.join("result.lbshare").into_os_string()])).collect();
            assert_eq!(app.upload_argv_seen, want, "every part, in order");
            upload_wait(app);
            // 0.1.4 fault: the second RESULT line used to break the upload. Now: one benchmark,
            // one link (the first part's), the other parts' links kept out of the view.
            assert_eq!(app.upload_view.end, Some(crate::upload::End::Ok), "{:?}", app.upload_view);
            let all = texts(app).join("\n");
            assert!(all.contains("Uploaded: 1 benchmark (3 parts). It is public on medusabench.com."), "{all}");
            assert!(all.contains(&url('a')) && !all.contains(&url('b')) && !all.contains(&url('c')), "{all}");
            assert!(!all.contains(crate::upload::BROKEN_TEXT), "{all}");
            upload_audit(app, "uploaded benchmark", &["upload-open-result", "upload-copy-link"]);
        });
        // The third part lost a scored scene: Upload is shown disabled with the reason.
        let mut bad = fx.clone();
        bad.verdict = mbench_score::Verdict { valid: false, partial: true, codes: vec!["COUNTER_DISAGREE".into()], why: Some(mbench_score::NotValid::Partial(vec![2])) };
        with_app(|app| {
            upload_ready(app, &runs[0], "echo CODE abcd2345 600& exit /b 0");
            app.results = parts(bad.clone());
            app.shown = Some(app.results[0].clone());
            frame(app, 1120, 800);
            let all = texts(app).join("\n");
            assert!(all.contains("The Explosions part cannot be uploaded: scene 3 was not measured. Run the test again to get a result you can upload."), "{all}");
            assert!(!tap_named(app, "share-upload", 1120, 800), "the button is disabled");
            app.upload_stage = UploadStage::Consent;
            app.act(Act::UploadConfirm);
            assert!(app.upload_run.is_none() && app.upload_argv_seen.is_empty(), "nothing started");
            assert!(matches!(&app.upload_view.end, Some(crate::upload::End::NotStarted(t)) if t.contains("The Explosions part cannot be uploaded")), "{:?}", app.upload_view.end);
            upload_audit(app, "blocked", &["share-export", "share-close"]);
        });
    }

    /// 0.1.2: Save share file / Save picture go through the "Save as" dialog
    /// (a seam here: no real dialog): the copy goes where the user chose, the
    /// full path is shown with Open folder, Cancel changes nothing, nothing is
    /// saved while a benchmark runs, and the run folder's own file stays.
    #[test]
    fn saves_go_where_the_user_chose_and_cancel_or_a_running_benchmark_change_nothing() {
        let tmp = mbench_testkit::temp();
        let run = upload_fixture_run(tmp.path());
        let out = mbench_testkit::mkdir(tmp.path(), "Downloads");
        with_app(|app| {
            upload_ready(app, &run, "exit /b 0");
            // Cancel: nothing written, no path, no message.
            app.save_seam = Some(None);
            app.act(Act::ShareExport);
            assert!(app.saved_path.is_none() && app.share_msg.is_empty() && std::fs::read_dir(&out).unwrap().next().is_none());
            // A chosen file: a copy of the run's share file, full path shown with the follow-up buttons.
            let chosen = out.join("MedusaBench-2026-12-15-1033-Quick-check.lbshare");
            app.save_seam = Some(Some(chosen.clone()));
            app.act(Act::ShareExport);
            assert_eq!(std::fs::read(&chosen).unwrap(), std::fs::read(run.join("result.lbshare")).unwrap());
            assert_eq!(app.saved_path.as_deref(), Some(chosen.as_path()));
            frame(app, 1120, 800);
            let all = texts(app).join("\n");
            assert!(all.contains(&chosen.display().to_string()), "{all}");
            for id in ["share-copy-path", "share-open-folder", "share-open-upload"] {
                assert!(hit_named(app, id).is_some(), "{id}");
            }
            upload_audit(app, "saved", &["share-open-folder", "share-picture"]);
            // The picture: a PNG where the user chose.
            let pic = out.join("MedusaBench-2026-12-15-1033-Quick-check.png");
            app.save_seam = Some(Some(pic.clone()));
            app.act(Act::SharePicture);
            assert!(std::fs::read(&pic).unwrap().starts_with(b"\x89PNG"), "a PNG file");
            assert_eq!(app.saved_path.as_deref(), Some(pic.as_path()));
            // 0.1.3: Cancel after a save keeps the earlier file, labelled as the earlier save.
            app.save_seam = Some(None);
            app.act(Act::SharePicture);
            assert_eq!(app.saved_path.as_deref(), Some(pic.as_path()));
            assert_eq!(app.share_msg, SAVE_CANCELLED_TEXT);
            frame(app, 1120, 800);
            let all = texts(app).join("\n");
            assert!(all.contains(&format!("Saved earlier: {}", pic.display())), "{all}");
            assert!(all.contains("Save cancelled. Nothing new was saved."), "{all}");
            // The next save drops the label again.
            app.save_seam = Some(Some(pic.clone()));
            app.act(Act::SharePicture);
            frame(app, 1120, 800);
            let all = texts(app).join("\n");
            assert!(!all.contains("Saved earlier") && !all.contains("Save cancelled"), "{all}");
            // Never while a benchmark runs.
            let again = out.join("again.lbshare");
            app.save_seam = Some(Some(again.clone()));
            app.chain_wait = Some(Instant::now());
            app.act(Act::ShareExport);
            assert!(!again.exists() && app.share_msg.contains("once the benchmark has finished"), "{}", app.share_msg);
            app.chain_wait = None;
            assert!(run.join("result.lbshare").is_file(), "the run folder keeps its own file for the upload helper");
        });
    }

    #[test]
    fn upload_is_off_with_the_environment_switch_and_needs_the_helper() {
        let tmp = mbench_testkit::temp();
        let run = upload_fixture_run(tmp.path());
        with_app(|app| {
            upload_ready(app, &run, "echo REFUSED UPLOAD_DISABLED: x.& exit /b 3");
            app.upload_off_override = Some(true);
            frame(app, 1120, 800);
            assert!(hit_named(app, "share-upload").is_none());
            assert!(has_text_exact(app, crate::upload::OPTED_OUT_TEXT), "{:?}", texts(app));
            upload_audit(app, "opted out", &["share-export", "share-copy", "share-close"]);
            app.act(Act::UploadBegin);
            assert_eq!(app.upload_stage, UploadStage::Idle);
            app.upload_stage = UploadStage::Consent;
            app.act(Act::UploadConfirm);
            assert!(app.upload_run.is_none() && app.upload_argv_seen.is_empty(), "no helper with uploads off");
            // Uploads on, but no helper beside the tool: nothing starts.
            app.upload_off_override = Some(false);
            app.host.mbench_exe = Some(mbench_testkit::put(tmp.path(), "bare/mbench.exe", b"MZ"));
            app.upload_reset();
            app.act(Act::UploadBegin);
            app.act(Act::UploadConfirm);
            assert!(app.upload_run.is_none() && app.upload_argv_seen.is_empty());
            assert_eq!(app.upload_view.end, Some(crate::upload::End::NotStarted(spawn::UPLOAD_NO_HELPER.into())));
            frame(app, 1120, 800);
            assert!(has_text_exact(app, spawn::UPLOAD_NO_HELPER));
            upload_audit(app, "no helper", &["upload-again"]);
        });
    }
    // ---- 0.1.6: uploads shown in the launcher, and removing one

    const SITE_ID: &str = "abcdefghijklmnopqrstuvwxyz";
    const SITE_ID2: &str = "zyxwvutsrqponmlkjihgfedcba";

    fn site_url(id: &str) -> String {
        format!("https://medusabench.com/r/{id}")
    }

    fn wait_remove(app: &mut App) {
        let run = app.takedown_run.as_ref().expect("a delete helper was started");
        let t = Instant::now();
        while !run.snapshot().done {
            assert!(t.elapsed() < Duration::from_secs(30), "delete stand-in did not finish");
            std::thread::sleep(Duration::from_millis(20));
        }
        app.collect();
        frame(app, 1120, 800);
    }

    /// The Results page on `run`, with the helper file beside the tool and `script` as the
    /// stand-in delete helper.
    fn takedown_ready(app: &mut App, run: &std::path::Path, script: &str) {
        let tool = app.host.mbench_exe.clone().unwrap();
        mbench_testkit::put(tool.parent().unwrap(), "mbench-fetch.exe", b"MZ");
        app.takedown_seam = Some(spawn::tests::stand_in(script));
        app.upload_off_override = Some(false);
        app.shown = Some(shown_of("Quick check", "2026-12-15 10:33", valid_report(43.6), Some(run.to_path_buf())));
        app.dest = Dest::Results;
        app.results_tab = ResultsTab::Summary;
        app.takedown_reset();
        app.takedown_argv_seen.clear();
        frame(app, 1120, 800);
    }

    #[test]
    fn an_upload_records_each_part_link_and_the_result_shows_it_on_the_site() {
        let tmp = mbench_testkit::temp();
        let run = upload_fixture_run(tmp.path());
        with_app(|app| {
            upload_ready(app, &run, &format!("echo CODE abcd2345 600& echo APPROVED& echo RESULT 1 new {}& echo OK: 1 result is shared on medusabench.com.& exit /b 0", site_url(SITE_ID)));
            assert!(!app.online().any(), "nothing is on the site before the upload");
            assert!(tap_named(app, "share-upload", 1120, 800));
            assert!(tap_named(app, "upload-confirm", 1120, 800));
            upload_wait(app);
            // The launcher wrote the part's link (id and address only) after the RESULT line.
            assert_eq!(crate::online::read_link(&run).map(|l| l.url), Some(site_url(SITE_ID)));
            let text = std::fs::read_to_string(run.join(crate::online::LINK_FILE)).unwrap();
            assert!(!text.to_ascii_lowercase().contains("token") && !text.contains("delete"), "{text}");
            app.act(Act::CloseShare);
            frame(app, 1120, 800);
            assert!(has_text_exact(app, crate::online::ON_SITE_TEXT), "{:?}", texts(app));
            for (w, h) in [(1120, 800), (980, 680)] {
                frame(app, w, h);
                assert!(violations(app).is_empty(), "{w}x{h}: {:#?}", violations(app));
                assert!(hit_named(app, "online-open").is_some() && hit_named(app, "online-remove").is_some());
                assert!(hit_named(app, "online-upload-rest").is_none(), "every part is up");
            }
            app.act(Act::OnlineOpen);
            assert!(app.result_note.is_empty(), "{}", app.result_note);
            // An existing result (already on the site) is recorded the same way.
            assert!(crate::online::takedown_link(&run));
            app.online_changed(std::slice::from_ref(&run));
            assert!(!app.online().any());
        });
    }

    #[test]
    fn a_benchmark_with_some_parts_up_is_incomplete_with_upload_the_rest() {
        let tmp = mbench_testkit::temp();
        let dirs: Vec<PathBuf> = (1..=3).map(|i| mbench_testkit::mkdir(tmp.path(), &format!("director-1-p{i}"))).collect();
        assert!(crate::online::write_link(&dirs[0], &crate::online::Link::from_url(&site_url(SITE_ID)).unwrap()));
        with_app(|app| {
            app.upload_off_override = Some(false);
            app.results = dirs.iter().map(|d| shown_of("Standard benchmark", "2026-12-15 10:33", valid_report(43.6), Some(d.clone()))).collect();
            app.shown = app.results.first().cloned();
            app.dest = Dest::Results;
            app.results_tab = ResultsTab::Summary;
            frame(app, 1120, 800);
            assert!(has_text_exact(app, "Incomplete on medusabench.com: 1 of 3 parts"), "{:?}", texts(app));
            assert!(tap_named(app, "online-upload-rest", 1120, 800));
            assert!(app.share_open && app.upload_stage == UploadStage::Consent, "Upload the rest opens the consent; nothing runs");
            assert!(app.upload_run.is_none() && app.upload_argv_seen.is_empty());
            // History: one entry for the benchmark, its Website cell opens the result.
            let mut e = hentry("2026-12-15 10:33", "Standard benchmark", "v02+v02-drive+v02-explosions", tmp.path().to_path_buf(), HistoryStatus::Valid, Some(70.0), Some(43.6), Some(34.0));
            e.chained = true;
            e.parts = dirs.iter().map(|d| hpart(d.clone(), "v02", "Flights", Some(70.0), Some(43.6), Some(34.0), HistoryStatus::Valid)).collect();
            e.online = crate::online::Online::of_dirs(&dirs);
            let mut single = hentry("2026-12-14 09:00", "Quick check", "v02", dirs[0].clone(), HistoryStatus::Valid, Some(70.0), Some(43.6), Some(34.0));
            single.online = crate::online::Online::of_dirs(&dirs[..1]);
            app.entries = vec![e, single];
            app.act(Act::CloseShare);
            app.upload_reset();
            app.results_tab = ResultsTab::History;
            for (w, h) in [(1120, 800), (980, 680), (1440, 900)] {
                frame(app, w, h);
                assert!(violations(app).is_empty(), "{w}x{h}: {:#?}", violations(app));
                assert!(has_text_exact(app, "Incomplete") && has_text_exact(app, "On site"), "{:?}", texts(app));
                // The runtime shows in full under the settings.
                assert!(has_text_exact(app, "larp v1.3.1-amd-rc.3") && has_text_exact(app, "Series X, 1440p, Balanced"), "{:?}", texts(app));
            }
            frame(app, 1120, 800);
            assert!(tap_named(app, "hist-site-1", 1120, 800));
            assert!(app.result_note.is_empty() && app.results_tab == ResultsTab::History, "complete: opens the page");
            assert!(tap_named(app, "hist-site-0", 1120, 800));
            assert_eq!((app.dest, app.results_tab), (Dest::Results, ResultsTab::Summary), "incomplete: opens the result");
        });
    }

    #[test]
    fn takedown_asks_in_the_window_first_and_nothing_runs_before_remove() {
        let tmp = mbench_testkit::temp();
        let run = mbench_testkit::mkdir(tmp.path(), "director-1");
        assert!(crate::online::write_link(&run, &crate::online::Link::from_url(&site_url(SITE_ID)).unwrap()));
        with_app(|app| {
            takedown_ready(app, &run, &format!("echo DELETED {SITE_ID}& echo DONE& exit /b 0"));
            // No question asked: the Remove act starts nothing.
            app.act(Act::RemoveConfirm);
            assert!(app.takedown_run.is_none() && app.takedown_argv_seen.is_empty(), "started without the question");
            // The button only asks, in the window; still nothing runs. Keep leaves it.
            assert!(tap_named(app, "online-remove", 1120, 800));
            assert_eq!(app.takedown_stage, RemoveStage::Confirm);
            assert!(app.takedown_run.is_none() && app.takedown_argv_seen.is_empty());
            frame(app, 1120, 800);
            assert!(has_text_exact(app, crate::online::REMOVE_ASK), "{:?}", texts(app));
            for (w, h) in [(1120, 800), (980, 680)] {
                frame(app, w, h);
                assert!(violations(app).is_empty(), "{w}x{h}: {:#?}", violations(app));
                assert!(hit_named(app, "remove-confirm").is_some() && hit_named(app, "remove-keep").is_some());
            }
            frame(app, 1120, 800);
            assert!(tap_named(app, "remove-keep", 1120, 800));
            assert_eq!(app.takedown_stage, RemoveStage::Idle);
            assert!(app.takedown_run.is_none() && app.takedown_argv_seen.is_empty());
            assert!(crate::online::read_link(&run).is_some());
            // A question asked for another benchmark starts nothing for this one.
            assert!(tap_named(app, "online-remove", 1120, 800));
            app.takedown_dirs = vec![tmp.path().join("other")];
            app.act(Act::RemoveConfirm);
            assert!(app.takedown_run.is_none() && app.takedown_argv_seen.is_empty());
            // Ask, then Remove: the helper runs with the documented command line.
            frame(app, 1120, 800);
            assert!(tap_named(app, "online-remove", 1120, 800));
            assert!(tap_named(app, "remove-confirm", 1120, 800));
            assert_eq!(app.takedown_argv_seen, ["delete", "--id", SITE_ID].map(std::ffi::OsString::from).to_vec());
            wait_remove(app);
            assert!(crate::online::read_link(&run).is_none(), "the removed part's link is gone");
            assert!(has_text_exact(app, "Removed from medusabench.com."), "{:?}", texts(app));
            assert!(!has_text_exact(app, crate::online::ON_SITE_TEXT));
            assert!(violations(app).is_empty(), "{:#?}", violations(app));
        });
    }

    #[test]
    fn takedown_shows_each_outcome_plainly_and_keeps_the_link_unless_the_site_said_so() {
        let tmp = mbench_testkit::temp();
        let run = mbench_testkit::mkdir(tmp.path(), "director-1");
        let link = crate::online::Link::from_url(&site_url(SITE_ID)).unwrap();
        let cases: Vec<(String, &str, bool)> = vec![
            (format!("echo GONE {SITE_ID}& echo DONE& exit /b 0"), crate::online::GONE_TEXT, false),
            ("echo REFUSED DELETE_NETWORK: helper words.& exit /b 3".into(), "Could not reach medusabench.com. Check your internet connection and try again.", true),
            ("echo REFUSED DELETE_KEY_MISSING: helper words.& exit /b 3".into(), crate::online::takedown_refusal_text("DELETE_KEY_MISSING"), true),
            // Hostile or foreign lines change nothing: another benchmark's id, a path, a code it does not know.
            (format!("echo DELETED {SITE_ID2}& echo DELETED ..\\..\\x& echo GONE {}& echo DONE& exit /b 0", SITE_ID.to_uppercase()), "Nothing was removed.", true),
            ("echo REFUSED SOMETHING_ELSE: helper words.& exit /b 3".into(), crate::online::takedown_refusal_text("SOMETHING_ELSE"), true),
            // No last line.
            (format!("echo DELETED {SITE_ID}& exit /b 0"), "Part of it was removed, then the online helper stopped without finishing. Open its page to check.", false),
        ];
        with_app(|app| {
            for (script, want, link_stays) in &cases {
                assert!(crate::online::write_link(&run, &link));
                takedown_ready(app, &run, script);
                app.act(Act::RemoveAsk);
                app.act(Act::RemoveConfirm);
                wait_remove(app);
                assert!(has_text_exact(app, want), "{script}: {:?}", texts(app));
                assert!(!texts(app).join("\n").contains("helper words"), "{script}");
                assert_eq!(crate::online::read_link(&run).is_some(), *link_stays, "{script}");
                assert!(violations(app).is_empty(), "{script}: {:#?}", violations(app));
            }
            // Without the helper beside the tool nothing starts.
            assert!(crate::online::write_link(&run, &link));
            takedown_ready(app, &run, "exit /b 0");
            app.host.mbench_exe = Some(mbench_testkit::put(tmp.path(), "bare/mbench.exe", b"MZ"));
            app.act(Act::RemoveAsk);
            app.act(Act::RemoveConfirm);
            assert!(app.takedown_run.is_none() && app.takedown_argv_seen.is_empty());
            frame(app, 1120, 800);
            assert!(has_text_exact(app, spawn::REMOVE_NO_HELPER), "{:?}", texts(app));
            assert!(crate::online::read_link(&run).is_some());
        });
    }

    /// The colour of the online panel's text row `want` (`None` when it is not shown).
    fn online_colour(app: &App, want: &str) -> Option<u32> {
        app.online_panel().into_iter().find_map(|r| match r {
            super::views_results::Row::Text(t, _, c) if t == want => Some(c),
            _ => None,
        })
    }

    /// A stand-in delete helper that waits about 3 s before it answers.
    fn slow_delete(id: &str) -> String {
        format!("%SystemRoot%\\System32\\ping.exe -n 4 127.0.0.1 >nul& echo DELETED {id}& echo DONE& exit /b 0")
    }

    #[test]
    fn takedown_gone_is_a_warning_with_its_page_to_open() {
        let tmp = mbench_testkit::temp();
        let run = mbench_testkit::mkdir(tmp.path(), "director-1");
        let dirs: Vec<PathBuf> = (1..=2).map(|i| mbench_testkit::mkdir(tmp.path(), &format!("director-2-p{i}"))).collect();
        with_app(|app| {
            // Every part GONE: a warning, never a sure removal, with its page to open.
            assert!(crate::online::write_link(&run, &crate::online::Link::from_url(&site_url(SITE_ID)).unwrap()));
            takedown_ready(app, &run, &format!("echo GONE {SITE_ID}& echo DONE& exit /b 0"));
            app.act(Act::RemoveAsk);
            app.act(Act::RemoveConfirm);
            wait_remove(app);
            assert!(has_text_exact(app, crate::online::GONE_TEXT), "{:?}", texts(app));
            assert_eq!(online_colour(app, crate::online::GONE_TEXT), Some(th::WARN));
            assert!(crate::online::read_link(&run).is_none(), "the GONE part's link is dropped");
            assert_eq!(app.takedown_open_target(), Some(site_url(SITE_ID).as_str()));
            for (w, h) in [(1120, 800), (980, 680)] {
                frame(app, w, h);
                assert!(violations(app).is_empty(), "{w}x{h}: {:#?}", violations(app));
            }
            app.result_note = "x".into();
            assert!(tap_named(app, "remove-open-page", 1120, 800));
            assert!(app.result_note.is_empty(), "{}", app.result_note);
            // A target that is not a result page is never opened.
            app.takedown_gone_url = Some("https://example.invalid/".into());
            assert_eq!(app.takedown_open_target(), None);
            app.act(Act::RemoveOpenPage);
            assert_eq!(app.result_note, "Could not open the result page.");
            // DELETED and GONE: both said plainly, a warning, the GONE part's page to open.
            app.result_note.clear();
            for (d, id) in dirs.iter().zip([SITE_ID, SITE_ID2]) {
                assert!(crate::online::write_link(d, &crate::online::Link::from_url(&site_url(id)).unwrap()));
            }
            takedown_ready(app, &dirs[0], &format!("echo DELETED {SITE_ID}& echo GONE {SITE_ID2}& echo DONE& exit /b 0"));
            app.results = dirs.iter().map(|d| shown_of("Standard benchmark", "2026-12-15 10:33", valid_report(43.6), Some(d.clone()))).collect();
            app.act(Act::RemoveAsk);
            app.act(Act::RemoveConfirm);
            wait_remove(app);
            let mixed = "Removed 1 part. medusabench.com has no result for the key of 1 part: it was removed already, or the key does not match. Open its page to check.";
            assert!(has_text_exact(app, mixed), "{:?}", texts(app));
            assert_eq!(online_colour(app, mixed), Some(th::WARN));
            assert_eq!(app.takedown_open_target(), Some(site_url(SITE_ID2).as_str()));
            assert!(hit_named(app, "remove-open-page").is_some());
            assert!(dirs.iter().all(|d| crate::online::read_link(d).is_none()));
            // A sure removal keeps the OK colour and has no page to open.
            assert!(crate::online::write_link(&run, &crate::online::Link::from_url(&site_url(SITE_ID)).unwrap()));
            takedown_ready(app, &run, &format!("echo DELETED {SITE_ID}& echo DONE& exit /b 0"));
            app.results.clear();
            app.act(Act::RemoveAsk);
            app.act(Act::RemoveConfirm);
            wait_remove(app);
            assert_eq!(online_colour(app, "Removed from medusabench.com."), Some(th::OK));
            assert!(app.takedown_open_target().is_none() && hit_named(app, "remove-open-page").is_none());
        });
    }

    #[test]
    fn a_running_takedown_keeps_the_launcher_and_refuses_the_update_switch_like_a_sending_upload() {
        let tmp = mbench_testkit::temp();
        let run = mbench_testkit::mkdir(tmp.path(), "director-1");
        assert!(crate::online::write_link(&run, &crate::online::Link::from_url(&site_url(SITE_ID)).unwrap()));
        with_app(|app| {
            // Nothing running: a close is not held.
            let now = Instant::now();
            assert!(!app.helper_must_finish() && !app.close_keep(now) && !app.closing);
            takedown_ready(app, &run, &slow_delete(SITE_ID));
            app.act(Act::RemoveAsk);
            app.act(Act::RemoveConfirm);
            assert!(app.takedown_busy() && app.helper_must_finish());
            // The update switch is refused like during a sending upload.
            app.update_ready = Some("0.1.7".into());
            app.update_switch_seam = Some(Ok(()));
            app.act(Act::UpdateRestart);
            assert!(!app.update_restarting);
            assert_eq!(app.update_failed, Some(update_notice::failure("UPDATE_BUSY")));
            // A close hides the window and waits, bounded, as for a sending upload.
            let now = Instant::now();
            assert!(app.close_keep(now) && app.closing);
            assert_eq!(app.upload_exit_at, Some(now + spawn::UPLOAD_EXIT_WAIT));
            assert!(!app.upload_exit_due(now), "the launcher waits while the remove runs");
            assert!(app.upload_exit_due(now + spawn::UPLOAD_EXIT_WAIT), "the wait is bounded");
            wait_remove(app);
            assert!(app.upload_exit_due(Instant::now()), "exit once it has ended");
            assert!(crate::online::read_link(&run).is_none(), "the remove finished and was applied");
            app.upload_exit_at = None;
            app.closing = false;
            app.update_failed = None;
            app.update_ready = None;
            app.update_switch_seam = None;
        });
    }

    #[test]
    fn takedown_is_not_offered_while_an_upload_sends_or_a_takedown_runs() {
        let tmp = mbench_testkit::temp();
        let run = mbench_testkit::mkdir(tmp.path(), "director-1");
        let other = mbench_testkit::mkdir(tmp.path(), "director-2");
        for (d, id) in [(&run, SITE_ID), (&other, SITE_ID2)] {
            assert!(crate::online::write_link(d, &crate::online::Link::from_url(&site_url(id)).unwrap()));
        }
        let shown = |d: &PathBuf| Some(shown_of("Quick check", "2026-12-15 10:33", valid_report(43.6), Some(d.clone())));
        with_app(|app| {
            // A remove runs: no Remove for another benchmark, and its acts do nothing.
            takedown_ready(app, &run, &slow_delete(SITE_ID));
            app.act(Act::RemoveAsk);
            app.act(Act::RemoveConfirm);
            assert!(app.takedown_busy());
            let pid = app.takedown_run.as_ref().unwrap().pid;
            app.shown = shown(&other);
            frame(app, 1120, 800);
            assert!(has_text_exact(app, crate::online::ON_SITE_TEXT), "{:?}", texts(app));
            assert!(hit_named(app, "online-open").is_some() && hit_named(app, "online-remove").is_none());
            app.act(Act::RemoveAsk);
            assert_eq!((app.takedown_stage, app.takedown_dirs.clone(), app.takedown_ids.clone()), (RemoveStage::Active, vec![run.clone()], vec![SITE_ID.to_string()]));
            app.shown = shown(&run);
            app.act(Act::RemoveConfirm);
            assert_eq!(app.takedown_run.as_ref().unwrap().pid, pid, "no second helper");
            wait_remove(app);
            app.shown = shown(&other);
            frame(app, 1120, 800);
            assert!(hit_named(app, "online-remove").is_some(), "offered again once it ended");
            // An upload is sending: no Remove, and the acts do nothing.
            let up = upload_fixture_run(tmp.path());
            assert!(crate::online::write_link(&up, &crate::online::Link::from_url(&site_url(SITE_ID)).unwrap()));
            app.takedown_reset();
            app.takedown_argv_seen.clear();
            upload_ready(app, &up, &format!("echo CODE abcd2345 600& echo APPROVED& %SystemRoot%\\System32\\ping.exe -n 6 127.0.0.1 >nul& echo RESULT 1 new {}& echo OK: 1 result is shared on medusabench.com.& exit /b 0", site_url(SITE_ID)));
            // Asked before the upload started: the question stays, without its Remove button.
            app.act(Act::CloseShare);
            app.act(Act::RemoveAsk);
            assert_eq!(app.takedown_stage, RemoveStage::Confirm);
            app.act(Act::OpenShare);
            app.act(Act::UploadBegin);
            app.act(Act::UploadConfirm);
            let t = Instant::now();
            while !app.upload_view.approved {
                assert!(t.elapsed() < Duration::from_secs(20));
                std::thread::sleep(Duration::from_millis(20));
                app.collect();
            }
            assert!(app.upload_sending());
            app.act(Act::CloseShare);
            frame(app, 1120, 800);
            assert!(has_text_exact(app, crate::online::REMOVE_ASK), "{:?}", texts(app));
            assert!(hit_named(app, "remove-confirm").is_none() && hit_named(app, "remove-keep").is_some());
            app.act(Act::RemoveConfirm);
            assert!(app.takedown_run.is_none() && app.takedown_argv_seen.is_empty(), "no remove while an upload sends");
            app.act(Act::RemoveKeep);
            frame(app, 1120, 800);
            assert!(hit_named(app, "online-open").is_some() && hit_named(app, "online-remove").is_none());
            app.act(Act::RemoveAsk);
            assert_eq!(app.takedown_stage, RemoveStage::Idle);
            upload_wait(app);
            frame(app, 1120, 800);
            assert!(hit_named(app, "online-remove").is_some(), "offered again once the upload ended");
        });
    }

    #[test]
    fn takedown_sends_the_ids_read_when_the_question_was_asked() {
        let tmp = mbench_testkit::temp();
        let run = mbench_testkit::mkdir(tmp.path(), "director-1");
        assert!(crate::online::write_link(&run, &crate::online::Link::from_url(&site_url(SITE_ID)).unwrap()));
        with_app(|app| {
            takedown_ready(app, &run, &format!("echo DELETED {SITE_ID}& echo DELETED {SITE_ID2}& echo DONE& exit /b 0"));
            app.act(Act::RemoveAsk);
            assert_eq!(app.takedown_ids, vec![SITE_ID.to_string()]);
            // The link file changes (a new upload of the part) before Remove is pressed: nothing is
            // sent (the old id would be removed while the new one stays public) and the question closes.
            assert!(crate::online::write_link(&run, &crate::online::Link::from_url(&site_url(SITE_ID2)).unwrap()));
            app.online_changed(std::slice::from_ref(&run));
            app.act(Act::RemoveConfirm);
            assert!(app.takedown_run.is_none() && app.takedown_argv_seen.is_empty(), "nothing sent for a changed link");
            assert_eq!(app.takedown_stage, RemoveStage::Idle);
            assert_eq!(crate::online::read_link(&run).map(|l| l.upload_id), Some(SITE_ID2.to_string()));
            // Asked again: the question names the id on the site now, and Remove sends exactly it.
            app.act(Act::RemoveAsk);
            assert_eq!(app.takedown_ids, vec![SITE_ID2.to_string()]);
            app.act(Act::RemoveConfirm);
            assert_eq!(app.takedown_argv_seen, ["delete", "--id", SITE_ID2].map(std::ffi::OsString::from).to_vec(), "the ids seen when asked");
            wait_remove(app);
            assert!(has_text_exact(app, "Removed from medusabench.com."), "{:?}", texts(app));
            assert!(crate::online::read_link(&run).is_none(), "the asked id's link goes");
        });
    }
}
