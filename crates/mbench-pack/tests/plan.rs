// SPDX-License-Identifier: GPL-3.0-or-later
//! V1-3 A3: plan round trip, one fixture per layout rule (SECV13-4), the
//! environment checks (E1-E8), the digest fixtures (SECV13-5), the arm event
//! (SECV13-2), the nonce (SECV13-11) and R1.2a's flag flip without CRC.

use mbench_pack::arm::{create_arm_event, event_exists};
use mbench_pack::corpus;
use mbench_pack::manifest::{self, Manifest};
use mbench_pack::nonce::new_nonce;
use mbench_pack::pack::{compile, Compiled, ProbeMode, ProbeStep};
use mbench_pack::plan::{self, check_env, decode, encode, encode_raw, fix_crc, plan_crc, EncodeParams, EnvInputs, PlanCode};
use mbench_pack::{testpacks, vocab, Code};
use sha2::{Digest, Sha256};

fn m() -> &'static Manifest {
    manifest::builtin()
}

fn compiled() -> Compiled {
    let f = testpacks::files(&testpacks::PROBE_A).unwrap();
    compile(&f, m(), vocab::builtin(), &ProbeMode::On { step: ProbeStep::Corpus }).unwrap()
}

fn params() -> EncodeParams {
    EncodeParams { nonce: [7; 16], issued_at_ms: 1_800_000_000_000, offline_asserted: true }
}

fn valid() -> Vec<u8> {
    encode(&compiled(), m(), &params()).unwrap().bytes
}

fn code_of(b: &[u8]) -> PlanCode {
    match decode(b, m()) {
        Ok(_) => PlanCode::Ok,
        Err(c) => c,
    }
}

/// Mutate a valid plan and recompute its CRC.
fn mutated(f: impl Fn(&mut Vec<u8>)) -> PlanCode {
    let mut b = valid();
    f(&mut b);
    fix_crc(&mut b);
    code_of(&b)
}

const R0: usize = plan::HEADER_SIZE;

#[test]
fn a3_round_trip() {
    let c = compiled();
    let e = encode(&c, m(), &params()).unwrap();
    assert_eq!(e.sha256, <[u8; 32]>::from(Sha256::digest(&e.bytes)));
    let p = decode(&e.bytes, m()).unwrap();
    assert_eq!(p.records, c.records);
    assert_eq!(p.nonce, [7; 16]);
    assert_eq!(p.probe_enabled, 1);
    assert_eq!(p.offline_asserted, 1);
    assert_eq!(p.manifest_hash, m().sha256);
    assert_eq!(p.pack_sha256, c.pack_sha256);
    assert_eq!(p.game_build_ts, 1_794_606_036);
    // SECVS-8: expiry from the worst-case length (strictly above the expected one).
    assert!(c.worst_run_ms > c.max_run_ms);
    assert_eq!(p.expiry_ms, 1_800_000_000_000 + c.worst_run_ms + plan::EXPIRY_MARGIN_MS);
    assert_eq!(encode_raw(&p, m()), e.bytes);
    assert_eq!(e.bytes.len(), plan::HEADER_SIZE + c.records.len() * plan::record_size(m()));
}

#[test]
fn a3_encoder_refusals() {
    let c = compiled();
    assert_eq!(encode(&c, m(), &EncodeParams { nonce: [0; 16], ..params() }).unwrap_err().code, Code::NonceZero);
    let long = Compiled { worst_run_ms: plan::EXPIRY_CAP_MS - plan::EXPIRY_MARGIN_MS + 1, ..c.clone() };
    assert_eq!(encode(&long, m(), &params()).unwrap_err().code, Code::PlanTime);
    let edge = Compiled { worst_run_ms: plan::EXPIRY_CAP_MS - plan::EXPIRY_MARGIN_MS, ..c.clone() };
    // SECVS-8: the expected length never decides expiry.
    let expected_only = Compiled { max_run_ms: plan::EXPIRY_CAP_MS, ..edge.clone() };
    assert!(encode(&expected_only, m(), &params()).is_ok());
    assert!(encode(&edge, m(), &params()).is_ok(), "exactly 6 h is allowed");
    let empty = Compiled { records: Vec::new(), ..c };
    assert_eq!(encode(&empty, m(), &params()).unwrap_err().code, Code::PlanCount);
}

