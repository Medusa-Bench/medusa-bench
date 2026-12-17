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

// V1-0: the name lists of the two rules are runtime-profile roles (cited
// there): `env.runtime_only_rc1` (rc.1 `cd23ba3`, `manifest.rs:51-69,
// 541-546`: the 15 `RUNTIME_ONLY` names), `env.runtime_only_head_extra`
// (Forgejo HEAD `491a9eb2`, `manifest.rs:54-100, 590-593`: four more),
// `env.places_head` (HEAD: the 11 `PLACES` names) and
// `env.runtime_only_prefixes` (name prefixes exempt under both rules).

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
    let env = &mbench_runtime::larp().env;
    let up = key.to_ascii_uppercase();
    if !(up.starts_with(env.prefix.as_str()) || up.starts_with("VKD3D_")) {
        return false;
    }
    if env.runtime_only_rc1.has(&up) || env.runtime_only_prefixes.iter().any(|p| up.starts_with(p.as_str())) {
        return false;
    }
    if rule == Rule::Head && (env.runtime_only_head_extra.has(&up) || env.places_head.has(&up)) {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rc1_names() {
        for k in mbench_runtime::larp().env.runtime_only_rc1.iter() {
            assert!(!affects_blobs(Rule::Rc1, k), "{k}");
            assert!(!affects_blobs(Rule::Head, k), "{k}");
        }
        assert!(!affects_blobs(Rule::Rc1, "LARP_LOG_X") && !affects_blobs(Rule::Rc1, "LARP_PRELOAD_Y"));
        assert!(affects_blobs(Rule::Rc1, "vkd3d_config"));
        assert!(affects_blobs(Rule::Rc1, "LARP_DATA_DIR") && !affects_blobs(Rule::Head, "LARP_DATA_DIR"));
        assert!(affects_blobs(Rule::Rc1, "LARP_STALL_S") && !affects_blobs(Rule::Head, "LARP_STALL_S"));
        assert!(!affects_blobs(Rule::Rc1, "MBENCH_PLAN") && !affects_blobs(Rule::Head, "MBENCH_PLAN"));
        for k in mbench_runtime::larp().env.places_head.iter().chain(mbench_runtime::larp().env.runtime_only_head_extra.iter()) {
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
