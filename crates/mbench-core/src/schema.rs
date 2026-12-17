// SPDX-License-Identifier: GPL-3.0-or-later
//! Schema ids after the 2026-12 rename (R3): documents are written with the
//! `mbench-<name>/<n>` id; documents written before carry `lbench-<name>/<n>`
//! and stay readable. Readers compare with [`is`], never with `==`.
//!
//! Not covered (frozen, still `lbench-` in files and hashes): the scene-pack,
//! manifest, vocabulary, plan-layout, test-copy-pin, sweep-pin / marker /
//! journal, save-backup and ViceHook state ids. See `FORMAT.md`.

/// The id as written before the rename, for an `mbench-` id (`None` otherwise).
pub fn legacy(current: &str) -> Option<String> {
    current.strip_prefix("mbench-").map(|r| format!("lbench-{r}"))
}

/// Does the document's `found` id name the schema `current` (an `mbench-` id),
/// in the new or the old spelling?
pub fn is(found: &str, current: &str) -> bool {
    match current.strip_prefix("mbench-") {
        Some(rest) => found == current || found.strip_prefix("lbench-") == Some(rest),
        None => found == current,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_and_old_spelling_match_nothing_else_does() {
        assert!(is("mbench-score/2", "mbench-score/2") && is("lbench-score/2", "mbench-score/2"));
        assert!(!is("mbench-score/1", "mbench-score/2") && !is("lbench-score/1", "mbench-score/2"));
        assert!(!is("xlbench-score/2", "mbench-score/2") && !is("lbench-score/2 ", "mbench-score/2") && !is("", "mbench-score/2"));
        // A frozen (lbench-) id only matches itself.
        assert!(is("lbench-scenepack/1", "lbench-scenepack/1") && !is("mbench-scenepack/1", "lbench-scenepack/1"));
        assert_eq!(legacy("mbench-run/2").as_deref(), Some("lbench-run/2"));
        assert_eq!(legacy("lbench-run/2"), None);
    }
}
