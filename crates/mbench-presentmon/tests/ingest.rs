// SPDX-License-Identifier: GPL-3.0-or-later
//! S5c session A: CSV ingest acceptance on the synthetic fixtures in
//! `fixtures/pm/` (S5-15 as R1-4, S5-15b, S5-16, S5-17 / S5-18 counts, S5-19,
//! S5-20 + SEC5-10, S5-22 summary privacy, SEC5-13 library side). Every file
//! the tests write lives in a temp dir.

use mbench_core::pm::{FrameKind, PmCapture, PmCode, PmProvenance, PmSummary, PmTimeUnit, PmValidity};
use mbench_core::{NeedleKind, Needles, SafeHex};
use mbench_presentmon::cmd::PM261_HEADER_MBENCH;
use mbench_presentmon::csv::MAX_DATA_ROWS;
use mbench_presentmon::{ingest_file, ingest_reader, IngestErr, IngestReq, QpcFreq};
use mbench_testkit as tk;
use std::io::Read;
use std::path::{Path, PathBuf};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures").join("pm").join(name)
}

fn bytes(name: &str) -> Vec<u8> {
    std::fs::read(fixture(name)).unwrap()
}

fn text(name: &str) -> String {
    String::from_utf8(bytes(name)).unwrap()
}

fn req() -> IngestReq {
    IngestReq { provenance: PmProvenance::External, pinned_header: None, pid: None, qpc: QpcFreq { hz: 6_000_000, assumed: false }, launch_id: None }
}

fn ingest_bytes(b: &[u8]) -> Result<PmCapture, IngestErr> {
    ingest_reader(b, &req())
}

/// Write `b` to a temp file and ingest it through the file path (S1 path
/// validator, plain-file check, size cap).
fn ingest_tmp(b: &[u8]) -> Result<PmCapture, IngestErr> {
    let t = tk::temp();
    let p = tk::put(t.path(), "in.csv", b);
    ingest_file(&p, &req())
}

fn code_of(r: Result<PmCapture, IngestErr>) -> (String, u8) {
    match r {
        Err(e) => (e.code().to_string(), e.exit()),
        Ok(c) => match c.summary.validity {
            PmValidity::Invalid { codes } => (codes[0].as_str().to_string(), 5),
            PmValidity::Valid => ("VALID".into(), 0),
        },
    }
}

fn header_line(name: &str) -> String {
    text(name).lines().next().unwrap().to_string()
}

fn approx(a: Option<f64>, b: f64) -> bool {
    a.is_some_and(|a| (a - b).abs() <= 1e-9)
}

/// The fixtures use the pinned 2.6.1 header exactly.
#[test]
fn fixtures_carry_the_pinned_header() {
    for f in ["xefg2x.csv", "fgoff.csv", "amdmix.csv", "multi.csv"] {
        assert_eq!(header_line(f), PM261_HEADER_MBENCH, "{f}");
    }
}

/// S5-15 as R1-4: exact hand-computed values, read through the file path.
#[test]
fn s5_15_xefg2x_golden() {
    let c = ingest_file(&fixture("xefg2x.csv"), &req()).unwrap();
    let s = &c.summary;
    assert_eq!(s.validity, PmValidity::Valid);
    assert!(s.flags.is_empty(), "{:?}", s.flags);
    assert_eq!(s.provenance, PmProvenance::External);
    assert_eq!(s.time_unit, PmTimeUnit::Qpc);
    assert!(s.frame_type_tracked);
    assert!((s.duration_ms - 12000.0).abs() <= 1e-9, "{}", s.duration_ms);
    assert_eq!((s.n_rows, s.n_unparsed, s.n_other_pid, s.n_other_swapchain), (721, 0, 0, 0));
    assert_eq!((s.n_application, s.n_intel_xefg, s.n_amd_afmf, s.n_amd_fsr_fg, s.n_unknown), (360, 361, 0, 0, 0));
    assert_eq!((s.n_displayed, s.n_dropped), (720, 0));
    assert_eq!((s.n_app_intervals, s.n_disp_intervals), (360, 720));
    assert!(approx(s.app_fps, 30.0), "{:?}", s.app_fps);
    assert!(approx(s.displayed_fps, 60.0), "{:?}", s.displayed_fps);
    assert_eq!(s.csv_sha256.as_str(), mbench_detect::fsread::sha256_bytes(&bytes("xefg2x.csv")));
    assert_eq!(s.check_invariants(), Ok(()));
    let p = &c.private.series;
    assert_eq!(p.frames.len(), 721);
    assert_eq!(p.frames[0].kind, FrameKind::IntelXefg);
    assert!(!p.frames[0].displayed);
    assert_eq!(p.rendered_ms.len(), 360);
    assert!(p.rendered_ms.iter().all(|v| *v == 33.333333333));
    assert_eq!(p.displayed_ms.len(), 720);
    assert!(p.frames.iter().filter(|f| f.kind != FrameKind::Application).all(|f| f.between_app_start_ms.is_none()));
}

