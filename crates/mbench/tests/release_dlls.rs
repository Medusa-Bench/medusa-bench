// SPDX-License-Identifier: GPL-3.0-or-later
//! A12: the A#12 test canary (`mbench_canary.dll`) is never built beside the
//! release exes by a plain `cargo build --release`, and a release zip that
//! holds any DLL outside the allow-list fails `tools\release\check-zip-dlls.ps1`
//! (which `make-release.ps1` runs on the zip it built).

use mbench_testkit as tk;
use std::path::{Path, PathBuf};
use std::process::Command;

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

/// `name = [ "a", "b" ]` list of the workspace Cargo.toml.
fn toml_list(text: &str, key: &str) -> Vec<String> {
    let at = text.find(&format!("\n{key} = [")).unwrap_or_else(|| panic!("{key} missing"));
    let rest = &text[at..];
    let body = &rest[rest.find('[').unwrap() + 1..rest.find(']').unwrap()];
    body.lines().map(str::trim).filter(|l| l.starts_with('"')).map(|l| l.trim_end_matches(',').trim_matches('"').to_string()).collect()
}

#[test]
fn a12_default_members_leave_the_canary_out_and_keep_everything_else() {
    let text = std::fs::read_to_string(workspace().join("Cargo.toml")).unwrap().replace("\r\n", "\n");
    let members = toml_list(&text, "members");
    let defaults = toml_list(&text, "default-members");
    assert!(members.iter().any(|m| m == "crates/mbench-testkit/canary"), "the canary stays a workspace member (cargo test --workspace)");
    assert!(!defaults.iter().any(|m| m.contains("canary")), "a plain build must not make mbench_canary.dll");
    let want: Vec<&String> = members.iter().filter(|m| !m.contains("canary")).collect();
    assert_eq!(defaults.iter().collect::<Vec<_>>(), want, "every other member is still built by default");
}

/// Make a zip of `files` (relative names under a `MedusaBench` top folder) the way make-release.ps1 does.
fn zip_of(dir: &Path, name: &str, files: &[&str]) -> PathBuf {
    let stage = dir.join(format!("stage-{name}")).join("MedusaBench");
    for f in files {
        tk::put(&stage, f, b"x");
    }
    let zip = dir.join(format!("{name}.zip"));
    let ps = format!(
        "$ErrorActionPreference='Stop'; Add-Type -AssemblyName System.IO.Compression.FileSystem; [System.IO.Compression.ZipFile]::CreateFromDirectory('{}', '{}', [System.IO.Compression.CompressionLevel]::Optimal, $true)",
        stage.display(),
        zip.display()
    );
    let st = Command::new("powershell.exe").args(["-NoProfile", "-NonInteractive", "-Command", &ps]).status().expect("powershell");
    assert!(st.success(), "zip {name}");
    zip
}

/// Make a zip whose entries carry exactly these names (names Windows cannot put on disk, such as
/// `foo.dll.` or `foo.dll:stream`, can still be zip entry names).
fn zip_with_entries(dir: &Path, name: &str, entries: &[&str]) -> PathBuf {
    let zip = dir.join(format!("{name}.zip"));
    let list = entries.iter().map(|e| format!("'{}'", e.replace('\'', "''"))).collect::<Vec<_>>().join(",");
    let ps = format!(
        "$ErrorActionPreference='Stop'; Add-Type -AssemblyName System.IO.Compression; Add-Type -AssemblyName System.IO.Compression.FileSystem; $z = [System.IO.Compression.ZipFile]::Open('{}', [System.IO.Compression.ZipArchiveMode]::Create); try {{ foreach ($n in @({list})) {{ $s = $z.CreateEntry($n).Open(); $s.WriteByte(120); $s.Dispose() }} }} finally {{ $z.Dispose() }}",
        zip.display()
    );
    let st = Command::new("powershell.exe").args(["-NoProfile", "-NonInteractive", "-Command", &ps]).status().expect("powershell");
    assert!(st.success(), "zip {name}");
    zip
}

fn check(zip: &Path) -> (i32, String) {
    check_with("powershell.exe", zip)
}

fn check_with(shell: &str, zip: &Path) -> (i32, String) {
    let script = workspace().join("tools").join("release").join("check-zip-dlls.ps1");
    let out = Command::new(shell).args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"]).arg(&script).arg("-ZipPath").arg(zip).output().expect("powershell");
    (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).into_owned())
}

