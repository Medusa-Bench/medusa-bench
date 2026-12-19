// SPDX-License-Identifier: GPL-3.0-or-later
//! Cross-check of the release tool and the launcher: `tools\release\make-update-manifest.ps1`
//! (PowerShell 7, .NET ECDsa) produced these fixtures with a throwaway key that was deleted
//! right after (only its public half is kept), from a zip written by .NET's ZipArchive the
//! same way `make-release.ps1` writes the release zip. The launcher's verifier (Windows CNG),
//! manifest parser and zip reader must accept them as they are, and refuse any change.

use std::path::{Path, PathBuf};

fn fixture(name: &str) -> Vec<u8> {
    let p: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures").join("ps-tool").join(name);
    std::fs::read(p).expect("fixture")
}

#[test]
fn the_release_tool_output_verifies_parses_and_matches_its_zip() {
    let pem = String::from_utf8(fixture("throwaway.pub.pem")).unwrap();
    let key = mbench_update::keys::parse_pem(&pem).expect("public key");
    let manifest = fixture("update.json");
    let sig = fixture("update.json.sig");
    // The zip is kept as one line of base64 (no binary files in the public tree).
    let zip = mbench_update::keys::base64_decode(std::str::from_utf8(&fixture("release-zip.b64")).unwrap()).expect("zip fixture");
    let (m, id) = mbench_update::manifest::verify_and_parse(&manifest, &sig, std::slice::from_ref(&key)).expect("verifies and parses");
    assert_eq!(id, key.id);
    assert_eq!((m.sequence, m.version.as_str(), m.files.len()), (5, "9.9.9", 5));
    assert_eq!(m.zip.size, zip.len() as u64);
    assert_eq!(m.zip.sha256, mbench_update::sha256(&zip));
    // The .NET zip passes the strict reader and every file matches the signed list.
    let plan = mbench_update::zipread::plan(&zip, &m).expect("zip plan");
    assert_eq!(plan.len(), 5);
    for e in &plan {
        let b = mbench_update::zipread::inflate(&zip, e).unwrap();
        assert_eq!(mbench_update::sha256(&b), m.file(&e.rel).unwrap().sha256, "{}", e.rel);
    }
    // Not the release keys, and any changed byte fails.
    assert!(mbench_update::manifest::verify_and_parse(&manifest, &sig, &mbench_update::keys::trusted()).is_err());
    let mut changed = manifest.clone();
    let i = changed.iter().position(|&b| b == b'5').unwrap();
    changed[i] = b'6';
    assert_eq!(mbench_update::manifest::verify_and_parse(&changed, &sig, std::slice::from_ref(&key)).unwrap_err().code, "UPDATE_SIGNATURE_INVALID");
}

