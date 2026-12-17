use super::*;
use mbench_testkit as tk;

const ID: &str = "7952987A";

fn host(la: &Path) -> HostEnv {
    HostEnv { local_appdata: Some(la.to_path_buf()), ..Default::default() }
}

/// A fake larp package with everything a real one holds that matters here.
fn package(root: &Path) -> PathBuf {
    let p = tk::mkdir(root, "play-install");
    tk::put(&p, r"bin\larp.exe", b"MZ-larp");
    tk::put(&p, r"bin\OptiScaler.ini", b"[x]\r\na=1\r\n");
    tk::put(&p, "launch.ps1", b"# launch");
    tk::put(&p, "game-dir.txt", b"D:\\GameData\\Game\r\n");
    tk::put(&p, &format!(r"data\{ID}\settings.ini"), b"resolution = default\r\n");
    tk::put(&p, &format!(r"data\{ID}\saves\slot1.sav"), b"SAVE-ONE");
    tk::put(&p, r"mods\theirs.asi", b"someone else's hook");
    tk::put(&p, r"cache\shaders\a.bin", b"cache");
    tk::put(&p, r"logs\play.log", b"log");
    p
}

fn rel_names(root: &Path) -> Vec<String> {
    let mut v: Vec<String> = tk::walk(root).iter().map(|p| p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/")).filter(|s| !s.is_empty()).collect();
    v.sort();
    v
}

#[test]
fn make_copy_copies_the_package_only_and_leaves_the_source_alone() {
    let t = tk::temp();
    let la = tk::mkdir(t.path(), "la");
    let src = package(t.path());
    let before = tk::snapshot(&src);
    let to = t.path().join("bench").join("copy");
    let done = make_copy(&host(&la), &src, &to).unwrap();
    assert_eq!(tk::snapshot(&src), before, "the play install changed");
    let names = rel_names(&to);
    for want in ["bin/larp.exe", "bin/OptiScaler.ini", "launch.ps1", "game-dir.txt", "data/7952987A/settings.ini", "mbench-benchcopy.json"] {
        assert!(names.iter().any(|n| n == want), "{want} missing: {names:?}");
    }
    for no in ["mods", "cache", "logs", "saves", "slot1.sav", "theirs.asi"] {
        assert!(!names.iter().any(|n| n.contains(no)), "{no} was copied: {names:?}");
    }
    assert_eq!(std::fs::read(to.join("game-dir.txt")).unwrap(), b"D:\\GameData\\Game\r\n");
    assert!(!partial_of(&to).exists());
    assert_eq!(config::read_marker(&to).as_deref(), Some(done.copy_id.as_str()));
    assert_eq!(done.files, 5);
    let cfg = config::load_from(Some(&la), &mut |_| true).unwrap();
    assert_eq!(mbench_detect::guard::resolve(cfg.play_install.as_deref().unwrap()), mbench_detect::guard::resolve(&src));
    assert_eq!(mbench_detect::guard::resolve(&cfg.bench_root), mbench_detect::guard::resolve(&to));
    assert_eq!(cfg.runs_root, la.join("mbench").join("runs"));
    // The copy is not the play install and nothing in it is the play install's file.
    assert!(config::disjoint(&cfg.bench_root, cfg.play_install.as_ref().unwrap()));
}

#[test]
fn a_source_file_with_a_second_name_is_copied_as_its_own_file() {
    let t = tk::temp();
    let la = tk::mkdir(t.path(), "la");
    let src = package(t.path());
    tk::extra_link(&src.join(r"bin\larp.exe"), &src.join(r"bin\larp-link.dll"));
    let to = t.path().join("bench");
    make_copy(&host(&la), &src, &to).unwrap();
    tk::overwrite(&to.join(r"bin\larp-link.dll"), b"changed in the copy");
    assert_eq!(std::fs::read(src.join(r"bin\larp.exe")).unwrap(), b"MZ-larp", "the copy shares bytes with the source");
    assert_eq!(std::fs::read(to.join(r"bin\larp.exe")).unwrap(), b"MZ-larp");
}

#[test]
fn links_in_the_source_are_skipped_not_followed() {
    let t = tk::temp();
    let la = tk::mkdir(t.path(), "la");
    let src = package(t.path());
    let outside = tk::mkdir(t.path(), "outside");
    tk::put(&outside, "secret.txt", b"not yours");
    tk::junction(&src.join("data").join("linked"), &outside);
    let to = t.path().join("bench");
    let done = make_copy(&host(&la), &src, &to).unwrap();
    assert_eq!(done.skipped_links, 1);
    assert!(!rel_names(&to).iter().any(|n| n.contains("secret") || n.contains("linked")));
}

fn refusal_code(r: Res<CopyDone>) -> &'static str {
    r.expect_err("expected a refusal").code
}

#[test]
fn make_copy_refusals_write_nothing() {
    let t = tk::temp();
    let la = tk::mkdir(t.path(), "la");
    let src = package(t.path());
    let h = host(&la);
    let full = tk::mkdir(t.path(), "full");
    tk::put(&full, "x.txt", b"x");
    let other = tk::mkdir(t.path(), "other-package");
    tk::put(&other, r"bin\larp.exe", b"MZ");
    tk::put(&other, "game-dir.txt", b"D:\\Game\\Game\r\n");
    tk::mkdir(t.path(), "half.partial");
    let real = tk::mkdir(t.path(), "real");
    tk::junction(&t.path().join("jump"), &real);
    let before = tk::snapshot(t.path());
    assert_eq!(refusal_code(make_copy(&h, &src, &src)), "TARGET_IS_PLAY_INSTALL");
    assert_eq!(refusal_code(make_copy(&h, &src, &src.join("bench"))), "TARGET_IS_PLAY_INSTALL");
    assert_eq!(refusal_code(make_copy(&h, &src, t.path())), "TARGET_IS_PLAY_INSTALL");
    assert_eq!(refusal_code(make_copy(&h, &src, &src.join("data"))), "TARGET_IS_PLAY_INSTALL");
    assert_eq!(refusal_code(make_copy(&h, t.path(), &t.path().join("bench"))), "NOT_A_PACKAGE");
    assert_eq!(refusal_code(make_copy(&h, &src, Path::new("relative\\x"))), "PATH_INVALID");
    assert_eq!(refusal_code(make_copy(&h, &src, Path::new(r"\\server\share\x"))), "PATH_INVALID");
    assert_eq!(refusal_code(make_copy(&h, &src, &la.join(r"VILauncher\bench"))), "TARGET_INSIDE_OR_ABOVE_PROTECTED");
    assert_eq!(refusal_code(make_copy(&h, &src, &la)), "TARGET_INSIDE_OR_ABOVE_PROTECTED");
    assert_eq!(refusal_code(make_copy(&h, &src, &other)), "TARGET_INSIDE_OR_ABOVE_PROTECTED");
    assert_eq!(refusal_code(make_copy(&h, &src, &full)), "TARGET_NOT_EMPTY");
    assert_eq!(refusal_code(make_copy(&h, &src, &t.path().join("half"))), "COPY_PARTIAL_LEFTOVER");
    assert_eq!(refusal_code(make_copy(&h, &src, &t.path().join("jump").join("bench"))), "REPARSE_IN_PATH");
    // Nothing was written anywhere, the play install included.
    assert_eq!(tk::snapshot(t.path()), before, "a refusal wrote something");
    assert!(!config::config_path(&la).exists());
}

#[test]
fn a_copy_cannot_be_the_source_of_a_copy() {
    let t = tk::temp();
    let la = tk::mkdir(t.path(), "la");
    let src = package(t.path());
    let h = host(&la);
    let first = t.path().join("bench1");
    make_copy(&h, &src, &first).unwrap();
    assert_eq!(refusal_code(make_copy(&h, &first, &t.path().join("bench2"))), "SOURCE_IS_BENCH_COPY");
}

#[test]
fn make_copy_refuses_the_play_install_and_allows_a_main_named_folder_elsewhere() {
    let t = tk::temp();
    let la = tk::mkdir(t.path(), "la");
    let main_dir = tk::mkdir(t.path(), r"Games\Larp\main");
    let src = main_dir.join("Larp");
    tk::put(&src, r"bin\larp.exe", b"MZ-larp");
    tk::put(&src, "BUILD.txt", b"b");
    tk::put(&src, "game-dir.txt", b"D:\\GameData\\Game\r\n");
    tk::put(&la, r"mbench\config.toml", format!("play_install = '{}'\nbench_root = '{}'\n", src.display(), t.path().join("bench").display()));
    let h = host(&la);
    // Above the play install and inside it: refused as the play install.
    assert_eq!(refusal_code(make_copy(&h, &src, &main_dir)), "TARGET_IS_PLAY_INSTALL");
    assert_eq!(refusal_code(make_copy(&h, &src, &src.join("bench"))), "TARGET_IS_PLAY_INSTALL");
    assert!(!main_dir.join("bench").exists() && !partial_of(&main_dir.join("bench")).exists());
    // A folder merely named "main" elsewhere is not the dev main install: allowed when disjoint.
    let other = t.path().join(r"GAMES\LARP\MAIN\other");
    let done = make_copy(&h, &src, &other).unwrap_or_else(|e| panic!("{}: {} {}", other.display(), e.code, e.text));
    assert!(done.files >= 2 && other.join(r"bin\larp.exe").is_file());
}