#[test]
fn a12_release_zip_dll_check_allows_only_vicehook() {
    let t = tk::temp();
    let ok = zip_of(t.path(), "ok", &["MedusaBench.exe", "README.txt", "app/mbench.exe", "app/bundle/ViceHook.dll", "app/bundle/lbench-director.asi", "app/packs/v02/pack.toml"]);
    let (code, out) = check(&ok);
    assert_eq!(code, 0, "{out}");
    for (name, files, bad) in [
        ("canary", vec!["app/mbench.exe", "app/bundle/ViceHook.dll", "app/mbench_canary.dll"], "MedusaBench/app/mbench_canary.dll"),
        ("canary-top", vec!["app/bundle/ViceHook.dll", "mbench_canary.dll"], "MedusaBench/mbench_canary.dll"),
        ("canary-deep", vec!["app/bundle/ViceHook.dll", "app/bundle/MBENCH_CANARY.DLL"], "MedusaBench/app/bundle/MBENCH_CANARY.DLL"),
        ("stray", vec!["app/bundle/ViceHook.dll", "dxgi.dll"], "MedusaBench/dxgi.dll"),
        ("stray-app", vec!["app/bundle/ViceHook.dll", "app/dxgi.dll"], "MedusaBench/app/dxgi.dll"),
        ("moved", vec!["app/ViceHook.dll"], "MedusaBench/app/ViceHook.dll"),
        ("flat-0.1.0", vec!["bundle/ViceHook.dll"], "MedusaBench/bundle/ViceHook.dll"),
    ] {
        let z = zip_of(t.path(), name, &files);
        let (code, out) = check(&z);
        assert_eq!(code, 1, "{name}: {out}");
        assert!(out.contains("REFUSED") && out.contains(bad), "{name}: {out}");
    }
}

#[test]
fn a12_release_zip_dll_check_refuses_trailing_dot_space_and_stream_names() {
    let t = tk::temp();
    let rows = [
        "MedusaBench/foo.dll.",
        "MedusaBench/foo.dll ",
        "MedusaBench/foo.dll:stream",
        "MedusaBench/mbench_canary.dll.",
        "MedusaBench/foo.DLL.",
        "MedusaBench/app/bundle/ViceHook.dll.",
    ];
    for shell in ["pwsh", "powershell.exe"] {
        let ok = zip_with_entries(t.path(), &format!("ok-{}", shell.trim_end_matches(".exe")), &["MedusaBench/MedusaBench.exe", "MedusaBench/app/mbench.exe", "MedusaBench/app/bundle/ViceHook.dll"]);
        let (code, out) = check_with(shell, &ok);
        assert_eq!(code, 0, "{shell} ok: {out}");
        for (i, bad) in rows.iter().enumerate() {
            let z = zip_with_entries(t.path(), &format!("odd{i}-{}", shell.trim_end_matches(".exe")), &["MedusaBench/app/bundle/ViceHook.dll", bad]);
            let (code, out) = check_with(shell, &z);
            println!("{shell} {bad:?} exit {code}");
            assert_eq!(code, 1, "{shell} {bad:?}: {out}");
            assert!(out.contains("REFUSED") && out.contains(&format!("'{bad}'")), "{shell} {bad:?}: {out}");
        }
    }
}

#[test]
fn a12_make_release_runs_the_zip_dll_check() {
    let text = std::fs::read_to_string(workspace().join("tools").join("release").join("make-release.ps1")).unwrap();
    assert!(text.contains("check-zip-dlls.ps1") && text.contains("mbench_canary.dll"), "make-release checks the list and the zip");
}

