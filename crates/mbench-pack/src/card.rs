// SPDX-License-Identifier: GPL-3.0-or-later
//! Pack card skeleton (PLAN-V1 V1-5a): a pure, I/O-free summary of a
//! compiled pack. It is built only from `Compiled`'s header fields and
//! `scenes` (never from `records`, anchors or paths), so no coordinate can
//! reach it. Calibration and overhead are constant lines until V1-5b wires
//! recorded results (E6: no card claims an overhead result without a valid
//! gate).

use crate::manifest::hex;
use crate::pack::Compiled;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardRow {
    pub position: usize,
    pub scene: String,
    pub class: &'static str,
    pub scored: bool,
    pub duration_s: u32,
    pub first_hit: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackCard {
    pub pack_id: String,
    pub version: String,
    /// 64 lowercase hex characters.
    pub pack_sha256: String,
    pub rows: Vec<CardRow>,
    pub run_minutes_max: u64,
}

/// Scored classes: gate, controlled, spectacle and flight. Detector and
/// probe positions are unscored.
fn scored(class: &str) -> bool {
    matches!(class, "gate" | "controlled" | "spectacle" | "flight")
}

pub fn card(c: &Compiled) -> PackCard {
    let rows = c.scenes.iter().map(|s| CardRow { position: s.position, scene: s.id.clone(), class: s.class, scored: scored(s.class), duration_s: s.duration_s, first_hit: !s.warm }).collect();
    PackCard { pack_id: c.pack_id.clone(), version: c.version.clone(), pack_sha256: hex(&c.pack_sha256), rows, run_minutes_max: c.max_run_ms.div_ceil(60_000) }
}

pub fn render(p: &PackCard) -> String {
    let mut o = format!("pack {} {}\npack_sha256 {}\n", p.pack_id, p.version, p.pack_sha256);
    for r in &p.rows {
        let s = if r.scored { "scored" } else { "unscored" };
        let w = if r.first_hit { "first-hit" } else { "warm" };
        o.push_str(&format!("pos {} scene {} class {} {} duration {} s {}\n", r.position, r.scene, r.class, s, r.duration_s, w));
    }
    let k = p.rows.iter().filter(|r| r.scored).count();
    o.push_str(&format!("scored {} of {} positions\nrun length up to {} min\ncalibration uncalibrated\noverhead unproven\n", k, p.rows.len(), p.run_minutes_max));
    o
}
