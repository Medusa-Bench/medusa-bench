// SPDX-License-Identifier: GPL-3.0-or-later
//! V1-8 (SECMO-8, -9, -10): the camera-path reference evaluator.
//!
//! `FORMAT.md` ("Camera path evaluation") is the normative text. The C
//! Director (MO-1b) evaluates the same f32 operations in the same order with
//! `+ - * /` only (no `<math.h>`, no square root: the compiler precomputes
//! the centripetal knots); this module is the reference its interpolation
//! tests compare against. Every divisor is guarded (`<= 0` or not finite is
//! an error, never a NaN pose).

use crate::manifest::{Manifest, RAD_BOUND_BITS};
use crate::plan::{header_fields, Record, INTERP_CENTRIPETAL, INTERP_LINEAR, KEY_ACTIONS, KIND_PATH_HEADER, KIND_PATH_KEY, PATH_KNOT_CELL_OF_COORD};

/// The f32 nearest pi.
pub const PI_BITS: u32 = 0x4049_0FDB;
/// The f32 nearest 2 pi (the `rad` / `rot` bound).
pub const TWO_PI_BITS: u32 = RAD_BOUND_BITS;
/// Most wrap steps (a key-domain yaw is within 8 pi: at most 4 are needed).
pub const WRAP_STEPS_MAX: usize = 8;
/// One path key as the plan carries it: time in ms since motion start,
/// position (m), rotation (radians; x pitch, y roll, z unwrapped yaw), FOV
/// (degrees) and the centripetal knot (0 for linear paths).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Key {
    pub t_ms: u32,
    pub pos: [f32; 3],
    pub rot: [f32; 3],
    pub fov: f32,
    pub knot: f32,
}

/// One camera path (one scene).
#[derive(Debug, Clone, PartialEq)]
pub struct Path {
    pub interp: u8,
    pub focus: bool,
    pub keys: Vec<Key>,
}

/// One evaluated pose. `rot.z` is wrapped into (-pi, pi]; `exhausted` is set
/// at or after the last key's time (the last pose is held, SECMO-10).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    pub pos: [f32; 3],
    pub rot: [f32; 3],
    pub fov: f32,
    pub exhausted: bool,
}

/// Why an evaluation failed (the Director stops with `ARG_DOMAIN`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvalErr {
    /// Fewer than two keys, or key times not strictly increasing.
    Shape,
    /// A divisor `<= 0` or not finite.
    Divisor,
    /// A non-finite result.
    NonFinite,
    /// The yaw did not wrap within [`WRAP_STEPS_MAX`] steps.
    Wrap,
}

fn lerp(a: f32, b: f32, s: f32) -> f32 {
    a + (b - a) * s
}

fn div(d: f32) -> Result<f32, EvalErr> {
    if d.is_finite() && d > 0.0 {
        Ok(d)
    } else {
        Err(EvalErr::Divisor)
    }
}

/// Wrap a yaw into (-pi, pi]: subtract 2 pi while above pi, add it while at
/// or below -pi, at most [`WRAP_STEPS_MAX`] steps.
pub fn wrap_yaw(z: f32) -> Result<f32, EvalErr> {
    let (pi, two) = (f32::from_bits(PI_BITS), f32::from_bits(TWO_PI_BITS));
    if !z.is_finite() {
        return Err(EvalErr::NonFinite);
    }
    let mut z = z;
    for _ in 0..=WRAP_STEPS_MAX {
        if z > pi {
            z -= two;
        } else if z <= -pi {
            z += two;
        } else {
            return Ok(z);
        }
    }
    Err(EvalErr::Wrap)
}