/// F5: the release tool refuses a key that is not one of the two trusted
/// release keys (exit 1, nothing written); with `-AllowTestKey` it signs, says
/// so and writes a marker file, and the launcher's verifier accepts that output
/// with the throwaway public key only. PowerShell 7 writes every file (a fresh
/// throwaway key and a small zip) inside a temp folder.
#[test]
fn the_release_tool_refuses_an_untrusted_key_unless_allow_test_key() {
    use mbench_testkit as tk;
    let t = tk::temp();
    let dir = t.path();
    let tool = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("tools").join("release").join("make-update-manifest.ps1");
    let prep = r#"
param($d)
$ErrorActionPreference = 'Stop'
$k = [System.Security.Cryptography.ECDsa]::Create([System.Security.Cryptography.ECCurve+NamedCurves]::nistP256)
[System.IO.File]::WriteAllText((Join-Path $d 'throwaway.pem'), $k.ExportPkcs8PrivateKeyPem())
[System.IO.File]::WriteAllText((Join-Path $d 'throwaway.pub.pem'), $k.ExportSubjectPublicKeyInfoPem())
$src = Join-Path $d 'src'
New-Item -ItemType Directory -Path (Join-Path $src 'MedusaBench\app') | Out-Null
[System.IO.File]::WriteAllText((Join-Path $src 'MedusaBench\MedusaBench.exe'), 'MZ launcher')
[System.IO.File]::WriteAllText((Join-Path $src 'MedusaBench\app\mbench.exe'), 'MZ runner')
[System.IO.File]::WriteAllText((Join-Path $src 'MedusaBench\app\mbench-fetch.exe'), 'MZ helper')
[System.IO.File]::WriteAllText((Join-Path $src 'MedusaBench\README.txt'), 'readme')
Add-Type -AssemblyName System.IO.Compression.FileSystem
[System.IO.Compression.ZipFile]::CreateFromDirectory($src, (Join-Path $d 'MedusaBench-9.9.9-windows.zip'))
New-Item -ItemType Directory -Path (Join-Path $d 'out') | Out-Null
"#;
    let pwsh = |args: &[&std::ffi::OsStr]| std::process::Command::new("pwsh").args(["-NoProfile", "-NonInteractive"]).args(args).output();
    let script = dir.join("prep.ps1");
    tk::put(dir, "prep.ps1", prep);
    match pwsh(&["-File".as_ref(), script.as_os_str(), dir.as_os_str()]) {
        Ok(o) if o.status.success() => {}
        Ok(o) => panic!("prep failed: {}", String::from_utf8_lossy(&o.stderr)),
        Err(e) => {
            tk::skipped(&format!("the_release_tool_refuses_an_untrusted_key_unless_allow_test_key: PowerShell 7 (pwsh) could not be started ({e})"));
            return;
        }
    }
    let out = dir.join("out");
    let zip = dir.join("MedusaBench-9.9.9-windows.zip");
    let key = dir.join("throwaway.pem");
    let run = |extra: &[&str]| {
        let mut a: Vec<&std::ffi::OsStr> = vec!["-File".as_ref(), tool.as_os_str(), "-ZipPath".as_ref(), zip.as_os_str(), "-Sequence".as_ref(), "3".as_ref(), "-Version".as_ref(), "9.9.9".as_ref(), "-KeyFile".as_ref(), key.as_os_str(), "-OutDir".as_ref(), out.as_os_str()];
        a.extend(extra.iter().map(|s| std::ffi::OsStr::new(*s)));
        pwsh(&a).expect("pwsh")
    };
    let refused = run(&[]);
    assert_eq!(refused.status.code(), Some(1), "{}", String::from_utf8_lossy(&refused.stdout));
    assert!(String::from_utf8_lossy(&refused.stdout).contains("not one of the two release keys") || String::from_utf8_lossy(&refused.stderr).contains("not one of the two release keys"));
    assert_eq!(std::fs::read_dir(&out).unwrap().count(), 0, "nothing written for an untrusted key");
    let ok = run(&["-AllowTestKey"]);
    let text = String::from_utf8_lossy(&ok.stdout);
    assert_eq!(ok.status.code(), Some(0), "{text}{}", String::from_utf8_lossy(&ok.stderr));
    assert!(text.contains("TEST KEY") && out.join("TEST-KEY-NOT-FOR-PUBLISHING.txt").is_file(), "{text}");
    let manifest = std::fs::read(out.join("update.json")).unwrap();
    let sig = std::fs::read(out.join("update.json.sig")).unwrap();
    let public = mbench_update::keys::parse_pem(&std::fs::read_to_string(dir.join("throwaway.pub.pem")).unwrap()).expect("public key");
    let (m, _) = mbench_update::manifest::verify_and_parse(&manifest, &sig, std::slice::from_ref(&public)).expect("test-key output verifies with its own key");
    assert_eq!((m.sequence, m.version.as_str()), (3, "9.9.9"));
    assert!(mbench_update::manifest::verify_and_parse(&manifest, &sig, &mbench_update::keys::trusted()).is_err(), "never accepted by the launcher's keys");
}
