// SPDX-License-Identifier: GPL-3.0-or-later
//! T10: `mbench package-mod --out <dir>`. Builds one zip holding the pinned
//! Director plugin (`mods\lbench-director.asi`), a small info file, a README, a
//! version file and SHA256SUMS, for a user to drop into the mods folder of any
//! VIctory-family runtime.
//!
//! Dormancy needs no Director change: the plugin does nothing but one DORMANT
//! log line unless ALL of these exist, and only mbench creates them for a run
//! (then removes them): `mods\lbench-director.lbplan` (one plan per run, with a
//! fresh random nonce), the `LBENCH_PLAN_SHA256` and `LBENCH_PLAN_NONCE`
//! environment of the launched game, and the named arm event
//! `Local\lbench-arm-<nonce>` held by mbench. This package contains none of them.

use mbench_detect::fsread;
use mbench_submit::{bugbundle, zipstore};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

pub const ASI_NAME: &str = "lbench-director.asi";
const ASI_CAP: u64 = 16 * 1024 * 1024;
const INFO_SCHEMA: &str = "mbench-mod/1";

/// The zip bytes for `asi`, which must hash to `expect` (the pinned build).
pub fn build(asi: &[u8], expect: Option<[u8; 32]>, version: &str, profiles: &[mbench_runtime::compat::LauncherProfile]) -> Result<Vec<u8>, String> {
    let got = fsread::sha256_bytes(asi);
    match expect {
        Some(e) if mbench_vicehook::pin::hex(&e) == got => {}
        Some(_) => return Err("the Director file is not the exact pinned build, so it was not packaged".into()),
        None => return Err("this mbench has no pinned Director build, so nothing was packaged".into()),
    }
    let info = serde_json::json!({
        "schema": INFO_SCHEMA,
        "package_version": version,
        "plugin": ASI_NAME,
        "plugin_sha256": got,
        "needs_vicehook": mbench_vicehook::pin::VH_VERSION,
        "state": "dormant",
        "armed_by": "mbench only, per run (plan file with a one-run nonce, plan environment, arm event); no setting in this package arms it",
    });
    let info = format!("{}\n", serde_json::to_string_pretty(&info).map_err(|_| "info file failed")?);
    let mut files: Vec<(String, Vec<u8>)> = vec![
        (format!("mods/{ASI_NAME}"), asi.to_vec()),
        ("mbench-mod.json".into(), info.into_bytes()),
        ("VERSION".into(), format!("{version}\n").into_bytes()),
        ("README-mod.txt".into(), readme(version, profiles).into_bytes()),
    ];
    let sums: String = files.iter().map(|(n, b)| format!("{} *{n}\n", fsread::sha256_bytes(b))).collect();
    files.push(("SHA256SUMS".into(), sums.into_bytes()));
    zipstore::write(&files).map_err(|e| e.to_string())
}

fn readme(version: &str, profiles: &[mbench_runtime::compat::LauncherProfile]) -> String {
    let mut s = format!(
        "Medusa Bench drop-in mod, version {version}\r\n\r\n\
         WHAT IT IS\r\n\
         The Medusa Bench Director plugin ({ASI_NAME}), the same pinned build the launcher installs for a run.\r\n\r\n\
         IT DOES NOTHING BY ITSELF\r\n\
         Without a plan from Medusa Bench the plugin only writes one line to its own log (DORMANT) and touches\r\n\
         nothing in the game. Medusa Bench arms it for one benchmark run (a plan file with a single-use code,\r\n\
         made fresh for that run and deleted after). Nothing in this package can arm it, and it has no settings.\r\n\r\n\
         INSTALL\r\n\
         1. Copy {ASI_NAME} from the mods folder of this zip into the mods folder of your runtime (next to ViceHook.dll).\r\n\
         2. Start Medusa Bench and pick that runtime. It checks the file against its pinned hash before every run.\r\n\
         To remove: delete {ASI_NAME} from the runtime's mods folder.\r\n\r\n\
         NEEDS\r\n\
         ViceHook {} in the same mods folder. Runtimes that have not been tested live show as untested.\r\n\r\n\
         MODS FOLDER BY RUNTIME (relative to the runtime exe's folder)\r\n",
        mbench_vicehook::pin::VH_VERSION
    );
    let mut groups: Vec<(&str, Vec<&str>)> = Vec::new();
    for p in profiles.iter().filter(|p| p.family && p.vicehook != "none") {
        match groups.iter_mut().find(|(dir, _)| *dir == p.mods_dir.as_str()) {
            Some((_, names)) => {
                if !names.contains(&p.display.as_str()) {
                    names.push(p.display.as_str());
                }
            }
            None => groups.push((p.mods_dir.as_str(), vec![p.display.as_str()])),
        }
    }
    for (dir, names) in groups {
        s.push_str(&format!("  {}: {}\r\n", names.join(", "), dir));
    }
    s.push_str("\r\nCHECK THE DOWNLOAD\r\nSHA256SUMS lists the hash of every file in this zip. Only the official download is supported.\r\n");
    s
}