/// Barry-Goldman (centripetal Catmull-Rom) on one component, with the four
/// points and knots of the segment and the parameter `u` in `[k1, k2]`.
fn bg(p: [f32; 4], k: [f32; 4], u: f32) -> Result<f32, EvalErr> {
    let (d10, d21, d32, d20, d31) = (div(k[1] - k[0])?, div(k[2] - k[1])?, div(k[3] - k[2])?, div(k[2] - k[0])?, div(k[3] - k[1])?);
    let a1 = (p[0] * (k[1] - u) + p[1] * (u - k[0])) / d10;
    let a2 = (p[1] * (k[2] - u) + p[2] * (u - k[1])) / d21;
    let a3 = (p[2] * (k[3] - u) + p[3] * (u - k[2])) / d32;
    let b1 = (a1 * (k[2] - u) + a2 * (u - k[0])) / d20;
    let b2 = (a2 * (k[3] - u) + a3 * (u - k[1])) / d31;
    let c = (b1 * (k[2] - u) + b2 * (u - k[1])) / d21;
    if c.is_finite() {
        Ok(c)
    } else {
        Err(EvalErr::NonFinite)
    }
}

/// The pose at `t_us` microseconds since motion start (FORMAT.md "Camera
/// path evaluation"). Segment `i` is the last key with `t_i <= t`; at or
/// after the last key the last pose is held and `exhausted` is set.
pub fn eval(p: &Path, t_us: u64) -> Result<Pose, EvalErr> {
    let n = p.keys.len();
    if n < 2 || p.keys.windows(2).any(|w| w[1].t_ms <= w[0].t_ms) || p.keys[0].t_ms != 0 {
        return Err(EvalErr::Shape);
    }
    let us = |k: &Key| u64::from(k.t_ms) * 1000;
    let last = &p.keys[n - 1];
    if t_us >= us(last) {
        let rot = [last.rot[0], last.rot[1], wrap_yaw(last.rot[2])?];
        return Ok(Pose { pos: last.pos, rot, fov: last.fov, exhausted: true });
    }
    let i = p.keys[..n - 1].iter().rposition(|k| us(k) <= t_us).ok_or(EvalErr::Shape)?;
    let (k1, k2) = (&p.keys[i], &p.keys[i + 1]);
    let den = div((us(k2) - us(k1)) as f32)?;
    let s = (t_us - us(k1)) as f32 / den;
    let mut pos = [0f32; 3];
    match p.interp {
        INTERP_LINEAR => pos = [0, 1, 2].map(|c| lerp(k1.pos[c], k2.pos[c], s)),
        INTERP_CENTRIPETAL => {
            // Phantom end points: the reflection of the neighbour, with the
            // mirrored knot spacing (no square root needed).
            let (p0, q0) = if i == 0 { ([0, 1, 2].map(|c| k1.pos[c] + (k1.pos[c] - k2.pos[c])), k1.knot - (k2.knot - k1.knot)) } else { (p.keys[i - 1].pos, p.keys[i - 1].knot) };
            let (p3, q3) = if i + 2 == n { ([0, 1, 2].map(|c| k2.pos[c] + (k2.pos[c] - k1.pos[c])), k2.knot + (k2.knot - k1.knot)) } else { (p.keys[i + 2].pos, p.keys[i + 2].knot) };
            let u = lerp(k1.knot, k2.knot, s);
            let k = [q0, k1.knot, k2.knot, q3];
            for (c, out) in pos.iter_mut().enumerate() {
                *out = bg([p0[c], k1.pos[c], k2.pos[c], p3[c]], k, u)?;
            }
        }
        _ => return Err(EvalErr::Shape),
    }
    let rot = [lerp(k1.rot[0], k2.rot[0], s), lerp(k1.rot[1], k2.rot[1], s), wrap_yaw(lerp(k1.rot[2], k2.rot[2], s))?];
    let fov = lerp(k1.fov, k2.fov, s);
    if pos.iter().chain(rot.iter()).any(|x| !x.is_finite()) || !fov.is_finite() {
        return Err(EvalErr::NonFinite);
    }
    Ok(Pose { pos, rot, fov, exhausted: false })
}

/// SECMO-8: the centripetal knots of a position list (f32 positions as the
/// plan carries them): `k_0 = 0`, `k_{i+1} = k_i + |p_{i+1} - p_i|^0.5`,
/// summed in f64 and rounded to f32 once per knot.
pub fn centripetal_knots(pos: &[[f32; 3]]) -> Vec<f32> {
    let mut acc = 0f64;
    let mut v = Vec::with_capacity(pos.len());
    for (i, p) in pos.iter().enumerate() {
        if i > 0 {
            acc += dist(&pos[i - 1], p).sqrt();
        }
        v.push(acc as f32);
    }
    v
}

