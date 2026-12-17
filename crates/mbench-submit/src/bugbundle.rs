// SPDX-License-Identifier: GPL-3.0-or-later
//! `mbench bugbundle <run dir>` (`mbench-bugbundle/1`, R25 §2.1 item 3): a
//! local, opt-in ZIP of our own run files for a bug report. Nothing is
//! uploaded: there is no network code here (gate `a21_dependency_tree`).
//!
//! * Our files only (an allowlist of names in the run folder): the run log,
//!   `os-events.json`, display / pack-run / routes / summary / pm / pdh json,
//!   console text and the Director and ViceHook logs. Never screenshots, the
//!   launcher's cache or the game's files.
//! * Redacted by default, with no switch to turn it off: every text goes
//!   through the user-name and machine-name needles, then
//!   [`crate::idscan::redact`] (drive paths, GUIDs, MACs, PCI ids, LUIDs).
//!   The result is re-checked with the privacy self-test and
//!   [`crate::idscan::has_device_id`]; a hit refuses the bundle
//!   (`BUGBUNDLE_PRIVACY`, nothing written).
//! * The launcher's `play.log` goes in only with `--include-launcher-tail`:
//!   a redacted tail plus `matched_lines.json` (the lines our classifiers key
//!   on). The README points to `larp.exe zip-logs` for launcher-side issues.
//! * Hard cap 24 MiB (under GitHub's 25 MB attachment limit), stored ZIP.
//! * The file list is printed before anything is written; the bytes go
//!   through `mbench_detect::out` staging (never overwrites).

use crate::idscan;
use crate::zipstore;
use mbench_core::Needles;
use mbench_detect::out::{create_staging, OutErr};
use mbench_detect::{fsread, guard};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub const SCHEMA: &str = "mbench-bugbundle/1";
pub const DEFAULT_NAME: &str = "lbench-bugbundle.zip";
/// 24 MiB, under GitHub's 25 MB attachment limit.
pub const CAP_BYTES: u64 = 24 * 1024 * 1024;
const FILE_CAP: u64 = 8 * 1024 * 1024;
/// Lines kept of the launcher log tail, and the byte cap of that tail.
pub const TAIL_LINES: usize = 400;
const TAIL_BYTES: usize = 256 * 1024;
const MATCH_CAP: usize = 200;

/// Run-folder files that may go in (exact names).
pub const ALLOWED: [&str; 11] = ["lbench.log.jsonl", "os-events.json", "display.json", "pack-run.json", "routes.json", "summary.json", "pm-windows.json", "pdh.json", "console.txt", "vh/lbench-director.log", "vh/ViceHook.log"];

/// What the launcher log lines are matched on (the markers mbench's own
/// classifiers use: stall and exception lines, device removed, panics, low
/// commit headroom).
pub const MARKERS: [&str; 8] = ["stall: no frame begun", "unhandled exception", "first-chance exception", "device removed: ", "0x887a0005", "0x887a0006", "panicked", "commit headroom"];

#[derive(Debug, PartialEq, Eq)]
pub enum BundleErr {
    /// The run folder is missing or not a plain folder.
    NoRun,
    /// Nothing of ours was found in it.
    Empty,
    /// A redacted file still held an identifier or a needle.
    Privacy(String),
    TooBig,
    Out(OutErr),
    BadOutName,
    Zip(&'static str),
}

impl BundleErr {
    pub fn code(&self) -> &'static str {
        match self {
            BundleErr::NoRun => "BUGBUNDLE_NO_RUN",
            BundleErr::Empty => "BUGBUNDLE_EMPTY",
            BundleErr::Privacy(_) => "BUGBUNDLE_PRIVACY",
            BundleErr::TooBig => "BUGBUNDLE_TOO_BIG",
            BundleErr::Out(_) | BundleErr::BadOutName => "BUGBUNDLE_OUT",
            BundleErr::Zip(_) => "BUGBUNDLE_ZIP",
        }
    }

