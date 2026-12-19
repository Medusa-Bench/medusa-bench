// SPDX-License-Identifier: GPL-3.0-or-later
//! The install folder and the staging step.
//!
//! Folder layout (requirement 5: the staging folder is inside the install
//! folder, `<install>\.update\`, so every move of the switch is a rename on
//! the same volume (atomic, no copy), it needs exactly the rights the install
//! folder already gives, and nothing is written next to the install folder,
//! whose parent may be a shared or system folder):
//!
//! ```text
//! <install>\MedusaBench.exe, README.txt, app\     the live release
//! <install>\.update\staged\                       the verified new release (extracted here)
//! <install>\.update\staged.json(.sig)             its signed manifest (present = ready)
//! <install>\.update\journal.json                  only while a switch runs
//! <install>\.update\aside\                        the old release while a switch runs
//! <install>\.update\previous\                     the one kept previous version
//! <install>\.update\lock                          held (no sharing, delete on close) while
//!                                                 a staging, switch or recovery runs
//! ```

use crate::keys::PublicKey;
use crate::manifest::{self, Manifest};
use crate::{refuse, write, Refusal};
use mbench_detect::fsread;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// A release install folder (`MedusaBench.exe` and `app\mbench.exe` beside
/// each other, all plain, no link).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Install {
    pub root: PathBuf,
}

fn not_installed<T>() -> Result<T, Refusal> {
    refuse("UPDATE_NOT_INSTALLED", "This copy of Medusa Bench is not a release folder (MedusaBench.exe with the app folder beside it), so it cannot update itself. Download the new version from the releases page.")
}

/// F2: a local drive-letter path (`C:\...`) without `.` or `..` parts. UNC
/// (`\\server\share`), `\\?\` and `\\.\` paths are not, because the switch
/// helper refuses them on its command line; such a folder is updated by hand.
pub fn plain_local_root(p: &Path) -> bool {
    use std::path::{Component, Prefix};
    let mut c = p.components();
    let disk = matches!(c.next(), Some(Component::Prefix(px)) if matches!(px.kind(), Prefix::Disk(_)));
    disk && matches!(c.next(), Some(Component::RootDir)) && !p.as_os_str().to_string_lossy().starts_with(r"\\") && p.components().all(|c| !matches!(c, Component::ParentDir | Component::CurDir))
}

impl Install {
    /// Check `root` has the release shape (on a local drive, see
    /// [`plain_local_root`]).
    pub fn at(root: &Path) -> Result<Install, Refusal> {
        if !plain_local_root(root) || !fsread::is_plain_dir(root) {
            return not_installed();
        }
        let ok = fsread::is_plain_file(&root.join(crate::LAUNCHER_NAME)) && fsread::is_plain_dir(&root.join(crate::APP_DIR)) && fsread::is_plain_file(&root.join(crate::APP_DIR).join("mbench.exe"));
        if !ok {
            return not_installed();
        }
        Ok(Install { root: root.to_path_buf() })
    }

    /// The install folder of a helper at `<install>\app\mbench-fetch.exe`.
    pub fn of_helper(exe: &Path) -> Result<Install, Refusal> {
        let app = exe.parent().filter(|d| d.file_name().is_some_and(|n| n.eq_ignore_ascii_case(crate::APP_DIR)));
        match app.and_then(Path::parent) {
            Some(root) => Install::at(root),
            None => not_installed(),
        }
    }

    /// F1: an install folder that is NOT in the release shape but holds the
    /// journal of an interrupted switch (`<root>\.update\journal.json`, a plain
    /// file in a plain folder): a switch stopped between its two moves of the
    /// `app` folder leaves no `app\`. Use it for [`crate::switch::recover`]
    /// only, then check the folder again with [`Install::at`].
    pub fn for_recovery(root: &Path) -> Result<Install, Refusal> {
        if !plain_local_root(root) || !fsread::is_plain_dir(root) {
            return not_installed();
        }
        let inst = Install { root: root.to_path_buf() };
        if !fsread::is_plain_dir(&inst.update_dir()) || !fsread::is_plain_file(&inst.journal()) {
            return not_installed();
        }
        Ok(inst)
    }