#[test]
fn make_copy_allows_a_user_name_containing_larp() {
    let t = tk::temp();
    let la = tk::mkdir(t.path(), "la");
    let src = package(t.path());
    let to = t.path().join(r"Users\LarpUser\bench");
    let done = make_copy(&host(&la), &src, &to).unwrap();
    assert_eq!(config::read_marker(&to).as_deref(), Some(done.copy_id.as_str()));
    let cfg = config::load_from(Some(&la), &mut |_| true).unwrap();
    assert_eq!(mbench_detect::guard::resolve(&cfg.bench_root), mbench_detect::guard::resolve(&to));
}

/// a7/b8 (S5): an apostrophe in the user or folder name round-trips through
/// the setup save (config.toml double-quoted rendering and parse).
#[test]
fn make_copy_round_trips_apostrophe_paths_in_config() {
    let t = tk::temp();
    let la = tk::mkdir(t.path(), "la");
    let src = package(t.path());
    let parent = tk::mkdir(t.path(), "Users/O'Brien");
    let to = parent.join("Larp Copy");
    let done = make_copy(&host(&la), &src, &to).unwrap();
    let text = std::fs::read_to_string(config::config_path(&la)).unwrap();
    assert!(text.contains("bench_root = \"") && text.contains("play_install = '") && text.contains("O'Brien"), "{text}");
    let cfg = config::load_from(Some(&la), &mut |_| true).unwrap();
    assert_eq!(mbench_detect::guard::resolve(&cfg.bench_root), mbench_detect::guard::resolve(&to));
    assert_eq!(mbench_detect::guard::resolve(cfg.play_install.as_deref().unwrap()), mbench_detect::guard::resolve(&src));
    assert_eq!(config::read_marker(&to).as_deref(), Some(done.copy_id.as_str()));
}

/// a6 (S5): a folder in a cloud-managed (offline) tree is refused with the
/// explicit CLOUD_SYNC_PATH code and message, not the generic path error.
/// Skipped when the OS refuses the offline attribute fixture.
#[test]
fn cloud_sync_folders_are_refused_with_a_plain_message() {
    let t = tk::temp();
    let la = tk::mkdir(t.path(), "la");
    let src = package(t.path());
    let cloud = tk::mkdir(t.path(), "OneDrive - Games");
    if !tk::try_set_offline(&cloud) {
        eprintln!("skipped cloud-sync fixture: this OS refused to set the offline attribute");
        return;
    }
    let e = crate::validate_scan_root(&cloud).unwrap_err();
    assert_eq!(e.code, "CLOUD_SYNC_PATH");
    assert_eq!(e.text, fsread::CLOUD_SYNC_MESSAGE);
    let h = host(&la);
    let e = make_copy(&h, &src, &cloud.join("bench")).unwrap_err();
    assert_eq!(e.code, "CLOUD_SYNC_PATH");
    assert_eq!(e.text, fsread::CLOUD_SYNC_MESSAGE);
    assert!(!cloud.join("bench").exists() && !partial_of(&cloud.join("bench")).exists());
    // A source inside the cloud tree is refused before copying anything.
    let in_cloud = package(&cloud);
    let e = make_copy(&h, &in_cloud, &t.path().join("bench")).unwrap_err();
    assert_eq!(e.code, "CLOUD_SYNC_PATH");
    assert_eq!(e.text, fsread::CLOUD_SYNC_MESSAGE);
    assert!(!t.path().join("bench").exists());
}

#[test]
fn detect_lists_packages_and_play_candidates_skip_the_copy() {
    let t = tk::temp();
    let la = tk::mkdir(t.path(), "la");
    let src = package(t.path());
    let h = host(&la);
    let roots = [mbench_detect::guard::resolve(t.path())];
    let src_resolved = mbench_detect::guard::resolve(&src);
    let found = detect(&h, &roots);
    assert_eq!(found.packages, vec![src_resolved.clone()]);
    let to = t.path().join("bench");
    make_copy(&h, &src, &to).unwrap();
    let found = detect(&h, &roots);
    assert_eq!(found.packages.len(), 2);
    let cfg = config::load_from(Some(&la), &mut |_| true).unwrap();
    assert_eq!(play_candidates(&found, &cfg), vec![src_resolved.clone()]);
    // First start item 5: after the config points at another copy, the first
    // copy (it holds mbench-benchcopy.json) is still never a play install.
    let other = t.path().join("bench2");
    make_copy(&h, &src, &other).unwrap();
    let found = detect(&h, &roots);
    assert_eq!(found.packages.len(), 3);
    let cfg = config::load_from(Some(&la), &mut |_| true).unwrap();
    assert!(config::disjoint(&to, &cfg.bench_root), "the config names the second copy");
    assert_eq!(play_candidates(&found, &cfg), vec![src_resolved]);
}

/// Defect E (g9): a fork package (engine not bin\larp.exe, game-dir.txt
/// present) used as a make-copy source is found as a package but is never a
/// play install; the larp.exe package next to it still is.
#[test]
fn a_fork_package_is_not_a_play_install() {
    let t = tk::temp();
    let la = tk::mkdir(t.path(), "la");
    let larp = package(&tk::mkdir(t.path(), "a"));
    let fork = package(&tk::mkdir(t.path(), "b"));
    tk::vh::make_generic(&fork, "vespera.exe");
    let h = host(&la);
    let roots = [mbench_detect::guard::resolve(t.path())];
    let found = detect(&h, &roots);
    let fork_resolved = mbench_detect::guard::resolve(&fork);
    assert!(found.packages.contains(&fork_resolved), "the fork package is found (as a runtime package): {:?}", found.packages);
    let _ = make_copy(&h, &fork, &t.path().join("bench"));
    let found = detect(&h, &roots);
    let cfg = config::load_from(Some(&la), &mut |_| true).unwrap();
    let c = play_candidates(&found, &cfg);
    assert!(!c.contains(&fork_resolved), "{c:?}");
    assert!(c.contains(&mbench_detect::guard::resolve(&larp)), "{c:?}");
}

#[test]
fn detect_adds_validated_custom_roots_to_the_default_roots() {
    let t = tk::temp();
    let la = tk::mkdir(t.path(), "la");
    let desktop = tk::mkdir(t.path(), "Desktop");
    let env = HostEnv { local_appdata: Some(la), desktop: Some(desktop.clone()), ..Default::default() };
    let made_default = package(&desktop);
    let custom_root = tk::mkdir(t.path(), "custom");
    let custom_pkg = package(&custom_root);
    let found = detect(&env, std::slice::from_ref(&custom_root));
    assert!(found.packages.contains(&made_default), "default roots lost: {:?}", found.packages);
    assert!(found.packages.contains(&custom_pkg), "custom root not scanned: {:?}", found.packages);
    // Invalid custom roots are skipped: relative, UNC, device, dot, trailing dot, junction.
    let real = tk::mkdir(t.path(), "real");
    let behind = package(&real);
    let link = t.path().join("link");
    tk::junction(&link, &real);
    let bad: Vec<PathBuf> = vec![PathBuf::from("relative"), PathBuf::from(r"\\server\share\x"), PathBuf::from(r"\\?\C:\x"), t.path().join("."), t.path().join("bad."), link.clone()];
    for b in &bad {
        assert!(crate::validate_scan_root(b).is_err(), "{b:?} accepted");
        let f = detect(&env, std::slice::from_ref(b));
        assert!(!f.packages.contains(&behind), "{b:?} followed: {:?}", f.packages);
    }
    assert!(crate::validate_scan_root(&custom_root).is_ok());
}

#[test]
fn detect_uses_the_persisted_custom_roots_when_none_are_passed() {
    let t = tk::temp();
    let la = tk::mkdir(t.path(), "la");
    let desktop = tk::mkdir(t.path(), "Desktop");
    let env = HostEnv { local_appdata: Some(la.clone()), desktop: Some(desktop.clone()), ..Default::default() };
    let custom_root = tk::mkdir(t.path(), "custom");
    let custom_pkg = package(&custom_root);
    mbench_detect::scan::write_custom_roots(&config::store_dir(&la), std::slice::from_ref(&custom_root)).unwrap();
    // `mbench setup detect` passes no explicit roots: scan-roots.txt applies.
    let found = detect(&env, &[]);
    assert!(found.packages.contains(&custom_pkg), "persisted custom root not scanned: {:?}", found.packages);
    // An explicit root list still replaces the persisted roots.
    let found = detect(&env, &[desktop]);
    assert!(!found.packages.contains(&custom_pkg));
}

// ---- install / uninstall ---------------------------------------------------

const VH: &[u8] = b"vicehook-test-bytes";
const DIR: &[u8] = b"director-test-bytes";
const PM: &[u8] = b"presentmon-test-bytes";

fn sha32(b: &[u8]) -> [u8; 32] {
    let hex = fsread::sha256_bytes(b);
    let mut out = [0u8; 32];
    for (i, x) in out.iter_mut().enumerate() {
        *x = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap();
    }
    out
}

fn pins() -> InstallPins {
    fn ok(p: &Path) -> Result<String, String> {
        fsread::sha256_file(p, None).map(|x| x.0).map_err(|_| "x".to_string())
    }
    InstallPins { verify_vicehook: ok, director_sha256: Some(sha32(DIR)), presentmon_size: PM.len() as u64, presentmon_sha256: Some(sha32(PM)) }
}

fn bundle(t: &Path) -> PathBuf {
    let b = tk::mkdir(t, "bundle");
    tk::put(&b, VICEHOOK_FILE, VH);
    tk::put(&b, DIRECTOR_FILE, DIR);
    tk::put(&b, mbench_presentmon::pin::PM_ASSET, PM);
    b
}

