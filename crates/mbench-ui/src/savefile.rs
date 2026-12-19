// SPDX-License-Identifier: GPL-3.0-or-later
//! 0.1.2: where the files a user asks for go (Save share file, Save picture).
//! Every such save opens the normal Windows "Save as" dialog (`IFileSaveDialog`)
//! owned by the launcher window, so the user picks the folder. It starts in the
//! last folder the user chose (kept in the launcher's own state folder), else in
//! Downloads, with a readable default name such as
//! `MedusaBench-2026-12-19-1431-Standard.lbshare`. The run folders under
//! `%LOCALAPPDATA%\mbench\runs` stay as they are (the upload helper reads the
//! share file there); a save writes a copy. Call [`ask_save_path`] from a worker
//! thread (the dialog is modal for its owner, not for the launcher's message loop).

use std::path::{Path, PathBuf};

/// The launcher state file holding the last folder chosen in the "Save as" dialog.
pub const LAST_DIR_FILE: &str = "save-folder.txt";

/// The readable default file name: `MedusaBench-<yyyy-mm-dd>-<hhmm>-<test>[-<part>].<ext>`.
/// `when` is the results page's `yyyy-mm-dd hh:mm` (anything else leaves the time
/// out); `test` and `part` keep ASCII letters and digits only (no user name and no
/// path part can get in).
pub fn default_name(when: &str, test: &str, part: Option<&str>, ext: &str) -> String {
    let mut name = String::from("MedusaBench");
    let b = when.as_bytes();
    let digits = |r: std::ops::Range<usize>| b.get(r.clone()).is_some_and(|s| s.iter().all(u8::is_ascii_digit));
    if digits(0..4) && b.get(4) == Some(&b'-') && digits(5..7) && b.get(7) == Some(&b'-') && digits(8..10) {
        name.push('-');
        name.push_str(&when[..10]);
        if b.get(10) == Some(&b' ') && digits(11..13) && b.get(13) == Some(&b':') && digits(14..16) {
            name.push('-');
            name.push_str(&when[11..13]);
            name.push_str(&when[14..16]);
        }
    }
    for word in [Some(test), part].into_iter().flatten() {
        let w = clean_word(word);
        if !w.is_empty() && !name.ends_with(&format!("-{w}")) {
            name.push('-');
            name.push_str(&w);
        }
    }
    format!("{name}.{ext}")
}

/// Letters and digits kept, every other run of characters one `-`, at most 40 characters.
fn clean_word(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.truncate(40);
    out.trim_end_matches('-').to_string()
}

/// `name` when no file of that name is in `dir`, else `name` with `-2`, `-3`, ...
/// before the extension (the first free one).
pub fn unused_name(dir: &Path, name: &str) -> String {
    if !dir.join(name).exists() {
        return name.to_string();
    }
    let (stem, ext) = name.rsplit_once('.').map_or((name, String::new()), |(s, e)| (s, format!(".{e}")));
    (2..1000).map(|i| format!("{stem}-{i}{ext}")).find(|n| !dir.join(n).exists()).unwrap_or_else(|| name.to_string())
}

/// The user's Downloads folder (the Windows known folder), when it exists.
pub fn downloads_dir() -> Option<PathBuf> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_Downloads, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
    // SAFETY: the returned string is read once and freed once.
    let p = unsafe {
        let w = SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None).ok()?;
        let s = w.to_string().ok();
        CoTaskMemFree(Some(w.0 as *const core::ffi::c_void));
        s?
    };
    Some(PathBuf::from(p)).filter(|d| d.is_dir())
}

/// The last folder chosen in the dialog (from `state`), when it still exists.
pub fn last_dir(state: &Path) -> Option<PathBuf> {
    let b = mbench_detect::fsread::read_capped(&state.join(LAST_DIR_FILE), 4096).ok()?;
    let s = String::from_utf8(b).ok()?;
    let p = PathBuf::from(s.trim());
    (p.is_absolute() && p.is_dir()).then_some(p)
}

/// Remember the folder of a saved file for the next dialog (best effort).
pub fn remember_dir(state: &Path, file: &Path) {
    if let Some(d) = file.parent().and_then(Path::to_str) {
        let _ = mbench_detect::out::put_state_file(state, LAST_DIR_FILE, format!("{d}\n").as_bytes());
    }
}

/// Where the dialog opens: the last folder chosen, else Downloads.
pub fn start_dir(state: Option<&Path>) -> Option<PathBuf> {
    state.and_then(last_dir).or_else(downloads_dir)
}

/// 0.1.3: the dialog's "Save as type" entry (name, pattern) for a save of
/// `ext`: only the kind being saved, so the dialog lists and adds that kind's
/// extension (the user can still type another one in the name). `None` for an
/// extension the launcher never saves.
pub fn file_type(ext: &str) -> Option<(&'static str, &'static str)> {
    match ext {
        "png" => Some(("PNG picture (*.png)", "*.png")),
        e if e == mbench_score::share::EXT => Some(("Medusa Bench share file (*.lbshare)", "*.lbshare")),
        _ => None,
    }
}

