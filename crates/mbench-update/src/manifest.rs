// SPDX-License-Identifier: GPL-3.0-or-later
//! The signed update manifest (`mbench-signed-update/1`), parsed only after
//! its signature passed ([`verify_and_parse`]).
//!
//! ```json
//! {
//!   "schema": "mbench-signed-update/1",
//!   "sequence": 3,
//!   "version": "0.1.2",
//!   "build_tag": "v0.1.2",
//!   "published_at": "2026-12-20T12:00:00Z",
//!   "summary": "Short plain text (optional)",
//!   "notes_url": "https://github.com/Medusa-Bench/medusa-bench/releases/tag/v0.1.2",
//!   "zip": {"url": "https://github.com/Medusa-Bench/medusa-bench/releases/download/v0.1.2/MedusaBench-0.1.2-windows.zip",
//!           "size": 41234567, "sha256": "<64 hex>"},
//!   "root": "MedusaBench",
//!   "files": [{"path": "MedusaBench.exe", "size": 123, "sha256": "<64 hex>"}, ...]
//! }
//! ```
//!
//! `files` lists every file inside the zip's `MedusaBench/` folder (forward
//! slashes, relative), nothing else may be extracted, and the top level may
//! only hold `MedusaBench.exe`, `README.txt` and `app/`.

use crate::keys::PublicKey;
use crate::{refuse, Refusal};

pub const SCHEMA: &str = "mbench-signed-update/1";
/// The one top folder inside the release zip.
pub const ROOT: &str = "MedusaBench";
/// Most files a release may list.
pub const FILES_MAX: usize = 5000;
/// Largest single file.
pub const FILE_MAX: u64 = 256 * 1024 * 1024;
/// Largest total of all files.
pub const TOTAL_MAX: u64 = 1024 * 1024 * 1024;
/// Longest relative path (bytes) and path component.
pub const PATH_MAX: usize = 200;
pub const COMPONENT_MAX: usize = 100;
/// Deepest folder nesting.
pub const DEPTH_MAX: usize = 12;
/// The only names allowed at the top of a release (files, files, folder).
pub const TOP_LEVEL: [&str; 3] = [crate::LAUNCHER_NAME, crate::README_NAME, crate::APP_DIR];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub path: String,
    pub size: u64,
    pub sha256: [u8; 32],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZipRef {
    pub url: String,
    pub size: u64,
    pub sha256: [u8; 32],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub sequence: u64,
    pub version: String,
    pub build_tag: String,
    pub published_at: String,
    pub summary: Option<String>,
    pub notes_url: Option<String>,
    pub zip: ZipRef,
    pub files: Vec<FileEntry>,
}

impl Manifest {
    /// The entry for `rel` (exact, case-insensitive: Windows names).
    pub fn file(&self, rel: &str) -> Option<&FileEntry> {
        self.files.iter().find(|f| f.path.eq_ignore_ascii_case(rel))
    }

    /// The top-level names this release holds, in switch order (`app` first,
    /// the launcher last so the window without a launcher is the shortest).
    pub fn top_items(&self) -> Vec<&'static str> {
        [crate::APP_DIR, crate::README_NAME, crate::LAUNCHER_NAME].into_iter().filter(|t| self.files.iter().any(|f| top_of(&f.path).eq_ignore_ascii_case(t))).collect()
    }
}

fn invalid<T>(what: &str) -> Result<T, Refusal> {
    Err(Refusal::new("UPDATE_MANIFEST_INVALID", format!("The update information is not valid ({what}).")))
}

fn printable(s: &str) -> bool {
    s.bytes().all(|b| (0x20..=0x7e).contains(&b))
}

/// Windows reserved device names (with or without an extension).
fn reserved_stem(c: &str) -> bool {
    let stem = c.split('.').next().unwrap_or("").to_ascii_uppercase();
    let stem = stem.trim_end_matches(' ');
    matches!(stem, "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$")
        || ((stem.starts_with("COM") || stem.starts_with("LPT")) && stem.len() == 4 && stem.as_bytes()[3].is_ascii_digit())
}