/// S5-15b: the first 600 rows only → `duration_ms = 599·50/3 < 10000`, so
/// INVALID(`PM_CAPTURE_TOO_SHORT`) although `n_application = 300`.
#[test]
fn s5_15b_span_is_exclusive() {
    let t = text("xefg2x.csv");
    let cut: Vec<&str> = t.lines().take(601).collect();
    let s = ingest_bytes(format!("{}\n", cut.join("\n")).as_bytes()).unwrap().summary;
    assert_eq!(s.n_application, 300);
    assert!((s.duration_ms - 599.0 * 50.0 / 3.0).abs() <= 1e-9);
    assert_eq!(s.validity, PmValidity::Invalid { codes: vec![PmCode::PmCaptureTooShort] });
    assert_eq!(s.check_invariants(), Ok(()));
}

fn without_sha(s: &PmSummary) -> serde_json::Value {
    let mut v = serde_json::to_value(s).unwrap();
    v["csv_sha256"] = serde_json::Value::Null;
    v
}

/// S5-16: `Intel_XEFG` tokens give the same summary except `csv_sha256`;
/// S5-20: the UTF-8 BOM + CRLF variant parses identically too.
#[test]
fn s5_16_spelling_and_bom_crlf_variants() {
    let base = ingest_bytes(&bytes("xefg2x.csv")).unwrap();
    let spelled = text("xefg2x.csv").replace("Intel XeSS-FG", "Intel_XEFG");
    let s2 = ingest_bytes(spelled.as_bytes()).unwrap();
    assert_eq!(without_sha(&s2.summary), without_sha(&base.summary));
    assert_ne!(s2.summary.csv_sha256, base.summary.csv_sha256);
    let bom = format!("\u{FEFF}{}", text("xefg2x.csv").replace('\n', "\r\n"));
    let s3 = ingest_tmp(bom.as_bytes()).unwrap();
    assert_eq!(without_sha(&s3.summary), without_sha(&base.summary));
    assert_eq!(s3.private, base.private);
    assert_eq!(s3.summary.csv_sha256.as_str(), mbench_detect::fsread::sha256_bytes(bom.as_bytes()));
}

/// S5-17 (ingest side; `fg_evidence` is session B): FG off → no generated rows.
#[test]
fn s5_17_fg_off_counts() {
    let s = ingest_file(&fixture("fgoff.csv"), &req()).unwrap().summary;
    assert_eq!(s.validity, PmValidity::Valid);
    assert_eq!((s.n_application, s.n_generated()), (721, Some(0)));
    assert_eq!(s.n_app_intervals, 720);
    assert!(approx(s.app_fps, 60.0));
}

/// S5-18 (ingest side): AFMF / FSR-FG / Unknown rows count into their fields.
#[test]
fn s5_18_amd_and_unknown_counts() {
    let s = ingest_file(&fixture("amdmix.csv"), &req()).unwrap().summary;
    assert_eq!((s.n_application, s.n_amd_afmf, s.n_amd_fsr_fg, s.n_unknown, s.n_intel_xefg), (360, 181, 179, 1, 0));
    assert_eq!(s.n_generated(), Some(360));
}

