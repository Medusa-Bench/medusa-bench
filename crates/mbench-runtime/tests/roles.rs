// SPDX-License-Identifier: GPL-3.0-or-later
//! V1-0 A8 (R1 SECV1-8; R2 SECV1-0-3/-6/-9): one set-equality gate per
//! security role. Each gate compares the profile accessor the code reads
//! (`mbench_runtime::larp()`) with the set extracted, inside the gate, from
//! `git show 10f2d37:<path>` (`V1_0_BASE`). The comparison is ordered list
//! equality (stricter than set equality: the v0 output order depends on it).
//! Probes: one entry dropped, the field emptied, one entry added, and one
//! entry moved to another role each make the gate fail.

use mbench_runtime::{larp, DirBase, RuntimeProfile, LARP_PROFILE_JSON};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

const V1_0_BASE: &str = "10f2d37";
/// The one proxy slot V1-P adds to the `V1_0_BASE` set.
const V1P_ADDED_PROXY: &str = "d3dcompiler_47.dll";

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

fn show(path: &str) -> String {
    // The base files are vendored (the public repository is one commit with no history). Where git
    // history exists, git's copy must equal the vendored bytes, so the baseline cannot drift.
    let name = Path::new(path).file_name().and_then(|n| n.to_str()).expect("file name");
    // Stored as `<name>.txt` so that no source scanner takes a frozen base file for current code.
    let vendored = std::fs::read(workspace().join("crates/mbench-runtime/tests/golden/base-10f2d37").join(format!("{name}.txt"))).unwrap_or_else(|_| panic!("vendored base {name} missing"));
    let o = Command::new("git").current_dir(workspace()).args(["show", &format!("{V1_0_BASE}:{}", path.replace("crates/mbench", "crates/lbench"))]).output().expect("git");
    if o.status.success() {
        assert_eq!(o.stdout, vendored, "vendored base {name} differs from git history at {V1_0_BASE}");
    }
    String::from_utf8(vendored).unwrap()
}

/// Every `"…"` literal in `s`, in order.
fn literals(s: &str) -> Vec<String> {
    s.split('"').skip(1).step_by(2).map(str::to_string).collect()
}

/// The literals between `start` and the next `end` (both literal markers).
fn block(text: &str, start: &str, end: &str) -> Vec<String> {
    let i = text.find(start).unwrap_or_else(|| panic!("{start} not found at {V1_0_BASE}"));
    let rest = &text[i + start.len()..];
    literals(&rest[..rest.find(end).unwrap()])
}

/// The one line of `text` containing every needle.
fn line<'a>(text: &'a str, needles: &[&str]) -> &'a str {
    let v: Vec<&str> = text.lines().filter(|l| needles.iter().all(|n| l.contains(n))).collect();
    assert_eq!(v.len(), 1, "{needles:?} at {V1_0_BASE}: {v:?}");
    v[0]
}

/// `.join("a").join("b")` → `a\b`.
fn joins(l: &str) -> String {
    l.split(".join(\"").skip(1).map(|s| s.split('"').next().unwrap()).collect::<Vec<_>>().join("\\")
}

type Roles = BTreeMap<&'static str, Vec<String>>;