    /// [`Install::at`], or else [`Install::for_recovery`] (recovery only).
    pub fn at_or_for_recovery(root: &Path) -> Result<Install, Refusal> {
        Install::at(root).or_else(|e| Install::for_recovery(root).map_err(|_| e))
    }

    /// The folder of a launcher at `<install>\MedusaBench.exe` (name checked).
    pub fn launcher_root(exe: &Path) -> Option<&Path> {
        exe.file_name().filter(|n| n.eq_ignore_ascii_case(crate::LAUNCHER_NAME)).and(exe.parent())
    }

    /// The install folder of a launcher at `<install>\MedusaBench.exe`.
    pub fn of_launcher(exe: &Path) -> Result<Install, Refusal> {
        if !exe.file_name().is_some_and(|n| n.eq_ignore_ascii_case(crate::LAUNCHER_NAME)) {
            return not_installed();
        }
        match exe.parent() {
            Some(root) => Install::at(root),
            None => not_installed(),
        }
    }

    pub fn update_dir(&self) -> PathBuf {
        self.root.join(crate::UPDATE_DIR)
    }
    pub fn staged_dir(&self) -> PathBuf {
        self.update_dir().join("staged")
    }
    pub fn staged_manifest(&self) -> PathBuf {
        self.update_dir().join("staged.json")
    }
    pub fn staged_sig(&self) -> PathBuf {
        self.update_dir().join("staged.json.sig")
    }
    pub fn aside_dir(&self) -> PathBuf {
        self.update_dir().join("aside")
    }
    pub fn previous_dir(&self) -> PathBuf {
        self.update_dir().join("previous")
    }
    pub fn journal(&self) -> PathBuf {
        self.update_dir().join("journal.json")
    }
    pub fn lock_path(&self) -> PathBuf {
        self.update_dir().join("lock")
    }

    /// `<install>\.update` as a plain folder (created when missing).
    pub fn ensure_update_dir(&self) -> Result<PathBuf, Refusal> {
        let d = self.update_dir();
        write::ensure_dir(&d).map_err(|_| not_writable())?;
        Ok(d)
    }

    /// Hold the update lock (`None`: a staging, switch or recovery is running).
    pub fn lock(&self) -> Result<write::Lock, Refusal> {
        self.ensure_update_dir()?;
        write::hold_lock(&self.lock_path()).ok_or_else(|| Refusal::new("UPDATE_BUSY", "Another update step is running in this folder. Wait for it to finish and try again."))
    }
}

pub fn not_writable() -> Refusal {
    Refusal::new(
        "UPDATE_NOT_WRITABLE",
        "Your Windows account cannot change the Medusa Bench folder, so the update cannot be installed there. Download the new version from the releases page and extract it into a folder you own.",
    )
}

/// Requirement 8: the install folder and its app folder must accept new files
/// from this account (never elevated).
pub fn check_writable(inst: &Install) -> Result<(), Refusal> {
    for d in [inst.root.clone(), inst.root.join(crate::APP_DIR)] {
        write::probe_writable(&d).map_err(|_| not_writable())?;
    }
    Ok(())
}

/// A verified, extracted update waiting for the switch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Staged {
    pub manifest: Manifest,
    /// SHA-256 of the exact signed manifest bytes (handed to the helper).
    pub manifest_sha256: [u8; 32],
    pub key_id: String,
    pub dir: PathBuf,
}

fn file_mismatch<T>() -> Result<T, Refusal> {
    refuse("UPDATE_FILE_MISMATCH", "A file of the update does not match the signed list, so the update was not installed.")
}

fn write_failed() -> Refusal {
    Refusal::new("UPDATE_WRITE_FAILED", "The update could not be written into the Medusa Bench folder (the disk may be full). Nothing was changed.")
}