/// S5-19: two PIDs without `--pid` → `PM_CSV_MULTI_PID` (exit 5); with
/// `--pid` the dominant swap chain is kept and the others are counted.
#[test]
fn s5_19_multi_pid_and_swap_chain() {
    let e = ingest_file(&fixture("multi.csv"), &req()).unwrap_err();
    assert_eq!((e.code(), e.exit()), ("PM_CSV_MULTI_PID", 5));
    let mut r = req();
    r.pid = Some(4242);
    let c = ingest_file(&fixture("multi.csv"), &r).unwrap();
    let s = &c.summary;
    assert_eq!((s.n_rows, s.n_other_pid, s.n_other_swapchain), (801, 30, 50));
    assert_eq!((s.n_application, s.n_intel_xefg), (360, 361));
    assert!((s.duration_ms - 12000.0).abs() <= 1e-9);
    assert_eq!(s.validity, PmValidity::Valid);
    // Same kept series as the single-chain file; the chain list (diagnostics) also
    // counts the other swap chain of the pid, never the other pid.
    let single = ingest_bytes(&bytes("xefg2x.csv")).unwrap().private.series;
    let mut multi = c.private.series.clone();
    assert_eq!(single.chains.len(), 1);
    assert_eq!(multi.chains.iter().filter(|k| !k.kept).map(|k| k.rows).sum::<u64>(), 50);
    assert_eq!(multi.chains.iter().filter(|k| k.kept).map(|k| k.rows).collect::<Vec<_>>(), vec![single.chains[0].rows]);
    multi.chains = single.chains.clone();
    assert_eq!(multi, single);
}

/// Replace the field at `col` (0-based) of data row `row` (0-based).
fn edit_field(t: &str, row: usize, col: usize, value: &str) -> String {
    let mut lines: Vec<String> = t.lines().map(str::to_string).collect();
    let mut f: Vec<String> = lines[row + 1].split(',').map(str::to_string).collect();
    f[col] = value.to_string();
    lines[row + 1] = f.join(",");
    format!("{}\n", lines.join("\n"))
}

fn col(name: &str) -> usize {
    PM261_HEADER_MBENCH.split(',').position(|c| c == name).unwrap()
}

/// S5-20 whole-file rejections: each exit 5 with the exact code, no panic.
#[test]
fn s5_20_file_level_rejections() {
    let t = text("xefg2x.csv");
    let h = PM261_HEADER_MBENCH;
    let body: String = t.lines().skip(1).map(|l| format!("{l}\n")).collect();
    let with_header = |nh: &str| format!("{nh}\n{body}");
    let mut long = t.clone();
    long.push_str(&"1".repeat(5 * 1024));
    long.push('\n');
    let cases: Vec<(&str, Vec<u8>, &str)> = vec![
        ("unknown column Foo", with_header(&format!("{h},Foo")).into_bytes(), "PM_CSV_UNKNOWN_COLUMN"),
        ("duplicate FrameType", with_header(&format!("{h},FrameType")).into_bytes(), "PM_CSV_DUP_COLUMN"),
        ("missing MsBetweenAppStart", with_header(&h.replace(",MsBetweenAppStart", "")).into_bytes(), "PM_CSV_MISSING_COLUMN"),
        ("v1 header", b"Application,ProcessID,SwapChainAddress,Runtime,SyncInterval,PresentFlags,Dropped,TimeInSeconds,msInPresentAPI,msBetweenPresents\nx,1,0x1,DXGI,1,0,0,1.0,1.0,1.0\n".to_vec(), "PM_CSV_UNSUPPORTED_LAYOUT"),
        ("v2 header", b"Application,ProcessID,SwapChainAddress,PresentRuntime,SyncInterval,PresentFlags,FrameType,CPUStartQPC,FrameTime,CPUBusy,CPUWait,DisplayedTime\n".to_vec(), "PM_CSV_UNSUPPORTED_LAYOUT"),
        ("TimeInDateTime", with_header(&h.replace("TimeInQPC", "TimeInDateTime")).into_bytes(), "PM_CSV_UNSUPPORTED_LAYOUT"),
        ("quoted field", edit_field(&t, 5, 0, "\"x.exe\"").into_bytes(), "PM_CSV_QUOTED"),
        ("UTF-16 BOM", {
            let mut v = vec![0xFF, 0xFE];
            for u in h.encode_utf16() {
                v.extend_from_slice(&u.to_le_bytes());
            }
            v
        }, "PM_CSV_ENCODING"),
        ("NUL byte", edit_field(&t, 5, 0, "x\0.exe").into_bytes(), "PM_CSV_ENCODING"),
        ("non-UTF-8 name", {
            let mut v = edit_field(&t, 5, 0, "QQQ").into_bytes();
            let i = v.windows(3).position(|w| w == b"QQQ").unwrap();
            v[i] = 0xC3;
            v[i + 1] = 0x28;
            v
        }, "PM_CSV_ENCODING"),
        ("5 KiB line", long.into_bytes(), "PM_CSV_LINE_TOO_LONG"),
        ("header only", format!("{h}\r\n").into_bytes(), "PM_CAPTURE_TOO_SHORT"),
        ("empty file", Vec::new(), "PM_CSV_EMPTY"),
    ];
    for (name, b, want) in cases {
        assert_eq!(code_of(ingest_tmp(&b)), (want.to_string(), 5), "{name}");
    }
}

