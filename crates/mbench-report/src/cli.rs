// SPDX-License-Identifier: GPL-3.0-or-later
//! `mbench report <run-input.json> --out <dir> [--range <start>..<end>]` and
//! `mbench report --import <file> [--evidence <evidence.json>] --out <dir>`.
//!
//! V1-7a: a report writes `run.json` as `mbench-run/2`, `evidence.json`
//! (whose SHA-256 is in `run.json`), `report.html` and an `LB2.` share code.
//! An import reads the file under its cap, checks the JSON depth, reads only
//! the top-level `schema` and then runs exactly one typed parser:
//! `mbench-run/1` → the v1 reader (labelled "legacy v1 import"),
//! `mbench-run/2` → the v2 parser, anything else → `IMPORT_JSON`. There is
//! no fallback from one to the other (SECV17-1, -12). `--evidence` (v2 only)
//! checks the evidence file's hash and recomputes the summaries
//! (`EVIDENCE_MISMATCH`, SECV17-4).
//!
//! Everything is written into a fresh staging folder inside `--out` through
//! `mbench_detect::out` (the one write module). Every written file is read
//! back and run through the privacy self-test, together with the decoded
//! share JSON; only then are the files promoted. On a hit the staging folder
//! is discarded and nothing reaches `--out` (Q5).
//!
//! Exit codes: 0 ok; 2 an input file is missing, not a plain file, or its path
//! was rejected; 3 an input is invalid; 4 privacy self-test failed (or its
//! needles are incomplete); 6 `--out` refused or the output could not be written.

use crate::evaluate::{evaluate, EvalOpts};
use crate::evidence::{self, DOC_MAX_DEPTH};
use crate::run::{RunDoc, RunDoc2};
use crate::runinput::{self, InputErr, InputFs, RealFs, RUN_INPUT_CAP};
use crate::share::{self, json_depth, Decoded, ShareCode};
use crate::view::View;
use crate::html;
use mbench_core::{sanitize_display, Needles, RUN2_SCHEMA, RUN_SCHEMA};
use mbench_detect::paths::PathReject;
use mbench_detect::fsread;
use mbench_detect::out::{create_staging, OutErr};
use mbench_detect::{guard, sys};
use mbench_stats::Verdict;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Crate-owned arguments (PV-S0-1).
#[derive(clap::Args, Debug)]
pub struct Args {
    /// The run input (schema mbench-runinput/1). A benchmark run folder from
    /// `pack run` is refused (REPORT_DIRECTOR_RUN_NOT_YET): use `mbench score`.
    pub input: Option<PathBuf>,
    /// The output folder (must exist; nothing in it is ever replaced).
    #[arg(long)]
    pub out: PathBuf,
    /// Render an imported run.json or share code (data only) instead of a run input.
    #[arg(long, conflicts_with = "input")]
    pub import: Option<PathBuf>,
    /// With --import of a v2 run.json: check this evidence.json against it
    /// (hash and recomputed summaries).
    #[arg(long, requires = "import")]
    pub evidence: Option<PathBuf>,
    /// One scene over this log-time range in seconds, e.g. 600..900 (default: the whole log).
    #[arg(long, conflicts_with = "import")]
    pub range: Option<String>,
}

pub const IMPORT_RUN_CAP: u64 = 8 * 1024 * 1024;
pub const IMPORT_SHARE_CAP: usize = 4096;
/// Cap for reading our own staged files back for the self-test.
const READ_BACK_CAP: u64 = 512 * 1024 * 1024;

