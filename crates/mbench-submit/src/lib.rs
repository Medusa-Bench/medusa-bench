// SPDX-License-Identifier: GPL-3.0-or-later
//! `mbench submit --prepare` (V1-7a): a local, privacy-checked submission
//! bundle built from the user's own `mbench-run/2` run. Nothing is uploaded:
//! there is no network code in this crate (gate `a21_dependency_tree`, A4).
//!
//! Inputs (PV17a-3, complete list):
//! 1. `<run>\run.json` through `read_input_path` (cap `IMPORT_RUN_CAP`), then
//!    the JSON depth pre-check, then the exact-schema parse;
//! 2. `<run>\evidence.json` through `read_input_path` (cap `EVIDENCE_CAP`),
//!    depth pre-check, typed parse and range check;
//! 3. the compiled-in test-copy pins (`larp_testcopy_pins()`; no file read);
//! 4. the tool's own executable, hashed only (`current_exe` +
//!    `fsread::read_capped`, 256 MiB);
//! 5. S-TESTER (R4): `<run>\pack-run.json`, when present, for its
//!    `trust_tier` field only (`SUBMIT_UNTESTED_RUNTIME` for `recorded`).
//!
//! Nothing else is read: not the test copy, not detect output, not PresentMon
//! files, not the Director log, and no path named inside either document.
//!
//! Refusals, each with nothing written: `SUBMIT_NOT_V2` (schema is not
//! `mbench-run/2`), `SUBMIT_LEGACY` (origin is not `local`),
//! `SUBMIT_NO_EVIDENCE` (no `evidence_ref`), `EVIDENCE_MISMATCH` (hash or
//! recomputed summaries differ), `SUBMIT_DIAG_NAME` (a pinned DLL name fails
//! `SafeDllName`), `SUBMIT_FILE_NAME` (a bundle name outside
//! [`BUNDLE_FILES`]); exit 4 when the privacy needles are incomplete (before
//! any read) or the self-test hits.
//!
//! Write path (SECV17-9): `guard::check_target` on `--out`, every file into
//! a `mbench_detect::out` staging folder, every staged file read back, the
//! privacy self-test over the read-back bytes (and over the preview built
//! from them), then `promote`. The preview printed is built from the staged
//! read-back bytes, never from in-memory buffers. Next to the needle
//! self-test, [`idscan`] refuses device-identifier shapes and paths
//! (SECV17-7). No SR11 exemption.
//!
//! Coarsening (R13 §3.1-3, SECV17-4/-10): only the bundle's copy of run.json
//! is coarsened (RAM and VRAM to GB buckets by default, whole GB with the
//! opt-in); evidence.json is copied byte for byte, so its hash stays valid.

pub mod bugbundle;
pub mod cli;
pub mod diag;
pub mod idscan;
pub mod zipstore;

use mbench_core::run2::{HwDetail, Opt, ATTESTATION_TEXT, THREAT_MODEL_TEXT};
use mbench_core::{Needles, Sha256Hex, RUN2_SCHEMA};
use mbench_detect::out::{create_staging, OutErr};
use mbench_detect::paths::PathReject;
use mbench_detect::{fsread, guard};
use mbench_report::cli::{probe_schema, IMPORT_RUN_CAP};
use mbench_report::evidence::{self, EvidenceErr, EVIDENCE_CAP};
use mbench_report::run::{coarse_gb, fine_gb, RunDoc2};
use mbench_report::runinput::{read_input_path, InputErr, InputFs};
use mbench_runtime::TestCopyPins;
use std::path::{Path, PathBuf};

/// SECV17-9 / SECV17-4: the only names a bundle can hold.
pub const BUNDLE_FILES: [&str; 4] = ["run.json", "evidence.json", "diagnostics.json", "manifest.sha256"];
// The default `--out` is `<runs_root>\submit` of the setup file (it must already
// exist; nothing creates it).
/// Input 4: cap on the tool's own executable (hashed only).
pub const TOOL_EXE_CAP: u64 = 256 * 1024 * 1024;
/// Cap for reading our own staged files back.
const READ_BACK_CAP: u64 = 512 * 1024 * 1024;
/// SECV17-8 (V1-7a part): the label on every exe and tool hash that is not
/// a known release hash.
pub const SELF_BUILT_LABEL: &str = "self-built: this hash links your submissions together";
/// Known release hashes of the mbench executable (none published yet).
pub const KNOWN_RELEASE_TOOL_SHA256: &[&str] = &[];

