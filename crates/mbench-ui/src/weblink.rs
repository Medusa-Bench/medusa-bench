// SPDX-License-Identifier: GPL-3.0-or-later
//! The project's web addresses, as compile-time constants, and one way to
//! open them in the default browser. Nothing here takes an address from a
//! caller, a file or the network. The browser is started from `spawn.rs`
//! (the only file allowed to start processes), through the shell's "open"
//! verb on a checked address; `tests/gates.rs` allows that one call there
//! and nowhere else.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Link {
    Upload,
    Site,
    Community,
    Repo,
    Releases,
}

/// The fixed address of `l`.
pub fn url(l: Link) -> &'static str {
    match l {
        Link::Upload => "https://medusabench.com/upload",
        Link::Site => "https://medusabench.com",
        Link::Community => "https://fluxer.gg/kppkPHaG",
        Link::Repo => "https://github.com/Medusa-Bench/medusa-bench",
        Link::Releases => "https://github.com/Medusa-Bench/medusa-bench/releases",
    }
}

/// The Ko-fi page. Empty until one is set up; while empty the launcher shows
/// no Ko-fi entry. Setting it is a one-line change here.
pub const KOFI: &str = "";

/// Opens `l` in the default browser. `false` when the shell refused.
pub fn open(l: Link) -> bool {
    shell_open(url(l))
}

/// Opens [`KOFI`]; `false` (and nothing opened) while it is empty.
pub fn open_kofi() -> bool {
    !KOFI.is_empty() && shell_open(KOFI)
}

fn shell_open(u: &'static str) -> bool {
    if cfg!(test) {
        // Tests never start a browser.
        return false;
    }
    crate::spawn::open_web(u)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOSTS: [&str; 3] = ["medusabench.com", "fluxer.gg", "github.com"];

    fn host(u: &str) -> &str {
        let rest = u.strip_prefix("https://").expect("https");
        rest.split('/').next().unwrap()
    }

    #[test]
    fn every_address_is_https_on_a_known_host() {
        for l in [Link::Upload, Link::Site, Link::Community, Link::Repo, Link::Releases] {
            let u = url(l);
            assert!(u.starts_with("https://"), "{u}");
            assert!(HOSTS.contains(&host(u)), "{u}");
            assert!(u.is_ascii() && !u.contains(['?', '#', '@', ' ', '\\']), "{u}");
        }
        if !KOFI.is_empty() {
            assert_eq!(host(KOFI), "ko-fi.com", "{KOFI}");
        }
        assert!(!open_kofi() || !KOFI.is_empty());
    }
}