/// A ready environment: package, copy made, bundle present.
fn ready() -> (tk::TempDir, HostEnv, Config, PathBuf) {
    let t = tk::temp();
    let la = tk::mkdir(t.path(), "la");
    let src = package(t.path());
    let h = host(&la);
    make_copy(&h, &src, &t.path().join("bench")).unwrap();
    let cfg = config::load_from(Some(&la), &mut |_| true).unwrap();
    let b = bundle(t.path());
    (t, h, cfg, b)
}

#[test]
fn install_stages_both_tools_outside_the_copy_and_is_repeatable() {
    let (t, h, cfg, b) = ready();
    let copy_before = tk::snapshot(&cfg.bench_root);
    let play_before = tk::snapshot(cfg.play_install.as_ref().unwrap());
    let d = install(&h, &cfg, &b, &pins()).unwrap();
    assert_eq!(d, InstallDone { written: 3, already_there: 0 });
    let store = t.path().join("la").join("mbench");
    assert_eq!(std::fs::read(store.join(VH_REL)).unwrap(), VH);
    assert_eq!(std::fs::read(store.join(DIRECTOR_REL)).unwrap(), DIR);
    assert_eq!(std::fs::read(store.join(PM_REL)).unwrap(), PM);
    assert!(store.join(config::MANIFEST_NAME).exists());
    assert_eq!(tk::snapshot(&cfg.bench_root), copy_before, "the benchmark copy was touched");
    assert_eq!(tk::snapshot(cfg.play_install.as_ref().unwrap()), play_before, "the play install was touched");
    // Again: nothing new, and the record still says setup created them.
    assert_eq!(install(&h, &cfg, &b, &pins()).unwrap(), InstallDone { written: 0, already_there: 3 });
    let m = read_manifest(&store).unwrap().unwrap();
    assert!(m.files.iter().all(|f| f.created) && m.dirs.len() == TOOL_DIRS.len());
}

/// F7: a fresh install creates `vicehook`, `vicehook\out`, `director` and
/// `director\out` with the protected DACL the legacy-store migration gives
/// them (owner = the current user; DACL protected, nothing inherited; full
/// control for the user and SYSTEM only), and uninstall still removes them.
#[test]
fn fresh_install_creates_the_tool_folders_with_the_protected_dacl() {
    use mbench_detect::out::{current_user_sid, read_dir_acl};
    let (t, h, cfg, b) = ready();
    let store = t.path().join("la").join("mbench");
    assert!(!store.join("vicehook").exists() && !store.join("director").exists() && !store.join("presentmon").exists(), "fresh store");
    install(&h, &cfg, &b, &pins()).unwrap();
    let user = current_user_sid().unwrap();
    let mut want = vec![user.clone(), "S-1-5-18".to_string()];
    want.sort();
    for d in TOOL_DIRS {
        let a = read_dir_acl(&store.join(d)).unwrap();
        assert!(a.dacl_protected && a.inherited_aces == 0 && a.other_aces == 0 && !a.null_dacl, "{d}: {a:?}");
        assert!(a.owner.as_deref().is_some_and(|o| o.eq_ignore_ascii_case(&user)), "{d}: owner {:?}", a.owner);
        let mut sids = a.allow_sids.clone();
        sids.sort();
        assert_eq!(sids, want, "{d}");
    }
    assert_eq!(read_manifest(&store).unwrap().unwrap().dirs, TOOL_DIRS.to_vec());
    // The store root itself keeps its inherited ACL (only the tool folders are protected).
    assert!(!read_dir_acl(&store).unwrap().dacl_protected);
    let u = uninstall(&h).unwrap();
    assert_eq!(u.removed, 3);
    assert!(TOOL_DIRS.iter().all(|d| !store.join(d).exists()), "the protected folders are removed again");
}

#[test]
fn install_refuses_tampered_tools_and_writes_nothing() {
    let (t, h, cfg, b) = ready();
    let store = t.path().join("la").join("mbench");
    tk::put(&b, DIRECTOR_FILE, b"tampered");
    assert_eq!(install(&h, &cfg, &b, &pins()).unwrap_err().code, "TOOL_HASH_MISMATCH");
    tk::put(&b, DIRECTOR_FILE, DIR);
    let mut p = pins();
    p.verify_vicehook = |_| Err("VH_HASH_MISMATCH".into());
    assert_eq!(install(&h, &cfg, &b, &p).unwrap_err().code, "TOOL_HASH_MISMATCH");
    let mut p = pins();
    p.director_sha256 = None;
    assert_eq!(install(&h, &cfg, &b, &p).unwrap_err().code, "TOOL_HASH_MISMATCH");
    assert!(!store.join("vicehook").exists() && !store.join("director").exists() && !store.join(config::MANIFEST_NAME).exists());
    tk::put(&b, mbench_presentmon::pin::PM_ASSET, b"wrong bytes");
    assert_eq!(install(&h, &cfg, &b, &pins()).unwrap_err().code, "PRESENTMON_HASH_MISMATCH");
    tk::put(&b, mbench_presentmon::pin::PM_ASSET, PM);
    let mut p = pins();
    p.presentmon_sha256 = None;
    assert_eq!(install(&h, &cfg, &b, &p).unwrap_err().code, "PRESENTMON_HASH_MISMATCH");
    tk::rmfile(&b.join(mbench_presentmon::pin::PM_ASSET));
    assert_eq!(install(&h, &cfg, &b, &pins()).unwrap_err().code, "BUNDLE_PRESENTMON_MISSING");
    tk::put(&b, mbench_presentmon::pin::PM_ASSET, PM);
    assert!(!store.join("vicehook").exists() && !store.join("director").exists() && !store.join("presentmon").exists() && !store.join(config::MANIFEST_NAME).exists());
    tk::rmfile(&b.join(VICEHOOK_FILE));
    assert_eq!(install(&h, &cfg, &b, &pins()).unwrap_err().code, "BUNDLE_MISSING");
}

#[test]
fn install_does_not_need_the_copy_and_backs_up_a_foreign_file_never_overwrites() {
    // The tool store is independent of the benchmark copy: install succeeds with
    // a bench_root that does not exist, writes nothing there, and stages the
    // tools only in the store.
    let (t0, h0, cfg0, b0) = ready();
    let nowhere = t0.path().join("nowhere");
    let no_copy = Config { bench_root: nowhere.clone(), ..cfg0 };
    let d0 = install(&h0, &no_copy, &b0, &pins()).unwrap();
    assert_eq!(d0, InstallDone { written: 3, already_there: 0 });
    assert!(!nowhere.exists(), "install must not create or touch the benchmark copy");
    let store0 = t0.path().join("la").join("mbench");
    assert_eq!((std::fs::read(store0.join(VH_REL)).unwrap().as_slice(), std::fs::read(store0.join(DIRECTOR_REL)).unwrap().as_slice(), std::fs::read(store0.join(PM_REL)).unwrap().as_slice()), (VH, DIR, PM));

    // A fresh store with a foreign file in the way backs it up and restores it on uninstall.
    let (t, h, cfg, b) = ready();
    let store = t.path().join("la").join("mbench");
    tk::put(&store, DIRECTOR_REL, b"somebody else's director");
    let d = install(&h, &cfg, &b, &pins()).unwrap();
    assert_eq!(d.written, 3);
    assert_eq!(std::fs::read(store.join(DIRECTOR_REL)).unwrap(), DIR);
    let bak = store.join(format!("{DIRECTOR_REL}.pre-mbench.bak"));
    assert_eq!(std::fs::read(&bak).unwrap(), b"somebody else's director");
    // Uninstall puts the earlier file back.
    let u = uninstall(&h).unwrap();
    assert_eq!((u.removed, u.restored), (3, 1));
    assert_eq!(std::fs::read(store.join(DIRECTOR_REL)).unwrap(), b"somebody else's director");
    assert!(!bak.exists());
}

/// R3 (c): an install record written before the rename (schema `lbench-setup-manifest/1`,
/// backup `.pre-lbench.bak`) still reads, and its backup is put back.
#[test]
fn an_old_pre_lbench_backup_and_manifest_schema_are_still_restored() {
    let (t, h, cfg, b) = ready();
    let store = t.path().join("la").join("mbench");
    tk::put(&store, DIRECTOR_REL, b"somebody else's director");
    install(&h, &cfg, &b, &pins()).unwrap();
    let mpath = store.join(config::MANIFEST_NAME);
    let old = std::fs::read_to_string(&mpath).unwrap().replace(".pre-mbench.bak", ".pre-lbench.bak").replace("mbench-setup-manifest/1", "lbench-setup-manifest/1");
    assert!(old.contains(".pre-lbench.bak") && old.contains("\"lbench-setup-manifest/1\""));
    tk::overwrite(&mpath, old.as_bytes());
    tk::put(&store, &format!("{DIRECTOR_REL}.pre-lbench.bak"), b"somebody else's director");
    let u = uninstall(&h).unwrap();
    assert_eq!((u.removed, u.restored), (3, 1));
    assert_eq!(std::fs::read(store.join(DIRECTOR_REL)).unwrap(), b"somebody else's director");
}

#[test]
fn backups_are_numbered_and_never_reused() {
    let (t, h, cfg, b) = ready();
    let store = t.path().join("la").join("mbench");
    tk::put(&store, DIRECTOR_REL, b"first");
    tk::put(&store, &format!("{DIRECTOR_REL}.pre-mbench.bak"), b"old backup");
    install(&h, &cfg, &b, &pins()).unwrap();
    assert_eq!(std::fs::read(store.join(format!("{DIRECTOR_REL}.pre-mbench.bak"))).unwrap(), b"old backup");
    assert_eq!(std::fs::read(store.join(format!("{DIRECTOR_REL}.pre-mbench.bak-2"))).unwrap(), b"first");
    let m = read_manifest(&store).unwrap().unwrap();
    assert!(m.files.iter().all(|f| !f.sha256.is_empty()));
    assert!(m.files.iter().any(|f| f.backup.as_deref() == Some(&format!("{DIRECTOR_REL}.pre-mbench.bak-2"))));
}