    pub fn exit_code(&self) -> u8 {
        match self {
            BundleErr::NoRun | BundleErr::Empty => 2,
            BundleErr::Privacy(_) => 4,
            BundleErr::TooBig => 5,
            _ => 6,
        }
    }
}

/// One file going into the bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub name: String,
    pub bytes: Vec<u8>,
    /// How many things were redacted in it.
    pub redactions: usize,
}

/// Names to blank besides the paths: the user name and machine name.
#[derive(Debug, Clone, Default)]
pub struct Identity {
    pub user: Vec<String>,
    pub machine: Vec<String>,
}

impl Identity {
    /// From the environment and the profile folder name (3+ chars only).
    pub fn from_host(profile: Option<&Path>) -> Identity {
        let mut id = Identity::default();
        for k in ["USERNAME", "USER"] {
            id.user.extend(std::env::var(k).ok());
        }
        id.user.extend(profile.and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()));
        for k in ["COMPUTERNAME", "HOSTNAME"] {
            id.machine.extend(std::env::var(k).ok());
        }
        id.user.retain(|s| s.chars().count() >= 3);
        id.machine.retain(|s| s.chars().count() >= 3);
        id
    }
}

fn replace_ci(text: &str, needle: &str, with: &str) -> (String, usize) {
    let (hay, nd) = (text.to_lowercase(), needle.to_lowercase());
    // Lowercasing can change byte lengths for exotic characters: then skip.
    if hay.len() != text.len() || nd.is_empty() {
        return (text.to_string(), 0);
    }
    let (mut out, mut last, mut n) = (String::with_capacity(text.len()), 0, 0);
    while let Some(i) = hay[last..].find(&nd) {
        out.push_str(&text[last..last + i]);
        out.push_str(with);
        last += i + nd.len();
        n += 1;
    }
    out.push_str(&text[last..]);
    (out, n)
}

/// Redact one text: paths and id shapes first (a user name inside a path goes
/// with the path), then the user and machine names. Returns the count.
pub fn redact_text(text: &str, id: &Identity) -> (String, usize) {
    let (mut t, mut n) = idscan::redact(text);
    for (list, with) in [(&id.user, "<user>"), (&id.machine, "<machine>")] {
        for name in list {
            let (r, k) = replace_ci(&t, name, with);
            t = r;
            n += k;
        }
    }
    (t, n)
}

fn strip_ansi(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\u{1b}' && it.peek() == Some(&'[') {
            for d in it.by_ref() {
                if d == 'm' {
                    break;
                }
            }
            continue;
        }
        o.push(c);
    }
    o
}

/// The last [`TAIL_LINES`] lines of the launcher log (ANSI removed, at most
/// [`TAIL_BYTES`]), and `matched_lines.json` over the whole log.
pub fn launcher_parts(log: &str) -> (String, Value) {
    let lines: Vec<String> = log.lines().map(|l| strip_ansi(l.trim_end_matches('\r'))).collect();
    let mut tail: Vec<&str> = lines.iter().rev().take(TAIL_LINES).map(|s| s.as_str()).collect();
    tail.reverse();
    let mut text = tail.join("\n");
    if text.len() > TAIL_BYTES {
        let mut cut = text.len() - TAIL_BYTES;
        while !text.is_char_boundary(cut) {
            cut += 1;
        }
        text = text[cut..].to_string();
    }
    let mut matched = Vec::new();
    let mut total = 0usize;
    for (i, l) in lines.iter().enumerate() {
        let low = l.to_lowercase();
        if let Some(m) = MARKERS.iter().find(|m| low.contains(*m)) {
            total += 1;
            if matched.len() < MATCH_CAP {
                matched.push(json!({"line": i + 1, "marker": m, "text": l.chars().take(300).collect::<String>()}));
            }
        }
    }
    (text + "\n", json!({"schema": "mbench-matched-lines/1", "markers": MARKERS, "total_matches": total, "lines": matched}))
}