/// Why `submit --prepare` stopped. Nothing was written in every case.
#[derive(Debug, PartialEq, Eq)]
pub enum SubmitErr {
    NeedlesIncomplete,
    Input(InputErr),
    TooDeep,
    Json,
    NotV2,
    Invalid(&'static str),
    Legacy,
    NoEvidence,
    Evidence(EvidenceErr),
    ToolHash,
    DiagName,
    FileName(String),
    /// S-TESTER (R4): the run's `pack-run.json` says `trust_tier: recorded`
    /// (an untested runtime); verified submission of those comes later.
    UntestedRuntime,
    /// cardfix item 2: the folder is a Director pack-run folder (it has
    /// `pack-run.json` and no `run.json`). Submitting Director runs is not
    /// available yet (V1-7b, deferred); nothing converts such a folder.
    DirectorRunNotYet,
    Output(OutErr),
    /// The self-test found personal data in these files (names only).
    Privacy(Vec<String>),
    /// A device identifier shape or a path in these files (SECV17-7).
    DeviceId(Vec<String>),
}

impl SubmitErr {
    pub fn code(&self) -> String {
        match self {
            SubmitErr::NeedlesIncomplete => "PRIVACY_NEEDLES_INCOMPLETE".into(),
            SubmitErr::Input(e) => e.code(),
            SubmitErr::TooDeep => "SUBMIT_TOO_DEEP".into(),
            SubmitErr::Json => "SUBMIT_JSON".into(),
            SubmitErr::NotV2 => "SUBMIT_NOT_V2".into(),
            SubmitErr::Invalid(w) => format!("SUBMIT_INVALID ({w})"),
            SubmitErr::Legacy => "SUBMIT_LEGACY".into(),
            SubmitErr::NoEvidence => "SUBMIT_NO_EVIDENCE".into(),
            SubmitErr::Evidence(e) => e.code(),
            SubmitErr::ToolHash => "SUBMIT_TOOL_HASH".into(),
            SubmitErr::DiagName => "SUBMIT_DIAG_NAME".into(),
            SubmitErr::FileName(_) => "SUBMIT_FILE_NAME".into(),
            SubmitErr::UntestedRuntime => "SUBMIT_UNTESTED_RUNTIME".into(),
            SubmitErr::DirectorRunNotYet => DIRECTOR_RUN_NOT_YET_CODE.into(),
            SubmitErr::Output(e) => format!("output refused: {e:?}"),
            SubmitErr::Privacy(files) => format!("privacy self-test failed in {}", files.join(", ")),
            SubmitErr::DeviceId(files) => format!("SUBMIT_DEVICE_ID in {}", files.join(", ")),
        }
    }

    /// The plain sentence the CLI prints under the code, when the code has one.
    pub fn plain(&self) -> Option<&'static str> {
        match self {
            SubmitErr::DirectorRunNotYet => Some(DIRECTOR_RUN_NOT_YET_TEXT),
            SubmitErr::UntestedRuntime => Some("This run used an untested runtime (your own recorded copy). Verified submission of those comes later."),
            _ => None,
        }
    }

    /// 2 an input could not be used; 3 an input is refused; 4 privacy; 6 output.
    pub fn exit_code(&self) -> u8 {
        match self {
            SubmitErr::NeedlesIncomplete | SubmitErr::Privacy(_) | SubmitErr::DeviceId(_) => 4,
            SubmitErr::Input(e) => e.exit_code(),
            SubmitErr::Evidence(e) => e.exit_code(),
            SubmitErr::ToolHash => 2,
            SubmitErr::Output(_) => 6,
            _ => 3,
        }
    }
}

/// The environment of one prepare; injected so tests can fake every input.
pub struct Ctx<'a> {
    pub roots: &'a [PathBuf],
    pub needles: &'a Needles,
    /// Inputs 1 and 2 go through this seam only.
    pub fs: &'a mut dyn InputFs,
    /// Input 3: the CLI passes `larp_testcopy_pins()`; tests pass fixtures.
    pub pins: &'a TestCopyPins,
    /// Input 4: the CLI passes [`own_exe_sha256`].
    pub tool_sha256: fn() -> Option<Sha256Hex>,
}