/// Run `body` after dot-sourcing tools\release\release-layout.ps1 under `shell`.
fn layout_ps(shell: &str, body: &str) -> (i32, String) {
    let script = workspace().join("tools").join("release").join("release-layout.ps1");
    let ps = format!("$ErrorActionPreference='Stop'; . '{}'; {body}", script.display());
    let out = Command::new(shell).env_remove("PSModulePath").args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &ps]).output().expect("powershell");
    (out.status.code().unwrap_or(-1), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

/// 0.1.1 one-program layout: the launcher is the only program at the top (`MedusaBench.exe`),
/// beside `README.txt`; every other release file maps unchanged under `app/`, where the launcher
/// looks for `app\mbench.exe`. The layout check refuses a flat or mixed list. Both shells.
#[test]
fn release_layout_one_program_at_the_top_everything_else_in_app() {
    let flat = ["mbench.exe", "mbench-launcher.exe", "mbench-fetch.exe", "bundle/ViceHook.dll", "packs/v02/pack.toml", "tools/run-test.ps1", "crates/mbench-runtime/profiles/a.json", "docs/METHOD.md", "licenses/crates/x-1.0/LICENSE", "README.md", "LICENSE"];
    let list = flat.iter().map(|f| format!("'{f}'")).collect::<Vec<_>>().join(",");
    for shell in ["pwsh", "powershell.exe"] {
        let (code, out) = layout_ps(shell, &format!("foreach ($f in @({list})) {{ Write-Output ('MAP ' + $f + ' -> ' + (Get-ReleaseZipRel $f)) }}"));
        assert_eq!(code, 0, "{shell}: {out}");
        assert!(out.contains("MAP mbench-launcher.exe -> MedusaBench.exe"), "{shell}: {out}");
        for f in flat.iter().filter(|f| **f != "mbench-launcher.exe") {
            assert!(out.contains(&format!("MAP {f} -> app/{f}\n")) || out.contains(&format!("MAP {f} -> app/{f}\r\n")), "{shell} {f}: {out}");
        }
        // The real list plus README.txt passes; README.txt is ASCII, CRLF and points at the program.
        let (code, out) = layout_ps(
            shell,
            &format!("$r = @(@({list}) | ForEach-Object {{ Get-ReleaseZipRel $_ }}) + 'README.txt'; $e = Test-ReleaseLayout $r; if ($e) {{ Write-Output ('ERR ' + $e) }} else {{ Write-Output 'LAYOUT OK' }}; $t = Get-ReleaseReadmeText; Write-Output ('README ' + ($t -replace \"`r`n\", '|'))"),
        );
        assert_eq!(code, 0, "{shell}: {out}");
        assert!(out.contains("LAYOUT OK"), "{shell}: {out}");
        assert!(out.contains("README Medusa Bench||To start: double-click MedusaBench.exe.|") && out.contains("app\\licenses\\") && out.contains("Do not extract it over this folder.") && out.contains("https://medusabench.com|"), "{shell}: {out}");
        assert!(!out.contains('\n') || out.lines().filter(|l| l.starts_with("README ")).all(|l| l.is_ascii() && !l.contains('\r') && l.ends_with('|')), "{shell}: {out}");
        // Refusals: a flat 0.1.0 list, a stray top-level file, the old start script, a second
        // launcher, a missing runner or helper.
        let good = "'MedusaBench.exe','README.txt','app/mbench.exe','app/mbench-fetch.exe','app/tools/run-test.ps1'";
        for (extra, drop, want) in [
            ("'mbench.exe'", "", "outside app/ is at the top level: mbench.exe"),
            ("'LICENSE'", "", "outside app/ is at the top level: LICENSE"),
            ("'app/Start Medusa Bench.cmd'", "", "flat-layout file"),
            ("'app/mbench-launcher.exe'", "", "flat-layout file"),
            ("'app/MedusaBench.exe'", "", "second launcher"),
            ("'app\\x.txt'", "", "backslash"),
            ("'app/mbench.exe'", "", "listed twice"),
            ("", "app/mbench.exe", "no app/mbench.exe"),
            ("", "app/mbench-fetch.exe", "no app/mbench-fetch.exe"),
            ("", "MedusaBench.exe", "no MedusaBench.exe"),
            ("", "README.txt", "no README.txt"),
        ] {
            let items = if extra.is_empty() { good.to_string() } else { format!("{good},{extra}") };
            let (code, out) = layout_ps(shell, &format!("$r = @(@({items}) | Where-Object {{ $_ -cne '{drop}' }}); $e = Test-ReleaseLayout $r; Write-Output ('ERR ' + $e)"));
            assert_eq!(code, 0, "{shell}: {out}");
            assert!(out.contains("ERR ") && out.contains(want), "{shell} {extra} {drop}: {out}");
        }
    }
    // make-release uses the mapping, the layout check and the README, and no longer writes the
    // old start script.
    let mr = std::fs::read_to_string(workspace().join("tools").join("release").join("make-release.ps1")).unwrap();
    assert!(mr.contains("release-layout.ps1") && mr.contains("Get-ReleaseZipRel") && mr.contains("Test-ReleaseLayout") && mr.contains("Get-ReleaseReadmeText"), "make-release uses the layout");
    assert!(!mr.contains("Rel = 'Start Medusa Bench.cmd'") && mr.contains("'app/bundle/ViceHook.dll'"), "no start script; the DLL allow-list moved under app/");
}

/// Run make-release.ps1 -SkipBuild -DryRun on a fake target folder (MZ stubs, no bundle).
fn dry_release(target: &Path, tag: &str, env_tag: Option<&str>) -> (i32, String) {
    dry_release_with(target, tag, env_tag, &[])
}

fn dry_release_with(target: &Path, tag: &str, env_tag: Option<&str>, extra: &[&str]) -> (i32, String) {
    let script = workspace().join("tools").join("release").join("make-release.ps1");
    let mut cmd = Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"]).arg(&script).args(["-Tag", tag, "-SkipBuild", "-DryRun", "-TargetDir"]).arg(target).args(extra);
    match env_tag {
        Some(v) => cmd.env("MBENCH_BUILD_TAG", v),
        None => cmd.env_remove("MBENCH_BUILD_TAG"),
    };
    let out = cmd.output().expect("powershell");
    (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).into_owned())
}

