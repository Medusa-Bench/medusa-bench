// SPDX-License-Identifier: GPL-3.0-or-later
//! The `affects_blobs` rule: which env keys change the pipeline-cache identity.
//! Two rule versions, as data, selected by the package's BUILD.txt commit.

/// Which manifest rule a package is built with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    Rc1,
    Head,
}

impl Rule {
    pub fn name(self) -> &'static str {
        match self {
            Rule::Rc1 => "rc.1",
            Rule::Head => "head",
        }
    }
}

/// rc.1 (`cd23ba3`, `crates/larp-gpu/src/pipeline/manifest.rs:51-69, 541-546`):
/// the 15 `RUNTIME_ONLY` names.
pub const RC1_RUNTIME_ONLY: [&str; 15] = [
    "LARP_PRELOAD",
    "LARP_KEEP_GRAPHICS_PIPELINES",
    "LARP_KEEP_DRAWN_PIPELINES",
    "LARP_KEEP_WORLD_LOAD",
    "LARP_QUAD_PREWARM",
    "LARP_QUAD_VARIANT_WAIT",
    "LARP_PIPELINE_WAIT_MS",
    "LARP_PIPELINE_HOLD_PRIORITY",
    "LARP_PIPELINE_BLOBS_MEMORY_MB",
    "LARP_WORKER_STACK_MB",
    "LARP_LOG",
    "LARP_CARD_TIMES",
    "LARP_TRACY_FINE",
    "LARP_TRACY_WAIT",
    "LARP_WARM_MANIFEST",
];

/// Forgejo HEAD (`491a9eb2`, `manifest.rs:54-100, 590-593`): four more `RUNTIME_ONLY` names.
pub const HEAD_EXTRA_RUNTIME_ONLY: [&str; 4] = ["LARP_STALL_S", "LARP_STACKS", "LARP_STACKS_AT_KILL", "LARP_TITLE_WATCHDOG"];

/// Forgejo HEAD: the 11 `PLACES` names, exempt from the identity.
pub const HEAD_PLACES: [&str; 11] = [
    "LARP_DATA_DIR",
    "LARP_CACHE_DIR",
    "LARP_CAPTURE",
    "LARP_INPUT_SCRIPT",
    "LARP_CONTROLS_INI",
    "LARP_DLSS_PATH",
    "LARP_FSR_PATH",
    "LARP_DITTOSR_PATH",
    "LARP_STREAMLINE_DIR",
    "LARP_SDL_PATH",
    "LARP_MFG_UNLOCKER_DLL",
];

/// Commit prefixes with a cited rule. Only cited entries belong here.
/// - `cd23ba3`: rc.1, `manifest.rs@cd23ba3:51-69, 541-546`.
/// - `491a9eb2`: Forgejo HEAD, `manifest.rs@491a9eb2:54-100, 590-593`.
pub const COMMIT_TABLE: [(&str, Rule); 2] = [("cd23ba3", Rule::Rc1), ("491a9eb2", Rule::Head)];

/// The rule for a BUILD.txt commit, and whether it was assumed (unknown commit
/// gets the stricter rc.1 rule, so more identity changes are predicted).
pub fn rule_for_commit(commit: Option<&str>) -> (Rule, bool) {
    if let Some(c) = commit.map(str::to_ascii_lowercase) {
        for (known, rule) in COMMIT_TABLE {
            if c.len() >= 7 && (c.starts_with(known) || known.starts_with(c.as_str())) {
                return (rule, false);
            }
        }
    }
    (Rule::Rc1, true)
}

/// Does this env key enter the pipeline-cache identity under `rule`?
pub fn affects_blobs(rule: Rule, key: &str) -> bool {
    let up = key.to_ascii_uppercase();
    if !(up.starts_with("LARP_") || up.starts_with("VKD3D_")) {
        return false;
    }
    if RC1_RUNTIME_ONLY.contains(&up.as_str()) || up.starts_with("LARP_PRELOAD_") || up.starts_with("LARP_LOG_") {
        return false;
    }
    if rule == Rule::Head && (HEAD_EXTRA_RUNTIME_ONLY.contains(&up.as_str()) || HEAD_PLACES.contains(&up.as_str())) {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rc1_names() {
        for k in RC1_RUNTIME_ONLY {
            assert!(!affects_blobs(Rule::Rc1, k), "{k}");
            assert!(!affects_blobs(Rule::Head, k), "{k}");
        }
        assert!(!affects_blobs(Rule::Rc1, "LARP_LOG_X") && !affects_blobs(Rule::Rc1, "LARP_PRELOAD_Y"));
        assert!(affects_blobs(Rule::Rc1, "vkd3d_config"));
        assert!(affects_blobs(Rule::Rc1, "LARP_DATA_DIR") && !affects_blobs(Rule::Head, "LARP_DATA_DIR"));
        assert!(affects_blobs(Rule::Rc1, "LARP_STALL_S") && !affects_blobs(Rule::Head, "LARP_STALL_S"));
        assert!(!affects_blobs(Rule::Rc1, "LBENCH_PLAN") && !affects_blobs(Rule::Head, "LBENCH_PLAN"));
        for k in HEAD_PLACES.iter().chain(&HEAD_EXTRA_RUNTIME_ONLY) {
            assert!(!affects_blobs(Rule::Head, k), "{k}");
        }
    }

    #[test]
    fn commit_selection() {
        assert_eq!(rule_for_commit(Some("cd23ba3")), (Rule::Rc1, false));
        assert_eq!(rule_for_commit(Some("CD23BA3F00")), (Rule::Rc1, false));
        assert_eq!(rule_for_commit(Some("491a9eb2")), (Rule::Head, false));
        for c in [Some("d61fde2"), Some("0000000"), Some("cd23"), None] {
            assert_eq!(rule_for_commit(c), (Rule::Rc1, true), "{c:?}");
        }
    }
}