#[test]
fn a3_one_fixture_per_layout_rule() {
    use PlanCode::*;
    let rs = plan::record_size(m());
    let max = plan::max_records(m()) as u32;
    assert_eq!(code_of(&valid()[..127]), PlanSize);
    assert_eq!(code_of(&vec![0u8; 131_073]), PlanSize);
    assert_eq!(code_of(&vec![0u8; plan::MAX_FILE + 1]), PlanSize);
    assert_eq!(mutated(|b| b[0] = b'X'), PlanMagic);
    assert_eq!(mutated(|b| b[8..10].copy_from_slice(&0u16.to_le_bytes())), PlanVersion);
    // V1-8 (SECMO-3): the version is 2; a version-1 plan is refused. S-GENERIC v2: version 3 is the
    // family plan (header 144), so version 3 with a 128-byte header is PLAN_HEADER; version 4 is refused.
    assert_eq!(mutated(|b| b[8..10].copy_from_slice(&1u16.to_le_bytes())), PlanVersion);
    assert_eq!(mutated(|b| b[8..10].copy_from_slice(&3u16.to_le_bytes())), PlanHeader);
    assert_eq!(mutated(|b| b[8..10].copy_from_slice(&4u16.to_le_bytes())), PlanVersion);
    assert_eq!(mutated(|b| b[10..12].copy_from_slice(&64u16.to_le_bytes())), PlanHeader);
    assert_eq!(mutated(|b| b[12..14].copy_from_slice(&(rs as u16 - 1).to_le_bytes())), PlanHeader);
    assert_eq!(mutated(|b| b[14] = 2), PlanFlag);
    assert_eq!(mutated(|b| b[15] = 2), PlanFlag);
    assert_eq!(mutated(|b| b[16..20].copy_from_slice(&0u32.to_le_bytes())), PlanCount);
    assert_eq!(mutated(|b| b[16..20].copy_from_slice(&(max + 1).to_le_bytes())), PlanCount);
    assert_eq!(mutated(|b| b.push(0)), PlanLength);
    assert_eq!(mutated(|b| {
        b.pop();
    }), PlanLength);
    let mut b = valid();
    b[20] ^= 1;
    assert_eq!(code_of(&b), PlanCrc);
    let mut b = valid();
    let crc_unzeroed = plan::crc32(&b);
    b[20..24].copy_from_slice(&crc_unzeroed.to_le_bytes());
    assert_ne!(crc_unzeroed, plan_crc(&b));
    assert_eq!(code_of(&b), PlanCrc, "CRC computed without zeroing its own field");
    assert_eq!(mutated(|b| b[24..32].fill(0)), PlanHeader);
    assert_eq!(mutated(|b| b[32..40].fill(0)), PlanTime);
    assert_eq!(mutated(|b| {
        let i: [u8; 8] = b[32..40].try_into().unwrap();
        b[40..48].copy_from_slice(&i);
    }), PlanTime);
    assert_eq!(mutated(|b| {
        let i = u64::from_le_bytes(b[32..40].try_into().unwrap());
        b[40..48].copy_from_slice(&(i - 1).to_le_bytes());
    }), PlanTime);
    assert_eq!(mutated(|b| {
        let i = u64::from_le_bytes(b[32..40].try_into().unwrap());
        b[40..48].copy_from_slice(&(i + plan::EXPIRY_CAP_MS + 1).to_le_bytes());
    }), PlanTime);
    assert_eq!(mutated(|b| {
        let i = u64::from_le_bytes(b[32..40].try_into().unwrap());
        b[40..48].copy_from_slice(&(i + plan::EXPIRY_CAP_MS).to_le_bytes());
    }), Ok, "expiry exactly issued + 6 h is accepted");
    assert_eq!(mutated(|b| b[48..64].fill(0)), PlanNonceZero);
    // V1-8 (SECMO-3): byte 3 is the record kind: a teleport as a path key is
    // PLAN_RECORD (its own field rule), and any kind above 3 is PLAN_RECORD.
    // v0.3: kind 3 (settle) on the teleport record: its cells are not a
    // settle cell 0 (bytes past 2 set: PLAN_PAD).
    assert_eq!(mutated(|b| b[R0 + 3] = 1), PlanRecord);
    assert_eq!(mutated(|b| b[R0 + 3] = 2), PlanRecord);
    assert_eq!(mutated(|b| b[R0 + 3] = 3), PlanPad);
    assert_eq!(mutated(|b| b[R0 + 3] = 4), PlanRecord);
    assert_eq!(mutated(|b| b[R0 + 3] = 0xFF), PlanRecord);
    // The first record is `teleport` (9 cells); the last record has fewer: an unused cell byte.
    // V1-5b.1: the used count is in cells (2-cell args), not args.
    let last = R0 + (decode(&valid(), m()).unwrap().records.len() - 1) * rs;
    let used = mbench_pack::manifest::cell_count(&m().exec(u16::from_le_bytes([valid()[last], valid()[last + 1]]) as usize).unwrap().args);
    assert!(used < m().k);
    assert_eq!(mutated(|b| b[last + plan::RECORD_PREFIX + used * 8] = 1), PlanPad);
    assert_eq!(mutated(|b| b[R0..R0 + 2].copy_from_slice(&(m().table.len() as u16).to_le_bytes())), PlanIndex);
    // teleport (index 0) -> clock (index 1): same budget class, other id.
    assert_eq!(mutated(|b| b[R0..R0 + 2].copy_from_slice(&1u16.to_le_bytes())), PlanIndexId);
    // V1-5b.1: teleport cell 1 is the entity's high cell (Director-owned): any value is ARG_DOMAIN.
    assert_eq!(mutated(|b| b[R0 + 32..R0 + 40].copy_from_slice(&(f32::NAN.to_bits() as u64).to_le_bytes())), ArgDomain);
    assert_eq!(mutated(|b| b[R0 + 24] = 1), ArgDomain, "a value in a Director handle cell");
    // V1-5b.1: teleport cell 2 is the v3 x | y cell: a NaN x half or a NaN y half is ARG_DOMAIN.
    assert_eq!(mutated(|b| b[R0 + 40..R0 + 44].copy_from_slice(&f32::NAN.to_bits().to_le_bytes())), ArgDomain, "v3 x half");
    assert_eq!(mutated(|b| b[R0 + 44..R0 + 48].copy_from_slice(&f32::NAN.to_bits().to_le_bytes())), ArgDomain, "v3 y half");
}