/// Create the folders of `rel`'s parent under `base` (each new one plain).
fn ensure_parents(base: &Path, rel: &str) -> Result<PathBuf, Refusal> {
    let parts: Vec<&str> = rel.split('/').collect();
    let mut cur = base.to_path_buf();
    for p in &parts[..parts.len() - 1] {
        cur.push(p);
        write::ensure_dir(&cur).map_err(|_| write_failed())?;
    }
    cur.push(parts[parts.len() - 1]);
    Ok(cur)
}

/// Steps 1-4: verify the signature, parse, check rollback and version, check
/// the zip's signed size and SHA-256, check every zip entry against the
/// signed list, then extract into a NEW `.update\staged` folder and check
/// every extracted file's SHA-256 before it is written. The signed manifest
/// is kept beside the folder (`staged.json` + `.sig`, written last).
#[allow(clippy::too_many_arguments)]
pub fn prepare(inst: &Install, manifest_bytes: &[u8], sig_file: &[u8], zip: &[u8], keys: &[PublicKey], running_version: &str, record_dir: &Path) -> Result<Staged, Refusal> {
    let (m, key_id) = manifest::verify_and_parse(manifest_bytes, sig_file, keys)?;
    let mut st = crate::state::load(record_dir)?;
    crate::state::check_install(&st, &m, &inst.root, running_version)?;
    crate::state::note_seen(&mut st, &m);
    crate::state::save(record_dir, &st)?;
    if zip.len() as u64 != m.zip.size || crate::sha256(zip) != m.zip.sha256 {
        return refuse("UPDATE_ZIP_MISMATCH", "The downloaded update zip does not match the signed size and SHA-256, so nothing was extracted.");
    }
    let plan = crate::zipread::plan(zip, &m)?;
    check_writable(inst)?;
    let _lock = inst.lock()?;
    crate::switch::recover_locked(inst)?;
    let dir = inst.staged_dir();
    for f in [inst.staged_manifest(), inst.staged_sig()] {
        write::drop_file(&f).map_err(|_| write_failed())?;
    }
    write::drop_tree(&dir).map_err(|_| write_failed())?;
    write::make_dir(&dir).map_err(|_| write_failed())?;
    let extracted = (|| {
        for e in &plan {
            let bytes = crate::zipread::inflate(zip, e)?;
            let want = m.file(&e.rel).ok_or_else(|| Refusal::new("UPDATE_FILE_MISMATCH", "not listed"))?;
            if bytes.len() as u64 != want.size || crate::sha256(&bytes) != want.sha256 {
                return file_mismatch();
            }
            let target = ensure_parents(&dir, &e.rel)?;
            write::put_new_file(&target, &bytes).map_err(|_| write_failed())?;
        }
        verify_tree(&dir, &m, false)
    })();
    if let Err(e) = extracted {
        let _ = write::drop_tree(&dir);
        return Err(e);
    }
    let saved = write::put_atomic(&inst.staged_sig(), sig_file).and_then(|_| write::put_atomic(&inst.staged_manifest(), manifest_bytes));
    if saved.is_err() {
        let _ = write::drop_tree(&dir);
        let _ = write::drop_file(&inst.staged_sig());
        return Err(write_failed());
    }
    Ok(Staged { manifest: m, manifest_sha256: crate::sha256(manifest_bytes), key_id, dir })
}

/// Every file under `dir` (relative, `/`-separated), refusing links, offline
/// entries and anything that is not a plain file or folder.
fn walk(dir: &Path) -> Result<Vec<(String, PathBuf)>, Refusal> {
    let mut out = Vec::new();
    let mut stack = vec![(dir.to_path_buf(), String::new(), 0usize)];
    while let Some((d, rel, depth)) = stack.pop() {
        if depth > manifest::DEPTH_MAX {
            return file_mismatch();
        }
        let Ok(rd) = std::fs::read_dir(&d) else { return file_mismatch() };
        for e in rd {
            let Ok(e) = e else { return file_mismatch() };
            let p = e.path();
            let Some(name) = e.file_name().to_str().map(str::to_string) else { return file_mismatch() };
            let r = if rel.is_empty() { name } else { format!("{rel}/{name}") };
            if fsread::is_plain_dir(&p) {
                stack.push((p, r, depth + 1));
            } else if fsread::is_plain_file(&p) {
                out.push((r, p));
            } else {
                return file_mismatch();
            }
            if out.len() > manifest::FILES_MAX {
                return file_mismatch();
            }
        }
    }
    Ok(out)
}

