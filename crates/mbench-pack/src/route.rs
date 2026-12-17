// SPDX-License-Identifier: GPL-3.0-or-later
//! R20 S1 (SECST-12): stress-drive routes. A route is a `paths/<name>.toml`
//! file with `kind = "route"`: the only other place besides `anchors.toml`
//! and camera paths where a pack may hold coordinates. `pack.toml` never
//! does (`PACK_COORDS` still refuses any numeric pair or triple there).
//!
//! A route is data only in S1: it is validated (coordinate gate = the
//! `world` v3 domain, speed cap = the SECST-5 `carvel` xy limit), hashed
//! (canonical JSON, see [`route_sha256`]) and the hash travels with the
//! compiled scene into `pack-run.json` and the score card. Nothing in the
//! plan or the Director reads a route yet (S4/S5 are separate, reviewed
//! slices).

use crate::error::{err, Code, PackErr};
use crate::manifest::{V3_DOMAINS, V3_WORLD};
use crate::plan;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Route points: at least a start and an end, at most this many.
pub const ROUTE_POINTS_MAX: usize = 256;
/// Laps (`repeat`): 1..=this.
pub const ROUTE_REPEAT_MAX: u32 = 4;
/// SECST-5: the `carvel` domain caps horizontal speed at 20 m/s; a route
/// never asks for more. The floor matches the stuck rule (< 2 m/s = stuck).
pub const ROUTE_SPEED_MIN_MPS: f64 = 2.0;
pub const ROUTE_SPEED_MAX_MPS: f64 = 20.0;
/// Consecutive points are 1..=200 m apart; one lap is at most 5 km.
pub const ROUTE_SEG_MIN_M: f64 = 1.0;
pub const ROUTE_SEG_MAX_M: f64 = 200.0;
pub const ROUTE_LAP_MAX_M: f64 = 5000.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RouteKind {
    Route,
}