fn env_for(b: &[u8]) -> EnvInputs {
    let p = decode(b, m()).unwrap();
    EnvInputs { plan_sha256: Sha256::digest(b).into(), env_nonce: Some(p.nonce), event_exists: true, now_ms: p.issued_at_ms + 5, build_ts: m().pe_timestamp, manifest_hash: m().sha256 }
}

fn env_code(b: &[u8], e: &EnvInputs) -> PlanCode {
    let p = decode(b, m()).unwrap();
    match check_env(b, &p, m(), e) {
        Ok(()) => PlanCode::Ok,
        Err(c) => c,
    }
}

#[test]
fn a3_check_env_each_rule_refuses_and_passes() {
    use PlanCode::*;
    let b = valid();
    let e = env_for(&b);
    let p = decode(&b, m()).unwrap();
    assert_eq!(env_code(&b, &e), Ok);
    assert_eq!(env_code(&b, &EnvInputs { plan_sha256: [1; 32], ..e.clone() }), PlanDigest);
    assert_eq!(env_code(&b, &EnvInputs { env_nonce: None, ..e.clone() }), NonceMismatch);
    assert_eq!(env_code(&b, &EnvInputs { env_nonce: Some([8; 16]), ..e.clone() }), NonceMismatch);
    assert_eq!(env_code(&b, &EnvInputs { event_exists: false, ..e.clone() }), HostLost);
    assert_eq!(env_code(&b, &EnvInputs { now_ms: p.issued_at_ms - plan::CLOCK_SKEW_MS - 1, ..e.clone() }), PlanNotYet);
    assert_eq!(env_code(&b, &EnvInputs { now_ms: p.issued_at_ms - plan::CLOCK_SKEW_MS, ..e.clone() }), Ok);
    assert_eq!(env_code(&b, &EnvInputs { now_ms: p.expiry_ms, ..e.clone() }), PlanExpired);
    assert_eq!(env_code(&b, &EnvInputs { now_ms: p.expiry_ms - 1, ..e.clone() }), Ok);
    assert_eq!(env_code(&b, &EnvInputs { build_ts: 1, ..e.clone() }), WrongBuild);
    assert_eq!(env_code(&b, &EnvInputs { manifest_hash: [2; 32], ..e.clone() }), WrongManifest);
    // E6: the real manifest is table_only, so probe_enabled 0 refuses.
    let mut q = p.clone();
    q.probe_enabled = 0;
    let b6 = encode_raw(&q, m());
    assert_eq!(env_code(&b6, &env_for(&b6)), ProofTooLow);
    // E7: no online native in the manifest, so offline_asserted 0 refuses.
    let mut q = p.clone();
    q.offline_asserted = 0;
    let b7 = encode_raw(&q, m());
    assert_eq!(env_code(&b7, &env_for(&b7)), OfflineUnasserted);
    // E8: nine explosions on one frame; four pass.
    let ex = p.records.iter().find(|r| r.budget == manifest::Budget::Explosion as u8).unwrap().clone();
    let mut q = p.clone();
    q.records = vec![ex.clone(); 9];
    let b8 = encode_raw(&q, m());
    assert_eq!(env_code(&b8, &env_for(&b8)), EffectBudget);
    q.records = vec![ex; 4];
    let b8 = encode_raw(&q, m());
    assert_eq!(env_code(&b8, &env_for(&b8)), Ok);
}

#[test]
fn a3_digest_binds_the_header_and_cells() {
    let b = valid();
    let e = env_for(&b);
    // offline_asserted flipped with the CRC recomputed: structurally valid, PLAN_DIGEST.
    for off in [14usize, 15] {
        let mut x = b.clone();
        x[off] ^= 1;
        fix_crc(&mut x);
        assert_eq!(code_of(&x), PlanCode::Ok);
        assert_eq!(env_code(&x, &e), PlanCode::PlanDigest, "flag at {off}");
    }
    // One arg cell changed within its domain (V1-5b.1: teleport's last cell is
    // `f32 -1 0`, pinned -1.0; set it to the bytes of 0.0, still in the domain).
    let mut x = b.clone();
    x[R0 + plan::RECORD_PREFIX + 8 * 8..R0 + plan::RECORD_PREFIX + 9 * 8].copy_from_slice(&u64::from(0.0f32.to_bits()).to_le_bytes());
    fix_crc(&mut x);
    assert_eq!(code_of(&x), PlanCode::Ok);
    assert_eq!(env_code(&x, &e), PlanCode::PlanDigest);
    // R1.2a: flag flipped and CRC not updated.
    let mut x = b.clone();
    x[14] ^= 1;
    assert_eq!(code_of(&x), PlanCode::PlanCrc);
}