#[test]
fn make_release_refuses_exes_built_for_another_build_tag() {
    // The tag must have a CHANGELOG entry and match the workspace version: the plain release tag of
    // this version (its "## <version>" entry exists once the version is set).
    let ver = env!("CARGO_PKG_VERSION");
    let tag = &format!("v{ver}");
    let t = tk::temp();
    let stage = |name: &str, compiled: &str| {
        let dir = t.path().join(name);
        tk::put(&dir, "mbench.exe", b"MZ stub");
        for exe in ["mbench-fetch.exe", "mbench-launcher.exe"] {
            tk::put(&dir, exe, format!("MZ stub\0{compiled}\0more"));
        }
        dir
    };
    // Right tag: passes the tag check and stops later at the missing bundle.
    let good = stage("good", tag);
    let (code, out) = dry_release(&good, tag, None);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("bundle folder not found") && !out.contains("build tag"), "{out}");
    // Real exes pack literals without separators: the tag followed by the package version passes.
    let packed = stage("packed", &format!("{tag}{ver}"));
    let (code, out) = dry_release(&packed, tag, None);
    assert!(code == 1 && out.contains("bundle folder not found") && !out.contains("build tag"), "{out}");
    // build.rs default or another tag: refused.
    for (name, compiled) in [("default", format!("v{ver}-rc1")), ("other", format!("v{ver}-rc3"))] {
        let dir = stage(name, &compiled);
        let (code, out) = dry_release(&dir, tag, None);
        assert_eq!(code, 1, "{name}: {out}");
        assert!(out.contains("REFUSED") && out.contains(&format!("was not built with build tag {tag}")), "{name}: {out}");
    }
    // MBENCH_BUILD_TAG set to a different tag: refused before anything is built.
    let (code, out) = dry_release(&good, tag, Some(&format!("v{ver}-rc1")));
    assert_eq!(code, 1, "{out}");
    assert!(out.contains(&format!("REFUSED: MBENCH_BUILD_TAG is 'v{ver}-rc1' but -Tag is {tag}")), "{out}");
}

/// Run a tools\release script with `args` under `shell`; returns (exit code, stdout + stderr).
/// PSModulePath is dropped so Windows PowerShell started from PowerShell 7 (e.g. `cargo test` run in
/// pwsh) loads its own modules (Get-FileHash) instead of the inherited PowerShell 7 paths.
fn release_tool(shell: &str, script: &str, args: &[&std::ffi::OsStr]) -> (i32, String) {
    let script = workspace().join("tools").join("release").join(script);
    let out = Command::new(shell).env_remove("PSModulePath").args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"]).arg(&script).args(args).output().expect("powershell");
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    (out.status.code().unwrap_or(-1), text)
}

