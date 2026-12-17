// SPDX-License-Identifier: GPL-3.0-or-later
//! V1-3 A5: the generated C header is byte-equal to the committed one; the
//! canonical table bytes and their hash agree across Rust and C; no
//! disputed id is in the C table; proof levels agree (SECV13-1, -13).

use mbench_pack::cheader::{self, parse_back, proof_num};
use mbench_pack::manifest::{self, Proof};
use sha2::{Digest, Sha256};

const COMMITTED: &str = include_str!("../../../director/gen/manifest_1_0_2_1.h");

#[test]
fn a5_header_is_byte_equal_and_hashes_agree() {
    let m = manifest::builtin();
    let gen = cheader::generate(m);
    assert_eq!(gen, COMMITTED.replace("\r\n", "\n"), "regenerate director/gen/manifest_1_0_2_1.h (cargo test -p mbench-pack --test header -- --ignored print_header --nocapture)");
    let (natives, canon, sha) = parse_back(COMMITTED);
    assert_eq!(canon, m.canonical_table(), "LB_MANIFEST_CANON == Rust re-serialisation");
    assert_eq!(canon, m.canon);
    assert_eq!(sha, m.sha256.to_vec(), "LB_MANIFEST_SHA256 == MANIFEST_SHA256");
    assert_eq!(<[u8; 32]>::from(Sha256::digest(&canon)), m.sha256);
    assert!(std::str::from_utf8(&canon).unwrap().starts_with("0\tf9f5fd94f97bc258\tteleport\ttable_only\tentity player,"));
    // Every executable entry, in order, with its proof; no disputed id.
    assert_eq!(natives.len(), m.table.len());
    for (i, (idx, id, proof)) in natives.iter().enumerate() {
        let e = m.exec(i).unwrap();
        assert_eq!((*idx as usize, *id, *proof), (i, e.native_id, proof_num(e.proof)));
    }
    let disputed: Vec<u64> = m.natives.iter().filter(|e| e.proof == Proof::Disputed).map(|e| e.native_id).collect();
    assert!(!disputed.is_empty());
    assert!(natives.iter().all(|(_, id, p)| !disputed.contains(id) && *p != proof_num(Proof::Disputed)));
    for d in &disputed {
        assert!(!COMMITTED.to_lowercase().contains(&format!("0x{d:016x}")), "disputed id {d:016x} in the header");
    }
    // Every plan refusal code is generated.
    for c in mbench_pack::plan::PlanCode::ALL {
        assert!(COMMITTED.contains(&format!("#define LB_PLAN_E_{} {}\n", c.as_str(), *c as u16)));
    }
}

#[test]
#[ignore]
fn print_header() {
    print!("{}", cheader::generate(manifest::builtin()));
}