/// S5-20 row-level cases: one bad field makes its row unparsed; in this
/// 721-row file a single unparsed row already exceeds 0.1 %, so the capture
/// is INVALID(`PM_CSV_TOO_MANY_BAD_ROWS`). Includes SEC5-10's `+5` in
/// `ProcessID`.
#[test]
fn s5_20_row_level_cases() {
    let t = text("xefg2x.csv");
    let mbp = col("MsBetweenPresents");
    let cases: Vec<(&str, String)> = vec![
        ("inf", edit_field(&t, 7, mbp, "inf")),
        ("NaN", edit_field(&t, 7, mbp, "NaN")),
        ("1e5", edit_field(&t, 7, mbp, "1e5")),
        ("+3", edit_field(&t, 7, mbp, "+3")),
        ("0x10", edit_field(&t, 7, mbp, "0x10")),
        ("negative MsBetweenPresents", edit_field(&t, 7, mbp, "-1.0")),
        ("NA in MsBetweenAppStart", edit_field(&t, 7, col("MsBetweenAppStart"), "NA")),
        ("+5 in ProcessID", edit_field(&t, 7, col("ProcessID"), "+5")),
        ("ProcessID over u32", edit_field(&t, 7, col("ProcessID"), "4294967296")),
        ("swap chain over 16 digits", edit_field(&t, 7, col("SwapChainAddress"), "0x11112222333344445")),
        ("field count", edit_field(&t, 7, col("DisplayTimeAbs"), "NA,NA")),
        ("Intel XeSS-FG2", edit_field(&t, 6, col("FrameType"), "Intel XeSS-FG2")),
    ];
    for (name, f) in cases {
        let s = ingest_bytes(f.as_bytes()).unwrap().summary;
        assert_eq!(s.n_unparsed, 1, "{name}");
        assert_eq!(s.validity, PmValidity::Invalid { codes: vec![PmCode::PmCsvTooManyBadRows] }, "{name}");
        assert_eq!(s.check_invariants(), Ok(()), "{name}");
        assert_eq!(s.flags.contains(&PmCode::PmFrametypeUnrecognised), name == "Intel XeSS-FG2", "{name}");
    }
}