/// One relative release path: forward slashes, printable ASCII without
/// `\ : * ? " < > |`, no empty / `.` / `..` component, no leading or trailing
/// space and no trailing dot in a component, no device name, bounded length
/// and depth, and a first component from [`TOP_LEVEL`] (`MedusaBench.exe` and
/// `README.txt` only as files directly at the top).
pub fn valid_rel_path(p: &str) -> bool {
    if p.is_empty() || p.len() > PATH_MAX || !printable(p) || p.starts_with('/') || p.ends_with('/') {
        return false;
    }
    if p.bytes().any(|b| matches!(b, b'\\' | b':' | b'*' | b'?' | b'"' | b'<' | b'>' | b'|')) {
        return false;
    }
    let comps: Vec<&str> = p.split('/').collect();
    if comps.len() > DEPTH_MAX {
        return false;
    }
    for c in &comps {
        if c.is_empty() || c.len() > COMPONENT_MAX || *c == "." || *c == ".." || c.starts_with(' ') || c.ends_with(' ') || c.ends_with('.') || reserved_stem(c) {
            return false;
        }
    }
    let top = comps[0];
    if top.eq_ignore_ascii_case(crate::APP_DIR) {
        // `app` is a folder: something must be inside it, and the exact case is required.
        top == crate::APP_DIR && comps.len() >= 2
    } else {
        (top == crate::LAUNCHER_NAME || top == crate::README_NAME) && comps.len() == 1
    }
}

/// The first component of a relative path.
pub fn top_of(p: &str) -> &str {
    p.split('/').next().unwrap_or("")
}

fn plain_zip_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 128 && name.ends_with(".zip") && !name.starts_with('.') && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

/// A plain `https://host/path` (no userinfo, port, query, fragment, spaces,
/// backslashes, control characters or dot segments).
pub fn split_https(url: &str) -> Option<(&str, &str)> {
    if url.is_empty() || url.len() > 512 || !printable(url) || url.contains('?') || url.contains('#') {
        return None;
    }
    let rest = url.strip_prefix("https://")?;
    let i = rest.find('/')?;
    let (host, path) = (&rest[..i], &rest[i..]);
    if host.is_empty() || !host.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-') {
        return None;
    }
    if path.contains(' ') || path.contains('\\') || path.contains("//") || path.split('/').any(|s| s == "." || s == "..") {
        return None;
    }
    Some((host, path))
}

/// Requirement 3: the only zip URL accepted is the GitHub release asset of
/// the pinned repository for exactly this build tag. The website is never a
/// zip host.
pub fn valid_zip_url(url: &str, build_tag: &str) -> bool {
    let Some((host, path)) = split_https(url) else { return false };
    if host != "github.com" {
        return false;
    }
    let prefix = format!("{}/download/{build_tag}/", crate::RELEASES_PATH);
    path.strip_prefix(&prefix).is_some_and(plain_zip_name)
}

/// Release notes: the pinned repository's releases pages or the site's downloads page.
pub fn valid_notes_url(url: &str) -> bool {
    let Some((host, path)) = split_https(url) else { return false };
    match host {
        "github.com" => path.strip_prefix(crate::RELEASES_PATH).is_some_and(|r| r.is_empty() || r.starts_with('/')),
        "medusabench.com" => path == "/downloads" || path.starts_with("/downloads/"),
        _ => false,
    }
}

fn valid_published_at(s: &str) -> bool {
    let b = s.as_bytes();
    let d = |r: std::ops::Range<usize>| b.get(r).is_some_and(|x| x.iter().all(u8::is_ascii_digit));
    b.len() == 20 && d(0..4) && b[4] == b'-' && d(5..7) && b[7] == b'-' && d(8..10) && b[10] == b'T' && d(11..13) && b[13] == b':' && d(14..16) && b[16] == b':' && d(17..19) && b[19] == b'Z'
}

fn hash_field(o: &serde_json::Map<String, serde_json::Value>) -> Option<[u8; 32]> {
    o.get("sha256").and_then(|v| v.as_str()).and_then(crate::parse_hex32)
}

