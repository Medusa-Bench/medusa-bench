// SPDX-License-Identifier: GPL-3.0-or-later
//! S-OPTI (O2; PLAN-TRUST "S-OPTI" + revision 2): the run's preset edit of
//! the gated copy's `bin\OptiScaler.ini`, its backup and marker in the copy's
//! protected record folder, the restore, and every refusal. Fixture trees
//! under a temp root (a marked, configured copy and its own LOCALAPPDATA);
//! nothing here reads or writes the real copies.

use crate::optipreset::{self, codes, Restored};
use crate::Res;
use mbench_detect::config::{self, Config};
use mbench_detect::out;
use mbench_testkit as tk;
use mbench_vicehook::record::{self, OPTI_PRESET_BACKUP, OPTI_PRESET_MARKER};
use std::path::PathBuf;

const ID: &str = "00112233445566778899aabbccddeeff";
const FG_OFF: &str = "1440p-balanced-fg-off";

/// The developer copy's shape: CRLF, `Key = value`, the closed keys `true`,
/// the R1 gap keys present (they must never change).
const INI: &str = "; OptiScaler\r\n[FrameGen]\r\n; on or off\r\nEnabled = true\r\nFGInput = upscaler\r\nFGOutput = xefg\r\n\r\n[Upscalers]\r\nDx12Upscaler = fsr31\r\n\r\n[FSR]\r\nFsr4Update = auto\r\nFsr4DoNotLoadAmdxc64 = auto\r\nFsrAgilitySDKUpgrade = auto\r\n\r\n[DLSS]\r\nEnabled = true\r\n\r\n[Menu]\r\nTTFFontPath = auto\r\nShowFps = true\r\n";

struct Copy {
    _t: tk::TempDir,
    root: PathBuf,
    la: PathBuf,
}