/// The expected roles, extracted from `V1_0_BASE`.
fn expected() -> Roles {
    let state = show("crates/mbench-vicehook/src/state.rs");
    let plan = show("crates/mbench-lab/src/plan.rs");
    let rules = show("crates/mbench-lab/src/rules.rs");
    let mut r = Roles::new();

    let mut proxy = block(&state, "pub const PROXY_DENYLIST: [&str; 14] = [", "];");
    assert_eq!(proxy, block(&plan, "pub const PROXY_DENYLIST: [&str; 14] = [", "];"), "the two V1_0_BASE copies differ");
    // V1-P named edit (SECV1-2, SECV1P-8; A3): the V1_0_BASE set plus exactly
    // d3dcompiler_47.dll, appended (15 names).
    proxy.push(V1P_ADDED_PROXY.to_string());
    r.insert("proxy_slots", proxy);

    // `<root>\mods` (root_mods) and `<root>\bin\mods`.
    let root_mods = format!("{}={}", literals(line(&state, &["let mut f = folder(\"root_mods\""]))[0], joins(line(&state, &["let dir = root.join(\"mods\")"])));
    let l = line(&state, &["other_folder(\"root_bin_mods\""]);
    r.insert("mods.package_dirs", vec![root_mods, format!("{}={}", literals(l)[0], joins(l))]);
    let l = line(&state, &["other_folder(\"localappdata_larp_mods\""]);
    r.insert("mods.per_user_load_dirs", vec![format!("{}={}", literals(l)[0], joins(l))]);

    // mfg_folders: two root entries, then the %LOCALAPPDATA% tuples.
    let body = &state[state.find("fn mfg_folders(").unwrap()..];
    let body = &body[..body.find("\n}\n").unwrap()];
    let mut mfg = Vec::new();
    for l in body.lines() {
        let lits = literals(l);
        if l.contains("let mut v = vec![") {
            for part in l.split("), (") {
                mfg.push(format!("{}=package:{}", literals(part)[0], joins(part)));
            }
        } else if lits.len() == 3 && l.trim_start().starts_with("(\"") {
            mfg.push(format!("{}=local_app_data:{}\\{}", lits[0], lits[1], lits[2]));
        }
    }
    r.insert("mods.mfg_dirs", mfg);

    r.insert("lab.root_refused_segment", vec![literals(line(&plan, &["to_lowercase().contains("]))[0].clone()]);
    r.insert("lab.pinned_files", block(&plan, "pub const PINNED: [&str; 6] = [", "];"));
    let ex = plan.lines().filter(|l| l.trim_start().starts_with("(true, \"") && l.contains("=> Some(\"")).map(|l| literals(l).join("=")).collect();
    r.insert("lab.slot_exclusions", ex);

    r.insert("env.runtime_only_rc1", block(&rules, "pub const RC1_RUNTIME_ONLY: [&str; 15] = [", "];"));
    r.insert("env.runtime_only_head_extra", block(&rules, "pub const HEAD_EXTRA_RUNTIME_ONLY: [&str; 4] = [", "];"));
    r.insert("env.places_head", block(&rules, "pub const HEAD_PLACES: [&str; 11] = [", "];"));
    let l = line(&rules, &["RC1_RUNTIME_ONLY.contains(", "starts_with("]);
    r.insert("env.runtime_only_prefixes", l.split("starts_with(\"").skip(1).map(|s| s.split('"').next().unwrap().to_string()).collect());
    r
}

/// The roles as the code reads them, from a profile.
fn actual(p: &RuntimeProfile) -> Roles {
    let s = |v: &mut dyn Iterator<Item = String>| v.collect::<Vec<_>>();
    let mut r = Roles::new();
    r.insert("proxy_slots", s(&mut p.proxy_slots.iter().map(|x| x.to_string())));
    r.insert("mods.package_dirs", s(&mut p.mods.package_dirs.iter().map(|d| format!("{}={}", d.label, d.path))));
    r.insert("mods.per_user_load_dirs", s(&mut p.mods.per_user_load_dirs.iter().map(|d| format!("{}={}", d.label, d.path))));
    let base = |b: DirBase| match b {
        DirBase::Package => "package",
        DirBase::LocalAppData => "local_app_data",
    };
    r.insert("mods.mfg_dirs", s(&mut p.mods.mfg_dirs.iter().map(|d| format!("{}={}:{}", d.label, base(d.base), d.path))));
    r.insert("lab.root_refused_segment", s(&mut p.lab.root_refused_segment.iter().map(|x| x.to_string())));
    r.insert("lab.pinned_files", s(&mut p.lab.pinned_files.iter().map(|x| x.to_string())));
    r.insert("lab.slot_exclusions", s(&mut p.lab.slot_exclusions.iter().map(|x| format!("{}={}", x.dir, x.reason))));
    r.insert("env.runtime_only_rc1", s(&mut p.env.runtime_only_rc1.iter().map(|x| x.to_string())));
    r.insert("env.runtime_only_head_extra", s(&mut p.env.runtime_only_head_extra.iter().map(|x| x.to_string())));
    r.insert("env.places_head", s(&mut p.env.places_head.iter().map(|x| x.to_string())));
    r.insert("env.runtime_only_prefixes", s(&mut p.env.runtime_only_prefixes.iter().map(|x| x.to_string())));
    r
}

/// The gate: every role equal to `V1_0_BASE`. Returns the failing roles.
fn gate(a: &Roles, e: &Roles) -> Vec<String> {
    assert_eq!(a.keys().collect::<Vec<_>>(), e.keys().collect::<Vec<_>>());
    e.iter().filter(|(k, v)| a[*k] != **v).map(|(k, v)| format!("{k}: profile {:?} != {V1_0_BASE} {v:?}", a[*k])).collect()
}