/// Why a report run stopped.
#[derive(Debug, PartialEq, Eq)]
pub enum Fail {
    Usage(&'static str),
    Input(InputErr),
    Import(String),
    /// A document this run produced failed its own check (a bug, never input).
    Internal(String),
    Output(OutErr),
    /// The self-test found personal data in these files (names only).
    Privacy(Vec<String>),
    NeedlesIncomplete,
    /// cardfix item 2: the input is a Director pack-run folder (`pack-run.json`
    /// inside). Reading those into `report` is V1-7b (deferred); nothing is read.
    DirectorRun,
}

/// cardfix item 2: the refusal code for a Director pack-run folder.
pub const DIRECTOR_RUN_CODE: &str = "REPORT_DIRECTOR_RUN_NOT_YET";
/// cardfix item 2: what that refusal says (plain words; no path).
pub const DIRECTOR_RUN_TEXT: &str = "This is a run folder from a benchmark run (pack run). mbench report does not read those yet: it takes a run input file (mbench-runinput/1). For this run, mbench score <run folder> shows the result card and its verdict, and mbench share export <run folder> --out <name>.lbshare writes a share file (offline; nothing is sent).";

/// cardfix item 2: a folder (no link, no junction) holding a `pack-run.json`
/// entry. Metadata only; nothing inside is opened.
pub fn is_director_run_folder(p: &Path) -> bool {
    fsread::is_plain_dir(p) && fsread::exists_nofollow(&p.join("pack-run.json"))
}

impl Fail {
    pub fn exit_code(&self) -> u8 {
        match self {
            Fail::Usage(_) => 2,
            Fail::Input(e) => e.exit_code(),
            Fail::Import(_) | Fail::Internal(_) | Fail::DirectorRun => 3,
            Fail::Output(_) => 6,
            Fail::Privacy(_) | Fail::NeedlesIncomplete => 4,
        }
    }
    pub fn message(&self) -> String {
        match self {
            Fail::Usage(m) => format!("usage: {m}"),
            Fail::Input(e) => format!("input rejected: {}", e.code()),
            Fail::Import(c) => format!("import rejected: {c}"),
            Fail::Internal(c) => format!("internal error: {c}; nothing was written"),
            Fail::Output(e) => format!("output refused: {e:?}"),
            Fail::Privacy(files) => format!("privacy self-test failed in {}; nothing was written to --out", files.join(", ")),
            Fail::NeedlesIncomplete => "privacy self-test needles incomplete (no user name or profile folder); nothing written".into(),
            Fail::DirectorRun => format!("input rejected: {DIRECTOR_RUN_CODE}; nothing was written. {DIRECTOR_RUN_TEXT}"),
        }
    }
}

/// What a successful run wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// File names promoted into `--out`.
    pub written: Vec<String>,
    /// Everything the self-test scanned (the written files plus the decoded share JSON).
    pub tested: Vec<String>,
    pub verdict: Verdict,
    pub reasons: Vec<String>,
}

/// The environment a run needs; injected so tests can fake roots and needles.
pub struct Ctx<'a> {
    pub roots: &'a [PathBuf],
    pub needles: &'a Needles,
    pub fs: &'a mut dyn InputFs,
    pub opts: EvalOpts,
    /// Test hook: edit the view before rendering (sentinel / privacy injection).
    pub view_hook: Option<&'a dyn Fn(&mut View)>,
}

/// `--range a..b` in seconds of log time → ms.
pub fn parse_range(s: &str) -> Option<(i64, i64)> {
    let (a, b) = s.split_once("..")?;
    let p = |x: &str| x.trim().parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0 && *v <= runinput::MAX_T_MS as f64 / 1000.0);
    let (a, b) = (p(a)?, p(b)?);
    let (a, b) = ((a * 1000.0).round() as i64, (b * 1000.0).round() as i64);
    (b > a).then_some((a, b))
}

fn read_plain(fs: &mut dyn InputFs, p: &Path, cap: u64) -> Result<Vec<u8>, InputErr> {
    if !fs.is_plain_file(p) {
        return Err(if fsread::exists_nofollow(p) { InputErr::NotPlainFile } else { InputErr::NotFound });
    }
    Ok(fs.read(p, cap)?)
}