#[test]
fn a3_env_cases_table_is_committed_and_named() {
    let gen = corpus::env_cases(m());
    let committed = include_str!("corpus/env-cases");
    assert_eq!(gen, committed.replace("\r\n", "\n"), "regenerate tests/corpus/env-cases (cargo test -p mbench-pack --test plan -- --ignored print_env_cases --nocapture)");
    let want = [
        ("pass", "OK"),
        ("e1-digest-mismatch", "PLAN_DIGEST"),
        ("e1-offline-flag-flipped", "PLAN_DIGEST"),
        ("e2-nonce-absent", "NONCE_MISMATCH"),
        ("e2-nonce-other", "NONCE_MISMATCH"),
        ("e3-event-missing", "HOST_LOST"),
        ("e4-not-yet", "PLAN_NOT_YET"),
        ("e4-skew-edge-pass", "OK"),
        ("e4-expired", "PLAN_EXPIRED"),
        ("e4-last-ms-pass", "OK"),
        ("e5-wrong-build", "WRONG_BUILD"),
        ("e5-wrong-manifest", "WRONG_MANIFEST"),
        ("e6-proof-too-low", "PROOF_TOO_LOW"),
        ("e7-offline-unasserted", "OFFLINE_UNASSERTED"),
        ("e8-effect-budget", "EFFECT_BUDGET"),
        ("e8-budget-edge-pass", "OK"),
        // SECV14-14: malformed env values, each with its exact code.
        ("e1-sha-absent", "PLAN_DIGEST"),
        ("e1-sha-short", "PLAN_DIGEST"),
        ("e1-sha-long", "PLAN_DIGEST"),
        ("e1-sha-uppercase", "PLAN_DIGEST"),
        ("e1-sha-nonhex", "PLAN_DIGEST"),
        ("e1-sha-oversize", "PLAN_DIGEST"),
        ("e1-sha-embedded-nul", "PLAN_DIGEST"),
        ("e2-nonce-short", "NONCE_MISMATCH"),
        ("e2-nonce-long", "NONCE_MISMATCH"),
        ("e2-nonce-uppercase", "NONCE_MISMATCH"),
        ("e2-nonce-nonhex", "NONCE_MISMATCH"),
        ("e2-nonce-oversize", "NONCE_MISMATCH"),
        ("e2-nonce-embedded-nul", "NONCE_MISMATCH"),
        // SECV14-9 (PV14-4): exact budget boundaries.
        ("e8-fires-scene-2-pass", "OK"),
        ("e8-fires-scene-3-over", "EFFECT_BUDGET"),
        ("e8-fires-plan-8-pass", "OK"),
        ("e8-fires-plan-9-over", "EFFECT_BUDGET"),
        ("e8-fires-max-children-0-pass", "OK"),
        ("e8-spawns-scene-16-pass", "OK"),
        ("e8-spawns-scene-17-over", "EFFECT_BUDGET"),
        ("e8-spawns-plan-460-pass", "OK"),
        ("e8-spawns-plan-461-over", "EFFECT_BUDGET"),
        ("e8-explosions-cross-scene-over", "EFFECT_BUDGET"),
        ("e8-explosions-cross-scene-pass", "OK"),
        // MO-4 (SECMO4-2): at most 24 explosions per plan.
        ("e8-explosions-plan-48-pass", "OK"),
        ("e8-explosions-plan-49-over", "EFFECT_BUDGET"),
    ];
    let lines: Vec<&str> = gen.lines().filter(|l| !l.starts_with('#')).collect();
    assert_eq!(lines.len(), want.len());
    for (l, (name, code)) in lines.iter().zip(want) {
        let f: Vec<&str> = l.split('\t').collect();
        assert_eq!((f[0], f[8]), (name, code));
    }
}

#[test]
#[ignore]
fn print_env_cases() {
    print!("{}", corpus::env_cases(m()));
}

#[test]
fn a3_arm_event() {
    let n = new_nonce().unwrap();
    assert!(!event_exists(&n));
    let ev = create_arm_event(&n).unwrap();
    assert!(ev.not_inheritable(), "HANDLE_FLAG_INHERIT must be clear");
    assert!(event_exists(&n));
    assert_eq!(create_arm_event(&n).unwrap_err().code, Code::ArmEventExists);
    assert!(event_exists(&n), "the refused second create must not close the first");
    drop(ev);
    assert!(!event_exists(&n), "OpenEventW must fail after the RAII value drops");
    assert_eq!(create_arm_event(&[0; 16]).unwrap_err().code, Code::NonceZero);
    assert_eq!(mbench_pack::arm::event_name(&[0xab; 16]), format!("Local\\lbench-arm-{}", "ab".repeat(16)));
}

#[test]
fn a3_nonces_are_distinct_and_non_zero() {
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..1000 {
        let n = new_nonce().unwrap();
        assert_ne!(n, [0; 16]);
        assert!(seen.insert(n));
    }
    assert_eq!(mbench_pack::nonce::check_nonce([0; 16]).unwrap_err().code, Code::NonceZero);
}

// ------------------------------------------------------------------ V1-5b.1

use mbench_pack::manifest::{cell_count, ArgShape, CellShape, RAD_BOUND_BITS};

