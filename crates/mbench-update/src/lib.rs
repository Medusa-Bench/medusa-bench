// SPDX-License-Identifier: GPL-3.0-or-later
//! Self-update of a Medusa Bench release folder.
//!
//! Chain of trust, in order:
//!
//! 1. [`sig`]: `update.json` is verified over its exact bytes against one of
//!    the two compiled-in ECDSA P-256 public keys ([`keys`]) with Windows'
//!    own `bcrypt.dll` BEFORE it is parsed.
//! 2. [`manifest`]: the strict parser (closed fields, the zip URL allow-list,
//!    the signed list of every release file with size and SHA-256).
//! 3. [`state`]: anti-rollback (`sequence` must grow; the version must be
//!    newer than the running build).
//! 4. [`zipread`] + [`stage`]: the downloaded zip must match the signed size
//!    and SHA-256; every entry is checked against the signed file list before
//!    anything is written, and the files are extracted into a new staging
//!    folder inside the install folder (`.update\staged`), never over live
//!    files.
//! 5. [`switch`]: the journaled switch, done by the helper after the launcher
//!    and every program of the install has exited: the old `app\`,
//!    `MedusaBench.exe` and `README.txt` are moved aside, the new ones moved
//!    in, the journal removed last; an interrupted switch is completed or
//!    rolled back on the next start. One previous version is kept.
//! 6. [`launch`]: the helper and the new launcher are started by full path
//!    from a handle that denies writers, after their SHA-256 was re-checked.
//!
//! Nothing here touches the network (`mbench-fetch` downloads the bytes),
//! nothing elevates, and nothing outside the install folder's own
//! `MedusaBench.exe`, `README.txt`, `app\` and `.update\` is ever changed
//! (user data in `%LOCALAPPDATA%\mbench` and the game copy are never touched,
//! apart from this module's own `update\` record there).

pub mod keys;
pub mod launch;
pub mod manifest;
pub mod procs;
pub mod sig;
pub mod stage;
pub mod state;
pub mod switch;
pub mod version;
pub mod write;
pub mod zipread;

/// The host that serves the signed manifest (and nothing else of an update).
pub const MANIFEST_HOST: &str = "medusabench.com";
/// The signed manifest's path on [`MANIFEST_HOST`].
pub const MANIFEST_PATH: &str = "/downloads/update.json";
/// The detached signature's path on [`MANIFEST_HOST`].
pub const SIGNATURE_PATH: &str = "/downloads/update.json.sig";
/// Largest accepted signed manifest (the file list makes it bigger than
/// `latest.json`).
pub const MANIFEST_MAX: u64 = 1024 * 1024;
/// Largest accepted signature file (base64 of 64 bytes plus a line end).
pub const SIGNATURE_MAX: u64 = 512;
/// Largest accepted release zip.
pub const ZIP_MAX: u64 = 256 * 1024 * 1024;
/// Releases path of the one GitHub repository allowed to host release zips
/// (exact case).
pub const RELEASES_PATH: &str = "/Medusa-Bench/medusa-bench/releases";
/// The release page offered for a manual update.
pub const RELEASES_PAGE: &str = "https://github.com/Medusa-Bench/medusa-bench/releases";

/// The launcher's file name in a release folder.
pub const LAUNCHER_NAME: &str = "MedusaBench.exe";
/// The program folder's name in a release folder.
pub const APP_DIR: &str = "app";
/// The readme beside the launcher.
pub const README_NAME: &str = "README.txt";
/// The helper (and the only network program) inside `app\`.
pub const HELPER_REL: &str = "app/mbench-fetch.exe";
/// The runner inside `app\`.
pub const RUNNER_REL: &str = "app/mbench.exe";
/// The update's own folder inside the install folder.
pub const UPDATE_DIR: &str = ".update";

/// One refusal: a stable code and a plain sentence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub code: &'static str,
    pub text: String,
}

impl Refusal {
    pub fn new(code: &'static str, text: impl Into<String>) -> Refusal {
        Refusal { code, text: text.into() }
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "REFUSED {}: {}", self.code, self.text)
    }
}

pub(crate) fn refuse<T>(code: &'static str, text: &str) -> Result<T, Refusal> {
    Err(Refusal::new(code, text))
}

/// Lower-case hex of `b`.
pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// SHA-256 of `b`.
pub fn sha256(b: &[u8]) -> [u8; 32] {
    use sha2::Digest;
    sha2::Sha256::digest(b).into()
}

/// Exactly 64 lower-case hex digits to 32 bytes.
pub fn parse_hex32(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 || !s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = u8::from_str_radix(s.get(2 * i..2 * i + 2)?, 16).ok()?;
    }
    Some(out)
}