/// The tree under `dir` is exactly the signed list (no extra file, none
/// missing, exact names); with `hash`, every file's size and SHA-256 too.
pub fn verify_tree(dir: &Path, m: &Manifest, hash: bool) -> Result<(), Refusal> {
    let files = walk(dir)?;
    let got: BTreeSet<&str> = files.iter().map(|(r, _)| r.as_str()).collect();
    let want: BTreeSet<&str> = m.files.iter().map(|f| f.path.as_str()).collect();
    if got != want {
        return file_mismatch();
    }
    if hash {
        for (rel, p) in &files {
            let Some(f) = m.file(rel) else { return file_mismatch() };
            match fsread::sha256_file(p, Some(f.size)) {
                Ok((h, n)) if n == f.size && h == crate::hex(&f.sha256) => {}
                _ => return file_mismatch(),
            }
        }
    }
    Ok(())
}

/// A staged update that is ready for the switch: its signed manifest verifies
/// against `keys`, passes the rollback and version checks, and its folder is
/// there. `Ok(None)` when nothing is staged.
pub fn staged_ready(inst: &Install, keys: &[PublicKey], running_version: &str, record_dir: &Path) -> Result<Option<Staged>, Refusal> {
    let mp = inst.staged_manifest();
    if !fsread::exists_nofollow(&mp) {
        return Ok(None);
    }
    let bad = || Refusal::new("UPDATE_NOT_STAGED", "The downloaded update is incomplete. Press Update now to download it again.");
    let bytes = fsread::read_capped(&mp, crate::MANIFEST_MAX).map_err(|_| bad())?;
    let sig = fsread::read_capped(&inst.staged_sig(), crate::SIGNATURE_MAX).map_err(|_| bad())?;
    let (m, key_id) = manifest::verify_and_parse(&bytes, &sig, keys)?;
    let st = crate::state::load(record_dir)?;
    crate::state::check_install(&st, &m, &inst.root, running_version)?;
    let dir = inst.staged_dir();
    if !fsread::is_plain_dir(&dir) {
        return Err(bad());
    }
    Ok(Some(Staged { manifest: m, manifest_sha256: crate::sha256(&bytes), key_id, dir }))
}

/// Drop a staged update that is no longer usable (an older one, a broken
/// one). Takes the lock; `false` when a step is running or a delete failed.
pub fn discard_staged(inst: &Install) -> bool {
    let Ok(_lock) = inst.lock() else { return false };
    if fsread::exists_nofollow(&inst.journal()) {
        return false;
    }
    write::drop_file(&inst.staged_manifest()).is_ok() && write::drop_file(&inst.staged_sig()).is_ok() && write::drop_tree(&inst.staged_dir()).is_ok()
}

/// Requirement 10: a private copy of the staged helper for the switch, in a
/// new protected folder (owner and SYSTEM only) under the user store, checked
/// against the signed SHA-256 when it is read. The caller starts it with
/// [`crate::launch::start_verified`], which checks the hash again from a
/// handle that denies writers.
pub fn private_helper(staged: &Staged, record_dir: &Path) -> Result<(PathBuf, [u8; 32]), Refusal> {
    let fail = || Refusal::new("UPDATE_HELPER_FAILED", "The update helper could not be prepared in your user data folder. Nothing was changed.");
    let Some(want) = staged.manifest.file(crate::HELPER_REL) else { return file_mismatch() };
    let src = staged.dir.join("app").join("mbench-fetch.exe");
    let bytes = fsread::read_capped(&src, manifest::FILE_MAX).map_err(|_| fail())?;
    if bytes.len() as u64 != want.size || crate::sha256(&bytes) != want.sha256 {
        return file_mismatch();
    }
    if let Some(store) = record_dir.parent() {
        write::ensure_dir(store).map_err(|_| fail())?;
    }
    write::ensure_dir(record_dir).map_err(|_| fail())?;
    let dir = record_dir.join("helper");
    write::drop_tree(&dir).map_err(|_| fail())?;
    write::make_private_dir(&dir).map_err(|_| fail())?;
    let exe = dir.join("mbench-update-helper.exe");
    write::put_new_file(&exe, &bytes).map_err(|_| fail())?;
    Ok((exe, want.sha256))
}