fn exec_action(i: u16) -> String {
    m().exec(i as usize).unwrap().action.clone()
}

fn f32c(f: f32) -> u64 {
    u64::from(f.to_bits())
}

/// The compiled records of one test pack under the corpus probe step.
fn records_of(set: &[(&str, &str)]) -> Vec<plan::Record> {
    let f = testpacks::files(set).unwrap();
    compile(&f, m(), vocab::builtin(), &ProbeMode::On { step: ProbeStep::Corpus }).unwrap().records
}

#[test]
fn v15b1_k_counts_cells() {
    let t = m().entry("teleport").unwrap();
    // G1: the gunfire and walk rows (12 cells each) set K; teleport stays 9 cells.
    assert_eq!(m().k, 12);
    assert_eq!((t.args.len(), cell_count(&t.args)), (7, 9));
    for a in ["gunfire", "walk"] {
        assert_eq!(cell_count(&m().entry(a).unwrap().args), 12, "{a}");
    }
    assert_eq!(plan::record_size(m()), 120);
    // T5 session mode: the 128 KiB plan file (was 64 KiB, 545 records).
    assert_eq!(plan::MAX_FILE, 131_072);
    assert_eq!(plan::max_records(m()), 1091);
}

/// N13: the `camoff` domain (the shoulder camera's offset): x in [-1.5, 1.5],
/// y in [-5, -2] (always behind), z in [0, 2.5]; the bounds inclusive; every
/// closed rig inside; only `cam_attach` takes it (with the camera and the
/// player entity), and `weapon` names the player only.
#[test]
fn n13_camoff_cell_rules() {
    let d = manifest::V3_CAMOFF;
    assert_eq!(manifest::V3_DOMAINS[d as usize].name, "camoff");
    let (xy, z) = (CellShape::V3Xy(d), CellShape::V3Z(d));
    let c = |x: f32, y: f32| f32c(x) | (f32c(y) << 32);
    let ok = |s, v| plan::check_cell(m(), s, v);
    assert_eq!(ok(xy, c(0.8, -3.5)), Ok(()));
    assert_eq!(ok(xy, c(-1.5, -5.0)), Ok(()));
    assert_eq!(ok(xy, c(1.5, -2.0)), Ok(()));
    for (x, y) in [(1.6, -3.5), (-1.6, -3.5), (0.8, -1.9), (0.8, -5.1), (0.8, 3.5), (f32::NAN, -3.5), (0.8, f32::INFINITY)] {
        assert_eq!(ok(xy, c(x, y)), Err(PlanCode::ArgDomain), "{x} {y}");
    }
    assert_eq!(ok(z, f32c(1.2)), Ok(()));
    assert_eq!(ok(z, f32c(0.0)), Ok(()));
    assert_eq!(ok(z, f32c(2.5)), Ok(()));
    assert_eq!(ok(z, f32c(2.6)), Err(PlanCode::ArgDomain));
    assert_eq!(ok(z, f32c(-0.1)), Err(PlanCode::ArgDomain));
    for (_, o) in mbench_pack::pack::SHOULDER_RIGS {
        assert_eq!(ok(xy, c(o[0] as f32, o[1] as f32)), Ok(()));
        assert_eq!(ok(z, f32c(o[2] as f32)), Ok(()));
    }
    let e = m().entry("cam_attach").unwrap();
    assert_eq!(m().shape_text(e), "handle camera,entity player,v3 camoff,bool");
    let w = m().entry("weapon").unwrap();
    assert!(m().shape_text(w).starts_with("entity player,enum weapon,"));
    // A manifest that gives camoff to another native, or a weapon for another entity, is refused.
    let raw = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../manifest/1.0.2.1.toml")).unwrap();
    let bad1 = raw.replacen("args = [\"handle camera\", \"v3 world\"]", "args = [\"handle camera\", \"v3 camoff\"]", 1);
    assert_ne!(bad1, raw);
    assert!(Manifest::parse(&bad1).is_err(), "camoff only on cam_attach");
    let bad2 = raw.replacen("args = [\"entity player\", \"enum weapon\"", "args = [\"entity nobody\", \"enum weapon\"", 1);
    assert_ne!(bad2, raw);
    assert!(Manifest::parse(&bad2).is_err(), "the weapon names the player only");
}