/// Parse a manifest whose signature already passed. Strict: closed fields,
/// printable ASCII, bounded sizes, the zip URL allow-list, the file list rules.
pub fn parse(bytes: &[u8]) -> Result<Manifest, Refusal> {
    if bytes.len() as u64 > crate::MANIFEST_MAX {
        return invalid("too large");
    }
    let Ok(text) = std::str::from_utf8(bytes) else { return invalid("not text") };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else { return invalid("not JSON") };
    let Some(obj) = value.as_object() else { return invalid("not an object") };
    const KEYS: &[&str] = &["schema", "sequence", "version", "build_tag", "published_at", "summary", "notes_url", "zip", "root", "files"];
    if obj.keys().any(|k| !KEYS.contains(&k.as_str())) {
        return invalid("unknown field");
    }
    if obj.get("schema").and_then(|v| v.as_str()) != Some(SCHEMA) {
        return invalid("unsupported schema");
    }
    let Some(sequence) = obj.get("sequence").and_then(|v| v.as_u64()).filter(|n| (1..=(1u64 << 53)).contains(n)) else { return invalid("sequence") };
    let Some(version) = obj.get("version").and_then(|v| v.as_str()).filter(|s| crate::version::parse(s).is_some()).map(str::to_string) else { return invalid("version") };
    let Some(build_tag) = obj.get("build_tag").and_then(|v| v.as_str()).filter(|s| s.len() <= 64 && crate::version::parse_tag(s).is_some()).map(str::to_string) else { return invalid("build_tag") };
    let want = format!("v{version}");
    if !(build_tag == want || build_tag.strip_prefix(&want).is_some_and(|r| r.starts_with('-'))) {
        return invalid("build_tag and version disagree");
    }
    let Some(published_at) = obj.get("published_at").and_then(|v| v.as_str()).filter(|s| valid_published_at(s)).map(str::to_string) else { return invalid("published_at") };
    let summary = match obj.get("summary") {
        None | Some(serde_json::Value::Null) => None,
        Some(v) => match v.as_str() {
            Some(s) if s.len() <= 300 && printable(s) => Some(s.to_string()),
            _ => return invalid("summary"),
        },
    };
    let notes_url = match obj.get("notes_url") {
        None | Some(serde_json::Value::Null) => None,
        Some(v) => match v.as_str() {
            Some(s) if valid_notes_url(s) => Some(s.to_string()),
            _ => return invalid("notes_url"),
        },
    };
    if obj.get("root").and_then(|v| v.as_str()) != Some(ROOT) {
        return invalid("root");
    }
    let Some(z) = obj.get("zip").and_then(|v| v.as_object()) else { return invalid("zip") };
    if z.len() != 3 || !["url", "size", "sha256"].iter().all(|k| z.contains_key(*k)) {
        return invalid("zip fields");
    }
    let Some(url) = z.get("url").and_then(|v| v.as_str()).filter(|u| valid_zip_url(u, &build_tag)).map(str::to_string) else { return invalid("zip url") };
    let Some(zsize) = z.get("size").and_then(|v| v.as_u64()).filter(|n| (1..=crate::ZIP_MAX).contains(n)) else { return invalid("zip size") };
    let Some(zsha) = hash_field(z) else { return invalid("zip sha256") };
    let Some(list) = obj.get("files").and_then(|v| v.as_array()) else { return invalid("files") };
    if list.is_empty() || list.len() > FILES_MAX {
        return invalid("file count");
    }
    let mut files = Vec::with_capacity(list.len());
    let mut seen = std::collections::HashSet::new();
    let mut total = 0u64;
    for f in list {
        let Some(o) = f.as_object() else { return invalid("file entry") };
        if o.len() != 3 || !["path", "size", "sha256"].iter().all(|k| o.contains_key(*k)) {
            return invalid("file entry fields");
        }
        let Some(path) = o.get("path").and_then(|v| v.as_str()).filter(|p| valid_rel_path(p)).map(str::to_string) else { return invalid("file path") };
        let Some(size) = o.get("size").and_then(|v| v.as_u64()).filter(|n| *n <= FILE_MAX) else { return invalid("file size") };
        let Some(sha256) = hash_field(o) else { return invalid("file sha256") };
        if !seen.insert(path.to_ascii_lowercase()) {
            return invalid("a file is listed twice");
        }
        total = total.saturating_add(size);
        files.push(FileEntry { path, size, sha256 });
    }
    if total > TOTAL_MAX {
        return invalid("files too large");
    }
    // A listed file must not also be a folder of another listed file.
    for f in &files {
        let pre = format!("{}/", f.path.to_ascii_lowercase());
        if seen.iter().any(|s| s.starts_with(&pre)) {
            return invalid("a file is also a folder");
        }
    }
    let m = Manifest { sequence, version, build_tag, published_at, summary, notes_url, zip: ZipRef { url, size: zsize, sha256: zsha }, files };
    for need in [crate::LAUNCHER_NAME, crate::HELPER_REL, crate::RUNNER_REL] {
        if m.file(need).is_none_or(|f| f.path != need) {
            return invalid("a required program is missing");
        }
    }
    Ok(m)
}