/// The save completion buckets a route is declared valid for (R20 s3.3);
/// `all` = every bucket. Never derived from a save's contents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub enum RouteBucket {
    #[serde(rename = "all")]
    All,
    #[serde(rename = "below-30")]
    Below30,
    #[serde(rename = "30-70")]
    Mid,
    #[serde(rename = "70-100")]
    High,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RoutePoint {
    pub pos: [f64; 3],
    pub speed_mps: f64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RouteToml {
    pub kind: RouteKind,
    pub bucket: RouteBucket,
    pub repeat: u32,
    pub point: Vec<RoutePoint>,
}

/// Whether a parsed `paths/*.toml` tree declares itself a route.
pub fn is_route(t: &toml::Table) -> bool {
    t.get("kind").and_then(|k| k.as_str()) == Some("route")
}

/// The route rules. Refusals name the file and the rule, never a value.
pub fn check(name: &str, r: &RouteToml) -> Result<(), PackErr> {
    if !(1..=ROUTE_REPEAT_MAX).contains(&r.repeat) {
        return err(Code::PathBounds, format!("{name}: repeat must be 1..={ROUTE_REPEAT_MAX}"));
    }
    if !(2..=ROUTE_POINTS_MAX).contains(&r.point.len()) {
        return err(Code::PathBounds, format!("{name}: a route has 2..={ROUTE_POINTS_MAX} points"));
    }
    let world = &V3_DOMAINS[V3_WORLD as usize];
    let mut lap = 0.0f64;
    for (i, p) in r.point.iter().enumerate() {
        // The coordinate gate: every component finite, an f32 in the world domain, and not the zero vector.
        let in_world = (0..3).all(|c| {
            let f = p.pos[c] as f32;
            p.pos[c].is_finite() && plan::f32_bits_in(f.to_bits(), world.lo[c], world.hi[c])
        });
        if !in_world || p.pos == [0.0; 3] {
            return err(Code::ArgDomain, format!("{name}: point {i}: position outside the world domain"));
        }
        if !p.speed_mps.is_finite() || !(ROUTE_SPEED_MIN_MPS..=ROUTE_SPEED_MAX_MPS).contains(&p.speed_mps) {
            return err(Code::ArgDomain, format!("{name}: point {i}: speed outside {ROUTE_SPEED_MIN_MPS}..={ROUTE_SPEED_MAX_MPS} m/s"));
        }
        if i > 0 {
            let q = &r.point[i - 1].pos;
            let d = ((p.pos[0] - q[0]).powi(2) + (p.pos[1] - q[1]).powi(2) + (p.pos[2] - q[2]).powi(2)).sqrt();
            if !(ROUTE_SEG_MIN_M..=ROUTE_SEG_MAX_M).contains(&d) {
                return err(Code::PathBounds, format!("{name}: point {i}: segment length outside {ROUTE_SEG_MIN_M}..={ROUTE_SEG_MAX_M} m"));
            }
            lap += d;
        }
    }
    if lap > ROUTE_LAP_MAX_M {
        return err(Code::PathBounds, format!("{name}: one lap is longer than {ROUTE_LAP_MAX_M} m"));
    }
    Ok(())
}

/// The canonical route hash: SHA-256 of the route's canonical JSON (sorted
/// keys, floats with exactly 3 decimals, LF; [`crate::canon`]). The file
/// name is not part of it, so renaming a route keeps its hash.
pub fn route_sha256(r: &RouteToml) -> [u8; 32] {
    let v = serde_json::to_value(r).expect("json");
    Sha256::digest(crate::canon::to_bytes(&v)).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(points: &[([f64; 3], f64)]) -> RouteToml {
        RouteToml { kind: RouteKind::Route, bucket: RouteBucket::All, repeat: 2, point: points.iter().map(|&(pos, speed_mps)| RoutePoint { pos, speed_mps }).collect() }
    }

    #[test]
    fn rules() {
        let ok = r(&[([10.0, 10.0, 5.0], 12.0), ([60.0, 10.0, 5.0], 12.0), ([60.0, 90.0, 5.0], 14.0)]);
        assert!(check("paths/r.toml", &ok).is_ok());
        let mut b = ok.clone();
        b.repeat = 0;
        assert_eq!(check("x", &b).unwrap_err().code, Code::PathBounds);
        b.repeat = ROUTE_REPEAT_MAX + 1;
        assert_eq!(check("x", &b).unwrap_err().code, Code::PathBounds);
        let mut b = ok.clone();
        b.point.truncate(1);
        assert_eq!(check("x", &b).unwrap_err().code, Code::PathBounds);
        let mut b = ok.clone();
        b.point[1].speed_mps = 20.5;
        assert_eq!(check("x", &b).unwrap_err().code, Code::ArgDomain);
        b.point[1].speed_mps = 1.9;
        assert_eq!(check("x", &b).unwrap_err().code, Code::ArgDomain);
        b.point[1].speed_mps = f64::NAN;
        assert_eq!(check("x", &b).unwrap_err().code, Code::ArgDomain);
        let mut b = ok.clone();
        b.point[1].pos[0] = 20001.0;
        assert_eq!(check("x", &b).unwrap_err().code, Code::ArgDomain);
        b.point[1].pos = [0.0; 3];
        assert_eq!(check("x", &b).unwrap_err().code, Code::ArgDomain);
        b.point[1].pos = [10.2, 10.0, 5.0];
        assert_eq!(check("x", &b).unwrap_err().code, Code::PathBounds, "segment under 1 m");
        b.point[1].pos = [260.0, 10.0, 5.0];
        assert_eq!(check("x", &b).unwrap_err().code, Code::PathBounds, "segment over 200 m");
        // 30 segments of 190 m = 5.7 km: over the lap cap.
        let long: Vec<([f64; 3], f64)> = (0..31).map(|i| ([10.0 + 190.0 * f64::from(i), 10.0, 5.0], 12.0)).collect();
        assert_eq!(check("x", &r(&long)).unwrap_err().code, Code::PathBounds);
    }

    #[test]
    fn hash_is_stable_and_value_sensitive() {
        let a = r(&[([10.0, 10.0, 5.0], 12.0), ([60.0, 10.0, 5.0], 12.0)]);
        assert_eq!(route_sha256(&a), route_sha256(&a.clone()));
        // Floats are canonicalised to 3 decimals: a sub-millimetre difference is the same route.
        let mut same = a.clone();
        same.point[0].pos[0] = 10.0001;
        assert_eq!(route_sha256(&a), route_sha256(&same));
        let mut moved = a.clone();
        moved.point[0].pos[0] = 10.01;
        assert_ne!(route_sha256(&a), route_sha256(&moved));
        let mut faster = a.clone();
        faster.point[1].speed_mps = 13.0;
        assert_ne!(route_sha256(&a), route_sha256(&faster));
        let mut laps = a.clone();
        laps.repeat = 3;
        assert_ne!(route_sha256(&a), route_sha256(&laps));
    }
}