/// The launcher's "Restart to update": re-verify the staged manifest's
/// signature with `keys` and the rollback/version rules, copy the staged
/// helper into a private folder (hash checked), and start it by full path
/// (hash checked again from a writer-denying handle) with the install folder,
/// the record folder, the SHA-256 of the verified manifest bytes, the SHA-256
/// of the running launcher (so the helper may restart it after a refusal) and
/// this process id to wait for. The caller closes itself right after.
pub fn start_switch(inst: &Install, record_dir: &Path, keys: &[PublicKey], running_version: &str, launcher_exe: &Path) -> Result<u32, Refusal> {
    let staged = staged_ready(inst, keys, running_version, record_dir)?.ok_or_else(|| Refusal::new("UPDATE_NOT_STAGED", "The downloaded update is incomplete. Press Update now to download it again."))?;
    if fsread::exists_nofollow(&inst.journal()) {
        return refuse("UPDATE_BUSY", "An earlier update has not finished. Start Medusa Bench again to finish or undo it, then try again.");
    }
    let (launcher_hex, _) = fsread::sha256_file(launcher_exe, None).map_err(|_| Refusal::new("UPDATE_START_FAILED", "The running launcher could not be read. Nothing was changed."))?;
    let (helper, want) = private_helper(&staged, record_dir)?;
    let dir = helper.parent().map(Path::to_path_buf).ok_or_else(|| Refusal::new("UPDATE_START_FAILED", "The update helper could not be started. Nothing was changed."))?;
    let s = |p: &Path| p.to_string_lossy().into_owned();
    let args = vec![
        "update".to_string(),
        "apply".into(),
        "--install".into(),
        s(&inst.root),
        "--record".into(),
        s(record_dir),
        "--manifest-sha256".into(),
        crate::hex(&staged.manifest_sha256),
        "--launcher-sha256".into(),
        launcher_hex,
        "--wait-pid".into(),
        std::process::id().to_string(),
        "--start".into(),
    ];
    crate::launch::start_verified(&helper, &args, &dir, &want, false)
}

/// Remove the private helper folder (the launcher does this on start).
pub fn drop_private_helper(record_dir: &Path) -> bool {
    write::drop_tree(&record_dir.join("helper")).is_ok()
}

/// Test fixtures shared by the staging, switch and end-to-end tests: a dummy
/// install with an old release, and a signed fake new release in memory.
#[cfg(any(test, feature = "testkit"))]
pub mod fixture {
    use crate::sig::testkey::TestKey;
    use crate::zipread::testzip::{build, Spec};
    #[cfg(test)]
    use std::path::{Path, PathBuf};

    pub const OLD: [(&str, &[u8]); 5] = [
        ("MedusaBench.exe", b"MZ old launcher"),
        ("README.txt", b"old readme\r\n"),
        ("app/mbench.exe", b"MZ old runner"),
        ("app/mbench-fetch.exe", b"MZ old helper"),
        ("app/old-only.txt", b"only in the old release"),
    ];

    /// A fake new release: its files, zip, manifest bytes and signature file.
    pub struct Release {
        pub files: Vec<(String, Vec<u8>)>,
        pub zip: Vec<u8>,
        pub manifest: Vec<u8>,
        pub sig: Vec<u8>,
    }

