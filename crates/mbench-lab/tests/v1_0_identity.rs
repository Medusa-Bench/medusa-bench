// SPDX-License-Identifier: GPL-3.0-or-later
//! V1-0 A11 (R2, SECV1-0-11): the lab identity key keeps its canonical JSON.
//! A fixed fake package (non-null `identity.larp_exe_sha256`, fixed D3D12
//! mtimes, injected GPU) gives the key recorded at `V1_0_BASE` = `10f2d37`;
//! the key still changes when only the larp.exe hash changes.

mod common;

use common::*;
use mbench_testkit as tk;

/// `identity.identity_key` of this fixture, produced by this test at
/// `10f2d37` (before the V1-0 refactor), not computed by hand.
const KEY_AT_V1_0_BASE: &str = "9f159783cb1c607b";

fn fixed() -> Fake {
    let f = fake("cd23ba3");
    for rel in ["bin/D3D12/D3D12Core.dll", "bin/D3D12/d3d12.dll"] {
        tk::set_mtime(&f.pkg.join(rel), at(T0));
    }
    f
}

#[test]
fn a11_identity_key_unchanged_from_v1_0_base() {
    let f = fixed();
    let v = plan_json(&f, &args(&f));
    let sha = v["identity"]["larp_exe_sha256"].as_str().expect("non-null larp_exe_sha256");
    assert_eq!(sha.len(), 64);
    let key = v["identity"]["identity_key"].as_str().unwrap();
    eprintln!("identity_key {key}");
    assert_eq!(key, KEY_AT_V1_0_BASE);
}

#[test]
fn a11_identity_key_still_hashes_the_exe_sha256() {
    let f = fixed();
    let a = plan_json(&f, &args(&f));
    tk::put(&f.pkg, "bin/larp.exe", b"MZ fake larp.exe, other bytes");
    let b = plan_json(&f, &args(&f));
    assert_ne!(a["identity"]["larp_exe_sha256"], b["identity"]["larp_exe_sha256"]);
    // Only the exe hash differs among the key's inputs.
    for k in ["rule_version", "affects_blobs", "optiscaler_version", "optiscaler_ini_sha256", "dxgi_spoof", "umd_driver_version", "d3d12"] {
        assert_eq!(a["identity"][k], b["identity"][k], "{k}");
    }
    assert_ne!(a["identity"]["identity_key"], b["identity"]["identity_key"]);
}

/// V1-0 A8 (R2.2): `lab.root_refused_segment` keeps its substring meaning, so
/// a lab-root component `mylarpdir` is still refused `LAB_ROOT_HAS_LARP`.
#[test]
fn a8_mylarpdir_is_still_refused() {
    let f = fake("cd23ba3");
    for p in ["mylarpdir", "x\\MyLarpDir\\y"] {
        let mut a = args(&f);
        a.lab_root = Some(f.root().join(p));
        let o = run(&f, &a, u64::MAX / 2);
        assert_eq!((o.code, o.stderr.trim()), (3, "error: LAB_ROOT_HAS_LARP"), "{p}");
        assert!(o.stdout.is_empty());
    }
}