#[test]
fn a_failed_install_rolls_everything_back() {
    let (t, h, cfg, b) = ready();
    let store = t.path().join("la").join("mbench");
    // The ViceHook file in the way is foreign (gets backed up first); the Director
    // write then fails because its temp name is taken by a folder.
    tk::put(&store, VH_REL, b"foreign vicehook");
    tk::mkdir(&store, r"director\out\.lbench-director.asi.setup-tmp");
    let e = install(&h, &cfg, &b, &pins()).unwrap_err();
    assert_eq!(e.code, "INSTALL_FAILED");
    assert_eq!(std::fs::read(store.join(VH_REL)).unwrap(), b"foreign vicehook");
    assert!(!store.join(format!("{VH_REL}.pre-mbench.bak")).exists(), "backup left behind");
    assert!(!store.join(DIRECTOR_REL).exists());
    assert!(!store.join(config::MANIFEST_NAME).exists());
}

#[test]
fn a_failed_install_removes_the_folders_and_files_it_made() {
    let (t, h, cfg, b) = ready();
    let store = t.path().join("la").join("mbench");
    tk::mkdir(&store, r"director\out\.lbench-director.asi.setup-tmp");
    assert_eq!(install(&h, &cfg, &b, &pins()).unwrap_err().code, "INSTALL_FAILED");
    assert!(!store.join(VH_REL).exists() && !store.join("vicehook").exists(), "a half install");
}

#[test]
fn uninstall_keeps_a_user_changed_file_and_its_backup_and_reports_it() {
    let (t, h, cfg, b) = ready();
    let store = t.path().join("la").join("mbench");
    tk::put(&store, VH_REL, b"foreign vicehook");
    install(&h, &cfg, &b, &pins()).unwrap();
    tk::overwrite(&store.join(VH_REL), b"user tuned");
    let u = uninstall(&h).unwrap();
    assert_eq!((u.removed, u.kept_changed, u.restored), (2, 1, 0));
    assert_eq!(u.kept, vec![VH_REL.to_string()]);
    assert_eq!(std::fs::read(store.join(VH_REL)).unwrap(), b"user tuned");
    assert_eq!(std::fs::read(store.join(format!("{VH_REL}.pre-mbench.bak"))).unwrap(), b"foreign vicehook");
}