/// Collect the allowlisted files of `run`. Missing ones are skipped.
fn read_run_files(run: &Path) -> Vec<(String, Vec<u8>)> {
    let mut names: Vec<String> = ALLOWED.iter().map(|s| s.to_string()).collect();
    if let Ok(rd) = std::fs::read_dir(run) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if n.ends_with(".console.txt") && n.len() <= 80 && n.bytes().all(|b| b.is_ascii_graphic()) {
                names.push(n);
            }
        }
    }
    names.sort();
    names.dedup();
    let mut v = Vec::new();
    for n in names {
        let p = run.join(n.replace('/', "\\"));
        if let Ok(b) = fsread::read_capped(&p, FILE_CAP) {
            v.push((n, b));
        }
    }
    v
}

/// The triage block of the README, from the run log and os-events.
fn triage(items: &[Item]) -> String {
    let mut o = String::new();
    let get = |n: &str| items.iter().find(|i| i.name == n).map(|i| String::from_utf8_lossy(&i.bytes).into_owned());
    if let Some(log) = get("run/lbench.log.jsonl") {
        let mut worst = ("INFO", 0u64);
        let mut mismatch = false;
        for l in log.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()) {
            let sev = l["sev"].as_u64().unwrap_or(0);
            if sev > worst.1 {
                worst = (["TRACE", "DEBUG", "INFO", "WARN", "ERROR", "FATAL"].into_iter().find(|x| l["level"] == *x).unwrap_or("INFO"), sev);
            }
            if l["code"] == "RUN_END" {
                o.push_str(&format!("run status      {}\n", l["attrs"]["status"].as_str().unwrap_or("?")));
                if let Some(c) = l["attrs"]["codes"].as_str() {
                    o.push_str(&format!("run codes       {c}\n"));
                    if c.split(',').any(|x| x.trim() == "GAME_CRASHED") {
                        o.push_str("game crashed    yes (an entry of the game's own crash log fell inside the run; only the exception code is kept, dump files are never copied)\n");
                    }
                }
            }
            if l["attrs"]["adapter_mismatch"] == true {
                mismatch = true;
            }
        }
        o.push_str(&format!("worst level     {}\nadapter_mismatch {}\n", worst.0, mismatch));
    } else {
        o.push_str("no lbench.log.jsonl in this run (older run)\n");
    }
    if let Some(ev) = get("run/os-events.json").and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
        o.push_str(&format!("windows events  display 4101: {}, app error 1000: {}, WER 1001: {}\n", ev["display_tdr_4101"], ev["app_error_1000"], ev["wer_1001"]));
    }
    o
}

fn readme(items: &[Item], launcher: bool) -> String {
    let mut s = String::new();
    s.push_str("mbench bug bundle (mbench-bugbundle/1)\n=======================================\n\n");
    s.push_str("TRIAGE (30 seconds)\n-------------------\n");
    s.push_str(&triage(items));
    s.push_str("\nWHAT IS IN HERE\n---------------\n");
    s.push_str("manifest.json   every file with size and SHA-256\n");
    s.push_str("run/            mbench's own files of one run: lbench.log.jsonl (structured log), os-events.json (Windows crash evidence: Display 4101, Application Error 1000, WER 1001), display/pack-run/routes/summary/pm/pdh json, console text, Director and ViceHook logs\n");
    if launcher {
        s.push_str("launcher/       play.log.tail.txt (last lines of the launcher's play.log) and matched_lines.json (the exact lines mbench's classifiers key on). Both opt-in, both redacted.\n");
    } else {
        s.push_str("The launcher's own log is NOT included (opt in with --include-launcher-tail).\n");
    }
    s.push_str("\nPRIVACY\n-------\n");
    s.push_str("Redacted before writing: drive paths become <path>, GUIDs/MACs/PCI ids/LUIDs become <id>, your Windows user name becomes <user>, your machine name <machine>.\n");
    s.push_str("No screenshots, no game files, no caches. mbench never uploads this file: you decide where it goes. GitHub accepts attachments up to 25 MB; this bundle is capped at 24 MiB.\n");
    s.push_str("\nWHERE TO REPORT\n---------------\n");
    s.push_str("Problems with Medusa Bench: open an issue on the project's issue tracker (linked from medusabench.com) or write to contact@medusabench.com, and attach this ZIP.\n");
    s.push_str("If the problem looks like the runtime (it fails to start, crashes, wrong GPU in its banner), contact the runtime's developer through its official page. If the runtime can export its logs (for example  bin\\larp.exe zip-logs  in its folder), add that ZIP too.\n");
    s
}