#[test]
fn a8_expected_sets_extracted_from_v1_0_base() {
    let e = expected();
    let n: BTreeMap<_, _> = e.iter().map(|(k, v)| (*k, v.len())).collect();
    let want: BTreeMap<_, _> = [
        ("proxy_slots", 15),
        ("mods.package_dirs", 2),
        ("mods.per_user_load_dirs", 1),
        ("mods.mfg_dirs", 6),
        ("lab.root_refused_segment", 1),
        ("lab.pinned_files", 6),
        ("lab.slot_exclusions", 4),
        ("env.runtime_only_rc1", 15),
        ("env.runtime_only_head_extra", 4),
        ("env.places_head", 11),
        ("env.runtime_only_prefixes", 2),
    ]
    .into_iter()
    .collect();
    assert_eq!(n, want, "{e:#?}");
    assert_eq!(e["mods.package_dirs"], ["root_mods=mods", "root_bin_mods=bin\\mods"]);
    assert_eq!(e["mods.per_user_load_dirs"], ["localappdata_larp_mods=larp\\mods"]);
    assert_eq!(e["lab.root_refused_segment"], ["larp"]);
}

#[test]
fn a8_every_role_equals_v1_0_base() {
    let bad = gate(&actual(larp()), &expected());
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// Probes on a parsed (unvalidated) copy of the embedded profile, so the gate
/// itself, not validation, is what refuses.
fn probe(edit: impl FnOnce(&mut serde_json::Value)) -> Roles {
    let mut v: serde_json::Value = serde_json::from_str(LARP_PROFILE_JSON).unwrap();
    edit(&mut v);
    actual(&serde_json::from_value::<RuntimeProfile>(v).unwrap())
}

fn role_ptr(role: &str) -> String {
    format!("/{}/value", role.replace('.', "/"))
}

#[test]
fn a8_probes_drop_empty_add_move_fail_every_role() {
    let e = expected();
    let roles: Vec<&str> = e.keys().copied().collect();
    for (i, role) in roles.iter().enumerate() {
        let ptr = role_ptr(role);
        let other = role_ptr(roles[(i + 1) % roles.len()]);
        // Dropped.
        let a = probe(|v| {
            v.pointer_mut(&ptr).unwrap().as_array_mut().unwrap().pop();
        });
        assert!(gate(&a, &e).iter().any(|b| b.starts_with(&format!("{role}:"))), "{role}: drop not caught");
        // Emptied.
        let a = probe(|v| *v.pointer_mut(&ptr).unwrap() = serde_json::json!([]));
        assert!(gate(&a, &e).iter().any(|b| b.starts_with(&format!("{role}:"))), "{role}: empty not caught");
        // Added (a copy of the first entry, so the shape stays valid).
        let a = probe(|v| {
            let arr = v.pointer_mut(&ptr).unwrap().as_array_mut().unwrap();
            let first = arr[0].clone();
            arr.push(first);
        });
        assert!(gate(&a, &e).iter().any(|b| b.starts_with(&format!("{role}:"))), "{role}: add not caught");
        // Moved to another role: removed here, appended there (when the
        // entry shapes match; otherwise appended as the other role's own
        // first entry, which is still an addition there).
        let a = probe(|v| {
            let moved = v.pointer_mut(&ptr).unwrap().as_array_mut().unwrap().remove(0);
            let dst = v.pointer_mut(&other).unwrap().as_array_mut().unwrap();
            let keys = |x: &serde_json::Value| x.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>());
            let same_shape = keys(&dst[0]) == keys(&moved);
            let x = if same_shape { moved } else { dst[0].clone() };
            dst.push(x);
        });
        let g = gate(&a, &e);
        assert!(g.iter().any(|b| b.starts_with(&format!("{role}:"))), "{role}: move not caught here");
        assert!(g.iter().any(|b| b.starts_with(&format!("{}:", roles[(i + 1) % roles.len()]))), "{role}: move not caught there");
    }
}

/// `lab.root_refused_segment` keeps its substring meaning (SECV1-0-9 table):
/// the source reads it with `to_lowercase().contains(` on Normal components.
#[test]
fn a8_root_refused_segment_is_a_substring_rule() {
    let plan = std::fs::read_to_string(workspace().join("crates/mbench-lab/src/plan.rs")).unwrap();
    let code: Vec<&str> = plan.lines().filter(|l| !l.trim_start().starts_with("//") && l.contains("root_refused_segment")).collect();
    assert_eq!(code.len(), 1, "{code:?}");
    assert!(code[0].contains("to_lowercase()") && code[0].contains(".contains("), "{}", code[0]);
}