#[test]
fn uninstall_refuses_a_backup_name_that_leaves_its_file() {
    let (t, h, _cfg, _b) = ready();
    let store = t.path().join("la").join("mbench");
    let victim = tk::put(t.path(), "victim.txt", b"keep me");
    let evil = format!(r#"{{"schema":"{MANIFEST_SCHEMA}","created":0,"files":[{{"rel":"{}","sha256":"x","size":7,"created":true,"backup":"..\\..\\victim.txt"}}],"dirs":[]}}"#, VH_REL.replace('\\', "\\\\"));
    tk::put(&store, config::MANIFEST_NAME, evil);
    assert_eq!(uninstall(&h).unwrap_err().code, "MANIFEST_INVALID");
    assert_eq!(std::fs::read(&victim).unwrap(), b"keep me");
}

#[test]
fn uninstall_removes_only_what_install_made() {
    let (t, h, cfg, b) = ready();
    let store = t.path().join("la").join("mbench");
    tk::put(&store, r"runs\keep.txt", b"results");
    install(&h, &cfg, &b, &pins()).unwrap();
    let copy_before = tk::snapshot(&cfg.bench_root);
    let d = uninstall(&h).unwrap();
    assert_eq!(d, UninstallDone { removed: 3, ..Default::default() });
    for gone in [VH_REL, DIRECTOR_REL, PM_REL, config::MANIFEST_NAME, "vicehook", "director", "presentmon"] {
        assert!(!store.join(gone).exists(), "{gone} left");
    }
    assert!(store.join(config::FILE_NAME).exists() && store.join(r"runs\keep.txt").exists());
    assert_eq!(tk::snapshot(&cfg.bench_root), copy_before);
    assert!(uninstall(&h).unwrap().nothing_installed);
}

#[test]
fn uninstall_keeps_changed_files_and_what_it_did_not_create() {
    let (t, h, cfg, b) = ready();
    let store = t.path().join("la").join("mbench");
    // The Director was already there (identical): setup did not create it.
    tk::put(&store, DIRECTOR_REL, DIR);
    install(&h, &cfg, &b, &pins()).unwrap();
    // The ViceHook file changes after setup.
    tk::overwrite(&store.join(VH_REL), b"edited by the user");
    let d = uninstall(&h).unwrap();
    assert_eq!(d, UninstallDone { removed: 1, kept_changed: 1, kept: vec![VH_REL.to_string()], ..Default::default() });
    assert_eq!(std::fs::read(store.join(DIRECTOR_REL)).unwrap(), DIR);
    assert_eq!(std::fs::read(store.join(VH_REL)).unwrap(), b"edited by the user");
    assert!(!store.join(PM_REL).exists());
    assert!(!store.join(config::MANIFEST_NAME).exists());
}

#[test]
fn uninstall_refuses_a_manifest_that_names_other_paths() {
    let (t, h, _cfg, _b) = ready();
    let store = t.path().join("la").join("mbench");
    let victim = tk::put(t.path(), "victim.txt", b"keep me");
    let evil = format!(r#"{{"schema":"{MANIFEST_SCHEMA}","created":0,"files":[{{"rel":"..\\..\\victim.txt","sha256":"x","size":7,"created":true}}],"dirs":[]}}"#);
    tk::put(&store, config::MANIFEST_NAME, evil);
    assert_eq!(uninstall(&h).unwrap_err().code, "MANIFEST_INVALID");
    assert_eq!(std::fs::read(&victim).unwrap(), b"keep me");
    let evil_dir = format!(r#"{{"schema":"{MANIFEST_SCHEMA}","created":0,"files":[],"dirs":["..\\.."]}}"#);
    tk::put(&store, config::MANIFEST_NAME, evil_dir);
    assert_eq!(uninstall(&h).unwrap_err().code, "MANIFEST_INVALID");
    let evil_pm = format!(r#"{{"schema":"{MANIFEST_SCHEMA}","created":0,"files":[{{"rel":"presentmon\\..\\..\\victim.txt","sha256":"x","size":7,"created":true}}],"dirs":[]}}"#);
    tk::put(&store, config::MANIFEST_NAME, evil_pm);
    assert_eq!(uninstall(&h).unwrap_err().code, "MANIFEST_INVALID");
    assert_eq!(std::fs::read(&victim).unwrap(), b"keep me");
}

#[test]
fn uninstall_does_not_follow_a_junction_in_the_store() {
    let (t, h, cfg, b) = ready();
    let store = t.path().join("la").join("mbench");
    install(&h, &cfg, &b, &pins()).unwrap();
    // Replace the staged folder by a junction to a folder holding an identical-named file.
    let elsewhere = tk::mkdir(t.path(), "elsewhere");
    tk::put(&elsewhere, r"out\lbench-director.asi", DIR);
    tk::rmfile(&store.join(DIRECTOR_REL));
    tk::rmdir(&store.join(r"director\out"));
    tk::junction(&store.join(r"director\out"), &elsewhere.join("out"));
    let d = uninstall(&h).unwrap();
    assert_eq!((d.removed, d.kept_changed), (2, 1));
    assert_eq!(std::fs::read(elsewhere.join(r"out\lbench-director.asi")).unwrap(), DIR, "followed a junction");
}

#[test]
fn presentmon_is_staged_verified_and_recorded() {
    let (t, h, cfg, b) = ready();
    let store = t.path().join("la").join("mbench");
    assert!(PM_REL.ends_with(mbench_presentmon::pin::PM_ASSET));
    let d = install(&h, &cfg, &b, &pins()).unwrap();
    assert_eq!(d.written, 3);
    assert_eq!(std::fs::read(store.join(PM_REL)).unwrap(), PM);
    let m = read_manifest(&store).unwrap().unwrap();
    let f = m.files.iter().find(|f| f.rel == PM_REL).unwrap();
    assert_eq!((f.size, f.sha256.as_str(), f.created), (PM.len() as u64, fsread::sha256_bytes(PM).as_str(), true));
    assert!(m.dirs.iter().any(|d| d == "presentmon"));
    let a = mbench_detect::out::read_dir_acl(&store.join("presentmon")).unwrap();
    assert!(a.dacl_protected && a.other_aces == 0 && !a.null_dacl);
    let u = uninstall(&h).unwrap();
    assert_eq!(u.removed, 3);
    assert!(!store.join(PM_REL).exists() && !store.join("presentmon").exists());
}

/// One-click flow: a bundle without PresentMon is accepted when the pinned
/// PresentMon was already fetched to its store destination. It counts as
/// already in place, is recorded as not created by setup, and uninstall keeps it.
#[test]
fn install_accepts_a_pinned_presentmon_already_at_the_store() {
    let (t, h, cfg, b) = ready();
    let store_dir = t.path().join("la").join("mbench");
    tk::rmfile(&b.join(mbench_presentmon::pin::PM_ASSET));
    tk::put(&store_dir, PM_REL, PM);
    let d = install(&h, &cfg, &b, &pins()).unwrap();
    assert_eq!(d, InstallDone { written: 2, already_there: 1 });
    assert_eq!(std::fs::read(store_dir.join(PM_REL)).unwrap(), PM);
    let m = read_manifest(&store_dir).unwrap().unwrap();
    let f = m.files.iter().find(|f| f.rel == PM_REL).unwrap();
    assert!(!f.created, "a pre-existing PresentMon must not be recorded as created");
    assert!(f.backup.is_none());
    assert_eq!((f.size, f.sha256.as_str()), (PM.len() as u64, fsread::sha256_bytes(PM).as_str()));
    assert!(!m.dirs.iter().any(|d| d == "presentmon"), "the pre-existing folder must not be claimed");
    let st = wizard::setup_state_with(&h, &pins());
    assert_eq!((st.tools.status, st.tools.verified), (wizard::ToolsStatus::Installed, true));
    assert_eq!(st.presentmon.status, wizard::PresentmonStatus::Ok);
    let u = uninstall(&h).unwrap();
    assert_eq!((u.removed, u.kept_changed, u.restored), (2, 0, 0));
    assert_eq!(std::fs::read(store_dir.join(PM_REL)).unwrap(), PM);
    assert!(!store_dir.join(VH_REL).exists() && !store_dir.join(DIRECTOR_REL).exists());
}

/// A bundle without PresentMon and a different file at the store destination is
/// refused with PRESENTMON_HASH_MISMATCH; nothing is overwritten or staged.
#[test]
fn install_refuses_a_wrong_presentmon_at_the_store() {
    let (t, h, cfg, b) = ready();
    let store_dir = t.path().join("la").join("mbench");
    tk::rmfile(&b.join(mbench_presentmon::pin::PM_ASSET));
    tk::put(&store_dir, PM_REL, b"wrong bytes");
    let before = tk::snapshot(t.path());
    assert_eq!(install(&h, &cfg, &b, &pins()).unwrap_err().code, "PRESENTMON_HASH_MISMATCH");
    assert_eq!(tk::snapshot(t.path()), before, "a refusal changed something");
    assert_eq!(std::fs::read(store_dir.join(PM_REL)).unwrap(), b"wrong bytes");
    assert!(!store_dir.join(VH_REL).exists() && !store_dir.join(DIRECTOR_REL).exists() && !store_dir.join(config::MANIFEST_NAME).exists());
}

/// Neither the bundle nor the store has PresentMon: BUNDLE_PRESENTMON_MISSING.
#[test]
fn install_needs_presentmon_in_the_bundle_or_the_store() {
    let (t, h, cfg, b) = ready();
    let store_dir = t.path().join("la").join("mbench");
    tk::rmfile(&b.join(mbench_presentmon::pin::PM_ASSET));
    let before = tk::snapshot(t.path());
    assert_eq!(install(&h, &cfg, &b, &pins()).unwrap_err().code, "BUNDLE_PRESENTMON_MISSING");
    assert_eq!(tk::snapshot(t.path()), before);
    assert!(!store_dir.join(VH_REL).exists() && !store_dir.join(DIRECTOR_REL).exists() && !store_dir.join(PM_REL).exists());
    assert!(!store_dir.join(config::MANIFEST_NAME).exists());
}

#[test]
fn presentmon_changed_file_is_kept_and_backup_preserved() {
    let (t, h, _cfg, b) = ready();
    let store = t.path().join("la").join("mbench");
    tk::put(&store, PM_REL, b"old presentmon");
    install(&h, &_cfg, &b, &pins()).unwrap();
    let bak = store.join(format!("{PM_REL}.pre-mbench.bak"));
    assert_eq!(std::fs::read(&bak).unwrap(), b"old presentmon");
    tk::overwrite(&store.join(PM_REL), b"user tuned presentmon");
    let u = uninstall(&h).unwrap();
    assert_eq!((u.removed, u.kept_changed, u.restored), (2, 1, 0));
    assert_eq!(u.kept, vec![PM_REL.to_string()]);
    assert_eq!(std::fs::read(store.join(PM_REL)).unwrap(), b"user tuned presentmon");
    assert_eq!(std::fs::read(&bak).unwrap(), b"old presentmon");
}

// ---- G8 wizard gaps

mod wizard_tests {
    use super::*;
    use crate::wizard::{self, Verdict};

    fn pkg(root: &Path, name: &str, game: Option<u64>) -> PathBuf {
        let p = root.join(name);
        tk::put(&p, r"bin\larp.exe", b"MZ");
        tk::put(&p, "BUILD.txt", b"b");
        if let Some(n) = game {
            let g = root.join(format!("{name}-game"));
            tk::put(&g, mbench_detect::GAME_EXE_NAME, vec![0u8; n as usize]);
            tk::put(&p, "game-dir.txt", g.to_string_lossy().as_bytes());
        }
        p
    }

    /// a5/c10: with no play install on file an unmarked folder is never adopted
    /// (no marker written into a possible real install); a marked copy or a known
    /// disjoint play install still works.
    #[test]
    fn adopt_guard_needs_play_install_or_an_existing_marker() {
        let t = tk::temp();
        let la = tk::mkdir(t.path(), "la");
        let h = host(&la);
        let pkg_dir = pkg(t.path(), "mine", None);
        let pkg_before = tk::snapshot(&pkg_dir);
        let e = wizard::adopt_with(&h, &pkg_dir, None).unwrap_err();
        assert_eq!(e.code, "ADOPT_PLAY_INSTALL_UNSET");
        assert!(config::read_marker(&pkg_dir).is_none(), "no marker in an unmarked folder");
        assert_eq!(tk::snapshot(&pkg_dir), pkg_before, "the folder was touched");
        assert!(!config::config_path(&la).exists());
        // An already-marked copy is safe to adopt even with no play install on file.
        let marked = pkg(t.path(), "marked", None);
        let id = "0123456789abcdef0123456789abcdef";
        tk::put(&marked, config::MARKER_NAME, format!(r#"{{"created_by":"mbench","copy_id":"{id}"}}"#));
        assert_eq!(wizard::adopt_with(&h, &marked, None).unwrap(), id);
        // With the play install known and disjoint, an unmarked package is adopted and marked.
        let play = pkg(t.path(), "play", None);
        let other = pkg(t.path(), "other", None);
        let cfg = Config { play_install: Some(play.clone()), bench_root: t.path().join("unset"), runs_root: la.join("r"), presentmon: la.join("pm.exe") };
        let new_id = wizard::adopt_with(&h, &other, Some(cfg.clone())).unwrap();
        assert_eq!(config::read_marker(&other).as_deref(), Some(new_id.as_str()));
        // The play install itself (or a folder inside it) is refused and gets no marker.
        let inside = pkg(&play, "inner", None);
        assert_eq!(wizard::adopt_with(&h, &play, Some(cfg.clone())).unwrap_err().code, "TARGET_IS_PLAY_INSTALL");
        assert_eq!(wizard::adopt_with(&h, &inside, Some(cfg)).unwrap_err().code, "TARGET_IS_PLAY_INSTALL");
        assert!(config::read_marker(&play).is_none() && config::read_marker(&inside).is_none());
    }

    /// a7/b8 (S5): adopting a package under an apostrophe path saves a
    /// double-quoted config that reads back to the same paths.
    #[test]
    fn adopt_round_trips_apostrophe_paths_in_config() {
        let t = tk::temp();
        let la = tk::mkdir(t.path(), "la");
        let parent = tk::mkdir(t.path(), "Users/O'Brien");
        let copy = pkg(&parent, "Larp Copy", None);
        let play = pkg(t.path(), "play", None);
        let base = Config { play_install: Some(play.clone()), bench_root: t.path().join("unset"), runs_root: la.join("r"), presentmon: la.join("pm.exe") };
        let id = wizard::adopt_with(&host(&la), &copy, Some(base)).unwrap();
        let cfg = config::load_from(Some(&la), &mut |_| true).unwrap();
        assert_eq!(cfg.bench_root, copy);
        assert_eq!(cfg.play_install.as_deref(), Some(play.as_path()));
        assert_eq!(config::read_marker(&copy).as_deref(), Some(id.as_str()));
        assert!(std::fs::read_to_string(config::config_path(&la)).unwrap().contains("bench_root = \""));
    }

    /// a6 (S5): adopting a folder under a cloud-managed root is refused with
    /// the explicit code/message and writes no marker.
    #[test]
    fn adopt_refuses_a_cloud_sync_folder_with_a_plain_message() {
        let t = tk::temp();
        let la = tk::mkdir(t.path(), "la");
        let cloud = tk::mkdir(t.path(), "OneDrive");
        let copy = pkg(&cloud, "copy", None);
        if !tk::try_set_offline(&cloud) {
            eprintln!("skipped cloud-sync fixture: this OS refused to set the offline attribute");
            return;
        }
        let e = wizard::adopt_with(&host(&la), &copy, None).unwrap_err();
        assert_eq!(e.code, "CLOUD_SYNC_PATH");
        assert_eq!(e.text, fsread::CLOUD_SYNC_MESSAGE);
        assert!(config::read_marker(&copy).is_none(), "no marker was written into a cloud-synced folder");
    }

    #[test]
    fn uninstall_copy_refuses_a_copy_inside_the_play_install() {
        let t = tk::temp();
        let la = tk::mkdir(t.path(), "la");
        let copy = pkg(t.path(), "copy", None);
        let id = "0123456789abcdef0123456789abcdef";
        tk::put(&copy, config::MARKER_NAME, format!(r#"{{"created_by":"mbench","copy_id":"{id}"}}"#));
        let cfg = Config { play_install: Some(t.path().to_path_buf()), bench_root: copy.clone(), runs_root: la.join("r"), presentmon: la.join("pm.exe") };
        assert_eq!(wizard::uninstall_copy(&host(&la), &cfg, Some(&wizard::confirm_word(id))).unwrap_err().code, "TARGET_IS_PLAY_INSTALL");
        assert!(copy.join(r"bin\larp.exe").exists(), "the copy was touched");
    }

    #[test]
    fn verdict_is_unsupported_for_another_build_and_unverified_without_game() {
        let t = tk::temp();
        assert_eq!(wizard::build_verdict(&pkg(t.path(), "a", Some(10))), Verdict::UnsupportedBuild);
        assert_eq!(wizard::require_supported(&pkg(t.path(), "b", Some(10))).unwrap_err().code, "UNSUPPORTED_BUILD");
        assert_eq!(wizard::build_verdict(&pkg(t.path(), "c", None)), Verdict::Unverified);
    }

    #[test]
    fn adopt_marks_the_folder_and_refuses_the_play_install_and_non_packages() {
        let t = tk::temp();
        let la = tk::mkdir(t.path(), "la");
        let play = pkg(t.path(), "play", None);
        let mine = pkg(t.path(), "mine", None);
        let base = Config { play_install: Some(play.clone()), bench_root: t.path().join("unset"), runs_root: la.join("r"), presentmon: la.join("pm.exe") };
        let id = wizard::adopt_with(&host(&la), &mine, Some(base.clone())).unwrap();
        assert_eq!(config::read_marker(&mine).as_deref(), Some(id.as_str()));
        let cfg = config::load_from(Some(&la), &mut |_| true).unwrap();
        assert_eq!(cfg.bench_root, mine);
        assert_eq!(cfg.play_install, Some(play));
        // The play install is refused, and so is a folder that is no package.
        let play_cfg = Config { play_install: Some(mine.clone()), ..cfg.clone() };
        assert_eq!(wizard::adopt_with(&host(&la), &mine, Some(play_cfg)).unwrap_err().code, "TARGET_IS_PLAY_INSTALL");
        let plain = tk::mkdir(t.path(), "plain");
        assert_eq!(wizard::adopt_with(&host(&la), &plain, None).unwrap_err().code, "NOT_A_PACKAGE");
        // Another build is refused and gets no marker.
        let odd = pkg(t.path(), "odd", Some(10));
        assert_eq!(wizard::adopt_with(&host(&la), &odd, Some(base)).unwrap_err().code, "UNSUPPORTED_BUILD");
        assert!(config::read_marker(&odd).is_none());
    }

    #[test]
    fn uninstall_copy_needs_the_marker_and_the_confirm_word_and_leaves_the_play_install() {
        let t = tk::temp();
        let la = tk::mkdir(t.path(), "la");
        let play = pkg(t.path(), "play", None);
        let play_before = tk::snapshot(&play);
        let copy = pkg(t.path(), "copy", None);
        tk::put(&copy, r"data\7952987A\saves\s1\x", b"save");
        let cfg = |c: &Path| Config { play_install: Some(play.clone()), bench_root: c.to_path_buf(), runs_root: la.join("r"), presentmon: la.join("pm.exe") };
        // No marker: left alone.
        assert_eq!(wizard::uninstall_copy(&host(&la), &cfg(&copy), Some("x")).unwrap_err().code, "NO_MARKER");
        let id = wizard::adopt_with(&host(&la), &copy, Some(cfg(&copy))).unwrap();
        assert_eq!(wizard::uninstall_copy(&host(&la), &cfg(&copy), None).unwrap_err().code, "CONFIRM_NEEDED");
        assert_eq!(wizard::uninstall_copy(&host(&la), &cfg(&copy), Some("nope")).unwrap_err().code, "CONFIRM_NEEDED");
        assert!(copy.exists());
        // The play install can never be the target.
        assert!(wizard::uninstall_copy(&host(&la), &cfg(&play), Some("x")).is_err());
        let done = wizard::uninstall_copy(&host(&la), &cfg(&copy), Some(&wizard::confirm_word(&id))).unwrap();
        assert!(done.files >= 4);
        assert!(!copy.exists());
        assert_eq!(tk::snapshot(&play), play_before);
        // The setup file no longer names the deleted copy and the status reads as a clean PC.
        assert!(!config::config_path(&la).exists(), "the setup file still names the deleted copy");
        assert_eq!(config::load_from(Some(&la), &mut |_| true).unwrap(), config::defaults_for(&la));
        let st = config::status_from(Some(&la), &mut |_| true);
        assert!(!st.config_present && st.first_run && !st.copy_marked);
    }

    #[test]
    fn presentmon_check_refuses_missing_and_wrong_files() {
        let t = tk::temp();
        let pm = tk::put(t.path(), "pm.exe", b"not the pin");
        let mut cfg = Config { play_install: None, bench_root: t.path().join("b"), runs_root: t.path().join("r"), presentmon: t.path().join("none.exe") };
        assert_eq!(wizard::presentmon_check(&cfg).unwrap_err().code, "PRESENTMON_MISSING");
        cfg.presentmon = pm;
        assert_eq!(wizard::presentmon_check(&cfg).unwrap_err().code, "PRESENTMON_WRONG");
    }

    #[test]
    fn setup_state_reports_a_clean_pc() {
        let t = tk::temp();
        let la = tk::mkdir(t.path(), "la");
        let st = wizard::setup_state_with(&host(&la), &pins());
        assert!(st.first_run && !st.config_present && st.config_error.is_none());
        assert_eq!(st.benchmark_copy.status, wizard::CopyStatus::Missing);
        assert_eq!(st.benchmark_copy.path.as_deref(), Some(config::defaults_for(&la).bench_root.as_path()));
        assert_eq!((st.tools.status, st.tools.verified), (wizard::ToolsStatus::Missing, false));
        assert_eq!(st.presentmon.status, wizard::PresentmonStatus::Missing);
        assert!(st.play_install.chosen.is_none() && st.play_install.detected.is_empty());
        assert!(st.runtime.runtimes.is_empty());
        assert_eq!(st.runtime.default, mbench_detect::runtimes::DefaultRuntime::Missing);
    }

    /// P1-10: the default benchmark copy under the store (`<la>\mbench\bench-copy`)
    /// is listed by the setup status as a runtime and is not offered as a play install.
    #[test]
    fn setup_state_lists_the_default_store_bench_copy_as_a_runtime() {
        let t = tk::temp();
        let la = tk::mkdir(t.path(), "la");
        let copy = config::defaults_for(&la).bench_root;
        tk::put(&copy, r"bin\larp.exe", b"MZ");
        tk::put(&copy, "game-dir.txt", "data/1\n");
        tk::put(&copy, r"data\1\settings.ini", "[Graphics]\r\n");
        let id = "0123456789abcdef0123456789abcdef";
        tk::put(&copy, config::MARKER_NAME, format!(r#"{{"created_by":"mbench","copy_id":"{id}"}}"#));
        let st = wizard::setup_state_with(&host(&la), &pins());
        assert_eq!(st.benchmark_copy.status, wizard::CopyStatus::Ready);
        assert!(st.runtime.runtimes.iter().any(|r| r.exe.starts_with(&copy)), "{:?}", st.runtime.runtimes);
        assert!(st.play_install.detected.iter().all(|p| p != &copy), "the copy is not a play install");
        let cfg = Config { play_install: None, bench_root: copy.clone(), runs_root: config::defaults_for(&la).runs_root, presentmon: config::defaults_for(&la).presentmon };
        tk::put(&config::store_dir(&la), config::FILE_NAME, config::render(&cfg));
        let st = wizard::setup_state_with(&host(&la), &pins());
        assert!(st.config_present && st.config_error.is_none());
        assert!(st.runtime.runtimes.iter().any(|r| r.exe.starts_with(&copy)));
    }

    /// g10 leftover: after a first start in which the game closed or crashed by itself (its
    /// files made, the "not confirmed" note names the configured copy) the status is "not
    /// confirmed" and the first start is offered again; a note for another copy is ignored, and
    /// without the note the first start is done.
    #[test]
    fn setup_state_first_start_not_confirmed_while_the_note_names_the_copy() {
        let t = tk::temp();
        let la = tk::mkdir(t.path(), "la");
        let d = config::defaults_for(&la);
        let copy = d.bench_root.clone();
        tk::put(&copy, r"bin\larp.exe", b"MZ");
        tk::put(&copy, "game-dir.txt", "data/1\n");
        tk::put(&copy, r"data\1\settings.ini", "[Graphics]\r\n");
        tk::mkdir(&copy, r"data\1\saves");
        tk::put(&copy, config::MARKER_NAME, r#"{"created_by":"mbench","copy_id":"0123456789abcdef0123456789abcdef"}"#);
        let cfg = Config { play_install: None, bench_root: copy.clone(), runs_root: d.runs_root.clone(), presentmon: d.presentmon.clone() };
        tk::put(&config::store_dir(&la), config::FILE_NAME, config::render(&cfg));
        let st = wizard::setup_state_with(&host(&la), &pins());
        assert_eq!(st.benchmark_copy.status, wizard::CopyStatus::Ready);
        assert!(!st.first_start_todo && !st.first_start_unconfirmed, "files there, no note: done");
        tk::put(&d.runs_root, config::FIRST_START_UNCONFIRMED_NAME, config::first_start_note_form(&copy));
        let st = wizard::setup_state_with(&host(&la), &pins());
        assert!(st.first_start_unconfirmed && st.first_start_todo, "not confirmed: the first start is offered again");
        assert!(crate::cli::FIRST_START_UNCONFIRMED_LINE.starts_with("not confirmed") && crate::cli::FIRST_START_UNCONFIRMED_LINE.contains("mbench setup first-start"));
        tk::put(&d.runs_root, config::FIRST_START_UNCONFIRMED_NAME, r"c:\another\copy");
        let st = wizard::setup_state_with(&host(&la), &pins());
        assert!(!st.first_start_unconfirmed && !st.first_start_todo, "a note for another copy is ignored");
    }

    #[test]
    fn setup_state_reports_ready_tampered_and_wrong_presentmon() {
        let (t, h, cfg, b) = ready();
        install(&h, &cfg, &b, &pins()).unwrap();
        let st = wizard::setup_state_with(&h, &pins());
        assert!(!st.first_run && st.config_present && st.config_error.is_none());
        assert_eq!((st.benchmark_copy.status, st.benchmark_copy.path.as_deref()), (wizard::CopyStatus::Ready, Some(cfg.bench_root.as_path())));
        assert_eq!((st.tools.status, st.tools.verified), (wizard::ToolsStatus::Installed, true));
        assert_eq!(st.presentmon.status, wizard::PresentmonStatus::Ok);
        assert_eq!(st.play_install.chosen.as_deref(), cfg.play_install.as_deref());
        // A11: after an update the pins move on; the untouched files are out of date, not changed.
        let mut newer = pins();
        newer.director_sha256 = Some([0x5a; 32]);
        let st = wizard::setup_state_with(&h, &newer);
        assert_eq!((st.tools.status, st.tools.verified), (wizard::ToolsStatus::OutOfDate, false));
        assert!(st.tools.reason == "These tools are not the version this build uses. Reinstall them." && !st.tools.reason.to_lowercase().contains("tamper"), "{}", st.tools.reason);
        let store = t.path().join("la").join("mbench");
        tk::overwrite(&store.join(VH_REL), b"not the pinned tool");
        let st = wizard::setup_state_with(&h, &pins());
        assert_eq!((st.tools.status, st.tools.verified), (wizard::ToolsStatus::Tampered, false));
        assert!(st.tools.problems.contains(&VH_REL.to_string()));
        tk::put(&store, VH_REL, VH);
        tk::overwrite(&cfg.presentmon, b"wrong presentmon");
        let st = wizard::setup_state_with(&h, &pins());
        assert_eq!(st.presentmon.status, wizard::PresentmonStatus::Wrong);
        assert_eq!(st.tools.status, wizard::ToolsStatus::Installed);
        tk::rmfile(&store.join(config::MANIFEST_NAME));
        let st = wizard::setup_state_with(&h, &pins());
        assert_eq!(st.tools.status, wizard::ToolsStatus::Foreign);
    }

    #[test]
    fn ready_lines_name_gpu_driver_and_preset() {
        let l = wizard::ready_lines("high");
        assert_eq!(l.len(), 3);
        assert!(l[0].starts_with("GPU:") && l[1].starts_with("Driver:") && l[2] == "Preset: high");
    }

    #[test]
    fn place_new_file_writes_fresh_and_never_replaces() {
        let t = tk::temp();
        let dir = tk::mkdir(t.path(), "dir");
        let dest = dir.join("PresentMon-2.6.1-x64.exe");
        place_new_file(&dest, b"verified bytes").unwrap();
        assert_eq!(fsread::read_capped(&dest, 64).unwrap(), b"verified bytes");
        assert_eq!(tk::walk(&dir).len(), 1, "temp file left behind");
        tk::overwrite(&dest, b"other bytes");
        assert_eq!(place_new_file(&dest, b"verified bytes").unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(fsread::read_capped(&dest, 64).unwrap(), b"other bytes");
        assert_eq!(tk::walk(&dir).len(), 1);
    }

    #[test]
    fn ensure_plain_dirs_only_creates_under_the_root() {
        let t = tk::temp();
        let root = tk::mkdir(t.path(), "la");
        let dir = root.join("mbench").join("presentmon");
        ensure_plain_dirs_under(&root, &dir).unwrap();
        assert!(fsread::is_plain_dir(&dir));
        ensure_plain_dirs_under(&root, &dir).unwrap();
        let outside = t.path().join("other").join("nested");
        assert!(ensure_plain_dirs_under(&root, &outside).is_err());
        let real = tk::mkdir(t.path(), "real");
        tk::junction(&root.join("linked"), &real);
        assert!(ensure_plain_dirs_under(&root, &root.join("linked").join("presentmon")).is_err());
        assert!(!real.join("presentmon").exists());
        // A `..` component is refused even though the text starts under root.
        let escaped = root.join("..").join("escaped");
        assert!(ensure_plain_dirs_under(&root, &escaped).is_err());
        assert!(!t.path().join("escaped").exists());
        let escaped_deep = root.join("mbench").join("..").join("..").join("escaped2");
        assert!(ensure_plain_dirs_under(&root, &escaped_deep).is_err());
        assert!(!t.path().join("escaped2").exists());
    }

    #[test]
    fn ensure_runs_dir_creates_a_missing_plain_chain_and_refuses_a_file() {
        let t = tk::temp();
        let runs = t.path().join("store").join("runs");
        ensure_runs_dir(&runs).unwrap();
        assert!(fsread::is_plain_dir(&runs), "missing runs folder created");
        ensure_runs_dir(&runs).unwrap();
        let other = tk::mkdir(t.path(), "other");
        tk::put(&other, "blocked", b"x");
        assert!(ensure_runs_dir(&other.join("blocked").join("runs")).is_err(), "a file on the path is refused");
    }

    /// d8: a denied (ACL read-only) target folder is refused up front with a
    /// plain not-writable code before any byte is copied, for make-copy,
    /// install and adopt. Skipped gracefully when icacls cannot apply the ACE.
    #[test]
    fn make_copy_install_and_adopt_refuse_a_non_writable_target_before_writing() {
        let t = tk::temp();
        let la = tk::mkdir(t.path(), "la");
        let src = package(t.path());
        let h = host(&la);
        let denied = tk::mkdir(t.path(), "locked");
        if !tk::deny_write(&denied) {
            eprintln!("skipping non-writable target test: icacls deny failed");
            return;
        }
        let before = tk::snapshot(&denied);
        let to = denied.join("bench");
        let e = make_copy(&h, &src, &to).expect_err("denied target must be refused");
        assert_eq!(e.code, "TARGET_NOT_WRITABLE");
        assert!(e.text.contains("not writable"), "{}", e.text);
        assert_eq!(tk::snapshot(&denied), before, "a refused copy wrote nothing");
        assert!(!to.exists() && !crate::partial_of(&to).exists());
        tk::allow_write(&denied);

        // install: a denied local appdata parent refuses before any tool write.
        let la_denied = tk::mkdir(t.path(), "la-denied");
        if tk::deny_write(&la_denied) {
            let h2 = host(&la_denied);
            let b = bundle(t.path());
            let cfg = config::defaults_for(&la_denied);
            let e = install(&h2, &cfg, &b, &pins()).expect_err("denied store must be refused");
            assert_eq!(e.code, "TOOLS_NOT_WRITABLE");
            assert!(e.text.contains("not writable"), "{}", e.text);
            assert!(tk::snapshot(&la_denied).is_empty(), "a refused install wrote nothing");
            tk::allow_write(&la_denied);
        } else {
            tk::allow_write(&la_denied);
        }

        // adopt: a denied copy folder refuses before the marker or setup file.
        let t2 = tk::temp();
        let la2 = tk::mkdir(t2.path(), "la");
        let copy = package(t2.path());
        let base = Config { play_install: Some(src.clone()), bench_root: config::defaults_for(&la2).bench_root, runs_root: config::defaults_for(&la2).runs_root, presentmon: config::defaults_for(&la2).presentmon };
        if tk::deny_write(&copy) {
            let e = wizard::adopt_with(&host(&la2), &copy, Some(base)).expect_err("denied copy folder must be refused");
            assert_eq!(e.code, "TARGET_NOT_WRITABLE");
            assert!(e.text.contains("not writable"), "{}", e.text);
            assert!(config::read_marker(&copy).is_none() && !config::config_path(&la2).exists());
            tk::allow_write(&copy);
        } else {
            tk::allow_write(&copy);
        }
    }

    /// d8: sharing-violation / access-denied retries with a small backoff
    /// survive a briefly held handle on a source file, a destination file and
    /// an existing tool file during install; a persistent refusal still fails.
    #[test]
    fn copy_install_and_rename_retry_through_a_brief_held_handle() {
        let t = tk::temp();
        let la = tk::mkdir(t.path(), "la");
        let src = package(t.path());
        let h = host(&la);
        let held = src.join(r"bin\larp.exe");
        let holder = tk::hold_no_share_for(&held, std::time::Duration::from_millis(120));
        let to = t.path().join("bench");
        let done = make_copy(&h, &src, &to).unwrap_or_else(|e| panic!("copy after held handle: {} {}", e.code, e.text));
        holder.join().expect("holder thread");
        assert_eq!(done.files, 5);
        assert_eq!(std::fs::read(to.join(r"bin\larp.exe")).unwrap(), b"MZ-larp");

        // retry_io retries transient OS errors (32) and returns on success.
        let mut n = 0;
        let v = crate::store::retry_io(|| {
            n += 1;
            if n < 3 { Err(std::io::Error::from_raw_os_error(32)) } else { Ok(7) }
        })
        .unwrap();
        assert_eq!((v, n), (7, 3));
        // A non-transient error is not retried.
        let mut m = 0;
        let e = crate::store::retry_io::<()>(|| {
            m += 1;
            Err(std::io::Error::from_raw_os_error(2))
        })
        .unwrap_err();
        assert_eq!((e.raw_os_error(), m), (Some(2), 1));

        // install backs up a held existing tool file (rename_new retries the
        // delete of the old name until the handle is released).
        let (t2, h2, cfg2, b2) = ready();
        let store = t2.path().join("la").join("mbench");
        let foreign = tk::put(&store, DIRECTOR_REL, b"somebody else's director");
        let holder2 = tk::hold_no_share_for(&foreign, std::time::Duration::from_millis(120));
        let d = install(&h2, &cfg2, &b2, &pins()).unwrap_or_else(|e| panic!("install after held handle: {} {}", e.code, e.text));
        holder2.join().expect("holder thread");
        assert_eq!(d.written, 3);
        assert_eq!(std::fs::read(store.join(DIRECTOR_REL)).unwrap(), DIR);
    }

    /// d8: a stale `.partial` folder is removed by the clickable cleanup verb
    /// (file by file, no recursive delete, links and marked folders refused),
    /// after which make-copy succeeds.
    #[test]
    fn discard_partial_removes_only_a_stale_plain_partial_then_copy_succeeds() {
        let t = tk::temp();
        let la = tk::mkdir(t.path(), "la");
        let src = package(t.path());
        let h = host(&la);
        let to = t.path().join("bench");
        let partial = crate::partial_of(&to);
        tk::put(&partial, r"bin\larp.exe", b"half");
        tk::mkdir(&partial, r"data\1\saves");
        let id = "a".repeat(32);
        tk::put(&partial, config::MARKER_NAME, format!(r#"{{"schema":"mbench-benchcopy/1","created_by":"mbench","copy_id":"{id}","created":1,"files":0}}"#));
        let e = wizard::discard_partial(&h, &to).expect_err("a marked partial is kept");
        assert_eq!(e.code, "PARTIAL_REFUSED");
        assert!(partial.exists());
        tk::rmfile(&partial.join(config::MARKER_NAME));
        let n = wizard::discard_partial(&h, &to).unwrap();
        assert_eq!(n, 1);
        assert!(!partial.exists());
        assert_eq!(wizard::discard_partial(&h, &to).expect_err("already gone").code, "NO_PARTIAL");
        // The copy works after the stale partial is gone.
        make_copy(&h, &src, &to).unwrap();
        // A link inside a partial refuses the cleanup and deletes nothing.
        let to2 = t.path().join("bench2");
        let partial2 = crate::partial_of(&to2);
        tk::mkdir(&partial2, "a");
        let outside = tk::mkdir(t.path(), "outside");
        tk::put(&outside, "keep.txt", b"k");
        tk::junction(&partial2.join("link"), &outside);
        assert_eq!(wizard::discard_partial(&h, &to2).expect_err("junction refused").code, "REPARSE_IN_PATH");
        assert!(partial2.join("a").exists() && outside.join("keep.txt").is_file());
    }

    #[test]
    fn rename_new_is_an_atomic_no_overwrite_move() {
        let t = tk::temp();
        let dir = tk::mkdir(t.path(), "dir");
        let from = tk::put(&dir, "from.bin", b"new bytes");
        let existing = tk::put(&dir, "existing.bin", b"older bytes");
        assert_eq!(crate::store::rename_new(&from, &existing).unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(fsread::read_capped(&existing, 64).unwrap(), b"older bytes");
        assert_eq!(fsread::read_capped(&from, 64).unwrap(), b"new bytes");
        let dest = dir.join("dest.bin");
        crate::store::rename_new(&from, &dest).unwrap();
        assert_eq!(fsread::read_capped(&dest, 64).unwrap(), b"new bytes");
        assert!(!from.exists(), "the source name is gone after the move");
        // A missing source is an error, not a silently created destination.
        let missing = dir.join("missing.bin");
        let other = dir.join("other.bin");
        assert!(crate::store::rename_new(&missing, &other).is_err());
        assert!(!other.exists());
    }
}

// --- S-GENERIC (G2) begin ---
/// G9: a release that ships its own launcher (and other program files) in
/// the package root: they are left out (counted), the rest is copied, the
/// source is unchanged, and the copy records (no ROOT_LOADABLE).
#[test]
fn make_copy_leaves_root_program_files_out() {
    let t = tk::temp();
    let la = tk::mkdir(t.path(), "la");
    let src = package(t.path());
    tk::put(&src, "vespera-launcher.exe", b"MZ launcher");
    tk::put(&src, "Helper.DLL", b"MZ dll");
    tk::put(&src, "x.asi", b"MZ asi");
    tk::put(&src, "notes.md", b"notes");
    let to = t.path().join("bench");
    let done = make_copy(&host(&la), &src, &to).unwrap();
    assert_eq!(done.root_loadables_left_out, 3);
    let names = rel_names(&to);
    for n in ["vespera-launcher.exe", "Helper.DLL", "x.asi"] {
        assert!(!names.iter().any(|x| x == n), "{n} copied: {names:?}");
        assert!(src.join(n).is_file(), "the source was changed");
    }
    assert!(names.iter().any(|x| x == "notes.md") && names.iter().any(|x| x == "bin/larp.exe"), "{names:?}");
    let w = mbench_vicehook::manifest::walk_bin(&to);
    assert!(!w.codes.contains(&"ROOT_LOADABLE"), "{:?}", w.codes);
    // Without any, nothing is reported.
    let t = tk::temp();
    let la = tk::mkdir(t.path(), "la");
    let src = package(t.path());
    assert_eq!(make_copy(&host(&la), &src, &t.path().join("bench")).unwrap().root_loadables_left_out, 0);
}

#[test]
fn make_copy_leaves_bin_mfg_out_on_every_path_and_says_so() {
    for generic in [false, true] {
        let t = tk::temp();
        let la = tk::mkdir(t.path(), "la");
        let src = package(t.path());
        if generic {
            // A renamed engine exe, no BUILD.txt (game-dir.txt only).
            tk::rmfile(&src.join(r"bin\larp.exe"));
            tk::put(&src, r"bin\vespera.exe", tk::vh::generic_engine_exe());
        }
        tk::put(&src, r"bin\mfg\dlssg.dll", b"frame gen");
        tk::put(&src, r"bin\MFG\nested\x.ini", b"x");
        let to = t.path().join("bench");
        let done = make_copy(&host(&la), &src, &to).unwrap();
        assert!(done.mfg_left_out);
        let names = rel_names(&to);
        assert!(!names.iter().any(|n| n.to_ascii_lowercase().starts_with("bin/mfg")), "{names:?}");
        assert!(names.iter().any(|n| n == if generic { "bin/vespera.exe" } else { "bin/larp.exe" }), "{names:?}");
        assert!(src.join(r"bin\mfg\dlssg.dll").exists(), "the source was changed");
    }
    // Without the folder nothing is reported.
    let t = tk::temp();
    let la = tk::mkdir(t.path(), "la");
    let src = package(t.path());
    assert!(!make_copy(&host(&la), &src, &t.path().join("bench")).unwrap().mfg_left_out);
}

/// A2: a copy made from a generic package (no bin\larp.exe) never becomes the play
/// install: a profile without one keeps none, a profile with one keeps it; a larp.exe
/// package still becomes the play install.
#[test]
fn make_copy_from_a_generic_package_keeps_the_play_install() {
    let t = tk::temp();
    let la = tk::mkdir(t.path(), "la");
    let fork = tk::mkdir(t.path(), "fork");
    let src = package(&fork);
    tk::rmfile(&src.join(r"bin\larp.exe"));
    tk::put(&src, r"bin\vespera.exe", tk::vh::generic_engine_exe());
    make_copy(&host(&la), &src, &t.path().join("bench1")).unwrap();
    let cfg = config::load_from(Some(&la), &mut |_| true).unwrap();
    assert_eq!(cfg.play_install, None, "a generic package became the play install");
    // A larp.exe package: the play install, as before.
    let own = package(t.path());
    make_copy(&host(&la), &own, &t.path().join("bench2")).unwrap();
    let cfg = config::load_from(Some(&la), &mut |_| true).unwrap();
    assert_eq!(mbench_detect::guard::resolve(cfg.play_install.as_deref().unwrap()), mbench_detect::guard::resolve(&own));
    // A second generic copy keeps that play install.
    make_copy(&host(&la), &src, &t.path().join("bench3")).unwrap();
    let cfg = config::load_from(Some(&la), &mut |_| true).unwrap();
    assert_eq!(mbench_detect::guard::resolve(cfg.play_install.as_deref().unwrap()), mbench_detect::guard::resolve(&own));
    assert_eq!(mbench_detect::guard::resolve(&cfg.bench_root), mbench_detect::guard::resolve(&t.path().join("bench3")));
}

#[test]
fn make_copy_refuses_a_source_with_only_a_non_engine_name_or_no_game_dir() {
    // No game-dir.txt and no BUILD.txt: still not a package (the check is kept).
    let t = tk::temp();
    let la = tk::mkdir(t.path(), "la");
    let src = package(t.path());
    tk::rmfile(&src.join(r"bin\larp.exe"));
    tk::put(&src, r"bin\vespera.exe", b"MZ");
    tk::rmfile(&src.join("game-dir.txt"));
    assert_eq!(refusal_code(make_copy(&host(&la), &src, &t.path().join("bench"))), "NOT_A_PACKAGE");
    // An exe name outside the generic shape (upper case, space) is not an engine name.
    let t = tk::temp();
    let la = tk::mkdir(t.path(), "la");
    let src = package(t.path());
    tk::rmfile(&src.join(r"bin\larp.exe"));
    tk::put(&src, r"bin\Some Launcher.exe", b"MZ");
    assert_eq!(refusal_code(make_copy(&host(&la), &src, &t.path().join("bench"))), "NOT_A_PACKAGE");
}
// --- S-GENERIC end ---