/// What [`build`] made.
#[derive(Debug)]
pub struct Built {
    pub items: Vec<Item>,
    pub zip: Vec<u8>,
}

impl Built {
    /// The list printed before anything is written.
    pub fn preview(&self) -> String {
        let mut o = format!("bug bundle {SCHEMA}: {} files, {} bytes (cap {} bytes)\n", self.items.len(), self.zip.len(), CAP_BYTES);
        for i in &self.items {
            o.push_str(&format!("  {:<34} {:>9} bytes  {} redacted\n", i.name, i.bytes.len(), i.redactions));
        }
        o
    }
}

/// Build the bundle in memory (no write). `launcher_log` is the launcher's
/// `play.log` text, used only when `include_launcher`.
pub fn build(run: &Path, include_launcher: bool, id: &Identity, needles: &Needles) -> Result<Built, BundleErr> {
    if !fsread::is_plain_dir(run) {
        return Err(BundleErr::NoRun);
    }
    let mut items: Vec<Item> = Vec::new();
    let push = |name: String, text: String, items: &mut Vec<Item>| -> Result<(), BundleErr> {
        let (r, n) = redact_text(&text, id);
        if idscan::has_device_id(r.as_bytes()) || !needles.self_test(r.as_bytes()).is_empty() {
            return Err(BundleErr::Privacy(name));
        }
        items.push(Item { name, bytes: r.into_bytes(), redactions: n });
        Ok(())
    };
    for (n, b) in read_run_files(run) {
        push(format!("run/{n}"), String::from_utf8_lossy(&b).into_owned(), &mut items)?;
    }
    if items.is_empty() {
        return Err(BundleErr::Empty);
    }
    let mut launcher_items = Vec::new();
    if include_launcher {
        if let Ok(b) = fsread::read_capped(&run.join("logs").join("play.log"), 64 * 1024 * 1024) {
            let (tail, matched) = launcher_parts(&String::from_utf8_lossy(&b));
            push("launcher/play.log.tail.txt".into(), tail, &mut launcher_items)?;
            push("launcher/matched_lines.json".into(), serde_json::to_string_pretty(&matched).expect("serialize") + "\n", &mut launcher_items)?;
        }
    }
    let assemble = |items: &[Item], launcher: &[Item]| -> Result<Vec<(String, Vec<u8>)>, BundleErr> {
        let all: Vec<Item> = items.iter().chain(launcher).cloned().collect();
        let manifest = json!({
            "schema": SCHEMA,
            "tool_version": env!("CARGO_PKG_VERSION"),
            "run": run.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            "redacted": true,
            "launcher_tail": !launcher.is_empty(),
            "cap_bytes": CAP_BYTES,
            "files": all.iter().map(|i| json!({"name": i.name, "bytes": i.bytes.len(), "sha256": fsread::sha256_bytes(&i.bytes), "redactions": i.redactions})).collect::<Vec<_>>(),
        });
        let mut files = vec![("README.txt".to_string(), readme(&all, !launcher.is_empty()).into_bytes()), ("manifest.json".to_string(), (serde_json::to_string_pretty(&manifest).expect("serialize") + "\n").into_bytes())];
        files.extend(all.into_iter().map(|i| (i.name, i.bytes)));
        Ok(files)
    };
    let mut files = assemble(&items, &launcher_items)?;
    if zipstore::size_of(&files) > CAP_BYTES && !launcher_items.is_empty() {
        // The opt-in launcher part is the first thing to give way.
        launcher_items.clear();
        files = assemble(&items, &launcher_items)?;
    }
    if zipstore::size_of(&files) > CAP_BYTES {
        return Err(BundleErr::TooBig);
    }
    // README and manifest are ours but pass the same check.
    for (n, b) in files.iter().take(2) {
        if idscan::has_device_id(b) || !needles.self_test(b).is_empty() {
            return Err(BundleErr::Privacy(n.clone()));
        }
    }
    let zip = zipstore::write(&files).map_err(BundleErr::Zip)?;
    let mut all = items;
    all.extend(launcher_items);
    Ok(Built { items: all, zip })
}