/// §5.2 totals rule on a large file: 101 bad rows of 120,000 (0.08 %) still
/// fail on the absolute bound; 100 bad rows pass the totals rule.
#[test]
fn s5_20_totals_rule() {
    let mut s = format!("{PM261_HEADER_MBENCH}\n");
    let mut q = 600_000_000u64;
    for i in 0..120_000u64 {
        let kind = if i % 2 == 0 { "Intel XeSS-FG" } else { "Application" };
        let mbp = if (1..=101).contains(&i) { "inf" } else { "16.666666667" };
        s.push_str(&format!("x.exe,4242,0x1A2B3C,DXGI,1,0,0,Composed: Flip,{kind},{q},NA,{mbp},16.666666667,0.25,0.5,5.0,{},1.0,1.5,1.5,0.75,4.25,4.25,0.125,NA,NA,NA,NA\n", q - 50));
        q += 100_000;
    }
    let r = ingest_bytes(s.as_bytes()).unwrap().summary;
    assert_eq!(r.n_unparsed, 101);
    assert_eq!(r.validity, PmValidity::Invalid { codes: vec![PmCode::PmCsvTooManyBadRows] });
    let s100 = s.replacen(",inf,", ",16.666666667,", 1);
    let r = ingest_bytes(s100.as_bytes()).unwrap().summary;
    assert_eq!(r.n_unparsed, 100);
    assert_eq!(r.validity, PmValidity::Valid);
}

/// SEC5-10: a QPC step back → INVALID(`PM_TIME_NONMONOTONIC`), never a wrap
/// (no huge duration). Also run under `cargo test --release`.
#[test]
fn sec5_10_qpc_step_back_no_wrap() {
    let t = text("xefg2x.csv");
    // Row 5 earlier than row 0 (the first kept row): checked_sub fails.
    let f = edit_field(&t, 5, col("TimeInQPC"), "1");
    let s = ingest_bytes(f.as_bytes()).unwrap().summary;
    match &s.validity {
        PmValidity::Invalid { codes } => assert!(codes.contains(&PmCode::PmTimeNonmonotonic), "{codes:?}"),
        v => panic!("{v:?}"),
    }
    assert!(s.duration_ms <= 12000.0 + 1e-9, "no wrap: {}", s.duration_ms);
    assert_eq!(s.check_invariants(), Ok(()));
    // A step back inside the chain that is still after the first row.
    let f = edit_field(&t, 9, col("TimeInQPC"), "600000001");
    let s = ingest_bytes(f.as_bytes()).unwrap().summary;
    assert!(matches!(&s.validity, PmValidity::Invalid { codes } if codes == &vec![PmCode::PmTimeNonmonotonic]), "{:?}", s.validity);
    // u64::MAX followed by a normal value: no overflow, no wrap.
    let f = edit_field(&t, 3, col("TimeInQPC"), &u64::MAX.to_string());
    let s = ingest_bytes(f.as_bytes()).unwrap().summary;
    assert!(matches!(&s.validity, PmValidity::Invalid { codes } if codes.contains(&PmCode::PmTimeNonmonotonic)));
}

/// S5-20: a 300 MiB sparse file → `PM_CSV_TOO_LARGE` from the metadata,
/// without a full read.
#[test]
fn s5_20_sparse_too_large() {
    let t = tk::temp();
    let p = tk::sparse(t.path(), "big.csv", 300 * 1024 * 1024);
    let start = std::time::Instant::now();
    let e = ingest_file(&p, &req()).unwrap_err();
    assert_eq!((e.code(), e.exit()), ("PM_CSV_TOO_LARGE", 5));
    assert!(start.elapsed() < std::time::Duration::from_secs(2), "no full read");
}

/// A reader that yields a header then `rows` lines of `x` (each unparsed).
struct Gen {
    head: Vec<u8>,
    pos: usize,
    left: u64,
}

impl Read for Gen {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let mut n = 0;
        while n + 2 <= buf.len() {
            if self.pos < self.head.len() {
                buf[n] = self.head[self.pos];
                self.pos += 1;
                n += 1;
            } else if self.left > 0 {
                buf[n] = b'x';
                buf[n + 1] = b'\n';
                self.left -= 1;
                n += 2;
            } else {
                break;
            }
        }
        Ok(n)
    }
}