/// What a successful prepare wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    /// File names promoted into `--out`.
    pub written: Vec<String>,
    /// The preview, built from the staged read-back bytes.
    pub preview: String,
}

/// Input 4: SHA-256 of the running executable (L1). The path comes from no
/// input; the bytes are only hashed.
pub fn own_exe_sha256() -> Option<Sha256Hex> {
    let p = std::env::current_exe().ok()?;
    fsread::read_capped(&p, TOOL_EXE_CAP).ok().map(|b| evidence::sha256_hex(&b))
}

fn path_str(p: &Path) -> Result<&str, SubmitErr> {
    p.to_str().ok_or(SubmitErr::Input(InputErr::PathRejected(PathReject::BadChar)))
}

/// R13 §3.1-3: the bundle's copy of run.json with RAM and VRAM rounded. A
/// document that is already coarse stays coarse.
pub fn coarsen(mut d: RunDoc2, fine_hardware: bool) -> RunDoc2 {
    let detail = match (d.hardware_detail, fine_hardware) {
        (HwDetail::CoarseGb, _) | (_, false) => HwDetail::CoarseGb,
        (_, true) => HwDetail::FineGb,
    };
    let round = |mb: u64| u64::from(if detail == HwDetail::FineGb { fine_gb(mb) } else { coarse_gb(mb) }) * 1024;
    if let Opt::Present(m) = &mut d.machine {
        m.ram_mb = m.ram_mb.map(round);
        if let Some(g) = &mut m.gpu {
            g.dedicated_vram_mb = round(g.dedicated_vram_mb);
        }
    }
    d.hardware_detail = detail;
    d
}

fn hash_label(h: &str, known: bool) -> String {
    if known {
        format!("{h} (a known release hash)")
    } else {
        format!("{h} ({SELF_BUILT_LABEL})")
    }
}

/// cardfix item 2: the refusal for a Director pack-run folder.
pub const DIRECTOR_RUN_NOT_YET_CODE: &str = "SUBMIT_DIRECTOR_RUN_NOT_YET";
/// cardfix item 2: what that refusal says (plain words; no path).
pub const DIRECTOR_RUN_NOT_YET_TEXT: &str = "This is a run folder from a benchmark run (pack run). Submitting those is not available yet: submit --prepare only takes a folder written by mbench report (run.json and evidence.json). For this run, mbench score <run folder> shows the result card, and mbench share export <run folder> --out <name>.lbshare writes a share file (offline; nothing is sent).";

/// cardfix item 2: a Director pack-run folder as `pack run` writes it: no
/// `run.json` entry at all and a `pack-run.json` entry. Metadata only (no
/// read, no follow); any `run.json` entry keeps the old path and its checks.
pub fn is_director_run_dir(run_dir: &Path) -> bool {
    let absent = |p: &Path| matches!(std::fs::symlink_metadata(p), Err(e) if e.kind() == std::io::ErrorKind::NotFound);
    absent(&run_dir.join("run.json")) && fsread::exists_nofollow(&run_dir.join("pack-run.json"))
}

/// `mbench submit --prepare --run <dir> [--out <dir>] [--fine-hardware]`.
/// S-TESTER (R4): the cap for reading `pack-run.json` (its tier field only).
pub const PACK_RUN_CAP: u64 = 4 * 1024 * 1024;

/// S-TESTER (R4): whether `<run>\pack-run.json` names a tier other than
/// `pinned`. No entry at all = `false` (as before this field existed); an
/// entry that is not a plain readable file (a directory, a reparse point, an
/// entry whose metadata cannot be read) or a file that cannot be read or
/// parsed refuses (fail closed; finding c of S-GENERIC).
pub fn recorded_runtime(fs: &mut dyn InputFs, run_dir: &Path) -> Result<bool, SubmitErr> {
    #[derive(serde::Deserialize)]
    struct Tier {
        #[serde(default)]
        trust_tier: Option<String>,
        #[serde(default)]
        launch_facts: Option<String>,
    }
    let p = run_dir.join("pack-run.json");
    if !fs.is_plain_file(&p) {
        return match std::fs::symlink_metadata(&p) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            _ => Err(SubmitErr::Input(InputErr::NotPlainFile)),
        };
    }
    let b = read_input_path(fs, path_str(&p)?, PACK_RUN_CAP).map_err(SubmitErr::Input)?;
    let t: Tier = serde_json::from_slice(&b).map_err(|_| SubmitErr::Json)?;
    // S-GENERIC (G7): inferred launch settings are never pinned either.
    Ok(t.trust_tier.is_some_and(|t| t != "pinned") || t.launch_facts.is_some_and(|f| f != "profiled"))
}