/// Write `zip` to `out` (`<dir>\<name>.zip`, or the run folder's own
/// `lbench-bugbundle.zip` when `out` is `None`) through `out.rs` staging.
pub fn write_out(zip: &[u8], run: &Path, out: Option<&Path>, roots: &[PathBuf]) -> Result<PathBuf, BundleErr> {
    let (dir, name) = match out {
        None => (run.to_path_buf(), DEFAULT_NAME.to_string()),
        Some(p) => {
            let name = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).ok_or(BundleErr::BadOutName)?;
            if !name.ends_with(".zip") {
                return Err(BundleErr::BadOutName);
            }
            let dir = p.parent().filter(|d| !d.as_os_str().is_empty()).map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));
            (std::path::absolute(&dir).unwrap_or(dir), name)
        }
    };
    let mut st = create_staging(&dir, roots).map_err(BundleErr::Out)?;
    if let Err(e) = st.write(&name, zip) {
        st.discard();
        return Err(BundleErr::Out(e));
    }
    st.promote().map_err(BundleErr::Out)?;
    Ok(dir.join(name))
}

/// For the CLI: roots as `submit` computes them.
pub fn roots() -> Vec<PathBuf> {
    guard::protected_roots(&mbench_detect::sys::host_env(), None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mbench_core::NeedleKind;
    use mbench_testkit as tk;

    fn id() -> Identity {
        Identity { user: vec!["zorbafett".into()], machine: vec!["ZORBA-PC".into()] }
    }

    fn needles() -> Needles {
        let mut n = Needles::base();
        n.add(NeedleKind::Username, "zorbafett");
        n.add(NeedleKind::ComputerName, "ZORBA-PC");
        n
    }

    fn run_dir(t: &Path) -> PathBuf {
        let log = "{\"t_ms\":0,\"code\":\"RUN_START\",\"sev\":9,\"level\":\"INFO\",\"attrs\":{}}\n{\"t_ms\":9,\"code\":\"RUN_END\",\"sev\":13,\"level\":\"WARN\",\"attrs\":{\"status\":\"invalid\",\"codes\":\"GAME_CRASH\",\"adapter_mismatch\":true}}\n";
        tk::put(t, "director-1/lbench.log.jsonl", log);
        tk::put(t, "director-1/pack-run.json", "{\"pack_id\":\"p\",\"note\":\"C:\\\\Users\\\\zorbafett\\\\Games\\\\x\"}");
        tk::put(t, "director-1/summary.json", "{\"env\":{\"input\":\"D:\\\\data\\\\in.txt\",\"host\":\"ZORBA-PC\",\"gpu\":\"PCI\\\\VEN_1002&DEV_7550\"}}");
        tk::put(t, "director-1/os-events.json", "{\"display_tdr_4101\":1,\"app_error_1000\":0,\"wer_1001\":0}");
        tk::put(t, "director-1/run.console.txt", "[0:01] launch 1/1\n");
        tk::put(t, "director-1/scene-0.png", vec![0u8; 5000]);
        tk::put(t, "director-1/input-script.txt", "secret");
        tk::put(t, "director-1/logs/play.log", "gpu            NVIDIA GeForce RTX 4090 (vendor 0x10de, device 0x2684)\nopen C:\\Users\\zorbafett\\AppData\\x\n2026-12-13T19:04:24Z  WARN larp_gpu::stall: stall: no frame begun for 20 s\nlarp: unhandled exception 0xc0000005 at x\nnormal line\n");
        t.join("director-1")
    }

    fn names(b: &Built) -> Vec<String> {
        zipstore::read(&b.zip).unwrap().into_iter().map(|(n, _)| n).collect()
    }

    #[test]
    fn game_crashed_code_shows_in_the_triage_and_no_dump_is_taken() {
        let t = tk::temp();
        let run = run_dir(t.path());
        let log = "{\"t_ms\":9,\"code\":\"RUN_END\",\"sev\":13,\"level\":\"WARN\",\"attrs\":{\"status\":\"invalid\",\"codes\":\"GAME_CRASH,GAME_CRASHED\"}}\n";
        tk::put(t.path(), "director-1/lbench.log.jsonl", log);
        tk::put(t.path(), "director-1/00000000-0000.dmp", vec![0u8; 5000]);
        let b = build(&run, false, &id(), &needles()).unwrap();
        let all = zipstore::read(&b.zip).unwrap();
        let readme = String::from_utf8(all.iter().find(|(n, _)| n == "README.txt").unwrap().1.clone()).unwrap();
        assert!(readme.contains("game crashed    yes") && readme.contains("dump files are never copied"), "{readme}");
        assert!(all.iter().all(|(n, _)| !n.ends_with(".dmp")));
    }

    #[test]
    fn default_bundle_is_small_redacted_and_ours_only() {
        let t = tk::temp();
        let run = run_dir(t.path());
        let b = build(&run, false, &id(), &needles()).unwrap();
        let n = names(&b);
        for want in ["README.txt", "manifest.json", "run/lbench.log.jsonl", "run/pack-run.json", "run/summary.json", "run/os-events.json", "run/run.console.txt"] {
            assert!(n.contains(&want.to_string()), "{want} in {n:?}");
        }
        assert!(!n.iter().any(|x| x.contains("scene-0.png") || x.contains("input-script") || x.starts_with("launcher/") || x.contains("play.log")), "{n:?}");
        assert!(b.zip.len() < 1_000_000);
        let all = zipstore::read(&b.zip).unwrap();
        for (name, bytes) in &all {
            let s = String::from_utf8_lossy(bytes).to_lowercase();
            for bad in ["zorbafett", "zorba-pc", "c:\\\\users", "ven_1002", "d:\\\\data"] {
                assert!(!s.contains(bad), "{name} holds {bad}");
            }
            assert!(!idscan::has_device_id(bytes), "{name}");
        }
        let pr = String::from_utf8(all.iter().find(|(n, _)| n == "run/pack-run.json").unwrap().1.clone()).unwrap();
        assert!(serde_json::from_str::<Value>(&pr).is_ok(), "{pr}");
        assert!(pr.contains("<path>"));
        let readme = String::from_utf8(all.iter().find(|(n, _)| n == "README.txt").unwrap().1.clone()).unwrap();
        assert!(readme.contains("zip-logs") && readme.contains("contact@medusabench.com") && readme.contains("the runtime's developer through its official page") && !readme.contains("github.com/") && readme.contains("run status      invalid") && readme.contains("adapter_mismatch true") && readme.contains("display 4101: 1"), "{readme}");
        let m: Value = serde_json::from_slice(&all.iter().find(|(n, _)| n == "manifest.json").unwrap().1).unwrap();
        assert_eq!(m["schema"], SCHEMA);
        assert_eq!(m["files"].as_array().unwrap().len(), 5);
        assert!(b.preview().contains("run/lbench.log.jsonl"));
    }

    #[test]
    fn launcher_tail_is_opt_in_and_redacted() {
        let t = tk::temp();
        let run = run_dir(t.path());
        let b = build(&run, true, &id(), &needles()).unwrap();
        let all = zipstore::read(&b.zip).unwrap();
        let get = |n: &str| String::from_utf8(all.iter().find(|(x, _)| x == n).unwrap().1.clone()).unwrap();
        let tail = get("launcher/play.log.tail.txt");
        assert!(tail.contains("RTX 4090") && !tail.to_lowercase().contains("zorbafett") && tail.contains("<path>"));
        let m: Value = serde_json::from_str(&get("launcher/matched_lines.json")).unwrap();
        assert_eq!(m["total_matches"], 2);
        assert_eq!(m["lines"][1]["marker"], "unhandled exception");
        assert!(get("README.txt").contains("launcher/"));
    }

    #[test]
    fn leftover_needle_refuses_and_empty_run_is_refused() {
        let t = tk::temp();
        let run = run_dir(t.path());
        // A needle the redactor does not know about is caught by the self-test.
        let mut n = needles();
        n.add(NeedleKind::Username, "norbert");
        tk::put(&run, "display.json", "{\"who\":\"norbert\"}");
        assert!(matches!(build(&run, false, &id(), &n), Err(BundleErr::Privacy(f)) if f == "run/display.json"));
        let e = tk::temp();
        tk::mkdir(e.path(), "r");
        assert_eq!(build(&e.path().join("r"), false, &id(), &needles()).unwrap_err(), BundleErr::Empty);
        assert_eq!(build(&e.path().join("missing"), false, &id(), &needles()).unwrap_err(), BundleErr::NoRun);
    }

    #[test]
    fn over_cap_drops_launcher_then_refuses() {
        let t = tk::temp();
        let run = run_dir(t.path());
        // 4 files of 7 MiB: fits the read cap each, 28 MiB total > cap.
        for n in ["display.json", "routes.json", "pm-windows.json", "pdh.json"] {
            tk::put(&run, n, "a".repeat(7 * 1024 * 1024));
        }
        assert_eq!(build(&run, true, &id(), &needles()).unwrap_err(), BundleErr::TooBig);
    }

    #[test]
    fn writes_through_staging_and_never_overwrites() {
        let t = tk::temp();
        let run = run_dir(t.path());
        let b = build(&run, false, &id(), &needles()).unwrap();
        let roots: Vec<PathBuf> = Vec::new();
        let p = write_out(&b.zip, &run, None, &roots).unwrap();
        assert_eq!(p, run.join(DEFAULT_NAME));
        assert_eq!(std::fs::read(&p).unwrap(), b.zip);
        assert!(matches!(write_out(&b.zip, &run, None, &roots), Err(BundleErr::Out(OutErr::DestinationExists(_)))));
        let out = tk::mkdir(t.path(), "outdir");
        let q = write_out(&b.zip, &run, Some(&out.join("my-bug.zip")), &roots).unwrap();
        assert!(q.exists());
        assert!(matches!(write_out(&b.zip, &run, Some(&out.join("bad.txt")), &roots), Err(BundleErr::BadOutName)));
        assert!(matches!(write_out(&b.zip, &run, Some(&out.join("Has Space.zip")), &roots), Err(BundleErr::Out(OutErr::BadName))));
        // Nothing but the two zips (and no staging folder) is left behind.
        assert!(std::fs::read_dir(&out).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().starts_with(".staging")));
    }

    #[test]
    fn redact_text_handles_names_in_any_case() {
        let (r, n) = redact_text("User=ZorbaFett host=zorba-pc C:\\Users\\ZorbaFett\\x", &id());
        assert!(!r.to_lowercase().contains("zorba"), "{r}");
        assert!(n >= 3);
    }
}
