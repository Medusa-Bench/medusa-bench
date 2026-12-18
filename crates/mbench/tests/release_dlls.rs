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
    let ok = zip_of(t.path(), "ok", &["mbench.exe", "bundle/ViceHook.dll", "bundle/lbench-director.asi", "packs/v02/pack.toml"]);
    let (code, out) = check(&ok);
    assert_eq!(code, 0, "{out}");
    for (name, files, bad) in [
        ("canary", vec!["mbench.exe", "bundle/ViceHook.dll", "mbench_canary.dll"], "MedusaBench/mbench_canary.dll"),
        ("canary-deep", vec!["bundle/ViceHook.dll", "bundle/MBENCH_CANARY.DLL"], "MedusaBench/bundle/MBENCH_CANARY.DLL"),
        ("stray", vec!["bundle/ViceHook.dll", "dxgi.dll"], "MedusaBench/dxgi.dll"),
        ("moved", vec!["ViceHook.dll"], "MedusaBench/ViceHook.dll"),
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
        "MedusaBench/bundle/ViceHook.dll.",
    ];
    for shell in ["pwsh", "powershell.exe"] {
        let ok = zip_with_entries(t.path(), &format!("ok-{}", shell.trim_end_matches(".exe")), &["MedusaBench/mbench.exe", "MedusaBench/bundle/ViceHook.dll"]);
        let (code, out) = check_with(shell, &ok);
        assert_eq!(code, 0, "{shell} ok: {out}");
        for (i, bad) in rows.iter().enumerate() {
            let z = zip_with_entries(t.path(), &format!("odd{i}-{}", shell.trim_end_matches(".exe")), &["MedusaBench/bundle/ViceHook.dll", bad]);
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
    // The tag must have a CHANGELOG entry and match the workspace version.
    let tag = "v0.1.0-rc4";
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
    let packed = stage("packed", &format!("{tag}0.1.0"));
    let (code, out) = dry_release(&packed, tag, None);
    assert!(code == 1 && out.contains("bundle folder not found") && !out.contains("build tag"), "{out}");
    // build.rs default or another tag: refused.
    for (name, compiled) in [("default", "v0.1.0-rc1"), ("other", "v0.1.0-rc3")] {
        let dir = stage(name, compiled);
        let (code, out) = dry_release(&dir, tag, None);
        assert_eq!(code, 1, "{name}: {out}");
        assert!(out.contains("REFUSED") && out.contains(&format!("was not built with build tag {tag}")), "{name}: {out}");
    }
    // MBENCH_BUILD_TAG set to a different tag: refused before anything is built.
    let (code, out) = dry_release(&good, tag, Some("v0.1.0-rc1"));
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("REFUSED: MBENCH_BUILD_TAG is 'v0.1.0-rc1' but -Tag is v0.1.0-rc4"), "{out}");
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
    let t = tk::temp();
    let dir = t.path().join("local");
    tk::put(&dir, "mbench.exe", b"MZ stub");
    for exe in ["mbench-fetch.exe", "mbench-launcher.exe"] {
        tk::put(&dir, exe, b"MZ stub\0v0.1.0-rc.local\0more");
    }
    // A .local tag without -LocalCandidate: refused before anything else.
    let (code, out) = dry_release(&dir, "v0.1.0-rc.local", None);
    assert!(code == 1 && out.contains("local candidates are built only with -LocalCandidate"), "{out}");
    // -LocalCandidate needs a .local tag.
    let (code, out) = dry_release_with(&dir, "v0.1.0-rc4", None, &["-LocalCandidate"]);
    assert!(code == 1 && out.contains("-LocalCandidate needs a tag ending in '.local'"), "{out}");
    // -LocalCandidate with a .local tag: no CHANGELOG entry needed, stops later at the missing bundle.
    let (code, out) = dry_release_with(&dir, "v0.1.0-rc.local", None, &["-LocalCandidate"]);
    assert!(code == 1 && out.contains("LOCAL CANDIDATE") && out.contains("bundle folder not found") && !out.contains("has no '##"), "{out}");
    // The zip name must keep the .local mark.
    let (code, out) = dry_release_with(&dir, "v0.1.0-rc.local", None, &["-LocalCandidate", "-ZipName", "MedusaBench-0.1.0-windows.zip"]);
    assert!(code == 1 && out.contains("must hold '.local'"), "{out}");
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
    for shell in ["pwsh", "powershell.exe"] {
        let (code, out) = release_tool(shell, "check-public-tree.ps1", &["-Path".as_ref(), root.as_os_str()]);
        assert_eq!(code, 1, "{shell}: {out}");
        assert!(out.contains("excluded internal path tracked: docs/BRIEF.md") && out.contains("bin/tool.exe"), "{shell}: {out}");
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