#[test]
fn v15b1_v3_cell_rules() {
    let world = CellShape::V3Xy(0);
    let z = CellShape::V3Z(0);
    let xy = |x: f32, y: f32| f32c(x) | (f32c(y) << 32);
    let ok = |s, c| plan::check_cell(m(), s, c);
    assert_eq!(ok(world, xy(1.5, -2.5)), Ok(()));
    assert_eq!(ok(world, xy(20000.0, -20000.0)), Ok(()));
    assert_eq!(ok(world, xy(-0.0, 0.0)), Ok(()));
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::from_bits(1), f32::from_bits(0x8000_0001), 20000.002, -20000.002] {
        assert_eq!(ok(world, xy(bad, 1.0)), Err(PlanCode::ArgDomain), "x {bad:?}");
        assert_eq!(ok(world, xy(1.0, bad)), Err(PlanCode::ArgDomain), "y {bad:?}");
        assert_eq!(ok(z, f32c(bad)), Err(PlanCode::ArgDomain), "z {bad:?}");
    }
    assert_eq!(ok(z, f32c(5000.0)), Ok(()));
    assert_eq!(ok(z, f32c(-2000.0)), Ok(()));
    assert_eq!(ok(z, f32c(5000.0004)), Err(PlanCode::ArgDomain));
    assert_eq!(ok(z, f32c(1.0) | (1 << 40)), Err(PlanCode::PlanPad), "non-zero z high bytes");
    assert_eq!(ok(z, f32c(f32::NAN) | (1 << 40)), Err(PlanCode::ArgDomain), "value before pad");
    let rot = CellShape::V3Xy(1);
    assert_eq!(ok(rot, xy(f32::from_bits(RAD_BOUND_BITS), -f32::from_bits(RAD_BOUND_BITS))), Ok(()));
    assert_eq!(ok(rot, xy(f32::from_bits(RAD_BOUND_BITS + 1), 0.0)), Err(PlanCode::ArgDomain));
    // V1-8: ids 2 (vel) and 3 (rotkey) exist; 4 is out of range.
    assert_eq!(ok(CellShape::V3Xy(2), 0), Ok(()), "vel");
    assert_eq!(ok(CellShape::V3Xy(2), xy(100.0, -100.0)), Ok(()), "vel bound");
    assert_eq!(ok(CellShape::V3Xy(2), xy(100.00001, 0.0)), Err(PlanCode::ArgDomain), "vel over");
    assert_eq!(ok(CellShape::V3Z(2), f32c(f32::INFINITY)), Err(PlanCode::ArgDomain), "vel inf");
    assert_eq!(ok(CellShape::V3Z(3), f32c(4.0 * f32::from_bits(RAD_BOUND_BITS))), Ok(()), "rotkey yaw 8 pi");
    assert_eq!(ok(CellShape::V3Xy(3), xy(f32::from_bits(RAD_BOUND_BITS + 1), 0.0)), Err(PlanCode::ArgDomain), "rotkey pitch over 2 pi");
    // R21 S4b (SECST-5): id 4 (carvel) exists: xy within +-20, z within +-5; 5 is out of range.
    assert_eq!(ok(CellShape::V3Xy(4), xy(20.0, -20.0)), Ok(()), "carvel xy bound");
    assert_eq!(ok(CellShape::V3Xy(4), xy(20.000002, 0.0)), Err(PlanCode::ArgDomain), "carvel x over");
    assert_eq!(ok(CellShape::V3Xy(4), xy(0.0, -20.000002)), Err(PlanCode::ArgDomain), "carvel y over");
    assert_eq!(ok(CellShape::V3Z(4), f32c(5.0)), Ok(()), "carvel z bound");
    assert_eq!(ok(CellShape::V3Z(4), f32c(-5.0000005)), Err(PlanCode::ArgDomain), "carvel z over");
    assert_eq!(ok(CellShape::V3Z(4), f32c(f32::NAN)), Err(PlanCode::ArgDomain), "carvel NaN");
    assert_eq!(ok(CellShape::V3Xy(5), 0), Err(PlanCode::ArgDomain), "domain id out of range");
}

#[test]
fn v15b1_rad_domain() {
    let r = CellShape::One(ArgShape::Rad);
    let b = RAD_BOUND_BITS;
    assert_eq!(plan::check_cell(m(), r, u64::from(b)), Ok(()), "+2pi");
    assert_eq!(plan::check_cell(m(), r, u64::from(b | 0x8000_0000)), Ok(()), "-2pi");
    assert_eq!(plan::check_cell(m(), r, u64::from(b + 1)), Err(PlanCode::ArgDomain), "next f32 above 2pi");
    assert_eq!(plan::check_cell(m(), r, u64::from((b + 1) | 0x8000_0000)), Err(PlanCode::ArgDomain), "next f32 below -2pi");
    assert_eq!(plan::check_cell(m(), r, f32c(1.0) | (1 << 33)), Err(PlanCode::PlanPad));
    assert_eq!(f32::from_bits(b), std::f64::consts::TAU as f32);
}

#[test]
fn v15b1_entity_cells_zero() {
    for s in [CellShape::EntityLo(0), CellShape::EntityHi(0)] {
        assert_eq!(plan::check_cell(m(), s, 0), Ok(()));
        assert_eq!(plan::check_cell(m(), s, 1), Err(PlanCode::ArgDomain));
        assert_eq!(plan::check_cell(m(), s, 1 << 32), Err(PlanCode::ArgDomain));
    }
    // In a plan: teleport cell 0 or 1 non-zero.
    assert_eq!(mutated(|b| b[R0 + plan::RECORD_PREFIX] = 1), PlanCode::ArgDomain);
    assert_eq!(mutated(|b| b[R0 + plan::RECORD_PREFIX + 8 + 7] = 1), PlanCode::ArgDomain);
}