#[test]
fn make_release_builds_local_candidates_only_with_the_switch() {
    // Tags of the workspace version (make-release checks that before the local-candidate rules).
    let ver = env!("CARGO_PKG_VERSION");
    let (local_tag, rc_tag) = (format!("v{ver}-rc.local"), format!("v{ver}-rc4"));
    let t = tk::temp();
    let dir = t.path().join("local");
    tk::put(&dir, "mbench.exe", b"MZ stub");
    for exe in ["mbench-fetch.exe", "mbench-launcher.exe"] {
        tk::put(&dir, exe, format!("MZ stub\0{local_tag}\0more"));
    }
    // A .local tag without -LocalCandidate: refused before anything else.
    let (code, out) = dry_release(&dir, &local_tag, None);
    assert!(code == 1 && out.contains("local candidates are built only with -LocalCandidate"), "{out}");
    // -LocalCandidate needs a .local tag.
    let (code, out) = dry_release_with(&dir, &rc_tag, None, &["-LocalCandidate"]);
    assert!(code == 1 && out.contains("-LocalCandidate needs a tag ending in '.local'"), "{out}");
    // -LocalCandidate with a .local tag: no CHANGELOG entry needed, stops later at the missing bundle.
    let (code, out) = dry_release_with(&dir, &local_tag, None, &["-LocalCandidate"]);
    assert!(code == 1 && out.contains("LOCAL CANDIDATE") && out.contains("bundle folder not found") && !out.contains("has no '##"), "{out}");
    // The zip name must keep the .local mark.
    let (code, out) = dry_release_with(&dir, &local_tag, None, &["-LocalCandidate", "-ZipName", &format!("MedusaBench-{ver}-windows.zip")]);
    assert!(code == 1 && out.contains("must hold '.local'"), "{out}");
}

/// Item I (0.1.1): the files make-release.ps1 ships under packs\ (tools\release\ship-packs.ps1):
/// exactly the entries of packs\ship-list.txt, in ordinal order, under both PowerShell editions; a
/// list naming a missing entry, a folder without pack.toml or an odd name refuses.
fn ship_files(shell: &str, packs: &Path) -> (bool, String) {
    let script = workspace().join("tools").join("release").join("ship-packs.ps1");
    let ps = format!("$ErrorActionPreference='Stop'; . '{}'; (Get-ShipPackFiles -PacksRoot '{}') -join \"`n\"", script.display(), packs.display());
    let out = Command::new(shell).env_remove("PSModulePath").args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &ps]).output().expect("powershell");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

#[test]
fn release_ships_exactly_the_pack_ship_list() {
    let packs = workspace().join("packs");
    let list: Vec<String> = std::fs::read_to_string(packs.join("ship-list.txt")).unwrap().lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(String::from).collect();
    for shell in ["pwsh", "powershell.exe"] {
        let (ok, out) = ship_files(shell, &packs);
        assert!(ok, "{shell}: {out}");
        let files: Vec<&str> = out.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        let mut sorted = files.clone();
        sorted.sort_unstable();
        assert_eq!(files, sorted, "{shell}: ordinal order");
        let mut tops: Vec<&str> = files.iter().map(|f| f.split('/').next().unwrap()).collect();
        tops.sort_unstable();
        tops.dedup();
        let mut want: Vec<&str> = list.iter().map(String::as_str).collect();
        want.sort_unstable();
        assert_eq!(tops, want, "{shell}: the zip ships exactly the list");
        for p in list.iter().filter(|e| packs.join(e).is_dir()) {
            for f in ["pack.toml", "anchors.toml", "license"] {
                assert!(files.contains(&format!("{p}/{f}").as_str()), "{shell}: {p}/{f}");
            }
        }
        assert!(!files.iter().any(|f| f.starts_with("test/") || f.starts_with("v02-exp-") || f.starts_with("v02-combat/") || f.starts_with("vocab/") || *f == "ship-list.txt"), "{shell}: {out}");
    }
    // A bad list refuses.
    let t = tk::temp();
    let root = t.path().join("packs");
    tk::put(&root, "p1/pack.toml", "x");
    tk::put(&root, "LICENSE", "x");
    tk::put(&root, "notapack/readme.txt", "x");
    for (list, why) in [("p1\nmissing\n", "missing entry"), ("p1\nnotapack\n", "without pack.toml"), ("../p1\n", "not a plain name"), ("p1\np1\n", "twice"), ("# only a comment\n", "lists nothing")] {
        tk::put(&root, "ship-list.txt", list);
        let (ok, out) = ship_files("powershell.exe", &root);
        assert!(!ok && out.contains(why), "{list:?}: {out}");
    }
    tk::put(&root, "ship-list.txt", "# comment\n\nLICENSE\np1\n");
    let (ok, out) = ship_files("pwsh", &root);
    assert!(ok, "{out}");
    assert_eq!(out.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>(), ["LICENSE", "p1/pack.toml"]);
}