pub fn prepare(run_dir: &Path, out: &Path, fine_hardware: bool, ctx: &mut Ctx) -> Result<Prepared, SubmitErr> {
    if !ctx.needles.identity_complete() {
        return Err(SubmitErr::NeedlesIncomplete);
    }
    // cardfix item 2: a Director pack-run folder has no run.json. Its trust
    // tier is checked first (a recorded or inferred run keeps its own refusal,
    // and an unreadable pack-run.json fails closed); every other Director run
    // gets the plain "not available yet" refusal. Nothing is written either way.
    if is_director_run_dir(run_dir) {
        if recorded_runtime(ctx.fs, run_dir)? {
            return Err(SubmitErr::UntestedRuntime);
        }
        return Err(SubmitErr::DirectorRunNotYet);
    }
    // Input 1.
    let run_bytes = read_input_path(ctx.fs, path_str(&run_dir.join("run.json"))?, IMPORT_RUN_CAP).map_err(SubmitErr::Input)?;
    let schema = probe_schema(&run_bytes).map_err(|c| if c == "IMPORT_TOO_DEEP" { SubmitErr::TooDeep } else { SubmitErr::Json })?;
    if !mbench_core::schema::is(&schema, RUN2_SCHEMA) {
        return Err(SubmitErr::NotV2);
    }
    let doc: RunDoc2 = serde_json::from_slice(&run_bytes).map_err(|_| SubmitErr::Json)?;
    doc.validate().map_err(|e| SubmitErr::Invalid(e.0))?;
    if doc.origin != mbench_core::run2::Origin::Local {
        return Err(SubmitErr::Legacy);
    }
    if !doc.evidence_ref.is_present() {
        return Err(SubmitErr::NoEvidence);
    }
    // S-TESTER (R4): a run on a recorded (untested) runtime is never
    // submitted as pinned. The tier is read from `pack-run.json` when the run
    // folder has one; with no file or no field, nothing changes.
    if recorded_runtime(ctx.fs, run_dir)? {
        return Err(SubmitErr::UntestedRuntime);
    }
    // Input 2.
    let (ev_bytes, ev) = evidence::load(ctx.fs, path_str(&run_dir.join("evidence.json"))?).map_err(SubmitErr::Evidence)?;
    debug_assert!(ev_bytes.len() as u64 <= EVIDENCE_CAP);
    evidence::verify(&doc, &ev_bytes, &ev).map_err(SubmitErr::Evidence)?;
    // Input 4.
    let tool = (ctx.tool_sha256)().ok_or(SubmitErr::ToolHash)?;
    // The bundle's documents.
    let bundle_doc = coarsen(doc, fine_hardware);
    bundle_doc.validate().map_err(|e| SubmitErr::Invalid(e.0))?;
    let diag = diag::diagnostics(ctx.pins, tool.clone(), bundle_doc.hardware_detail).map_err(|_| SubmitErr::DiagName)?;
    let run_json = serde_json::to_vec_pretty(&bundle_doc).map_err(|_| SubmitErr::Json)?;
    let diag_json = serde_json::to_vec_pretty(&diag).map_err(|_| SubmitErr::Json)?;
    let mut files: Vec<(&str, Vec<u8>)> = vec![("run.json", run_json), ("evidence.json", ev_bytes), ("diagnostics.json", diag_json)];
    files.push(("manifest.sha256", manifest(&files)));
    let exe = bundle_doc.runtime.exe_sha256.as_option().map(|h| h.to_string());
    let known_exe = |h: &str| mbench_runtime::larp().exe_sha256_known.iter().any(|k| k.as_str() == h);
    let header = [
        "mbench submission bundle (a local folder only; nothing is uploaded)".to_string(),
        format!("attestation: {ATTESTATION_TEXT}"),
        format!("evidence: {THREAT_MODEL_TEXT}"),
        match bundle_doc.hardware_detail {
            HwDetail::FineGb => "hardware: finer values (whole GB), by your --fine-hardware opt-in".to_string(),
            _ => "hardware: coarse GB buckets (the default; --fine-hardware gives whole GB)".to_string(),
        },
        format!("runtime exe sha256: {}", exe.as_deref().map_or("absent".to_string(), |h| hash_label(h, known_exe(h)))),
        format!("tool sha256: {}", hash_label(tool.as_str(), KNOWN_RELEASE_TOOL_SHA256.contains(&tool.as_str()))),
        format!("dll entries: {}", diag::DLL_BASIS_TEXT),
    ]
    .join("\n");
    write_bundle(out, ctx.roots, ctx.needles, &files, &header)
}