#[test]
fn v15b1_handle_entity_kind_rules() {
    let swap = |from: &str, to: &str| Manifest::parse(&manifest::MANIFEST_TOML.replacen(from, to, 1));
    assert_eq!(swap("args = [\"entity player\", \"rad\"]", "args = [\"handle player\", \"rad\"]").unwrap_err().code, Code::Manifest, "handle player");
    assert_eq!(swap("args = [\"handle camera\", \"bool\"]\nbudget", "args = [\"entity camera\", \"bool\"]\nbudget").unwrap_err().code, Code::Manifest, "entity camera");
    assert_eq!(swap("returns = \"entity player\"", "returns = \"handle player\"").unwrap_err().code, Code::Manifest, "handle player return");
    assert_eq!(swap("name = \"camera\"\ncells = 1", "name = \"camera\"\ncells = 3").unwrap_err().code, Code::Manifest, "cells 3");
    // SECV15B1-10: the world z upper bound is in the hashed canon.
    assert!(String::from_utf8(m().canon.clone()).unwrap().contains("v3\t0\tworld\tc69c4000\t469c4000\tc69c4000\t469c4000\tc4fa0000\t459c4000\n"));
}

/// SECV15B1-11: a synthetic manifest whose native has a `v3` (2 cells) then
/// an `enum`: the enum's key proof is read from cell 2 (its cell), not cell 1
/// (the arg index, which is the v3 z cell). Key 0 is in_game, key 1 is
/// disputed; the record's z is 0.0 (cell 1 = 0) and its enum cell is 1, so the
/// old arg-index `zip` reads key 0 (in_game) and this test fails.
/// The C twin is `test_v15b1_synthetic_proof` in director/tests/test_main.c.
#[test]
fn v15b1_record_proof_binds_by_cell() {
    let t = manifest::MANIFEST_TOML
        .replacen(
            "args = [\"v3 world\", \"f32 0 500\", \"i32 0 0\"]\nbudget = \"none\"\nproof = \"table_only\"\nproof_source = \"\"",
            "args = [\"v3 world\", \"enum weather\", \"i32 0 0\"]\nbudget = \"none\"\nproof = \"in_game\"\nproof_source = \"synthetic test\"",
            1,
        )
        .replacen("key = \"0x36A83D84\"\nproof = \"table_only\"\nproof_source = \"\"", "key = \"0x36A83D84\"\nproof = \"in_game\"\nproof_source = \"synthetic test\"", 1)
        .replacen("key = \"0x30FDAF5C\"\nproof = \"table_only\"", "key = \"0x30FDAF5C\"\nproof = \"disputed\"", 1);
    assert_eq!(t.matches("synthetic test").count(), 2, "both in_game swaps applied");
    assert!(t.contains("key = \"0x30FDAF5C\"\nproof = \"disputed\""), "disputed swap applied");
    let sm = Manifest::parse(&t).unwrap();
    let index = (0..).map_while(|i| sm.exec(i)).position(|e| e.action == "clear_area").unwrap() as u16;
    let x = 100.0f32.to_bits() as u64;
    let y = (200.0f32.to_bits() as u64) << 32;
    let mut cells = vec![0u64; sm.k];
    cells[0] = x | y; // v3 x|y
    cells[1] = 0; // v3 z = 0.0: the cell the old arg-index zip would read as the enum
    cells[2] = 1; // enum weather key 1 = disputed
    let r = plan::Record { index, budget: 0, kind: plan::KIND_ACTION, scene: 0, every_frames: 0, native_id: 0, at_frame: 0, at_ms: 0, cells: cells.clone() };
    assert_eq!(plan::record_proof(&sm, &r), Some(manifest::Proof::Disputed), "enum key proof read from cell 2");
    // Control: key 0 in cell 2 is in_game, so the native is fully in_game.
    cells[2] = 0;
    let r0 = plan::Record { cells, ..r };
    assert_eq!(plan::record_proof(&sm, &r0), Some(manifest::Proof::InGame), "control: key 0 is in_game");
}

#[test]
fn v15b1_teleport_emit() {
    let recs = records_of(&testpacks::LD3_SMOKE);
    let ti = recs.iter().position(|r| exec_action(r.index) == "teleport").unwrap();
    let (t, h) = (&recs[ti], &recs[ti + 1]);
    let (x, y, z) = (1111.125f32, -2222.25f32, 33.5f32);
    let anchors = testpacks::LD3_SMOKE[1].1;
    assert!(anchors.contains("pos = [1111.125, -2222.25, 33.5]"), "the smoke anchor");
    assert_eq!(t.cells, vec![0, 0, f32c(x) | (f32c(y) << 32), f32c(z), 0, 0, 0, 0, f32c(-1.0), 0, 0, 0]);
    assert_eq!(exec_action(h.index), "heading");
    let deg: f64 = anchors.split("heading_deg = ").nth(1).unwrap().split(|c: char| c != '.' && !c.is_ascii_digit()).next().unwrap().parse().unwrap();
    let rad = (deg * std::f64::consts::PI / 180.0) as f32;
    assert_eq!(h.cells[..3], [0, 0, f32c(rad)]);
    assert!(h.cells[3..].iter().all(|c| *c == 0));
}

