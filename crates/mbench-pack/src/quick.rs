// SPDX-License-Identifier: GPL-3.0-or-later
//! Quick mode (`mbench pack run --quick`): a shortened copy of a pack, made before it is compiled.
//!
//! * a pack with more than [`KEEP_SCENES`] positions keeps the first [`KEEP_SCENES`] (for the
//!   flights pack: the unscored sanity spin and the first two flights); the other scenes are dropped;
//! * the window of a camera-flight or drive scene is halved (never below [`MIN_WINDOW_S`]); scenes
//!   with scripted events (combat, explosions) keep their window, since their event times lie inside it.
//!
//! The rewrite is text only, on `pack.toml`; the result goes through the normal compile, so every pack
//! rule still applies. The changed bytes change the pack sha256, and the run record carries the quick
//! flag, which is part of the comparability key.

use crate::error::{Code, PackErr};
use crate::fsio::PackFiles;

/// Positions kept by quick mode.
pub const KEEP_SCENES: usize = 3;
/// The shortest window quick mode produces.
pub const MIN_WINDOW_S: u32 = 10;

fn err<T>(detail: impl Into<String>) -> Result<T, PackErr> {
    Err(PackErr::new(Code::Schema, detail.into()))
}

/// The quick copy of `files` (unchanged when the pack is already short and has nothing to halve).
pub fn apply(files: &PackFiles) -> Result<PackFiles, PackErr> {
    let Some(bytes) = files.get("pack.toml") else { return err("quick: pack.toml is missing") };
    let Ok(text) = std::str::from_utf8(bytes) else { return err("quick: pack.toml is not UTF-8") };
    let text = text.replace("\r\n", "\n");
    // Split into the header and the [[scene]] blocks.
    let mut parts: Vec<String> = Vec::new();
    for line in text.split_inclusive('\n') {
        if line.starts_with("[[scene]]") || parts.is_empty() {
            parts.push(String::new());
        }
        if let Some(p) = parts.last_mut() {
            p.push_str(line);
        }
    }
    let header = parts.first().cloned().unwrap_or_default();
    // The order line (one line, `order = [..]`).
    let mut order: Vec<String> = Vec::new();
    let mut new_header = String::new();
    for line in header.split_inclusive('\n') {
        if line.starts_with("order") && line.contains('=') {
            order = line.split('"').skip(1).step_by(2).map(str::to_string).collect();
            if order.len() > KEEP_SCENES {
                order.truncate(KEEP_SCENES);
            }
            let ids: Vec<String> = order.iter().map(|x| format!("\"{x}\"")).collect();
            new_header.push_str(&format!("order = [{}]\n", ids.join(", ")));
        } else {
            new_header.push_str(line);
        }
    }
    if order.is_empty() {
        return err("quick: the pack has no order line");
    }
    let mut out = new_header;
    for block in parts.iter().skip(1) {
        let id = block.lines().find_map(|l| l.strip_prefix("id = \"")).and_then(|r| r.split('"').next()).unwrap_or("");
        if !order.iter().any(|o| o == id) {
            continue;
        }
        out.push_str(&halve_window(block));
    }
    let mut files = files.clone();
    files.files.insert("pack.toml".to_string(), out.into_bytes());
    Ok(files)
}

fn halve_window(block: &str) -> String {
    let flight_or_drive = block.contains("type = \"c2lite\"") || block.contains("vehicle = {");
    if !flight_or_drive || block.contains("events") && !block.contains("action = \"spawn-vehicle\"") {
        return block.to_string();
    }
    let mut out = String::new();
    for line in block.split_inclusive('\n') {
        if line.starts_with("timeline") {
            if let Some(i) = line.find("window_s = ") {
                let rest = &line[i + 11..];
                let n: String = rest.chars().take_while(char::is_ascii_digit).collect();
                if let Ok(w) = n.parse::<u32>() {
                    let q = (w / 2).max(MIN_WINDOW_S).min(w);
                    out.push_str(&format!("{}window_s = {q}{}", &line[..i], &rest[n.len()..]));
                    continue;
                }
            }
        }
        out.push_str(line);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pack(dir: &str) -> PackFiles {
        crate::fsio::load_dir(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("packs").join(dir).as_path()).unwrap()
    }

    fn compile(f: &PackFiles, probe: &str, spawn: bool) -> crate::pack::Compiled {
        let p = crate::pack::probe_step_from_cli(probe).unwrap();
        let sm = if spawn { crate::pack::SpawnMode::On } else { crate::pack::SpawnMode::Off };
        crate::pack::compile_modes(f, crate::manifest::builtin(), crate::vocab::builtin(), &crate::pack::ProbeMode::On { step: p }, crate::pack::FxMode::Off, sm).unwrap()
    }

    #[test]
    fn flights_keep_three_positions_with_shorter_windows() {
        let full = compile(&pack("v02"), "v01", false);
        let q = compile(&apply(&pack("v02")).unwrap(), "v01", false);
        assert_eq!(full.scenes.len(), 4);
        assert_eq!(q.scenes.len(), 3);
        assert_eq!(q.scenes.iter().map(|s| s.window_s).collect::<Vec<_>>(), vec![10, 25, 25]);
        assert_ne!(full.pack_sha256, q.pack_sha256);
        assert!(q.max_run_ms < full.max_run_ms);
    }

    #[test]
    fn drive_window_is_halved() {
        let q = compile(&apply(&pack("v02-drive")).unwrap(), "vs-drive", true);
        assert_eq!(q.scenes.iter().map(|s| s.window_s).collect::<Vec<_>>(), vec![30]);
    }

    #[test]
    fn combat_is_left_alone() {
        let f = pack("v02-combat");
        assert_eq!(apply(&f).unwrap().get("pack.toml"), f.get("pack.toml"));
    }
}