/// `manifest.sha256`: one `sha256  name` line per file, sorted by name.
pub fn manifest(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut lines: Vec<String> = files.iter().map(|(n, b)| format!("{}  {n}\n", evidence::sha256_hex(b))).collect();
    lines.sort_by(|a, b| a[66..].cmp(&b[66..]));
    lines.concat().into_bytes()
}

/// One preview section: a length-prefixed header and the exact bytes.
fn section(name: &str, bytes: &[u8]) -> String {
    format!("=== {name} ({} bytes) ===\n{}\n=== end {name} ===\n", bytes.len(), String::from_utf8_lossy(bytes))
}

/// SECV17-9: the only bundle writer. Every name must be in [`BUNDLE_FILES`]
/// (else `SUBMIT_FILE_NAME`, staging discarded, nothing promoted); the out
/// folder passes `guard::check_target`; files are staged, read back, the
/// self-test runs over the read-back bytes and the preview built from them,
/// and only then are they promoted.
pub fn write_bundle(out: &Path, roots: &[PathBuf], needles: &Needles, files: &[(&str, Vec<u8>)], header: &str) -> Result<Prepared, SubmitErr> {
    if !needles.identity_complete() {
        return Err(SubmitErr::NeedlesIncomplete);
    }
    if let Some((n, _)) = files.iter().find(|(n, _)| !BUNDLE_FILES.contains(n)) {
        return Err(SubmitErr::FileName(mbench_core::sanitize_display(n)));
    }
    let resolved = guard::check_target(out, roots).map_err(|g| SubmitErr::Output(OutErr::Guard(g)))?;
    for (name, _) in files {
        if fsread::exists_nofollow(&resolved.as_path().join(name)) {
            return Err(SubmitErr::Output(OutErr::DestinationExists(name.to_string())));
        }
    }
    let mut st = create_staging(out, roots).map_err(SubmitErr::Output)?;
    for (name, bytes) in files {
        if !BUNDLE_FILES.contains(name) {
            st.discard();
            return Err(SubmitErr::FileName(mbench_core::sanitize_display(name)));
        }
        if let Err(e) = st.write(name, bytes) {
            st.discard();
            return Err(SubmitErr::Output(e));
        }
    }
    let mut preview = format!("{header}\n");
    let mut tainted = Vec::new();
    let mut device = Vec::new();
    for (name, _) in files {
        let back = match fsread::read_capped(&st.staging_dir().join(name), READ_BACK_CAP) {
            Ok(b) => b,
            Err(_) => {
                st.discard();
                return Err(SubmitErr::Output(OutErr::Io));
            }
        };
        if !needles.self_test(&back).is_empty() {
            tainted.push(name.to_string());
        }
        if idscan::has_device_id(&back) {
            device.push(name.to_string());
        }
        preview.push_str(&section(name, &back));
    }
    if tainted.is_empty() && !needles.self_test(preview.as_bytes()).is_empty() {
        tainted.push("preview".into());
    }
    if device.is_empty() && idscan::has_device_id(preview.as_bytes()) {
        device.push("preview".into());
    }
    if !tainted.is_empty() {
        st.discard();
        return Err(SubmitErr::Privacy(tainted));
    }
    if !device.is_empty() {
        st.discard();
        return Err(SubmitErr::DeviceId(device));
    }
    let p = st.promote().map_err(SubmitErr::Output)?;
    let written = p.files.iter().filter_map(|f| f.file_name().map(|n| n.to_string_lossy().into_owned())).collect();
    Ok(Prepared { written, preview })
}