/// S5-20: 2,000,001 data rows → `PM_CSV_TOO_MANY_ROWS`; exactly 2,000,000 is
/// read (and then fails the totals rule, not the cap).
#[test]
fn s5_20_too_many_rows() {
    let head = format!("{PM261_HEADER_MBENCH}\n").into_bytes();
    let e = ingest_reader(Gen { head: head.clone(), pos: 0, left: MAX_DATA_ROWS + 1 }, &req()).unwrap_err();
    assert_eq!((e.code(), e.exit()), ("PM_CSV_TOO_MANY_ROWS", 5));
    let s = ingest_reader(Gen { head, pos: 0, left: MAX_DATA_ROWS }, &req()).unwrap().summary;
    assert_eq!((s.n_rows, s.n_unparsed), (MAX_DATA_ROWS, MAX_DATA_ROWS));
}

/// SEC5-10: `csv_sha256` equals the SHA-256 of the file bytes as read.
#[test]
fn sec5_10_sha_of_bytes_read() {
    for f in ["xefg2x.csv", "multi.csv"] {
        let mut r = req();
        r.pid = Some(4242);
        let s = ingest_file(&fixture(f), &r).unwrap().summary;
        assert_eq!(s.csv_sha256.as_str(), mbench_detect::fsread::sha256_bytes(&bytes(f)), "{f}");
    }
}

/// §5.1: a `pm capture` file must carry the pinned header byte for byte;
/// a UTF-8 BOM (real 2.6.1 files have one) is not a difference.
#[test]
fn pinned_header_and_provenance() {
    let mut r = req();
    r.pinned_header = Some(PM261_HEADER_MBENCH);
    r.pid = Some(4242);
    r.provenance = PmProvenance::MbenchCapture { exe_sha256: SafeHex::new(&mbench_detect::fsread::hex(&mbench_presentmon::pin::Pin::PRESENTMON.sha256)).unwrap() };
    let bom = format!("\u{FEFF}{}", text("xefg2x.csv").replace('\n', "\r\n"));
    let s = ingest_reader(bom.as_bytes(), &r).unwrap().summary;
    assert_eq!(s.provenance, r.provenance);
    assert_eq!(s.validity, PmValidity::Valid);
    let drift = text("xefg2x.csv").replacen("MsFlipDelay", "MsFlipDelayX", 1);
    let e = ingest_reader(drift.as_bytes(), &r).unwrap_err();
    assert_eq!((e.code(), e.exit()), ("PM_CSV_HEADER_DRIFT", 5));
    assert!(e.message().contains("first difference at index 26"), "{}", e.message());
}

/// No `FrameType` column: ingest succeeds with `PM_NO_FRAMETYPE`, rows
/// count as application rows; `TimeInMs` files need no QPC frequency.
#[test]
fn no_frametype_and_time_in_ms() {
    let t = text("fgoff.csv");
    let mut out = Vec::new();
    let ft = col("FrameType");
    let tq = col("TimeInQPC");
    for (i, l) in t.lines().enumerate() {
        let mut f: Vec<String> = l.split(',').map(str::to_string).collect();
        if i == 0 {
            f[tq] = "TimeInMs".into();
        } else {
            let q: u64 = f[tq].parse().unwrap();
            f[tq] = format!("{:.4}", (q - 600_000_000) as f64 / 6000.0 + 100.0);
        }
        f.remove(ft);
        out.push(f.join(","));
    }
    let s = ingest_bytes(format!("{}\n", out.join("\n")).as_bytes()).unwrap().summary;
    assert_eq!(s.flags, vec![PmCode::PmNoFrametype]);
    assert!(!s.frame_type_tracked);
    assert_eq!(s.time_unit, PmTimeUnit::Ms);
    assert_eq!(s.n_application, 721);
    assert!((s.duration_ms - 12000.0).abs() <= 1e-6, "{}", s.duration_ms);
    assert_eq!(s.validity, PmValidity::Valid);
    let mut q = req();
    q.qpc.assumed = true;
    let s = ingest_reader(&bytes("xefg2x.csv")[..], &q).unwrap().summary;
    assert_eq!(s.flags, vec![PmCode::PmQpcFreqAssumed]);
}