/// Write the files into staging, self-test each one as read back, then promote.
fn stage_and_promote(out: &Path, ctx: &Ctx, files: &[(&str, Vec<u8>)], extra_tested: &[(&str, Vec<u8>)]) -> Result<(Vec<String>, Vec<String>), Fail> {
    let resolved = guard::check_target(out, ctx.roots).map_err(|g| Fail::Output(OutErr::Guard(g)))?;
    // Refuse before staging anything: `promote` re-checks (TOCTOU backstop) but
    // a refused promote would leave the staging folder behind.
    for (name, _) in files {
        if fsread::exists_nofollow(&resolved.as_path().join(name)) {
            return Err(Fail::Output(OutErr::DestinationExists(name.to_string())));
        }
    }
    let mut st = create_staging(out, ctx.roots).map_err(Fail::Output)?;
    for (name, bytes) in files {
        if let Err(e) = st.write(name, bytes) {
            st.discard();
            return Err(Fail::Output(e));
        }
    }
    let mut tested = Vec::new();
    let mut tainted = Vec::new();
    for (name, _) in files {
        let back = match fsread::read_capped(&st.staging_dir().join(name), READ_BACK_CAP) {
            Ok(b) => b,
            Err(_) => {
                st.discard();
                return Err(Fail::Output(OutErr::Io));
            }
        };
        tested.push(name.to_string());
        if !ctx.needles.self_test(&back).is_empty() {
            tainted.push(name.to_string());
        }
    }
    for (name, bytes) in extra_tested {
        tested.push(name.to_string());
        if !ctx.needles.self_test(bytes).is_empty() {
            tainted.push(name.to_string());
        }
    }
    if !tainted.is_empty() {
        st.discard();
        return Err(Fail::Privacy(tainted));
    }
    let p = st.promote().map_err(Fail::Output)?;
    let written = p.files.iter().filter_map(|f| f.file_name().map(|n| n.to_string_lossy().into_owned())).collect();
    Ok((written, tested))
}

fn render(view: &View, ctx: &Ctx) -> String {
    let mut v = view.clone();
    if let Some(h) = ctx.view_hook {
        h(&mut v);
    }
    html::document(&v.body(), &v.json_data)
}

/// `mbench report <input> --out <dir>`.
pub fn report(input: &Path, out: &Path, range: Option<(i64, i64)>, ctx: &mut Ctx) -> Result<Outcome, Fail> {
    if !ctx.needles.identity_complete() {
        return Err(Fail::NeedlesIncomplete);
    }
    if is_director_run_folder(input) {
        return Err(Fail::DirectorRun);
    }
    let bytes = read_plain(ctx.fs, input, RUN_INPUT_CAP).map_err(Fail::Input)?;
    let inp = runinput::load(&bytes, ctx.fs).map_err(Fail::Input)?;
    let ev = evaluate(&inp, range, ctx.opts);
    ev.doc.validate().map_err(|e| Fail::Internal(format!("produced run document failed validation ({})", e.0)))?;
    // The evidence file is written once in its final form; run.json carries its hash.
    let evid = evidence::build(&inp);
    evidence::check(&evid).map_err(|e| Fail::Internal(format!("produced evidence failed its check ({})", e.code())))?;
    let evid_bytes = evidence::to_bytes(&evid);
    let doc = RunDoc2::local(ev.doc.clone(), Some(evidence::sha256_hex(&evid_bytes)));
    doc.validate().map_err(|e| Fail::Internal(format!("produced run document failed validation ({})", e.0)))?;
    evidence::verify(&doc, &evid_bytes, &evid).map_err(|e| Fail::Internal(format!("produced evidence does not recompute ({})", e.code())))?;
    let run_json = serde_json::to_vec_pretty(&doc).map_err(|_| Fail::Import("serialize".into()))?;
    let share_doc = share::from_run2(&doc, false);
    let code: Option<ShareCode> = share::encode(&share_doc).ok();
    let share_json = serde_json::to_vec(&share_doc).map_err(|_| Fail::Import("serialize".into()))?;
    let view = View::from_run2(&doc, &ev.series, String::from_utf8_lossy(&run_json).into_owned(), code.clone(), false);
    let page = render(&view, ctx);
    let mut files: Vec<(&str, Vec<u8>)> = vec![("run.json", run_json), ("evidence.json", evid_bytes), ("report.html", page.into_bytes())];
    let mut extra: Vec<(&str, Vec<u8>)> = Vec::new();
    if let Some(c) = &code {
        files.push(("share.txt", c.as_str().as_bytes().to_vec()));
        // The decoded share JSON, as a reader of the code would see it.
        let decoded = match share::decode(c.as_str()).map_err(|e| Fail::Internal(format!("produced share code failed decode ({})", e.code())))? {
            Decoded::V2(d, _) => serde_json::to_vec(&d),
            Decoded::Legacy(d, _) => serde_json::to_vec(&d),
        };
        extra.push(("share.decoded.json", decoded.map_err(|_| Fail::Import("serialize".into()))?));
    } else {
        extra.push(("share.decoded.json", share_json));
    }
    let (written, tested) = stage_and_promote(out, ctx, &files, &extra)?;
    Ok(Outcome { written, tested, verdict: doc.verdict, reasons: doc.reasons.iter().map(|r| r.code.as_str().to_string()).collect() })
}