    pub fn default_files(helper: &[u8]) -> Vec<(String, Vec<u8>)> {
        vec![
            ("MedusaBench.exe".into(), b"MZ new launcher".to_vec()),
            ("README.txt".into(), b"new readme\r\n".to_vec()),
            ("app/mbench.exe".into(), b"MZ new runner".to_vec()),
            ("app/mbench-fetch.exe".into(), helper.to_vec()),
            ("app/packs/scene.toml".into(), vec![b'p'; 3000]),
        ]
    }

    pub fn release(key: &TestKey, sequence: u64, version: &str, files: Vec<(String, Vec<u8>)>) -> Release {
        let zip = build(&files.iter().map(|(p, d)| Spec::file(&format!("MedusaBench/{p}"), d)).collect::<Vec<_>>());
        let list: Vec<serde_json::Value> = files.iter().map(|(p, d)| serde_json::json!({"path": p, "size": d.len(), "sha256": crate::hex(&crate::sha256(d))})).collect();
        let v = serde_json::json!({
            "schema": crate::manifest::SCHEMA,
            "sequence": sequence,
            "version": version,
            "build_tag": format!("v{version}"),
            "published_at": "2026-12-20T12:00:00Z",
            "zip": {"url": format!("https://github.com/Medusa-Bench/medusa-bench/releases/download/v{version}/MedusaBench-{version}-windows.zip"), "size": zip.len(), "sha256": crate::hex(&crate::sha256(&zip))},
            "root": "MedusaBench",
            "files": list,
        });
        let manifest = serde_json::to_vec_pretty(&v).unwrap();
        let sig = key.sign_file(&manifest);
        Release { files, zip, manifest, sig }
    }

    /// A dummy install `<base>\MedusaBench` holding [`OLD`].
    #[cfg(test)]
    pub fn install(base: &Path) -> PathBuf {
        let root = base.join("MedusaBench");
        for (p, d) in OLD {
            mbench_testkit::put(&root, p, d);
        }
        root
    }

    /// Every file under `dir` as (relative path, bytes), sorted.
    #[cfg(test)]
    pub fn snapshot(dir: &Path) -> Vec<(String, Vec<u8>)> {
        let mut v: Vec<(String, Vec<u8>)> = mbench_testkit::walk(dir)
            .into_iter()
            .filter(|p| p.is_file())
            .map(|p| (p.strip_prefix(dir).unwrap().to_string_lossy().replace('\\', "/"), std::fs::read(&p).unwrap()))
            .collect();
        v.sort();
        v
    }

    /// The release items only (`MedusaBench.exe`, `README.txt`, `app\`).
    #[cfg(test)]
    pub fn live(root: &Path) -> Vec<(String, Vec<u8>)> {
        snapshot(root).into_iter().filter(|(p, _)| !p.starts_with(".update/")).collect()
    }

    #[cfg(test)]
    pub fn old_files() -> Vec<(String, Vec<u8>)> {
        let mut v: Vec<(String, Vec<u8>)> = OLD.iter().map(|(p, d)| (p.to_string(), d.to_vec())).collect();
        v.sort();
        v
    }

    #[cfg(test)]
    pub fn sorted(mut v: Vec<(String, Vec<u8>)>) -> Vec<(String, Vec<u8>)> {
        v.sort();
        v
    }
}

#[cfg(test)]
mod tests {
    use super::fixture::*;
    use super::*;
    use crate::sig::testkey::TestKey;
    use mbench_testkit as tk;