/// Requirement 1: verify the detached signature over the exact bytes first,
/// then parse. Returns the manifest and the id of the key that signed it.
pub fn verify_and_parse(bytes: &[u8], sig_file: &[u8], keys: &[PublicKey]) -> Result<(Manifest, String), Refusal> {
    if bytes.len() as u64 > crate::MANIFEST_MAX {
        return refuse("UPDATE_MANIFEST_INVALID", "The update information is larger than allowed.");
    }
    let key_id = crate::sig::verify_manifest(bytes, sig_file, keys)?;
    Ok((parse(bytes)?, key_id))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn sample_json(sequence: u64, version: &str) -> serde_json::Value {
        let h = "ab".repeat(32);
        serde_json::json!({
            "schema": SCHEMA,
            "sequence": sequence,
            "version": version,
            "build_tag": format!("v{version}"),
            "published_at": "2026-12-20T12:00:00Z",
            "summary": "Fixes",
            "notes_url": format!("https://github.com/Medusa-Bench/medusa-bench/releases/tag/v{version}"),
            "zip": {"url": format!("https://github.com/Medusa-Bench/medusa-bench/releases/download/v{version}/MedusaBench-{version}-windows.zip"), "size": 10, "sha256": h},
            "root": "MedusaBench",
            "files": [
                {"path": "MedusaBench.exe", "size": 1, "sha256": h},
                {"path": "README.txt", "size": 1, "sha256": h},
                {"path": "app/mbench.exe", "size": 1, "sha256": h},
                {"path": "app/mbench-fetch.exe", "size": 1, "sha256": h},
                {"path": "app/packs/a.toml", "size": 1, "sha256": h}
            ]
        })
    }

    fn parse_v(v: &serde_json::Value) -> Result<Manifest, Refusal> {
        parse(serde_json::to_string(v).unwrap().as_bytes())
    }

    #[test]
    fn sample_parses_and_lists_top_items_in_switch_order() {
        let m = parse_v(&sample_json(3, "0.1.2")).unwrap();
        assert_eq!((m.sequence, m.version.as_str(), m.files.len()), (3, "0.1.2", 5));
        assert_eq!(m.top_items(), ["app", "README.txt", "MedusaBench.exe"]);
        assert!(m.file("APP/MBENCH.EXE").is_some());
    }

    #[test]
    fn manifest_rejects_bad_fields() {
        let base = sample_json(3, "0.1.2");
        type Mutate = Box<dyn Fn(&mut serde_json::Value)>;
        let cases: Vec<(&str, Mutate)> = vec![
            ("unknown field", Box::new(|v| v["extra"] = 1.into())),
            ("schema", Box::new(|v| v["schema"] = "mbench-update/1".into())),
            ("sequence 0", Box::new(|v| v["sequence"] = 0.into())),
            ("sequence text", Box::new(|v| v["sequence"] = "3".into())),
            ("sequence negative", Box::new(|v| v["sequence"] = (-1).into())),
            ("version", Box::new(|v| v["version"] = "0.1".into())),
            ("tag mismatch", Box::new(|v| v["build_tag"] = "v0.1.3".into())),
            ("published_at", Box::new(|v| v["published_at"] = "yesterday".into())),
            ("notes on other host", Box::new(|v| v["notes_url"] = "https://example.com/x".into())),
            ("root", Box::new(|v| v["root"] = "Other".into())),
            ("zip on the site", Box::new(|v| v["zip"]["url"] = "https://medusabench.com/downloads/MedusaBench-0.1.2-windows.zip".into())),
            ("zip other repo", Box::new(|v| v["zip"]["url"] = "https://github.com/someone/medusa-bench/releases/download/v0.1.2/x.zip".into())),
            ("zip other tag", Box::new(|v| v["zip"]["url"] = "https://github.com/Medusa-Bench/medusa-bench/releases/download/v0.1.1/x.zip".into())),
            ("zip http", Box::new(|v| v["zip"]["url"] = "http://github.com/Medusa-Bench/medusa-bench/releases/download/v0.1.2/x.zip".into())),
            ("zip size 0", Box::new(|v| v["zip"]["size"] = 0.into())),
            ("zip too big", Box::new(|v| v["zip"]["size"] = (crate::ZIP_MAX + 1).into())),
            ("zip sha upper", Box::new(|v| v["zip"]["sha256"] = "AB".repeat(32).into())),
            ("zip extra", Box::new(|v| v["zip"]["x"] = 1.into())),
            ("files empty", Box::new(|v| v["files"] = serde_json::json!([]))),
            ("file traversal", Box::new(|v| v["files"][4]["path"] = "app/../x".into())),
            ("file absolute", Box::new(|v| v["files"][4]["path"] = "/app/x".into())),
            ("file drive", Box::new(|v| v["files"][4]["path"] = "C:/x".into())),
            ("file ads", Box::new(|v| v["files"][4]["path"] = "app/x.txt:evil".into())),
            ("file backslash", Box::new(|v| v["files"][4]["path"] = "app\\x".into())),
            ("file device", Box::new(|v| v["files"][4]["path"] = "app/NUL.txt".into())),
            ("file other top", Box::new(|v| v["files"][4]["path"] = "other/x".into())),
            ("file app case", Box::new(|v| v["files"][4]["path"] = "App/x".into())),
            ("file trailing dot", Box::new(|v| v["files"][4]["path"] = "app/x.".into())),
            ("file dup case", Box::new(|v| v["files"][4]["path"] = "app/MBENCH.exe".into())),
            ("file size", Box::new(|v| v["files"][4]["size"] = (FILE_MAX + 1).into())),
            ("file also folder", Box::new(|v| v["files"][4]["path"] = "app/mbench.exe/x".into())),
            ("no helper", Box::new(|v| v["files"][3]["path"] = "app/other.exe".into())),
            ("file extra field", Box::new(|v| v["files"][4]["mode"] = 1.into())),
        ];
        for (name, f) in cases {
            let mut v = base.clone();
            f(&mut v);
            let e = parse_v(&v).expect_err(name);
            assert_eq!(e.code, "UPDATE_MANIFEST_INVALID", "{name}");
        }
        assert!(parse(b"not json").is_err());
        assert!(parse(&vec![b' '; crate::MANIFEST_MAX as usize + 1]).is_err());
    }

    #[test]
    fn rel_path_rules() {
        for ok in ["MedusaBench.exe", "README.txt", "app/mbench.exe", "app/packs/v01/scene a.toml", "app/licenses/LICENSE-MIT.txt"] {
            assert!(valid_rel_path(ok), "{ok}");
        }
        for bad in ["", "app", "app/", "/app/x", "app//x", "app/./x", "app/../x", "app/x/..", "C:/x", "app/x:y", "app\\x", "app/ x", "app/x ", "app/x.", "app/con", "app/COM1.txt", "app/lpt9", "app/CONOUT$", "x.exe", "README.txt/x", "MedusaBench.exe/x", "app/\u{e9}", "app/a*b", "app/a?b", "app/a|b", "app/a\"b", "app/a<b", "app/a>b", "app/\t"] {
            assert!(!valid_rel_path(bad), "{bad:?}");
        }
        assert!(!valid_rel_path(&format!("app/{}", "a/".repeat(DEPTH_MAX))));
        assert!(!valid_rel_path(&format!("app/{}", "a".repeat(COMPONENT_MAX + 1))));
    }

    #[test]
    fn zip_url_allow_list() {
        let ok = "https://github.com/Medusa-Bench/medusa-bench/releases/download/v0.1.2/MedusaBench-0.1.2-windows.zip";
        assert!(valid_zip_url(ok, "v0.1.2"));
        for bad in [
            "https://github.com/medusa-bench/medusa-bench/releases/download/v0.1.2/MedusaBench-0.1.2-windows.zip",
            "https://github.com/Medusa-Bench/medusa-bench/releases/download/v0.1.2/MedusaBench-0.1.2-windows.zip?x=1",
            "https://github.com/Medusa-Bench/medusa-bench/releases/download/v0.1.2/../v0.1.1/a.zip",
            "https://github.com:443/Medusa-Bench/medusa-bench/releases/download/v0.1.2/a.zip",
            "https://user@github.com/Medusa-Bench/medusa-bench/releases/download/v0.1.2/a.zip",
            "https://objects.githubusercontent.com/Medusa-Bench/medusa-bench/releases/download/v0.1.2/a.zip",
            "https://medusabench.com/Medusa-Bench/medusa-bench/releases/download/v0.1.2/a.zip",
            "https://github.com/Medusa-Bench/medusa-bench/releases/download/v0.1.2/a.exe",
            "https://github.com/Medusa-Bench/medusa-bench/releases/download/v0.1.2/sub/a.zip",
            "https://github.com/Medusa-Bench/medusa-bench/releases/download/v0.1.2/.a.zip",
            "http://github.com/Medusa-Bench/medusa-bench/releases/download/v0.1.2/a.zip",
            "https://github.com/Medusa-Bench/medusa-bench/releases/download/v0.1.2//a.zip",
            "https://GITHUB.com/Medusa-Bench/medusa-bench/releases/download/v0.1.2/a.zip",
        ] {
            assert!(!valid_zip_url(bad, "v0.1.2"), "{bad}");
        }
        assert!(!valid_zip_url(ok, "v0.1.3"));
    }
}