/// Euclidean distance of two f32 positions, in f64.
pub fn dist(a: &[f32; 3], b: &[f32; 3]) -> f64 {
    (0..3).map(|c| (f64::from(b[c]) - f64::from(a[c])).powi(2)).sum::<f64>().sqrt()
}

/// Rebuild scene `scene`'s path from decoded records (a decoded plan's
/// records are structurally valid: header first, then `3 n` key records).
pub fn from_records(m: &Manifest, records: &[Record], scene: u16) -> Option<Path> {
    let hi = records.iter().position(|r| r.scene == scene && r.kind == KIND_PATH_HEADER)?;
    let h = header_fields(records[hi].cells[0])?;
    let keys = records.get(hi + 1..hi + 1 + 3 * h.count as usize)?;
    let f = |c: u64| f32::from_bits(c as u32);
    let xy = |c: u64| [f32::from_bits(c as u32), f32::from_bits((c >> 32) as u32)];
    let mut out = Vec::with_capacity(h.count as usize);
    for k in keys.chunks(3) {
        let act = |r: &Record| m.exec(r.index as usize).map(|e| e.action.clone());
        if k.iter().any(|r| r.kind != KIND_PATH_KEY) || (0..3).any(|j| act(&k[j]).as_deref() != Some(KEY_ACTIONS[j])) {
            return None;
        }
        let (c, r, v) = (&k[0].cells, &k[1].cells, &k[2].cells);
        let p = xy(c[1]);
        let q = xy(r[1]);
        out.push(Key { t_ms: k[0].at_ms, pos: [p[0], p[1], f(c[2])], rot: [q[0], q[1], f(r[2])], fov: f(v[1]), knot: f(c[PATH_KNOT_CELL_OF_COORD]) });
    }
    Some(Path { interp: h.interp, focus: h.focus, keys: out })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(t_ms: u32, x: f32, yaw: f32) -> Key {
        Key { t_ms, pos: [x, 0.0, 10.0], rot: [0.0, 0.0, yaw], fov: 50.0, knot: 0.0 }
    }

    #[test]
    fn wrap_is_bounded_and_half_open() {
        let pi = f32::from_bits(PI_BITS);
        assert_eq!(wrap_yaw(pi), Ok(pi));
        assert!(wrap_yaw(-pi).unwrap() > 0.0);
        assert!(wrap_yaw(8.0 * pi).unwrap().abs() < 1e-5);
        assert_eq!(wrap_yaw(f32::NAN), Err(EvalErr::NonFinite));
        assert_eq!(wrap_yaw(1.0e6), Err(EvalErr::Wrap));
    }

    #[test]
    fn linear_is_exact_at_keys_and_holds_after() {
        let p = Path { interp: INTERP_LINEAR, focus: false, keys: vec![key(0, 0.0, 0.0), key(10_000, 100.0, 1.0)] };
        assert_eq!(eval(&p, 0).unwrap().pos[0], 0.0);
        assert_eq!(eval(&p, 5_000_000).unwrap().pos[0], 50.0);
        let e = eval(&p, 20_000_000).unwrap();
        assert!(e.exhausted && e.pos[0] == 100.0);
    }

    #[test]
    fn centripetal_passes_through_keys_and_guards_divisors() {
        let pos = [[0.0f32, 0.0, 0.0], [10.0, 5.0, 0.0], [20.0, 0.0, 1.0], [30.0, 5.0, 0.0]];
        let k = centripetal_knots(&pos);
        let keys: Vec<Key> = (0..4).map(|i| Key { t_ms: i as u32 * 1000, pos: pos[i], rot: [0.0; 3], fov: 50.0, knot: k[i] }).collect();
        let p = Path { interp: INTERP_CENTRIPETAL, focus: false, keys };
        for (i, want) in pos.iter().enumerate().take(3) {
            let e = eval(&p, i as u64 * 1_000_000).unwrap();
            assert!(e.pos.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-3), "key {i}");
        }
        let mut bad = p.clone();
        bad.keys[2].knot = bad.keys[1].knot;
        assert_eq!(eval(&bad, 1_500_000), Err(EvalErr::Divisor));
    }
}