    #[test]
    fn prepare_stages_a_verified_release_and_refuses_bad_input_without_touching_live_files() {
        let t = tk::temp();
        let root = install(t.path());
        let record = tk::mkdir(t.path(), "la").join("mbench").join("update");
        let key = TestKey::generate();
        let keys = [key.public.clone()];
        let inst = Install::at(&root).unwrap();
        let rel = release(&key, 3, "0.1.2", default_files(b"MZ new helper"));
        // Wrong key, tampered manifest, tampered zip, older version: refused, nothing staged.
        let other = TestKey::generate();
        let bad_sig = other.sign_file(&rel.manifest);
        assert_eq!(prepare(&inst, &rel.manifest, &bad_sig, &rel.zip, &keys, "0.1.1", &record).unwrap_err().code, "UPDATE_SIGNATURE_INVALID");
        let mut tampered = rel.manifest.clone();
        let n = tampered.len();
        tampered[n / 2] ^= 1;
        assert_eq!(prepare(&inst, &tampered, &rel.sig, &rel.zip, &keys, "0.1.1", &record).unwrap_err().code, "UPDATE_SIGNATURE_INVALID");
        let mut zip = rel.zip.clone();
        zip[40] ^= 1;
        assert_eq!(prepare(&inst, &rel.manifest, &rel.sig, &zip, &keys, "0.1.1", &record).unwrap_err().code, "UPDATE_ZIP_MISMATCH");
        assert_eq!(prepare(&inst, &rel.manifest, &rel.sig, &rel.zip, &keys, "0.1.2", &record).unwrap_err().code, "UPDATE_NOT_NEWER");
        assert!(!inst.staged_dir().exists());
        // A release whose zip holds a file not in its list.
        let mut extra = default_files(b"MZ new helper");
        extra.push(("app/x.txt".into(), b"x".to_vec()));
        let mut r2 = release(&key, 3, "0.1.2", default_files(b"MZ new helper"));
        r2.zip = crate::zipread::testzip::build(&extra.iter().map(|(p, d)| crate::zipread::testzip::Spec::file(&format!("MedusaBench/{p}"), d)).collect::<Vec<_>>());
        let mut v: serde_json::Value = serde_json::from_slice(&r2.manifest).unwrap();
        v["zip"]["size"] = r2.zip.len().into();
        v["zip"]["sha256"] = crate::hex(&crate::sha256(&r2.zip)).into();
        r2.manifest = serde_json::to_vec(&v).unwrap();
        r2.sig = key.sign_file(&r2.manifest);
        assert_eq!(prepare(&inst, &r2.manifest, &r2.sig, &r2.zip, &keys, "0.1.1", &record).unwrap_err().code, "UPDATE_ZIP_INVALID");
        // The good one stages exactly the list and keeps the signed manifest beside it.
        let s = prepare(&inst, &rel.manifest, &rel.sig, &rel.zip, &keys, "0.1.1", &record).unwrap();
        assert_eq!(snapshot(&s.dir), sorted(rel.files.clone()));
        assert_eq!(std::fs::read(inst.staged_manifest()).unwrap(), rel.manifest);
        assert_eq!(live(&root), old_files(), "live files untouched");
        verify_tree(&s.dir, &s.manifest, true).unwrap();
        let ready = staged_ready(&inst, &keys, "0.1.1", &record).unwrap().unwrap();
        assert_eq!(ready.manifest_sha256, crate::sha256(&rel.manifest));
        // The compiled-in keys do not accept this throwaway-signed staging.
        assert_eq!(staged_ready(&inst, &crate::keys::trusted(), "0.1.1", &record).unwrap_err().code, "UPDATE_SIGNATURE_INVALID");
        // A planted or changed file in the staging folder is caught before a switch.
        tk::put(&s.dir, "app/planted.dll", "MZ");
        assert_eq!(verify_tree(&s.dir, &s.manifest, false).unwrap_err().code, "UPDATE_FILE_MISMATCH");
        tk::rmfile(&s.dir.join("app").join("planted.dll"));
        tk::overwrite(&s.dir.join("app").join("mbench.exe"), "MZ new runnex");
        assert!(verify_tree(&s.dir, &s.manifest, false).is_ok(), "same names");
        assert_eq!(verify_tree(&s.dir, &s.manifest, true).unwrap_err().code, "UPDATE_FILE_MISMATCH");
        // The seen sequence was recorded: an older signed manifest is now refused.
        let old = release(&key, 2, "0.1.3", default_files(b"MZ new helper"));
        assert_eq!(prepare(&inst, &old.manifest, &old.sig, &old.zip, &keys, "0.1.1", &record).unwrap_err().code, "UPDATE_ROLLBACK");
    }