/// S5-22 (summary side): the shareable summary of a capture whose process
/// name holds a user-profile-like string and whose swap chain is
/// `0xDEADBEEF` contains neither, nor the PID; the privacy self-test passes
/// on it, and catches the profile path when it is injected.
#[test]
fn s5_22_summary_privacy() {
    let name = "C__Users_SomeName_x.exe";
    let f = text("xefg2x.csv").replace("lbench-fixture.exe", name).replace("0x1A2B3C", "0xDEADBEEF");
    let c = ingest_bytes(f.as_bytes()).unwrap();
    let j = serde_json::to_vec(&c.summary).unwrap();
    let js = String::from_utf8(j.clone()).unwrap();
    for needle in [name, "SomeName", "DEADBEEF", "deadbeef", "3735928559", "4242"] {
        assert!(!js.contains(needle), "{needle} in {js}");
    }
    let mut n = Needles::base();
    n.add(NeedleKind::Username, "SomeName");
    n.add(NeedleKind::UserProfile, "C:\\Users\\SomeName");
    assert!(n.self_test(&j).is_empty());
    let mut v: serde_json::Value = serde_json::from_slice(&j).unwrap();
    v["csv_sha256"] = serde_json::json!("C:\\Users\\SomeName\\x.csv");
    assert!(!n.self_test(&serde_json::to_vec(&v).unwrap()).is_empty());
    // The private series has numbers only: no name, chain or PID either.
    let p = serde_json::to_string(&c.private).unwrap();
    for needle in [name, "DEADBEEF", "deadbeef", "3735928559", "4242"] {
        assert!(!p.contains(needle), "{needle} in private");
    }
}

/// SEC5-13 (library side): a header column equal to the user-name needle is
/// reported by index only; the error's code, message and debug form do not
/// contain it.
#[test]
fn sec5_13_no_column_name_echo() {
    let needle = std::env::var("USERNAME").unwrap_or_else(|_| "SomeName".into());
    let f = format!("{PM261_HEADER_MBENCH},{needle}\n");
    let e = ingest_tmp(f.as_bytes()).unwrap_err();
    assert_eq!(e.code(), "PM_CSV_UNKNOWN_COLUMN");
    let all = format!("{} {} {e:?}", e.code(), e.message());
    assert!(!all.to_lowercase().contains(&needle.to_lowercase()), "{all}");
    assert!(all.contains("index 28"), "{all}");
}

/// Path refusals: not absolute, a folder, a missing file, a junction.
#[test]
fn path_refusals() {
    let t = tk::temp();
    let e = ingest_file(Path::new("rel\\x.csv"), &req()).unwrap_err();
    assert_eq!((e.code(), e.exit()), ("PM_CSV_PATH_REJECTED", 2));
    let e = ingest_file(Path::new("\\\\server\\share\\x.csv"), &req()).unwrap_err();
    assert_eq!(e.code(), "PM_CSV_PATH_REJECTED");
    let e = ingest_file(&t.path().join("absent.csv"), &req()).unwrap_err();
    assert_eq!((e.code(), e.exit()), ("PM_CSV_NOT_FOUND", 2));
    let d = tk::mkdir(t.path(), "dir.csv");
    let e = ingest_file(&d, &req()).unwrap_err();
    assert_eq!((e.code(), e.exit()), ("PM_CSV_NOT_REGULAR", 3));
    let target = tk::mkdir(t.path(), "real");
    tk::copy(&fixture("xefg2x.csv"), &target.join("x.csv"));
    tk::junction(&t.path().join("j"), &target);
    // Through a junctioned folder the file itself is plain; a junction as
    // the input is refused.
    let e = ingest_file(&t.path().join("j"), &req()).unwrap_err();
    assert_eq!(e.code(), "PM_CSV_NOT_REGULAR");
}