#[test]
fn v15b1_weather_emit() {
    let recs = records_of(&testpacks::LD3_SMOKE);
    let w = recs.iter().find(|r| exec_action(r.index) == "weather").unwrap();
    let key = w.cells[0];
    assert_eq!(w.cells[..7], [key, 1, 1, 0, f32c(0.0), 0, 0]);
}

#[test]
fn v15b1_explosion_tag_set() {
    let probe = testpacks::PROBE_A[0].1;
    let line = "{ at_frame = 120, action = \"explosion\", at = \"a02\", tag = 0, size = 1.0, audible = true },";
    assert!(probe.contains(line));
    let with_tag = |t: i64| {
        let p = probe.replacen(line, &line.replace("tag = 0", &format!("tag = {t}")), 1);
        let set = [("pack.toml", p.as_str()), testpacks::PROBE_A[1], testpacks::PROBE_A[2]];
        let f = testpacks::files(&set).unwrap();
        compile(&f, m(), vocab::builtin(), &ProbeMode::On { step: ProbeStep::Corpus }).map(|c| c.records)
    };
    // MO-4 (SECMO4-5): the tag cell is the `explosion_tag` enum index
    // (grenade 0, car 5, bullet 12); the legacy event timing becomes at_ms.
    for (t, idx) in [(0, 0u64), (5, 1), (12, 2)] {
        let recs = with_tag(t).unwrap();
        let e = recs.iter().find(|r| exec_action(r.index) == "explosion" && r.at_ms == 500).unwrap();
        assert_eq!((e.cells[2], e.at_frame), (idx, 0), "MO-4: the tag is the enum index in cell 2");
    }
    for t in [1, 3, 13, 14, 15] {
        let e = with_tag(t).unwrap_err();
        assert_eq!(e.code, Code::ArgDomain, "tag {t}");
        assert!(e.detail.contains("{0, 5, 12}"), "{}", e.detail);
    }
}

#[test]
fn v15b1_camera_emit_order() {
    let recs = records_of(&testpacks::PROBE_A);
    let acts: Vec<String> = recs.iter().filter(|r| r.scene == 0).map(|r| exec_action(r.index)).collect();
    let pos = |a: &str| acts.iter().position(|x| x == a).unwrap();
    assert!(pos("cam_create") < pos("cam_active") && pos("cam_active") < pos("render_cams"), "{acts:?}");
    assert_eq!(pos("cam_active"), pos("cam_create") + 1);
    let a = recs.iter().find(|r| exec_action(r.index) == "cam_active").unwrap();
    assert_eq!(a.cells[..2], [0, 1], "cam_active(cam, true)");
}

#[test]
fn v15b1_cam_rot_radians() {
    let path = testpacks::PROBE_A[2].1;
    let rot_line = path.lines().find(|l| l.contains("rot_deg")).unwrap().to_string();
    let p = path.replacen(&rot_line, "rot_deg = [90.0, 0.0, -90.0]", 1);
    let set = [testpacks::PROBE_A[0], testpacks::PROBE_A[1], ("paths/cam-a.toml", p.as_str())];
    let recs = compile(&testpacks::files(&set).unwrap(), m(), vocab::builtin(), &ProbeMode::On { step: ProbeStep::Corpus }).unwrap().records;
    let r = recs.iter().find(|r| exec_action(r.index) == "cam_rot").unwrap();
    let half_pi = std::f32::consts::FRAC_PI_2;
    assert_eq!(r.cells[1], f32c(half_pi) | (f32c(0.0) << 32), "90 deg -> bits of f32(pi/2)");
    assert_eq!(r.cells[2], f32c(-half_pi));
    assert_eq!(r.cells[3..5], [2, 0]);
}

#[test]
fn v15b1_fire_shape() {
    let recs = records_of(&testpacks::PROBE_A);
    let f = recs.iter().find(|r| exec_action(r.index) == "fire").unwrap();
    // MO-4 (SECMO4-5): max_children pinned 0 whatever the legacy event says.
    assert_eq!(f.cells[2..6], [f32c(0.0), 0, f32c(1.0), 0], "[V3, max_children 0, 0, 1.0, 0]");
    assert_eq!(m().entry("fire").unwrap().returns, manifest::Returns::I32);
    // MO-4 (SECMO4-1): fire_stop is table_only with a Director call site, plus the count.
    let set = m().director_call_set(std::slice::from_ref(f));
    assert!(set.iter().any(|&i| m().director[i as usize].action == "fire_stop"));
    assert!(set.iter().any(|&i| m().director[i as usize].action == "fire_count"));
    assert_eq!(m().director_native("fire_stop").unwrap().1.proof, manifest::Proof::TableOnly);
}

#[test]
fn v15b1_cases_committed_match_generator() {
    let committed = include_str!("corpus/v15b1-cases");
    assert_eq!(corpus::v15b1_cases(m()), committed.replace("\r\n", "\n"), "regenerate tests/corpus/v15b1-cases (cargo test -p mbench-pack --test plan -- --ignored print_v15b1_cases --nocapture)");
    assert!(committed.lines().count() >= 100);
    assert!(committed.lines().all(|l| l.split('\t').count() == 3));
}

#[test]
#[ignore]
fn print_v15b1_cases() {
    print!("{}", corpus::v15b1_cases(m()));
}