    #[test]
    fn an_unwritable_install_folder_is_refused_plainly() {
        let t = tk::temp();
        let root = install(t.path());
        let record = tk::mkdir(t.path(), "la").join("mbench").join("update");
        let key = TestKey::generate();
        let rel = release(&key, 1, "0.1.2", default_files(b"MZ new helper"));
        let inst = Install::at(&root).unwrap();
        if !tk::deny_write(&root) {
            tk::skipped("an_unwritable_install_folder_is_refused_plainly: icacls /deny was refused on this PC");
            return;
        }
        let r = prepare(&inst, &rel.manifest, &rel.sig, &rel.zip, std::slice::from_ref(&key.public), "0.1.1", &record);
        tk::allow_write(&root);
        let e = r.unwrap_err();
        assert_eq!(e.code, "UPDATE_NOT_WRITABLE");
        assert!(e.text.contains("releases page"));
        assert_eq!(live(&root), old_files());
    }

    /// F2: UNC and `\\?\` roots are refused up front (the update is then
    /// offered as a manual download), because the switch helper refuses them.
    #[test]
    fn unc_and_verbatim_roots_are_refused() {
        let t = tk::temp();
        let root = install(t.path());
        assert!(Install::at(&root).is_ok());
        let s = root.to_string_lossy().into_owned();
        let drive = &s[..1];
        let rest = &s[2..];
        for bad in [format!(r"\\?\{s}"), format!(r"\\localhost\{drive}${rest}"), format!(r"\\.\{s}"), format!("//localhost/{drive}${}", rest.replace('\\', "/")), format!(r"{s}\..\MedusaBench"), r"MedusaBench".to_string(), format!(r"{drive}:MedusaBench")] {
            let p = Path::new(&bad);
            assert!(!plain_local_root(p), "{bad}");
            assert_eq!(Install::at(p).unwrap_err().code, "UPDATE_NOT_INSTALLED", "{bad}");
            assert!(Install::for_recovery(p).is_err(), "{bad}");
        }
        assert!(plain_local_root(&root));
    }

    #[test]
    fn install_shape_and_private_helper() {
        let t = tk::temp();
        assert_eq!(Install::at(t.path()).unwrap_err().code, "UPDATE_NOT_INSTALLED");
        assert_eq!(Install::for_recovery(t.path()).unwrap_err().code, "UPDATE_NOT_INSTALLED", "no journal: nothing to recover");
        let root = install(t.path());
        assert!(Install::of_helper(&root.join("app").join("mbench-fetch.exe")).is_ok());
        assert!(Install::of_launcher(&root.join("MedusaBench.exe")).is_ok());
        assert!(Install::of_launcher(&root.join("other.exe")).is_err());
        assert!(Install::of_helper(&root.join("mbench-fetch.exe")).is_err());
        let key = TestKey::generate();
        let record = tk::mkdir(t.path(), "la").join("mbench").join("update");
        let rel = release(&key, 1, "0.1.2", default_files(b"MZ new helper"));
        let inst = Install::at(&root).unwrap();
        let s = prepare(&inst, &rel.manifest, &rel.sig, &rel.zip, std::slice::from_ref(&key.public), "0.1.1", &record).unwrap();
        let (exe, sha) = private_helper(&s, &record).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"MZ new helper");
        assert_eq!(sha, crate::sha256(b"MZ new helper"));
        // The private folder carries the protected ACL (owner and SYSTEM only).
        let acl = mbench_detect::out::read_dir_acl(exe.parent().unwrap()).expect("acl");
        assert!(acl.dacl_protected && acl.allow_sids.len() == 2 && acl.inherited_aces == 0, "{acl:?}");
        // A changed staged helper is refused before it is copied.
        tk::overwrite(&s.dir.join("app").join("mbench-fetch.exe"), "MZ evil");
        assert_eq!(private_helper(&s, &record).unwrap_err().code, "UPDATE_FILE_MISMATCH");
        assert!(drop_private_helper(&record));
    }
}
