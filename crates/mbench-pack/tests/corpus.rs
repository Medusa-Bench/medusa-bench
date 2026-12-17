// SPDX-License-Identifier: GPL-3.0-or-later
//! V1-3 A4: the four-class mutation corpus (SECV13-3).

use mbench_pack::corpus::{self, parse_container, Corpus, CLASS_SIZE, HISTOGRAM_FLOOR};
use mbench_pack::manifest;
use mbench_pack::plan::{decode, encode_raw, PlanCode};
use sha2::{Digest, Sha256};

#[test]
fn a4_corpus_classes_histogram_parity_and_digest() {
    let m = manifest::builtin();
    let c: Corpus = std::panic::catch_unwind(|| corpus::generate(m)).expect("no panic while generating or decoding");
    assert_eq!(c.reencode_failures, 0, "every accepted input re-encodes byte-identically");
    println!("corpus histogram (code: inputs):");
    for (code, n) in &c.histogram {
        println!("  {:<20} {n}", code.as_str());
    }
    let mut short = Vec::new();
    for code in PlanCode::STRUCTURAL.iter().chain([&PlanCode::Ok]) {
        let n = c.histogram.get(code).copied().unwrap_or(0);
        if n < HISTOGRAM_FLOOR {
            short.push(format!("{} ({n})", code.as_str()));
        }
    }
    assert!(short.is_empty(), "codes under the floor of {HISTOGRAM_FLOOR}: {short:?}");
    assert!(c.histogram.keys().all(|k| PlanCode::STRUCTURAL.contains(k) || *k == PlanCode::Ok), "only structural codes from the decoder");
    // Containers: four classes, >= 10,000 inputs each, stored codes equal a fresh decode.
    let mut h = Sha256::new();
    for (class, bytes) in &c.files {
        h.update(bytes);
        let (cl, inputs) = parse_container(bytes).expect("container parses");
        assert_eq!(cl, *class);
        assert!(inputs.len() >= CLASS_SIZE);
        for (code, input) in &inputs {
            let again = match decode(input, m) {
                Ok(p) => {
                    assert_eq!(&encode_raw(&p, m), input);
                    PlanCode::Ok
                }
                Err(e) => e,
            };
            assert_eq!(again as u16, *code);
        }
    }
    assert_eq!(<[u8; 32]>::from(h.finalize()), c.digest, "the digest is recomputable from the files alone");
    println!("corpus digest {}", c.digest_hex());
    assert_eq!(c.digest_hex(), corpus::COMMITTED_SHA256.trim(), "tests/corpus/corpus.sha256 is stale");
    corpus::verify_digest(&c, corpus::COMMITTED_SHA256).unwrap();
    assert_eq!(corpus::verify_digest(&c, &"0".repeat(64)).unwrap_err().code, mbench_pack::Code::CorpusDigest);
}

#[test]
fn a4_generation_is_deterministic() {
    let m = manifest::builtin();
    assert_eq!(corpus::generate(m).digest, corpus::generate(m).digest);
}