/// The top-level `schema` string of a JSON document (nothing else is read).
#[derive(serde::Deserialize)]
struct SchemaProbe {
    schema: String,
}

/// SECV17-1/-12: depth pre-check, then the top-level schema only.
pub fn probe_schema(bytes: &[u8]) -> Result<String, &'static str> {
    if json_depth(bytes) > DOC_MAX_DEPTH {
        return Err("IMPORT_TOO_DEEP");
    }
    serde_json::from_slice::<SchemaProbe>(bytes).map(|p| p.schema).map_err(|_| "IMPORT_JSON")
}

/// A run.json read by exact schema (SECV17-1): v1 → the v1 reader (and the
/// original v1 document for its legacy view), v2 → the v2 parser.
pub enum ImportedRun {
    Legacy(Box<RunDoc>, Box<RunDoc2>),
    V2(Box<RunDoc2>),
}

/// Parse untrusted run.json bytes by their exact schema. `IMPORT_TOO_DEEP`,
/// `IMPORT_JSON` (also for any schema but the two run schemas, the code a
/// non-run document always got) or `IMPORT_INVALID (…)`.
pub fn parse_run(bytes: &[u8]) -> Result<ImportedRun, String> {
    let schema = probe_schema(bytes)?;
    if mbench_core::schema::is(&schema, RUN_SCHEMA) {
        let doc: RunDoc = serde_json::from_slice(bytes).map_err(|_| "IMPORT_JSON".to_string())?;
        doc.validate().map_err(|e| format!("IMPORT_INVALID ({})", e.0))?;
        let v2 = RunDoc2::from_legacy_v1(doc.clone());
        v2.validate().map_err(|e| format!("IMPORT_INVALID ({})", e.0))?;
        Ok(ImportedRun::Legacy(Box::new(doc), Box::new(v2)))
    } else if mbench_core::schema::is(&schema, RUN2_SCHEMA) {
        let doc: RunDoc2 = serde_json::from_slice(bytes).map_err(|_| "IMPORT_JSON".to_string())?;
        doc.validate().map_err(|e| format!("IMPORT_INVALID ({})", e.0))?;
        Ok(ImportedRun::V2(Box::new(doc)))
    } else {
        Err("IMPORT_JSON".into())
    }
}

/// `mbench report --import <file> --out <dir>` (no evidence file).
pub fn import(file: &Path, out: &Path, ctx: &mut Ctx) -> Result<Outcome, Fail> {
    import_with_evidence(file, None, out, ctx)
}

