// SPDX-License-Identifier: GPL-3.0-or-later
//! V1-0 scope 3 (meter grammar registry) and A7 (grammar fixture provenance).

use mbench_core::Variant;
use mbench_logs::analyze::variant;
use mbench_logs::grammar::{grammar, GRAMMAR_SET};
use std::path::{Path, PathBuf};

fn corpus_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("corpus")
}

#[test]
fn every_profile_meter_id_resolves_and_ids_are_the_variant_names() {
    let ids: Vec<&str> = mbench_runtime::larp().meter.iter().map(|g| g.as_str()).collect();
    assert_eq!(ids, ["larp-canonical", "fork-victory"]);
    for id in &ids {
        let l = GRAMMAR_SET.get(id).unwrap_or_else(|| panic!("{id} not in the registry"));
        assert_eq!(serde_json::to_value(l.variant).unwrap(), serde_json::json!(id));
    }
    assert_eq!(GRAMMAR_SET.layouts().len(), ids.len());
    assert!(GRAMMAR_SET.get("darner-fps").is_none());
}

#[test]
fn variant_precedence_follows_the_profile_order() {
    assert_eq!(variant(1, 1), Variant::LarpCanonical);
    assert_eq!(variant(1, 0), Variant::LarpCanonical);
    assert_eq!(variant(0, 3), Variant::ForkVictory);
    assert_eq!(variant(0, 0), Variant::Unknown);
}

/// The message part of the first `::host:` line holding `fps,` in a fixture.
fn fps_message(file: &str) -> String {
    let t = std::fs::read_to_string(corpus_dir().join(file)).unwrap();
    let l = t.lines().find(|l| l.contains("_gpu::host: ") && l.contains(" fps, ")).unwrap();
    l.split_once("_gpu::host: ").unwrap().1.to_string()
}

#[test]
fn registry_lines_are_the_grammar_regexes() {
    let g = grammar();
    let canonical = GRAMMAR_SET.get("larp-canonical").unwrap();
    let victory = GRAMMAR_SET.get("fork-victory").unwrap();
    let (c, v) = (fps_message("canonical_window.txt"), fps_message("victory.txt"));
    assert!((canonical.line)(g).is_match(&c) && !(canonical.line)(g).is_match(&v));
    assert!((victory.line)(g).is_match(&v) && !(victory.line)(g).is_match(&c));
}

/// Fixtures without exactly one well-formed provenance line.
fn provenance_gaps(manifest: &str, fixtures: &[String]) -> Vec<String> {
    let mut bad = Vec::new();
    let lines: Vec<&str> = manifest.lines().filter(|l| !l.trim().is_empty() && !l.starts_with('#')).collect();
    for f in fixtures {
        let rows: Vec<Vec<&str>> = lines.iter().map(|l| l.split(" | ").collect::<Vec<_>>()).filter(|r| r[0] == f).collect();
        let ok = rows.len() == 1
            && rows[0].len() == 4
            && !rows[0][3].trim().is_empty()
            && match rows[0][1] {
                "format-string" => {
                    let c = rows[0][2];
                    c.split_once('@').is_some_and(|(repo, rest)| repo.contains('/') && rest.split(' ').next().is_some_and(|h| h.len() >= 7 && h.bytes().all(|b| b.is_ascii_hexdigit())))
                        && c.split("; ").all(|cite| cite.rsplit_once(':').is_some_and(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())))
                }
                "public-excerpt" => rows[0][2].starts_with("https://"),
                _ => false,
            };
        if !ok {
            bad.push(f.clone());
        }
    }
    bad
}

#[test]
fn a7_every_grammar_fixture_has_provenance() {
    let manifest = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("corpus_provenance.txt")).unwrap();
    let mut fixtures: Vec<String> = std::fs::read_dir(corpus_dir()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    fixtures.sort();
    assert!(fixtures.len() >= 8);
    let gaps = provenance_gaps(&manifest, &fixtures);
    assert!(gaps.is_empty(), "fixtures without provenance: {gaps:?}");
    // Probes: a fixture with no line, with a line lacking file:line, with an
    // unknown kind, and with two lines each fail.
    let extra = vec!["new_layout.txt".to_string()];
    assert_eq!(provenance_gaps(&manifest, &extra), extra);
    for probe in [
        "new_layout.txt | format-string | owner/repo@1234567 src/x.rs | MIT",
        "new_layout.txt | readme | owner/repo@1234567 src/x.rs:1 | MIT",
        "new_layout.txt | format-string | owner/repo@1234567 src/x.rs:1 |  ",
        "new_layout.txt | public-excerpt | http://example.invalid/x | MIT",
    ] {
        assert_eq!(provenance_gaps(&format!("{manifest}\n{probe}\n"), &extra), extra, "{probe}");
    }
    let good = "new_layout.txt | format-string | owner/repo@1234567 src/x.rs:12 | MIT";
    assert!(provenance_gaps(&format!("{manifest}\n{good}\n"), &extra).is_empty());
    assert_eq!(provenance_gaps(&format!("{manifest}\n{good}\n{good}\n"), &extra), extra, "two lines");
}