#[test]
fn make_manifest_refuses_local_candidates() {
    let t = tk::temp();
    let local = tk::put(t.path(), "MedusaBench-0.1.0-rc.local-windows.zip", b"PK stub");
    let plain = tk::put(t.path(), "MedusaBench-0.1.0-rc4-windows.zip", b"PK stub");
    let out_file = t.path().join("latest.json");
    let sums = t.path().join("SHA256SUMS");
    let run = |zip: &Path, version: &str, tag: &str| {
        let args: Vec<&std::ffi::OsStr> = vec![
            "-ZipPath".as_ref(), zip.as_os_str(), "-Version".as_ref(), version.as_ref(), "-BuildTag".as_ref(), tag.as_ref(),
            "-OutFile".as_ref(), out_file.as_os_str(), "-SumsFile".as_ref(), sums.as_os_str(), "-Force".as_ref(),
        ];
        release_tool("powershell.exe", "make-manifest.ps1", &args)
    };
    let (code, out) = run(&local, "0.1.0-rc.local", "v0.1.0-rc.local");
    assert!(code == 1 && out.contains("local candidate"), "{out}");
    assert!(!out_file.exists(), "nothing written for a local candidate");
    // A .local zip name with an ordinary version is refused too.
    let (code, out) = run(&local, "0.1.0-rc4", "v0.1.0-rc4");
    assert!(code == 1 && out.contains("is a local candidate"), "{out}");
    // Control: an ordinary zip still gets a manifest.
    let (code, out) = run(&plain, "0.1.0-rc4", "v0.1.0-rc4");
    assert_eq!(code, 0, "{out}");
    assert!(out_file.exists());
}

#[test]
fn check_public_tree_scans_a_plain_folder_without_git() {
    let t = tk::temp();
    let root = t.path().join("export");
    tk::put(&root, "README.md", "Medusa Bench\n");
    tk::put(&root, "docs/METHOD.md", "method\n");
    for shell in ["pwsh", "powershell.exe"] {
        let (code, out) = release_tool(shell, "check-public-tree.ps1", &["-Path".as_ref(), root.as_os_str()]);
        assert_eq!(code, 0, "{shell}: {out}");
        assert!(out.contains("folder mode") && out.contains("over 2 files"), "{shell}: {out}");
    }
    tk::put(&root, "docs/BRIEF.md", "internal\n");
    tk::put(&root, "bin/tool.exe", b"MZ");
    // A build-named folder is never source, whatever it holds (the coordinate gate skips one).
    tk::put(&root, "target-x/CACHEDIR.TAG", "Signature: 8a477f597d28d172789f06886806bc55\n");
    for shell in ["pwsh", "powershell.exe"] {
        let (code, out) = release_tool(shell, "check-public-tree.ps1", &["-Path".as_ref(), root.as_os_str()]);
        assert_eq!(code, 1, "{shell}: {out}");
        assert!(out.contains("excluded internal path tracked: docs/BRIEF.md") && out.contains("bin/tool.exe"), "{shell}: {out}");
        assert!(out.contains("tracked binary/log/env/fixtures path: target-x/CACHEDIR.TAG"), "{shell}: {out}");
    }
}

/// Registry crates (`name-version`) linked into the shipped exes, read from `cargo tree` directly.
fn linked_crates() -> std::collections::BTreeSet<String> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let out = Command::new(cargo)
        .current_dir(workspace())
        .args(["tree", "--locked", "--offline", "-e", "normal", "--prefix", "none", "-p", "mbench", "-p", "mbench-ui", "--target", "x86_64-pc-windows-msvc"])
        .output()
        .expect("cargo tree");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| !l.contains(":\\")) // workspace crates carry their path
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let (name, ver) = (it.next()?, it.next()?);
            Some(format!("{name}-{}", ver.strip_prefix('v')?))
        })
        .collect()
}