/// Ask where to save with the Windows "Save as" dialog owned by `owner` (the
/// launcher's window), starting in `start` with the file name `name` (made
/// unique there). `None` when the user cancels or no dialog is available.
pub fn ask_save_path(owner: isize, start: Option<&Path>, name: &str, ext: &str) -> Option<PathBuf> {
    use windows::core::HSTRING;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{FileSaveDialog, IFileSaveDialog, IShellItem, SHCreateItemFromParsingName, FOS_FORCEFILESYSTEM, FOS_NOREADONLYRETURN, FOS_OVERWRITEPROMPT, FOS_PATHMUSTEXIST, SIGDN_FILESYSPATH};
    let name = start.map_or_else(|| name.to_string(), |d| unused_name(d, name));
    // SAFETY: COM is initialised on this thread for the whole call and released at the end;
    // every pointer handed to COM is a live local; the returned string is freed once.
    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let r = (|| {
            let dlg: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
            let opts = dlg.GetOptions().ok()?;
            dlg.SetOptions(opts | FOS_FORCEFILESYSTEM | FOS_OVERWRITEPROMPT | FOS_PATHMUSTEXIST | FOS_NOREADONLYRETURN).ok()?;
            if let Some(d) = start {
                if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(d.as_os_str()), None) {
                    let _ = dlg.SetFolder(&item);
                }
            }
            // 0.1.3: "Save as type" was empty; it now names the kind being saved.
            let kind = file_type(ext).map(|(n, p)| (HSTRING::from(n), HSTRING::from(p)));
            if let Some((n, p)) = &kind {
                let _ = dlg.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: windows::core::PCWSTR(n.as_ptr()), pszSpec: windows::core::PCWSTR(p.as_ptr()) }]);
                let _ = dlg.SetFileTypeIndex(1);
            }
            let _ = dlg.SetFileName(&HSTRING::from(name.as_str()));
            let _ = dlg.SetDefaultExtension(&HSTRING::from(ext));
            dlg.Show(Some(HWND(owner as *mut core::ffi::c_void))).ok()?;
            let item = dlg.GetResult().ok()?;
            let path = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let s = path.to_string().ok();
            CoTaskMemFree(Some(path.0 as *const core::ffi::c_void));
            s.filter(|s| !s.is_empty()).map(PathBuf::from)
        })();
        if init {
            CoUninitialize();
        }
        r
    }
}

/// Write `bytes` to the path the user chose (through the one output module:
/// a side file first, then renamed over the final name; the dialog already
/// asked before replacing a file), so a failure never leaves half a file.
pub fn write_chosen(path: &Path, bytes: &[u8]) -> Result<(), mbench_detect::out::OutErr> {
    mbench_detect::out::put_user_file(path, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_names_are_readable_and_hold_no_path_or_user_part() {
        assert_eq!(default_name("2026-12-19 14:31", "Standard", None, "lbshare"), "MedusaBench-2026-12-19-1431-Standard.lbshare");
        assert_eq!(default_name("2026-12-19 14:31", "Standard", Some("Drive"), "png"), "MedusaBench-2026-12-19-1431-Standard-Drive.png");
        assert_eq!(default_name("2026-12-19 14:31", "City skyline", Some("City skyline"), "png"), "MedusaBench-2026-12-19-1431-City-skyline.png", "a part named like the test is not repeated");
        assert_eq!(default_name("2026-12-19", "Night", None, "png"), "MedusaBench-2026-12-19-Night.png");
        assert_eq!(default_name("yesterday", r"C:\Users\someone\x", None, "png"), "MedusaBench-C-Users-someone-x.png", "no path separators survive");
        assert_eq!(default_name("", "", None, "lbshare"), "MedusaBench.lbshare");
        let n = default_name("2026-12-19 14:31", "a/b\\c:d*e?f\"g<h>i|j", None, "png");
        assert!(!n.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|']), "{n}");
    }

    /// 0.1.3 fault: the Save-as dialog's "Save as type" box was empty.
    #[test]
    fn the_save_dialog_names_the_file_type_being_saved() {
        assert_eq!(file_type(mbench_score::share::EXT), Some(("Medusa Bench share file (*.lbshare)", "*.lbshare")));
        assert_eq!(file_type("png"), Some(("PNG picture (*.png)", "*.png")));
        assert_eq!(file_type("exe"), None);
        let src = include_str!("savefile.rs");
        assert!(src.contains("dlg.SetFileTypes(") && src.contains("dlg.SetDefaultExtension("));
    }

    #[test]
    fn unused_names_count_up_and_never_reuse_a_file() {
        let t = mbench_testkit::temp();
        let d = t.path();
        assert_eq!(unused_name(d, "MedusaBench-x.png"), "MedusaBench-x.png");
        mbench_testkit::put(d, "MedusaBench-x.png", b"1");
        assert_eq!(unused_name(d, "MedusaBench-x.png"), "MedusaBench-x-2.png");
        mbench_testkit::put(d, "MedusaBench-x-2.png", b"2");
        assert_eq!(unused_name(d, "MedusaBench-x.png"), "MedusaBench-x-3.png");
    }

    #[test]
    fn last_folder_round_trips_and_a_missing_folder_is_ignored() {
        let t = mbench_testkit::temp();
        let state = t.path().join("state");
        let out = mbench_testkit::mkdir(t.path(), "picked");
        assert_eq!(last_dir(&state), None);
        remember_dir(&state, &out.join("MedusaBench-x.png"));
        assert_eq!(last_dir(&state), Some(out.clone()));
        assert_eq!(start_dir(Some(&state)), Some(out.clone()));
        remember_dir(&state, &t.path().join("gone").join("MedusaBench-x.png"));
        assert_eq!(last_dir(&state), None, "a folder that is not there falls back to Downloads");
    }

    #[test]
    fn a_chosen_file_is_written_whole_and_may_replace_one_the_dialog_asked_about() {
        let t = mbench_testkit::temp();
        let f = t.path().join("MedusaBench x.lbshare");
        write_chosen(&f, b"one").unwrap();
        write_chosen(&f, b"two").unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"two");
        assert!(!t.path().join("MedusaBench x.lbshare.mbench-part").exists());
        assert!(write_chosen(&t.path().join("missing").join("x.png"), b"x").is_err());
    }
}