/// `mbench report --import <file> [--evidence <file>] --out <dir>`: a
/// run.json (≤ 8 MiB) or a share code file (≤ 4 KiB), rendered as data only
/// into `report.html`. `--evidence` is accepted only with a v2 run.json that
/// has an `evidence_ref`; the evidence file is read through the input path
/// rules and checked before anything is written.
pub fn import_with_evidence(file: &Path, evidence_file: Option<&Path>, out: &Path, ctx: &mut Ctx) -> Result<Outcome, Fail> {
    if !ctx.needles.identity_complete() {
        return Err(Fail::NeedlesIncomplete);
    }
    let bytes = read_plain(ctx.fs, file, IMPORT_RUN_CAP).map_err(Fail::Input)?;
    let trimmed = String::from_utf8_lossy(&bytes);
    let trimmed = trimmed.trim();
    let is_code = trimmed.starts_with(share::PREFIX) || trimmed.starts_with(share::PREFIX_V2);
    let (view, verdict, reasons, decoded) = if is_code {
        if bytes.len() > IMPORT_SHARE_CAP {
            return Err(Fail::Import(share::ShareErr::TooLong.code().into()));
        }
        if evidence_file.is_some() {
            return Err(Fail::Import(evidence::EvidenceErr::Mismatch.code()));
        }
        match share::decode(trimmed).map_err(|e| Fail::Import(e.code().into()))? {
            Decoded::Legacy(doc, code) => {
                let json = serde_json::to_string(&doc).map_err(|_| Fail::Import("serialize".into()))?;
                let v = View::from_share_legacy(&doc, code, json.clone());
                (v, doc.verdict, doc.reasons.clone(), json.into_bytes())
            }
            Decoded::V2(doc, code) => {
                let json = serde_json::to_string(&doc).map_err(|_| Fail::Import("serialize".into()))?;
                let v = View::from_share2(&doc, code, json.clone());
                (v, doc.verdict, doc.reasons.clone(), json.into_bytes())
            }
        }
    } else {
        match parse_run(&bytes).map_err(Fail::Import)? {
            ImportedRun::Legacy(v1, v2) => {
                if evidence_file.is_some() {
                    return Err(Fail::Import(evidence::EvidenceErr::Mismatch.code()));
                }
                let json = serde_json::to_string(&v2).map_err(|_| Fail::Import("serialize".into()))?;
                let v = View::from_legacy_v1(&v1, json.clone());
                (v, v2.verdict, v2.reasons.clone(), json.into_bytes())
            }
            ImportedRun::V2(doc) => {
                if let Some(ef) = evidence_file {
                    let s = ef.to_str().ok_or(Fail::Input(InputErr::PathRejected(PathReject::BadChar)))?;
                    let (eb, ed) = evidence::load(ctx.fs, s).map_err(|e| match e {
                        evidence::EvidenceErr::Input(i) => Fail::Input(i),
                        other => Fail::Import(other.code()),
                    })?;
                    evidence::verify(&doc, &eb, &ed).map_err(|e| Fail::Import(e.code()))?;
                }
                let json = serde_json::to_string(&doc).map_err(|_| Fail::Import("serialize".into()))?;
                let code = share::encode(&share::from_run2(&doc, false)).ok();
                let v = View::from_run2(&doc, &[], json.clone(), code, true);
                (v, doc.verdict, doc.reasons.clone(), json.into_bytes())
            }
        }
    };
    let page = render(&view, ctx);
    let (written, tested) = stage_and_promote(out, ctx, &[("report.html", page.into_bytes())], &[("import.decoded.json", decoded)])?;
    Ok(Outcome { written, tested, verdict, reasons: reasons.iter().map(|r| r.code.as_str().to_string()).collect() })
}

/// CLI entry point.
pub fn run(args: Args) -> ExitCode {
    let env = sys::host_env();
    let needles = sys::host_needles(&env);
    let roots = guard::protected_roots(&env, None);
    let mut fs = RealFs;
    let mut ctx = Ctx { roots: &roots, needles: &needles, fs: &mut fs, opts: EvalOpts::default(), view_hook: None };
    let res = match (&args.input, &args.import) {
        _ if args.evidence.is_some() && args.import.is_none() => Err(Fail::Usage("--evidence needs --import <run.json>")),
        (Some(i), None) => match args.range.as_deref().map(parse_range) {
            Some(None) => Err(Fail::Usage("--range wants <start>..<end> in seconds of log time, start < end")),
            Some(Some(r)) => report(i, &args.out, Some(r), &mut ctx),
            None => report(i, &args.out, None, &mut ctx),
        },
        (None, Some(f)) => import_with_evidence(f, args.evidence.as_deref(), &args.out, &mut ctx),
        _ => Err(Fail::Usage("give a run input, or --import <file>")),
    };
    match res {
        Ok(o) => {
            println!("verdict {:?}", o.verdict);
            if !o.reasons.is_empty() {
                println!("reasons {}", o.reasons.iter().take(3).map(|r| sanitize_display(r)).collect::<Vec<_>>().join(", "));
            }
            println!("wrote {}", o.written.join(", "));
            ExitCode::SUCCESS
        }
        Err(f) => {
            eprintln!("error: {}", sanitize_display(&f.message()));
            ExitCode::from(f.exit_code())
        }
    }
}