pub fn run(out: &Path, director: Option<PathBuf>) -> ExitCode {
    let src = match director.or_else(|| mbench_detect::out::state_dir().map(|d| d.join("director").join("out").join(ASI_NAME))) {
        Some(p) => p,
        None => {
            eprintln!("error: no Director file given and no state folder on this PC; use --director <file>");
            return ExitCode::from(2);
        }
    };
    let asi = match fsread::read_capped(&src, ASI_CAP) {
        Ok(b) => b,
        Err(_) => {
            eprintln!("error: could not read the Director file; nothing was written");
            return ExitCode::from(2);
        }
    };
    let version = env!("CARGO_PKG_VERSION");
    let zip = match build(&asi, mbench_vicehook::pin::DIRECTOR_ASI_SHA256, version, &mbench_runtime::compat::launcher_profiles()) {
        Ok(z) => z,
        Err(e) => {
            eprintln!("error: {e}; nothing was written");
            return ExitCode::from(2);
        }
    };
    let out = std::path::absolute(out).unwrap_or_else(|_| out.to_path_buf());
    let name = format!("mbench-mod-{version}.zip");
    match bugbundle::write_out(&zip, &out, Some(&out.join(&name)), &bugbundle::roots()) {
        Ok(p) => {
            println!("wrote {}", p.display());
            println!("sha256 {}", fsread::sha256_bytes(&zip));
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: could not write the package: {}; nothing was written", mbench_core::sanitize_display(e.code()));
            ExitCode::from(e.exit_code())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mbench_detect::scan::HostEnv;
    use mbench_testkit as tk;

    const ASI: &[u8] = b"MZ fake director";

    fn pin() -> Option<[u8; 32]> {
        Some(mbench_vicehook::pin::hex32(&fsread::sha256_bytes(ASI)))
    }

    fn zip() -> Vec<(String, Vec<u8>)> {
        let z = build(ASI, pin(), "9.9.9", &mbench_runtime::compat::launcher_profiles()).unwrap();
        zipstore::read(&z).expect("readable zip")
    }

    /// What a user does: copy the zip's `mods\` files into the runtime's mods folder.
    fn drop_in(files: &[(String, Vec<u8>)], mods: &Path) {
        for (n, b) in files {
            if let Some(leaf) = n.strip_prefix("mods/") {
                tk::put(mods, leaf, b);
            }
        }
    }

    #[test]
    fn contents_and_sums() {
        let f = zip();
        let names: Vec<&str> = f.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["mods/lbench-director.asi", "mbench-mod.json", "VERSION", "README-mod.txt", "SHA256SUMS"]);
        let sums = String::from_utf8(f[4].1.clone()).unwrap();
        for (n, b) in &f[..4] {
            assert!(sums.contains(&format!("{} *{n}\n", fsread::sha256_bytes(b))), "{n}");
        }
        assert!(String::from_utf8_lossy(&f[3].1).contains("DORMANT"));
        assert!(String::from_utf8_lossy(&f[3].1).contains("VODKA"));
        let info: serde_json::Value = serde_json::from_slice(&f[1].1).unwrap();
        assert_eq!((info["schema"].as_str(), info["state"].as_str()), (Some("mbench-mod/1"), Some("dormant")));
    }

    #[test]
    fn contains_nothing_that_arms() {
        for (n, b) in zip() {
            assert!(!n.ends_with(".lbplan"), "{n}");
            let t = String::from_utf8_lossy(&b).to_lowercase();
            if n != "README-mod.txt" && n != "mbench-mod.json" {
                continue;
            }
            assert!(!t.contains("local\\lbench-arm-") && !t.contains("nonce\":"), "{n}");
        }
    }

    #[test]
    fn same_bytes_every_time() {
        let p = mbench_runtime::compat::launcher_profiles();
        assert_eq!(build(ASI, pin(), "1.0.0", &p).unwrap(), build(ASI, pin(), "1.0.0", &p).unwrap());
    }

    #[test]
    fn refuses_unpinned_or_other_build() {
        let p = mbench_runtime::compat::launcher_profiles();
        assert!(build(b"other", pin(), "1", &p).unwrap_err().contains("pinned"));
        assert!(build(ASI, None, "1", &p).is_err());
    }

    #[test]
    fn drops_into_larpcity_and_vodka_portable_layouts() {
        let t = tk::temp();
        let env = HostEnv { local_appdata: Some(tk::mkdir(t.path(), "la")), appdata: Some(tk::mkdir(t.path(), "ad")), ..Default::default() };
        // LarpCity package: <pkg>\bin\larp.exe, mods in bin\mods.
        let pkg = tk::mkdir(t.path(), "pkg");
        tk::put(&pkg, r"bin\larp.exe", b"MZ");
        tk::put(&pkg, "BUILD.txt", "LarpCity v1.3.1 - Windows NVIDIA\n");
        tk::mkdir(&pkg, "data");
        // VODKA portable: exe + portable flag, data beside it.
        let la = env.local_appdata.clone().unwrap();
        tk::put(&la, r"VODKA\vodka.exe", b"MZ");
        tk::put(&la, r"VODKA\portable.txt", b"");
        tk::mkdir(&la, r"VODKA\data");
        let list = mbench_detect::runtimes::list(&env, std::slice::from_ref(&pkg));
        assert!(list.len() >= 2, "found {}", list.len());
        let files = zip();
        for r in &list {
            drop_in(&files, &tk::mkdir(&r.mods_dir, ""));
            let got = std::fs::read(r.mods_dir.join(ASI_NAME)).unwrap();
            assert_eq!(fsread::sha256_bytes(&got), fsread::sha256_bytes(ASI), "{}", r.id);
            assert!(!r.mods_dir.join("lbench-director.lbplan").exists(), "dormant: no plan beside it ({})", r.id);
        }
    }

    #[test]
    fn cli_writes_a_readable_zip_for_a_different_pc() {
        // A different PC: other drive and user name, no state folder involved.
        let t = tk::temp();
        let out = tk::mkdir(t.path(), r"Users\other person\Desktop\mods out");
        let z = build(ASI, pin(), "0.1.0", &[]).unwrap();
        let p = bugbundle::write_out(&z, &out, Some(&out.join("mbench-mod-0.1.0.zip")), &[]).unwrap();
        let back = zipstore::read(&std::fs::read(p).unwrap()).unwrap();
        assert_eq!(back.len(), 5);
    }
}