#[test]
fn crate_licences_one_folder_per_linked_crate_each_with_a_licence_file() {
    let want = linked_crates();
    assert!(want.len() > 20, "{want:?}");
    let t = tk::temp();
    let dir = t.path().join("crates");
    let (code, out) = release_tool("powershell.exe", "collect-crate-licenses.ps1", &["-OutDir".as_ref(), dir.as_os_str()]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains(&format!("crates: {}", want.len())), "{out}");
    let got: std::collections::BTreeSet<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(got, want, "one licences folder per linked crate");
    for c in &got {
        let files: Vec<_> = std::fs::read_dir(dir.join(c)).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_lowercase()).collect();
        assert!(files.iter().any(|f| f.starts_with("licen") || f.starts_with("copying") || f.starts_with("unlicense")), "{c}: {files:?}");
    }
    // make-release ships that folder as licenses/crates.
    let mr = std::fs::read_to_string(workspace().join("tools").join("release").join("make-release.ps1")).unwrap();
    assert!(mr.contains("collect-crate-licenses.ps1") && mr.contains("licenses/crates/"), "make-release includes the crate licences");
}

/// Every pack names the owner of the third-party positions it holds, and make-release ships the
/// licence texts. Keyed by anchor id: these ids carry the same upstream position in every pack.
#[test]
fn packs_name_the_sources_of_their_positions_and_the_zip_ships_the_texts() {
    const VIRAGE: &str = "Copyright (c) 2026 The VIrage Team";
    const VISE: &str = "Copyright (c) 2026 letilav0";
    const GTADB: &str = "Copyright (C) 2025-2026 GTADB.ORG and contributors";
    let owners = |id: &str| -> &[&str] {
        match id {
            "base-01-r1" | "fx-near-c" | "fx-01-r2" | "fx-p1" => &[VISE],
            "city-01-r2" => &[GTADB, VISE],
            "str-02-r1" | "city-01-r1" | "ngt-01-r1" | "hwy-f-r1" | "city-dr-r1" | "canyon-r1" | "car-s1" | "car-f1" | "car-c1" => &[VIRAGE],
            _ if id.starts_with("fly-") => &[VIRAGE],
            _ => &[],
        }
    };
    let flat = |p: &Path| std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display())).split_whitespace().collect::<Vec<_>>().join(" ");
    let mut checked = 0;
    for e in std::fs::read_dir(workspace().join("packs")).unwrap() {
        let dir = e.unwrap().path();
        if !dir.join("pack.toml").is_file() {
            continue;
        }
        let name = dir.file_name().unwrap().to_string_lossy().into_owned();
        let lic = flat(&dir.join("license"));
        let anchors = std::fs::read_to_string(dir.join("anchors.toml")).unwrap();
        let ids: Vec<&str> = anchors.lines().filter_map(|l| l.trim().strip_prefix("id = \"")?.split('"').next()).collect();
        assert!(!ids.is_empty(), "{name}: no anchors");
        let need: std::collections::BTreeSet<&str> = ids.iter().flat_map(|id| owners(id)).copied().collect();
        for c in &need {
            assert!(lic.contains(c), "{name}/license does not hold '{c}'");
        }
        // Only the made-up placeholder packs may say that nothing is third-party.
        assert_eq!(need.is_empty(), matches!(name.as_str(), "quick" | "standard"), "{name}: sources {need:?}");
        assert_eq!(lic.contains("No third-party path data"), need.is_empty(), "{name}: third-party statement");
        checked += 1;
    }
    assert!(checked > 30, "{checked} packs");
    let third = flat(&workspace().join("THIRD-PARTY-LICENSES.md"));
    let mr = std::fs::read_to_string(workspace().join("tools").join("release").join("make-release.ps1")).unwrap();
    for (file, owner) in [("VIrage-LICENSE.txt", VIRAGE), ("VISE-LICENSE.txt", VISE)] {
        let text = flat(&workspace().join("tools").join("release").join("notices").join(file));
        assert!(text.starts_with("MIT License") && text.contains(owner) && text.contains("Permission is hereby granted"), "{file}");
        assert!(mr.contains(&format!("licenses/{file}")), "make-release ships {file}");
        assert!(third.contains(owner) && third.contains(file), "THIRD-PARTY-LICENSES.md names {file}");
    }
    assert!(third.contains(GTADB));
}