fn copy_with(ini: Option<&[u8]>) -> Copy {
    let t = tk::temp();
    let root = tk::mkdir(t.path(), "Bench\\Larp");
    tk::put(&root, "bin\\larp.exe", "x");
    tk::put(&root, "bin\\fsr\\amd_fidelityfx_dx12.dll", "ffx");
    if let Some(b) = ini {
        tk::put(&root, "bin\\OptiScaler.ini", b);
    }
    tk::put(&root, config::MARKER_NAME, format!(r#"{{"schema":"mbench-benchcopy/1","created_by":"mbench","copy_id":"{ID}","created":1,"files":1}}"#));
    let la = tk::mkdir(t.path(), "LocalAppData");
    tk::mkdir(&la, "mbench");
    let cfg = Config { bench_root: root.clone(), ..config::defaults_for(&la) };
    tk::put(&la, &config::config_path(&la).strip_prefix(&la).unwrap().to_string_lossy(), config::render(&cfg));
    Copy { _t: t, root, la }
}

fn copy() -> Copy {
    copy_with(Some(INI.as_bytes()))
}

impl Copy {
    fn ini(&self) -> Vec<u8> {
        std::fs::read(self.root.join("bin\\OptiScaler.ini")).unwrap()
    }
    fn ctx(&self) -> record::CopyContext {
        record::context(&self.root, Some(&self.la)).unwrap()
    }
    fn pending_files(&self) -> Vec<bool> {
        let d = self.ctx().dir;
        vec![d.join(OPTI_PRESET_MARKER).exists(), d.join(OPTI_PRESET_BACKUP).exists()]
    }
    fn apply(&self, preset: &str) -> Res<optipreset::Applied> {
        optipreset::apply_in(&self.root, &self.la, preset, &|| Ok(()), &|| false)
    }
    fn restore(&self) -> Res<Restored> {
        optipreset::restore_in(&self.root, &self.la, &|| false)
    }
    fn bin_names(&self) -> Vec<String> {
        let mut v: Vec<String> = mbench_vicehook::manifest::walk_bin(&self.root).files.iter().map(|f| f.folded.clone()).collect();
        v.sort();
        v
    }
}

fn edited(ini: &str) -> Vec<u8> {
    ini.replace("[FrameGen]\r\n; on or off\r\nEnabled = true", "[FrameGen]\r\n; on or off\r\nEnabled = false").replace("ShowFps = true", "ShowFps = false").into_bytes()
}

#[test]
fn o2_apply_sets_only_the_closed_keys_then_restore_is_byte_identical() {
    let c = copy();
    let bin_before = c.bin_names();
    let a = c.apply(FG_OFF).unwrap();
    assert!(a.wrote, "{a:?}");
    assert_eq!(a.keys, ["FrameGen.Enabled", "Menu.ShowFps"]);
    // Exactly the two values changed; [DLSS] Enabled, the R1 gap keys, comments and CRLF stay.
    assert_eq!(c.ini(), edited(INI));
    // Backup and marker are in the copy's protected record folder, never inside the walked bin:
    // the bin walk (gate clause d) sees the same files.
    let ctx = c.ctx();
    assert_eq!(c.pending_files(), [true, true]);
    assert!(record::protected_dir_ok(&ctx.dir) && record::protected_dir_ok(&ctx.records_dir));
    assert!(!ctx.dir.starts_with(&c.root));
    assert_eq!(std::fs::read(ctx.dir.join(OPTI_PRESET_BACKUP)).unwrap(), INI.as_bytes());
    assert_eq!(c.bin_names(), bin_before, "no stage or backup file in bin");
    assert!(record::opti_preset_pending(&ctx));
    let m: optipreset::Marker = serde_json::from_slice(&std::fs::read(ctx.dir.join(OPTI_PRESET_MARKER)).unwrap()).unwrap();
    assert_eq!((m.target.as_str(), m.copy_id.as_str()), (r"bin\OptiScaler.ini", ID));
    assert_eq!(m.pre_sha256, crate::sha256(INI.as_bytes()).iter().map(|b| format!("{b:02x}")).collect::<String>());
    // Restore: the user's bytes, then both pending files go.
    assert_eq!(c.restore().unwrap(), Restored::Done { wrote: true, game_changed: false });
    assert_eq!(c.ini(), INI.as_bytes());
    assert_eq!(c.pending_files(), [false, false]);
    assert!(!record::opti_preset_pending(&ctx));
    assert_eq!(c.bin_names(), bin_before);
    // Nothing pending: a no-op.
    assert_eq!(c.restore().unwrap(), Restored::Nothing);
}

#[test]
fn o2_whole_file_rewrite_during_the_run_is_restored_byte_identical() {
    // The game's OptiScaler rewrites the whole file (LF, `Key=value`, comments dropped):
    // the restore writes the user's bytes back whatever the file holds now.
    let c = copy();
    c.apply(FG_OFF).unwrap();
    tk::overwrite(&c.root.join("bin\\OptiScaler.ini"), "[FrameGen]\nEnabled=false\n[Menu]\nShowFps=false\n");
    assert_eq!(c.restore().unwrap(), Restored::Done { wrote: true, game_changed: true });
    assert_eq!(c.ini(), INI.as_bytes());
    assert_eq!(c.pending_files(), [false, false]);
}

#[test]
fn o2_crash_between_write_and_restore_then_recover_restores_byte_identical() {
    // A crash right after the edit leaves the preset bytes and both files; the
    // next start (or `mbench recover`) restores them before anything else.
    let c = copy();
    c.apply(FG_OFF).unwrap();
    assert_eq!(c.ini(), edited(INI));
    // A stage leftover of the interrupted writer (exact name) is cleaned up too.
    let m: optipreset::Marker = serde_json::from_slice(&std::fs::read(c.ctx().dir.join(OPTI_PRESET_MARKER)).unwrap()).unwrap();
    tk::put(&c.root, &format!(r"bin\OptiScaler.ini.mbench-stage-{}", m.run_id), "half");
    assert_eq!(optipreset::restore_in(&c.root, &c.la, &|| false).unwrap(), Restored::Done { wrote: true, game_changed: false });
    assert_eq!(c.ini(), INI.as_bytes());
    assert!(!c.root.join(format!(r"bin\OptiScaler.ini.mbench-stage-{}", m.run_id)).exists());
    assert_eq!(c.pending_files(), [false, false]);
}

#[test]
fn o2_a_second_run_with_a_pending_backup_refuses_and_never_overwrites_it() {
    let c = copy();
    c.apply(FG_OFF).unwrap();
    let bak = std::fs::read(c.ctx().dir.join(OPTI_PRESET_BACKUP)).unwrap();
    let e = c.apply(FG_OFF).unwrap_err();
    assert_eq!(e.code, codes::OPTI_PRESET_PENDING);
    assert_eq!(std::fs::read(c.ctx().dir.join(OPTI_PRESET_BACKUP)).unwrap(), bak, "the backup is never overwritten");
    assert_eq!(c.ini(), edited(INI));
    // The run restores first, then edits again.
    c.restore().unwrap();
    assert!(c.apply(FG_OFF).unwrap().wrote);
    c.restore().unwrap();
    assert_eq!(c.ini(), INI.as_bytes());
}

#[test]
fn o2_an_existing_backup_file_makes_the_editor_refuse() {
    let c = copy();
    let ctx = c.ctx();
    let user = out::current_user_sid().unwrap();
    for d in [&ctx.records_dir, &ctx.dir] {
        out::create_protected_dir(d, &user).unwrap();
    }
    out::write_new_file_in(&ctx.dir, OPTI_PRESET_BACKUP, b"someone else's bytes").unwrap();
    assert_eq!(c.apply(FG_OFF).unwrap_err().code, codes::OPTI_PRESET_PENDING);
    assert_eq!(c.ini(), INI.as_bytes());
    assert_eq!(std::fs::read(ctx.dir.join(OPTI_PRESET_BACKUP)).unwrap(), b"someone else's bytes");
    // A backup without its marker that differs from the file: the restore keeps it and writes nothing.
    assert_eq!(c.restore().unwrap_err().code, codes::OPTI_PRESET_RESTORE_REFUSED);
    assert_eq!(c.ini(), INI.as_bytes());
    assert_eq!(c.pending_files(), [false, true]);
}

#[test]
fn o2_interrupted_before_the_edit_cleans_up_without_writing() {
    // Backup only (interrupted before the marker): equal to the file -> removed, nothing written.
    let c = copy();
    let ctx = c.ctx();
    let user = out::current_user_sid().unwrap();
    for d in [&ctx.records_dir, &ctx.dir] {
        out::create_protected_dir(d, &user).unwrap();
    }
    out::write_new_file_in(&ctx.dir, OPTI_PRESET_BACKUP, INI.as_bytes()).unwrap();
    assert_eq!(c.restore().unwrap(), Restored::Nothing);
    assert_eq!(c.pending_files(), [false, false]);
    // Marker only (interrupted before the backup was confirmed) with the user's file in place.
    c.apply(FG_OFF).unwrap();
    c.restore().unwrap();
    let m = optipreset::Marker {
        schema: optipreset::MARKER_SCHEMA.into(),
        copy_id: ID.into(),
        bench_root: c.root.to_string_lossy().into_owned(),
        target: optipreset::TARGET_REL.into(),
        pre_sha256: crate::sha256(INI.as_bytes()).iter().map(|b| format!("{b:02x}")).collect(),
        written_sha256: "0".repeat(64),
        run_id: super::RUN.into(),
        keys: vec!["FrameGen.Enabled".into()],
    };
    out::write_new_file_in(&ctx.dir, OPTI_PRESET_MARKER, &m.to_bytes()).unwrap();
    assert_eq!(c.restore().unwrap(), Restored::Done { wrote: false, game_changed: false });
    assert_eq!((c.ini(), c.pending_files()), (INI.as_bytes().to_vec(), vec![false, false]));
}

/// A change applied to a stored marker (tamper cases).
type MarkerEdit = Box<dyn Fn(&mut optipreset::Marker)>;

fn rewrite_marker(c: &Copy, f: impl Fn(&mut optipreset::Marker)) {
    let ctx = c.ctx();
    let mut m: optipreset::Marker = serde_json::from_slice(&std::fs::read(ctx.dir.join(OPTI_PRESET_MARKER)).unwrap()).unwrap();
    f(&mut m);
    assert!(out::drop_state_file(&ctx.dir, OPTI_PRESET_MARKER));
    out::write_new_file_in(&ctx.dir, OPTI_PRESET_MARKER, &m.to_bytes()).unwrap();
}

#[test]
fn o2_a_marker_pointing_outside_the_gated_copy_is_refused_by_recover() {
    let other = tk::temp();
    let cases: Vec<MarkerEdit> = vec![
        Box::new(|m| m.target = r"bin\other.ini".into()),
        Box::new(|m| m.target = r"..\OptiScaler.ini".into()),
        Box::new(|m| m.copy_id = "ffeeddccbbaa99887766554433221100".into()),
        Box::new(move |m| m.bench_root = other.path().to_string_lossy().into_owned()),
        Box::new(|m| m.schema = "mbench-opti-preset/2".into()),
        Box::new(|m| m.keys = vec!["Libraries.Path".into()]),
    ];
    for (i, f) in cases.iter().enumerate() {
        let c = copy();
        c.apply(FG_OFF).unwrap();
        rewrite_marker(&c, f);
        let e = c.restore().unwrap_err();
        assert_eq!(e.code, codes::OPTI_PRESET_MARKER_INVALID, "case {i}");
        assert_eq!(c.ini(), edited(INI), "case {i}: nothing written");
        assert_eq!(c.pending_files(), [true, true], "case {i}: kept");
        // A pending marker that does not validate also blocks a new edit.
        assert_eq!(c.apply(FG_OFF).unwrap_err().code, codes::OPTI_PRESET_PENDING);
    }
    // An unknown field is refused as well.
    let c = copy();
    c.apply(FG_OFF).unwrap();
    let ctx = c.ctx();
    let mut v: serde_json::Value = serde_json::from_slice(&std::fs::read(ctx.dir.join(OPTI_PRESET_MARKER)).unwrap()).unwrap();
    v["extra"] = serde_json::json!("x");
    assert!(out::drop_state_file(&ctx.dir, OPTI_PRESET_MARKER));
    out::write_new_file_in(&ctx.dir, OPTI_PRESET_MARKER, &serde_json::to_vec(&v).unwrap()).unwrap();
    assert_eq!(c.restore().unwrap_err().code, codes::OPTI_PRESET_MARKER_INVALID);
}

#[test]
fn o2_a_tampered_backup_is_refused_and_kept() {
    let c = copy();
    c.apply(FG_OFF).unwrap();
    let ctx = c.ctx();
    assert!(out::drop_state_file(&ctx.dir, OPTI_PRESET_BACKUP));
    out::write_new_file_in(&ctx.dir, OPTI_PRESET_BACKUP, b"[Libraries]\r\nPath = evil\r\n").unwrap();
    assert_eq!(c.restore().unwrap_err().code, codes::OPTI_PRESET_RESTORE_REFUSED);
    assert_eq!(c.ini(), edited(INI), "nothing written");
    assert_eq!(c.pending_files(), [true, true]);
}

#[test]
fn o2_hardlinked_target_and_junction_refused_nothing_written() {
    // A hard link on the target (it would edit another tree too).
    let c = copy();
    let elsewhere = tk::temp();
    tk::extra_link(&c.root.join("bin\\OptiScaler.ini"), &elsewhere.path().join("x.ini"));
    assert_eq!(c.apply(FG_OFF).unwrap_err().code, "SWEEP_PATH_REFUSED");
    assert_eq!(std::fs::read(elsewhere.path().join("x.ini")).unwrap(), INI.as_bytes());
    assert_eq!(c.pending_files(), [false, false]);
    // A junction on an ancestor (bin).
    let c = copy();
    let real = tk::temp();
    let moved = real.path().join("realbin");
    tk::mv(&c.root.join("bin"), &moved);
    tk::junction(&c.root.join("bin"), &moved);
    assert_eq!(c.apply(FG_OFF).unwrap_err().code, "SWEEP_PATH_REFUSED");
    assert_eq!(std::fs::read(moved.join("OptiScaler.ini")).unwrap(), INI.as_bytes());
    assert_eq!(c.pending_files(), [false, false]);
}

#[test]
fn o2_read_only_file_refused_and_the_attribute_never_cleared() {
    let c = copy();
    let p = c.root.join("bin\\OptiScaler.ini");
    tk::make_tree_readonly(&c.root.join("bin"));
    assert!(std::fs::metadata(&p).unwrap().permissions().readonly());
    assert_eq!(c.apply(FG_OFF).unwrap_err().code, codes::OPTI_PRESET_REFUSED);
    assert!(std::fs::metadata(&p).unwrap().permissions().readonly(), "never cleared");
    assert_eq!(c.pending_files(), [false, false]);
    tk::clear_readonly(&c.root.join("bin"));
    assert_eq!(c.ini(), INI.as_bytes());
}

#[test]
fn o2_gate_refusal_or_a_running_game_writes_nothing() {
    let c = copy();
    let e = optipreset::apply_in(&c.root, &c.la, FG_OFF, &|| Err(crate::Refusal::new(codes::OPTI_PRESET_GATE, "x")), &|| false).unwrap_err();
    assert_eq!(e.code, codes::OPTI_PRESET_GATE);
    assert_eq!((c.ini(), c.pending_files()), (INI.as_bytes().to_vec(), vec![false, false]));
    let e = optipreset::apply_in(&c.root, &c.la, FG_OFF, &|| Ok(()), &|| true).unwrap_err();
    assert_eq!(e.code, codes::OPTI_PRESET_GAME_RUNNING);
    assert_eq!(c.pending_files(), [false, false]);
    // A file that changes while the gate runs refuses.
    let p = c.root.join("bin\\OptiScaler.ini");
    let e = optipreset::apply_in(&c.root, &c.la, FG_OFF, &|| {
        tk::overwrite(&p, "[FrameGen]\r\nEnabled = true\r\n");
        Ok(())
    }, &|| false)
    .unwrap_err();
    assert_eq!(e.code, codes::OPTI_PRESET_REFUSED);
    assert_eq!(c.pending_files(), [false, false]);
    // The restore waits for no game under the root: refused and kept while one runs.
    let c = copy();
    c.apply(FG_OFF).unwrap();
    assert_eq!(optipreset::restore_in(&c.root, &c.la, &|| true).unwrap_err().code, codes::OPTI_PRESET_GAME_RUNNING);
    assert_eq!((c.ini(), c.pending_files()), (edited(INI), vec![true, true]));
}

#[test]
fn o2_the_real_arm_gate_judges_the_users_bytes() {
    // The production gate is `state_with_embedded_gate`; here the same `state_with_gate` over
    // a fixture package with pins captured from it: equal bytes pass, a changed ini fails (f).
    let t = tk::temp();
    let root = tk::vh::vh_package(t.path(), Some(mbench_vicehook::pin::VH_KNOWN_BUILD));
    tk::put(&root, "bin\\OptiScaler.ini", INI);
    tk::put(&root, "bin\\fakenvapi.ini", "[fakenvapi]\r\nenable_logs=0\r\n");
    tk::put(&root, config::MARKER_NAME, format!(r#"{{"schema":"mbench-benchcopy/1","created_by":"mbench","copy_id":"{ID}","created":1,"files":1}}"#));
    let la = tk::mkdir(t.path(), "LocalAppData");
    tk::mkdir(&la, "mbench");
    let cfg = Config { bench_root: root.clone(), ..config::defaults_for(&la) };
    tk::put(&la, &config::config_path(&la).strip_prefix(&la).unwrap().to_string_lossy(), config::render(&cfg));
    let title = t.path().join("Game").join("game_scarlett_master.exe");
    let pins = mbench_runtime::TestCopyPins::parse(&mbench_vicehook::manifest::capture(&root, Some(&title)).unwrap()).unwrap();
    let temp = tk::mkdir(t.path(), "Temp");
    let env = mbench_vicehook::state::VhEnv { host: mbench_detect::scan::HostEnv { local_appdata: Some(la.clone()), ..Default::default() }, temp: Some(temp) };
    let arm = mbench_vicehook::state::Arm::None;
    let gate = || {
        let r = mbench_vicehook::state::state_with_gate(&root, &env, &mbench_vicehook::Pin::VICEHOOK, None, arm, &pins, "digest");
        optipreset::gate_ok(&r.arm_gate, arm)
    };
    assert!(optipreset::apply_in(&root, &la, FG_OFF, &gate, &|| false).unwrap().wrote);
    // While the edit is pending the gate refuses (clause f): no run can treat the preset bytes as the user's.
    assert_eq!(gate().unwrap_err().code, codes::OPTI_PRESET_GATE);
    assert_eq!(optipreset::restore_in(&root, &la, &|| false).unwrap(), Restored::Done { wrote: true, game_changed: false });
    assert!(gate().is_ok());
    // A user change before the run: the gate refuses, nothing is written.
    tk::overwrite(&root.join("bin\\OptiScaler.ini"), INI.replace("fsr31", "xess"));
    assert_eq!(optipreset::apply_in(&root, &la, FG_OFF, &gate, &|| false).unwrap_err().code, codes::OPTI_PRESET_GATE);
    assert_eq!(std::fs::read(root.join("bin\\OptiScaler.ini")).unwrap(), INI.replace("fsr31", "xess").as_bytes());
}

#[test]
fn o2_nothing_written_cases() {
    // A frame-generation-on preset never writes (frame generation is never turned on).
    let c = copy();
    let a = c.apply("1440p-balanced-fg-on").unwrap();
    assert!(!a.wrote);
    assert_eq!((c.ini(), c.pending_files()), (INI.as_bytes().to_vec(), vec![false, false]));
    // An unknown preset id refuses.
    assert_eq!(c.apply("1440p-ultra-fg-off").unwrap_err().code, codes::OPTI_PRESET_REFUSED);
    // No OptiScaler.ini: nothing written.
    let n = copy_with(None);
    assert!(!n.apply(FG_OFF).unwrap().wrote);
    assert!(!n.root.join("bin\\OptiScaler.ini").exists());
    assert_eq!(n.pending_files(), [false, false]);
    // Already off: nothing written, no backup.
    let off = copy_with(Some(edited(INI).as_slice()));
    assert!(!off.apply(FG_OFF).unwrap().wrote);
    assert_eq!(off.pending_files(), [false, false]);
    // `auto` / absent: left as is (no key ever added), the other key still set.
    let auto = copy_with(Some(b"[FrameGen]\r\nEnabled = true\r\n[Menu]\r\nShowFps = auto\r\n"));
    let a = auto.apply(FG_OFF).unwrap();
    assert_eq!((a.keys.clone(), a.skipped.clone()), (vec!["FrameGen.Enabled".to_string()], vec!["Menu.ShowFps not true or false".to_string()]));
    assert_eq!(auto.ini(), b"[FrameGen]\r\nEnabled = false\r\n[Menu]\r\nShowFps = auto\r\n");
    auto.restore().unwrap();
    let absent = copy_with(Some(b"[FrameGen]\r\nEnabled = true\r\n"));
    let a = absent.apply(FG_OFF).unwrap();
    assert_eq!(a.skipped, ["Menu.ShowFps absent"]);
    assert_eq!(absent.ini(), b"[FrameGen]\r\nEnabled = false\r\n", "no key or section added");
    // Not the configured copy: refused.
    let c = copy();
    let other = copy();
    assert_eq!(optipreset::apply_in(&c.root, &other.la, FG_OFF, &|| Ok(()), &|| false).unwrap_err().code, codes::OPTI_PRESET_REFUSED);
    assert_eq!(c.ini(), INI.as_bytes());
}

#[test]
fn o2_strict_parsing_refuses_and_writes_nothing() {
    let refused: &[(&str, &[u8], &str)] = &[
        ("misleading header", b"[FrameGen] ; x\r\nEnabled = true\r\n", "INI_AMBIGUOUS"),
        ("header with a space inside", b"[ FrameGen ]\r\nEnabled = true\r\n", "INI_AMBIGUOUS"),
        ("unclosed header", b"[FrameGen\r\nEnabled = true\r\n", "INI_AMBIGUOUS"),
        ("inline comment on an edited line", b"[FrameGen]\r\nEnabled = true ; on\r\n", "INI_AMBIGUOUS"),
        ("duplicate key", b"[FrameGen]\r\nEnabled = true\r\nenabled = false\r\n", "INI_AMBIGUOUS"),
        ("duplicate section", b"[FrameGen]\r\nEnabled = true\r\n[framegen]\r\nX = 1\r\n", "INI_AMBIGUOUS"),
        ("NUL", b"[FrameGen]\r\nEnabled = true\0\r\n", "INI_UNSAFE_BYTES"),
        ("bare CR", b"[FrameGen]\rEnabled = true\r\n", "INI_UNSAFE_BYTES"),
    ];
    for (what, b, code) in refused {
        assert_eq!(optipreset::plan_edit(b).unwrap_err().code, *code, "{what}");
        let c = copy_with(Some(b));
        assert_eq!(c.apply(FG_OFF).unwrap_err().code, *code, "{what}");
        assert_eq!((c.ini(), c.pending_files()), (b.to_vec(), vec![false, false]), "{what}");
    }
    // Over the cap.
    let mut big = b"[FrameGen]\r\nEnabled = true\r\n".to_vec();
    big.resize(4 * 1024 * 1024 + 1, b';');
    assert_eq!(optipreset::plan_edit(&big).unwrap_err().code, codes::OPTI_PRESET_REFUSED);
    // A BOM and LF endings are fine; [DLSS] Enabled is never the frame-generation key.
    let p = optipreset::plan_edit(b"\xEF\xBB\xBF[DLSS]\nEnabled = true\n[FrameGen]\nEnabled=true\n").unwrap();
    assert_eq!(p.edited.unwrap(), b"\xEF\xBB\xBF[DLSS]\nEnabled = true\n[FrameGen]\nEnabled=false\n");
}

#[test]
fn o2_closed_key_list_never_touches_the_r1_gap_keys() {
    // The R1 note's keys ([Menu] TTFFontPath, [FSR] FsrAgilitySDKUpgrade / Fsr4Update /
    // Fsr4DoNotLoadAmdxc64, [FrameGen] FGInput / FGOutput, [Upscalers]) are never edited by the
    // preset; the recorded and pinned gates keep comparing them whole-file.
    assert_eq!(optipreset::KEYS, [("FrameGen", "Enabled"), ("Menu", "ShowFps")]);
    let e = optipreset::plan_edit(INI.as_bytes()).unwrap().edited.unwrap();
    let a = mbench_runtime::ini::parse(INI.as_bytes()).unwrap();
    let b = mbench_runtime::ini::parse(&e).unwrap();
    for (s, k) in [("Menu", "TTFFontPath"), ("FSR", "FsrAgilitySDKUpgrade"), ("FSR", "Fsr4Update"), ("FSR", "Fsr4DoNotLoadAmdxc64"), ("FrameGen", "FGInput"), ("FrameGen", "FGOutput"), ("Upscalers", "Dx12Upscaler"), ("DLSS", "Enabled")] {
        assert_eq!(a.get(s, k), b.get(s, k), "{s}.{k}");
    }
    assert_eq!(e.len(), INI.len() + 2, "only true -> false twice");
}

#[test]
fn o2_preset_ids() {
    assert_eq!(optipreset::preset_fg_off("1440p-balanced-fg-off"), Some(true));
    assert_eq!(optipreset::preset_fg_off("4k-native-fg-on"), Some(false));
    for bad in ["", "1440p-balanced-fg", "1440p-ultra-fg-off", "1440P-balanced-fg-off", "1440p-balanced-fg-off-x", "8k-native-fg-off"] {
        assert_eq!(optipreset::preset_fg_off(bad), None, "{bad}");
    }
    assert_eq!(optipreset::arm_of("vicehook"), Some(mbench_vicehook::state::Arm::Vicehook));
    assert_eq!(optipreset::arm_of("director-installed"), Some(mbench_vicehook::state::Arm::DirectorInstalled));
    assert_eq!(optipreset::arm_of("none"), None);
    assert_eq!(optipreset::arm_of("sweep"), None);
}

// ------------------------------------------------------------------ F1 to F6 (fix round)

use mbench_vicehook::record::{OPTI_PRESET_BACKUP_STAGE, OPTI_PRESET_GAME_CHANGED_NOTE, OPTI_PRESET_MARKER_STAGE};

/// The protected record folder of a copy that has not been edited yet.
fn protected(c: &Copy) -> record::CopyContext {
    let ctx = c.ctx();
    let user = out::current_user_sid().unwrap();
    for d in [&ctx.records_dir, &ctx.dir] {
        if !d.exists() {
            out::create_protected_dir(d, &user).unwrap();
        }
    }
    ctx
}

fn put_rec(ctx: &record::CopyContext, name: &str, b: &[u8]) {
    out::write_new_file_in(&ctx.dir, name, b).unwrap();
}

fn rec_names(ctx: &record::CopyContext) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(&ctx.dir).map(|r| r.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
    v.sort();
    v
}

fn valid_marker(c: &Copy, pre: &[u8]) -> Vec<u8> {
    optipreset::Marker {
        schema: optipreset::MARKER_SCHEMA.into(),
        copy_id: ID.into(),
        bench_root: c.root.to_string_lossy().into_owned(),
        target: optipreset::TARGET_REL.into(),
        pre_sha256: crate::hex(&crate::sha256(pre)),
        written_sha256: crate::hex(&crate::sha256(&edited(INI))),
        run_id: super::RUN.into(),
        keys: vec!["FrameGen.Enabled".into(), "Menu.ShowFps".into()],
    }
    .to_bytes()
}

/// F1 (b): every row of the truth table in `restore_in` (marker x backup).
#[test]
fn f1_truth_table_rows() {
    let half = &INI.as_bytes()[..INI.len() / 2];
    let partial_json = &valid_marker(&copy(), INI.as_bytes())[..40];
    // (row, marker bytes, backup bytes, ini edited?, expected: Ok(None)=nothing / Ok(Some(wrote)) / Err(code))
    type Row<'a> = (&'a str, Option<Vec<u8>>, Option<Vec<u8>>, bool, Result<Option<bool>, &'static str>);
    let c0 = copy();
    let vm = valid_marker(&c0, INI.as_bytes());
    let rows: Vec<Row> = vec![
        ("absent/absent", None, None, false, Ok(None)),
        ("empty/absent", Some(vec![]), None, false, Ok(None)),
        ("partial json/absent", Some(partial_json.to_vec()), None, false, Ok(None)),
        ("absent/equal", None, Some(INI.into()), false, Ok(None)),
        ("empty/equal", Some(vec![]), Some(INI.into()), false, Ok(None)),
        ("partial json/equal", Some(partial_json.to_vec()), Some(INI.into()), false, Ok(None)),
        // F1c: a prefix (0 B included) is never a kill state with staged writes: refused, kept.
        ("absent/strict prefix", None, Some(half.to_vec()), false, Err(codes::OPTI_PRESET_RESTORE_REFUSED)),
        ("empty/strict prefix", Some(vec![]), Some(half.to_vec()), false, Err(codes::OPTI_PRESET_RESTORE_REFUSED)),
        ("empty/0 B", Some(vec![]), Some(vec![]), false, Err(codes::OPTI_PRESET_RESTORE_REFUSED)),
        ("absent/0 B", None, Some(vec![]), false, Err(codes::OPTI_PRESET_RESTORE_REFUSED)),
        ("absent/other bytes", None, Some(b"[Libraries]\r\nPath = evil\r\n".to_vec()), false, Err(codes::OPTI_PRESET_RESTORE_REFUSED)),
        ("empty/other bytes", Some(vec![]), Some(b"other".to_vec()), false, Err(codes::OPTI_PRESET_RESTORE_REFUSED)),
        ("absent/longer than the ini", None, Some([INI.as_bytes(), b"x"].concat()), false, Err(codes::OPTI_PRESET_RESTORE_REFUSED)),
        ("garbage/backup of an edited ini", Some(b"{".to_vec()), Some(INI.into()), true, Err(codes::OPTI_PRESET_RESTORE_REFUSED)),
        ("json not a marker/equal", Some(b"{\"x\":1}".to_vec()), Some(INI.into()), false, Err(codes::OPTI_PRESET_MARKER_INVALID)),
        ("valid/absent, ini = pre", Some(vm.clone()), None, false, Ok(Some(false))),
        ("valid/absent, ini edited", Some(vm.clone()), None, true, Err(codes::OPTI_PRESET_RESTORE_REFUSED)),
        ("valid/0 B backup", Some(vm.clone()), Some(vec![]), true, Err(codes::OPTI_PRESET_RESTORE_REFUSED)),
        ("valid/strict prefix backup", Some(vm.clone()), Some(half.to_vec()), true, Err(codes::OPTI_PRESET_RESTORE_REFUSED)),
        ("valid/tampered backup", Some(vm.clone()), Some(b"other".to_vec()), true, Err(codes::OPTI_PRESET_RESTORE_REFUSED)),
        ("valid/valid", Some(vm.clone()), Some(INI.into()), true, Ok(Some(true))),
    ];
    for (row, m, b, ed, want) in rows {
        let c = copy();
        let ctx = protected(&c);
        // The marker's bench_root must name this copy.
        let m = m.map(|m| if m == vm { valid_marker(&c, INI.as_bytes()) } else { m });
        if let Some(b) = &b {
            put_rec(&ctx, OPTI_PRESET_BACKUP, b);
        }
        if let Some(m) = &m {
            put_rec(&ctx, OPTI_PRESET_MARKER, m);
        }
        // Stage leftovers of the protected folder are always cleaned with the rest.
        put_rec(&ctx, OPTI_PRESET_BACKUP_STAGE, half);
        put_rec(&ctx, OPTI_PRESET_MARKER_STAGE, b"");
        if ed {
            tk::overwrite(&c.root.join("bin\\OptiScaler.ini"), edited(INI));
        }
        let ini_before = c.ini();
        let got = c.restore();
        match want {
            Ok(None) => {
                assert_eq!(got.unwrap(), Restored::Nothing, "{row}");
                assert_eq!(c.ini(), ini_before, "{row}: nothing written");
                assert!(rec_names(&ctx).is_empty(), "{row}: {:?}", rec_names(&ctx));
                // Not stuck: a new edit and its restore work.
                assert!(c.apply(FG_OFF).unwrap().wrote, "{row}");
                c.restore().unwrap();
                assert_eq!(c.ini(), INI.as_bytes(), "{row}");
            }
            Ok(Some(w)) => {
                assert_eq!(got.unwrap(), Restored::Done { wrote: w, game_changed: false }, "{row}");
                assert_eq!(c.ini(), INI.as_bytes(), "{row}");
                assert!(rec_names(&ctx).is_empty(), "{row}: {:?}", rec_names(&ctx));
            }
            Err(code) => {
                assert_eq!(got.unwrap_err().code, code, "{row}");
                assert_eq!(c.ini(), ini_before, "{row}: nothing written");
                assert_eq!(c.pending_files(), [m.is_some(), b.is_some()], "{row}: kept");
                assert_eq!(c.apply(FG_OFF).unwrap_err().code, codes::OPTI_PRESET_PENDING, "{row}: never an edit on top");
            }
        }
    }
}

/// F1c (preset recheck): after a real apply, outside damage destroys the marker
/// (deleted, 0 B, garbage) and cuts the backup to its first 952 bytes or to 0 B.
/// Never "nothing to restore" with the ini left edited: refused, every file kept,
/// the edit stays pending.
#[test]
fn f1c_damaged_marker_and_cut_backup_after_a_real_apply_are_refused() {
    let mut big = INI.to_string();
    while big.len() < 2048 {
        big.push_str("; padding line of the user's OptiScaler.ini\r\n");
    }
    for (mrow, marker) in [("marker deleted", None), ("marker 0 B", Some(Vec::new())), ("marker garbage", Some(b"{\"schema\":".to_vec()))] {
        for (brow, cut) in [("backup cut to 952 B", 952usize), ("backup cut to 0 B", 0)] {
            let row = format!("{mrow}, {brow}");
            let c = copy_with(Some(big.as_bytes()));
            assert!(c.apply(FG_OFF).unwrap().wrote, "{row}");
            let ctx = c.ctx();
            let edited_ini = c.ini();
            assert_ne!(edited_ini, big.as_bytes(), "{row}: the apply edited the ini");
            assert!(out::drop_state_file(&ctx.dir, OPTI_PRESET_BACKUP), "{row}");
            put_rec(&ctx, OPTI_PRESET_BACKUP, &big.as_bytes()[..cut]);
            assert!(out::drop_state_file(&ctx.dir, OPTI_PRESET_MARKER), "{row}");
            if let Some(m) = &marker {
                put_rec(&ctx, OPTI_PRESET_MARKER, m);
            }
            let e = c.restore().unwrap_err();
            assert_eq!(e.code, codes::OPTI_PRESET_RESTORE_REFUSED, "{row}");
            assert_eq!(c.ini(), edited_ini, "{row}: nothing written");
            assert_eq!(c.pending_files(), [marker.is_some(), true], "{row}: every file kept");
            assert_eq!(std::fs::read(ctx.dir.join(OPTI_PRESET_BACKUP)).unwrap(), &big.as_bytes()[..cut], "{row}: the backup is unchanged");
            assert!(record::opti_preset_pending(&ctx), "{row}: still pending");
            assert_eq!(c.apply(FG_OFF).unwrap_err().code, codes::OPTI_PRESET_PENDING, "{row}: never an edit on top");
        }
    }
}

/// F1: a kill at every create / write / rename point of the backup and the marker (and
/// around the ini edit) leaves a state the next restore resolves without any hand work:
/// the user's bytes in place, no pending or stage file, and the next run edits again.
#[test]
fn f1_kill_loop_over_every_writer_point() {
    let mut k = 0;
    loop {
        let c = copy();
        let bin_before = c.bin_names();
        optipreset::fault::arm(Some(k));
        let r = c.apply(FG_OFF);
        let steps = optipreset::fault::steps();
        optipreset::fault::arm(None);
        if k >= steps {
            assert!(r.unwrap().wrote, "no kill at {k}: the edit ran");
            assert!(k >= 10, "every point was reached ({k})");
            break;
        }
        assert!(r.is_err(), "kill at {k}");
        let got = c.restore().unwrap_or_else(|e| panic!("kill at {k}: {e:?}"));
        assert!(matches!(got, Restored::Nothing | Restored::Done { game_changed: false, .. }), "kill at {k}: {got:?}");
        assert_eq!(c.ini(), INI.as_bytes(), "kill at {k}");
        let ctx = c.ctx();
        assert!(rec_names(&ctx).is_empty(), "kill at {k}: {:?}", rec_names(&ctx));
        assert_eq!(c.bin_names(), bin_before, "kill at {k}");
        assert!(c.apply(FG_OFF).unwrap().wrote, "kill at {k}: not stuck");
        c.restore().unwrap();
        assert_eq!(c.ini(), INI.as_bytes());
        k += 1;
    }
}

/// F1 (a): the writer never leaves a partial final file and keeps create-new semantics.
#[test]
fn f1_staged_writer_create_new_and_no_partial_final() {
    let c = copy();
    let ctx = protected(&c);
    for stop in [out::StagePoint::Created, out::StagePoint::HalfWritten, out::StagePoint::Flushed] {
        let r = out::write_new_file_staged_in_with(&ctx.dir, OPTI_PRESET_BACKUP, OPTI_PRESET_BACKUP_STAGE, INI.as_bytes(), &mut |p| p != stop);
        assert!(r.is_err());
        assert!(!ctx.dir.join(OPTI_PRESET_BACKUP).exists(), "{stop:?}: no final file");
    }
    // A stage leftover is replaced; the final file appears complete.
    out::write_new_file_staged_in(&ctx.dir, OPTI_PRESET_BACKUP, OPTI_PRESET_BACKUP_STAGE, INI.as_bytes()).unwrap();
    assert_eq!(std::fs::read(ctx.dir.join(OPTI_PRESET_BACKUP)).unwrap(), INI.as_bytes());
    assert!(!ctx.dir.join(OPTI_PRESET_BACKUP_STAGE).exists());
    // An existing final file refuses and is never overwritten.
    assert!(out::write_new_file_staged_in(&ctx.dir, OPTI_PRESET_BACKUP, OPTI_PRESET_BACKUP_STAGE, b"other").is_err());
    assert_eq!(std::fs::read(ctx.dir.join(OPTI_PRESET_BACKUP)).unwrap(), INI.as_bytes());
}

/// F2: an ini near the cap whose edited bytes would be over it refuses before any write.
#[test]
fn f2_edited_output_over_the_cap_refuses_and_writes_nothing() {
    let head = b"[FrameGen]\r\nEnabled = true\r\n[Menu]\r\nShowFps = true\r\n;";
    let mut big = head.to_vec();
    big.resize(4_194_303, b';');
    assert_eq!(optipreset::plan_edit(&big).unwrap_err().code, codes::OPTI_PRESET_REFUSED);
    let c = copy_with(Some(&big));
    assert_eq!(c.apply(FG_OFF).unwrap_err().code, codes::OPTI_PRESET_REFUSED);
    assert_eq!((c.ini(), c.pending_files()), (big.clone(), vec![false, false]), "untouched");
    // Exactly at the cap after the edit is still fine.
    big.truncate(4_194_302);
    assert_eq!(optipreset::plan_edit(&big).unwrap().edited.unwrap().len() as u64, crate::apply::FILE_CAP);
}

/// F3: a file the game changed during the run is still put back byte-identical, with its
/// own result and a note the run takes once; a plain restore leaves no note.
#[test]
fn f3_game_changed_file_is_restored_and_reported() {
    let c = copy();
    c.apply(FG_OFF).unwrap();
    c.restore().unwrap();
    assert!(!optipreset::take_game_changed_for(&c.root, &c.la), "a plain restore leaves no note");
    c.apply(FG_OFF).unwrap();
    tk::overwrite(&c.root.join("bin\\OptiScaler.ini"), [edited(INI), b"[Menu]\r\nScale = 1.5\r\n".to_vec()].concat());
    assert_eq!(c.restore().unwrap(), Restored::Done { wrote: true, game_changed: true });
    assert_eq!(c.ini(), INI.as_bytes());
    assert!(c.ctx().dir.join(OPTI_PRESET_GAME_CHANGED_NOTE).exists());
    assert!(!record::opti_preset_pending(&c.ctx()), "the note is never pending");
    assert!(optipreset::take_game_changed_for(&c.root, &c.la));
    assert!(!optipreset::take_game_changed_for(&c.root, &c.la), "taken once");
    assert_eq!(codes::OPTI_PRESET_GAME_CHANGED, "OPTI_PRESET_GAME_CHANGED");
}

/// F6: orphan stage files of the writer's exact shape in the copy's bin go on every
/// restore (marker or not); a link, a folder or any other name is never touched, and the
/// record's bin walk sees the same files as before.
#[test]
fn f6_orphan_bin_stages_are_removed_only_by_exact_shape() {
    let c = copy();
    let bin_before = c.bin_names();
    let orphan = format!("bin\\OptiScaler.ini{}{}", crate::apply::STAGE_INFIX, super::RUN);
    tk::put(&c.root, &orphan, "half");
    let keep = [
        "bin\\OptiScaler.ini.mbench-stage-0123".to_string(),
        "bin\\OptiScaler.ini.mbench-stage-FEDCBA9876543210FEDCBA9876543210".to_string(),
        format!("bin\\OptiScaler.ini.lbench-stage-{}", super::RUN),
        format!("bin\\other.ini.mbench-stage-{}", super::RUN),
    ];
    for k in &keep {
        tk::put(&c.root, k, "x");
    }
    let dir_name = format!("bin\\OptiScaler.ini.mbench-stage-{}", "f".repeat(32));
    tk::mkdir(&c.root, &dir_name);
    // No marker: the restore point still removes the orphan.
    assert_eq!(c.restore().unwrap(), Restored::Nothing);
    assert!(!c.root.join(&orphan).exists());
    for k in &keep {
        assert!(c.root.join(k).exists(), "{k} kept");
    }
    assert!(c.root.join(&dir_name).is_dir(), "a folder is never touched");
    // The record's bin walk: the same files as before apart from the kept look-alikes.
    let walked: Vec<String> = c.bin_names().into_iter().filter(|n| !n.contains("-stage-")).collect();
    assert_eq!(walked, bin_before);
    assert!(optipreset::is_bin_stage_name(&format!("OptiScaler.ini.mbench-stage-{}", super::RUN)));
    assert!(!optipreset::is_bin_stage_name(&format!("OptiScaler.ini.mbench-stage-{}x", super::RUN)));
}

/// sgv2e item 4: the production running check is the saves' rule on the gated
/// copy's root, so an engine of another family (a stub named `clancy.exe`,
/// running from the copy's `bin`) blocks the edit and the restore exactly like
/// `larp.exe`; the old larp-name check did not see it.
#[test]
fn sgv2e_a_running_non_larp_engine_blocks_apply_and_restore() {
    use std::process::{Child, Command, Stdio};
    struct Kill(Child);
    impl Drop for Kill {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let c = copy();
    let stub = c.root.join("bin\\clancy.exe");
    tk::put(&c.root, "bin\\clancy.exe", std::fs::read(tk::helper_exe("mbench-sleeper")).unwrap());
    let start = || Kill(Command::new(&stub).arg("60").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().expect("spawn stub"));
    let settle = |want: bool| {
        for _ in 0..200 {
            if optipreset::game_running(&c.root) == want {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        panic!("game_running never became {want}");
    };
    let g = start();
    settle(true);
    // The old check (larp names only) missed it.
    assert!(crate::spawn::game_pids(&c.root, &crate::spawn::game_exe_names()).unwrap().is_empty());
    let e = optipreset::apply_for(&c.root, &c.la, FG_OFF, &|| Ok(())).unwrap_err();
    assert_eq!(e.code, codes::OPTI_PRESET_GAME_RUNNING);
    assert_eq!((c.ini(), c.pending_files()), (INI.as_bytes().to_vec(), vec![false, false]));
    drop(g);
    settle(false);
    assert!(optipreset::apply_for(&c.root, &c.la, FG_OFF, &|| Ok(())).unwrap().wrote);
    assert_eq!(c.pending_files(), [true, true]);
    let g = start();
    settle(true);
    assert_eq!(optipreset::restore_for(&c.root, &c.la).unwrap_err().code, codes::OPTI_PRESET_GAME_RUNNING);
    assert_eq!((c.ini(), c.pending_files()), (edited(INI), vec![true, true]));
    drop(g);
    settle(false);
    assert_eq!(optipreset::restore_for(&c.root, &c.la).unwrap(), Restored::Done { wrote: true, game_changed: false });
    assert_eq!((c.ini(), c.pending_files()), (INI.as_bytes().to_vec(), vec![false, false]));
}
