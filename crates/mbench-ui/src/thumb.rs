// SPDX-License-Identifier: GPL-3.0-or-later
//! Vector tiles for packs and scenes: flat shapes in a 100 x 60 box, drawn by
//! the window code with GDI. No game images are shipped or read.

use crate::args::Pack;
use crate::theme::rgb;

pub const W: i32 = 100;
pub const H: i32 = 60;

#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    Rect(i32, i32, i32, i32),
    Ellipse(i32, i32, i32, i32),
    Poly(Vec<(i32, i32)>),
    Line(i32, i32, i32, i32),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Prim {
    pub shape: Shape,
    pub color: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Vista,
    Spin,
    Town,
    Road,
    City,
    Explosion,
    Dolly,
    Flight,
}

/// The tile kind of a scene name from the pack tables.
pub fn kind_of_scene(name: &str) -> Kind {
    match name {
        "vista-spin" | "pan" => Kind::Spin,
        "town-dolly" => Kind::Town,
        "dolly" => Kind::Dolly,
        "road-flight" => Kind::Road,
        "flight" => Kind::Flight,
        "city-traffic" | "city-heavy" => Kind::City,
        "fx-port" => Kind::Explosion,
        _ => Kind::Vista,
    }
}

pub fn kind_of_pack(p: Pack) -> Kind {
    match p {
        Pack::V02 | Pack::V02NightFlight => Kind::Flight,
        Pack::V02Drive | Pack::V02DriveFast | Pack::V02DriveCity | Pack::V02NightHighway | Pack::V02NightCity => Kind::Road,
        Pack::V02Fx | Pack::V02Combat | Pack::V02NightFx => Kind::Explosion,
        Pack::V02SkyDay | Pack::V02SkyNight => Kind::City,
        Pack::V01Full => Kind::Vista,
        Pack::V01Quick => Kind::Road,
        Pack::MotionPan => Kind::Spin,
        Pack::MotionDolly => Kind::Dolly,
        Pack::MotionFlight => Kind::Flight,
        Pack::Explosions => Kind::Explosion,
    }
}

/// Sky and ground colours behind the shapes (top, bottom).
pub fn backdrop(k: Kind) -> (u32, u32) {
    match k {
        Kind::Vista | Kind::Spin => (rgb(58, 96, 150), rgb(40, 74, 62)),
        Kind::Town | Kind::Dolly => (rgb(96, 120, 150), rgb(70, 66, 62)),
        Kind::Road | Kind::Flight => (rgb(70, 110, 168), rgb(54, 56, 64)),
        Kind::City => (rgb(52, 56, 90), rgb(34, 36, 48)),
        Kind::Explosion => (rgb(40, 30, 40), rgb(60, 40, 36)),
    }
}

fn r(x: i32, y: i32, w: i32, h: i32, c: u32) -> Prim {
    Prim { shape: Shape::Rect(x, y, w, h), color: c }
}
fn e(x: i32, y: i32, w: i32, h: i32, c: u32) -> Prim {
    Prim { shape: Shape::Ellipse(x, y, w, h), color: c }
}
fn p(pts: &[(i32, i32)], c: u32) -> Prim {
    Prim { shape: Shape::Poly(pts.to_vec()), color: c }
}
fn l(x0: i32, y0: i32, x1: i32, y1: i32, c: u32) -> Prim {
    Prim { shape: Shape::Line(x0, y0, x1, y1), color: c }
}

/// The shapes of one tile, back to front, over the backdrop.
pub fn tile(k: Kind) -> Vec<Prim> {
    let white = rgb(235, 240, 250);
    let sun = rgb(255, 214, 120);
    match k {
        Kind::Vista => vec![e(70, 8, 16, 16, sun), p(&[(0, 40), (22, 14), (42, 36), (60, 20), (80, 40), (100, 30), (100, 60), (0, 60)], rgb(88, 110, 140)), p(&[(0, 50), (30, 32), (55, 48), (100, 38), (100, 60), (0, 60)], rgb(52, 92, 72))],
        Kind::Spin => vec![p(&[(0, 46), (24, 24), (50, 44), (74, 26), (100, 46), (100, 60), (0, 60)], rgb(52, 92, 72)), e(30, 10, 40, 40, white), e(34, 14, 32, 32, backdrop(Kind::Spin).0), p(&[(62, 12), (74, 18), (64, 24)], white), r(46, 26, 8, 8, white)],
        Kind::Town => vec![r(6, 26, 18, 34, rgb(150, 130, 112)), r(28, 18, 20, 42, rgb(176, 150, 124)), r(52, 30, 16, 30, rgb(140, 120, 104)), r(72, 22, 22, 38, rgb(168, 142, 120)), r(33, 26, 4, 5, sun), r(40, 26, 4, 5, sun), r(78, 30, 4, 5, sun)],
        Kind::Dolly => vec![r(0, 44, 100, 16, rgb(70, 66, 62)), r(8, 22, 20, 28, rgb(150, 130, 112)), r(72, 22, 20, 28, rgb(168, 142, 120)), r(40, 30, 20, 20, white), r(44, 34, 12, 12, rgb(40, 44, 56)), l(2, 56, 98, 56, rgb(240, 200, 90))],
        Kind::Road => vec![p(&[(44, 22), (56, 22), (96, 60), (4, 60)], rgb(40, 42, 50)), l(50, 24, 50, 30, white), l(50, 36, 50, 46, white), l(50, 52, 50, 60, white), e(12, 6, 14, 14, sun)],
        Kind::Flight => vec![p(&[(44, 28), (56, 28), (90, 60), (10, 60)], rgb(40, 42, 50)), p(&[(50, 8), (62, 22), (50, 18), (38, 22)], white), l(50, 28, 50, 60, rgb(240, 200, 90))],
        Kind::City => vec![r(4, 20, 14, 40, rgb(70, 74, 110)), r(22, 8, 16, 52, rgb(84, 88, 128)), r(42, 24, 14, 36, rgb(70, 74, 110)), r(60, 12, 16, 48, rgb(84, 88, 128)), r(80, 28, 16, 32, rgb(70, 74, 110)), r(0, 50, 100, 10, rgb(30, 32, 40)), r(10, 52, 12, 5, rgb(255, 120, 100)), r(56, 53, 12, 5, white), r(78, 52, 12, 5, rgb(255, 214, 120))],
        Kind::Explosion => vec![p(&[(50, 4), (58, 22), (78, 12), (68, 30), (96, 34), (70, 42), (82, 58), (58, 48), (50, 58), (42, 48), (18, 58), (30, 42), (4, 34), (32, 30), (22, 12), (42, 22)], rgb(255, 150, 60)), p(&[(50, 16), (56, 28), (70, 28), (58, 36), (62, 48), (50, 40), (38, 48), (42, 36), (30, 28), (44, 28)], rgb(255, 224, 120))],
    }
}

// ---------- real card art (P4): five captured scenes, 480 x 270, top-down 24-bit BGR ----------

/// Width of every embedded card capture.
pub const ART_W: u32 = 480;
/// Height of every embedded card capture.
pub const ART_H: u32 = 270;
/// Bytes in one card capture (480 * 270 * 3).
pub const ART_BYTES: usize = (ART_W as usize) * (ART_H as usize) * 3;

/// One embedded card capture: raw top-down 24-bit BGR pixels, `w` x `h`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Art {
    pub bytes: &'static [u8],
    pub w: u32,
    pub h: u32,
}

const ART_FLIGHT_HIGHWAY: &[u8] = include_bytes!("../assets/cards/flight-highway.bgr");
const ART_CITY_NIGHT: &[u8] = include_bytes!("../assets/cards/city-night.bgr");
const ART_CITY_ROAD: &[u8] = include_bytes!("../assets/cards/city-road.bgr");
const ART_EXPLOSIONS: &[u8] = include_bytes!("../assets/cards/explosions.bgr");
const ART_DRIVE_BRIDGE: &[u8] = include_bytes!("../assets/cards/drive-bridge.bgr");

fn art(bytes: &'static [u8]) -> Art {
    Art { bytes, w: ART_W, h: ART_H }
}

/// The card picture of a benchmark pack; `None` only for an unknown pack.
pub fn pack_art(pack: Pack) -> Option<Art> {
    Some(match pack {
        Pack::V02 => art(ART_FLIGHT_HIGHWAY),
        Pack::V02Drive | Pack::V02DriveFast | Pack::V02DriveCity | Pack::V02NightHighway | Pack::V02NightCity => art(ART_DRIVE_BRIDGE),
        Pack::V02Fx | Pack::V02Combat | Pack::V02NightFx | Pack::Explosions => art(ART_EXPLOSIONS),
        Pack::V02NightFlight | Pack::V02SkyNight => art(ART_CITY_NIGHT),
        Pack::V02SkyDay => art(ART_CITY_ROAD),
        Pack::V01Full => art(ART_CITY_NIGHT),
        Pack::V01Quick => art(ART_FLIGHT_HIGHWAY),
        Pack::MotionPan => art(ART_CITY_NIGHT),
        Pack::MotionDolly => art(ART_CITY_ROAD),
        Pack::MotionFlight => art(ART_FLIGHT_HIGHWAY),
    })
}

/// The card picture of a scene table key or label (`flight-hwy`, `Close explosions`, ...).
/// Unknown flight-like keys get a stable pick among the three flight captures; anything
/// else unknown gives `None`.
pub fn scene_art(scene_key: &str) -> Option<Art> {
    let key: String = scene_key
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c == ' ' || c == '_' { '-' } else { c })
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    let key = key.trim_matches('-');
    let flight = |which: usize| match which {
        0 => art(ART_FLIGHT_HIGHWAY),
        1 => art(ART_CITY_NIGHT),
        _ => art(ART_CITY_ROAD),
    };
    Some(match key {
        "flight-hwy" | "flight-highway" | "flight-1" | "sanity-spin" | "flight" | "motion-flight" | "vista-static" => art(ART_FLIGHT_HIGHWAY),
        "flight-city-entry" | "flight-2" | "city-night" | "city-heavy" | "vista-spin" | "pan" | "night-pan-1" | "night-pan-3" | "night-city-telephoto" => art(ART_CITY_NIGHT),
        "flight-low-square" | "flight-3" | "city-road" | "road-flight" | "city-traffic" | "city-pan-1" | "city-pan-3" | "city-telephoto" => art(ART_CITY_ROAD),
        "drive" | "drive-highway-fast" | "drive-city" | "drive-bridge" | "dolly" | "town-dolly" => art(ART_DRIVE_BRIDGE),
        "combat" | "fx-port" | "explosions" | "explosion" | "close-explosions" | "fx" => art(ART_EXPLOSIONS),
        _ => {
            if key.contains("explosion") || key.contains("combat") {
                art(ART_EXPLOSIONS)
            } else if key.contains("drive") {
                art(ART_DRIVE_BRIDGE)
            } else if key.contains("flight") {
                // Deterministic fallback for a flight scene without a named capture.
                let sum: usize = key.bytes().map(usize::from).sum();
                flight(sum % 3)
            } else {
                return None;
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::args::{scene_name, ALL};

    fn inside(prim: &Prim) -> bool {
        let ok = |x: i32, y: i32| (0..=W).contains(&x) && (0..=H).contains(&y);
        match &prim.shape {
            Shape::Rect(x, y, w, h) | Shape::Ellipse(x, y, w, h) => ok(*x, *y) && ok(x + w, y + h),
            Shape::Poly(v) => v.len() >= 3 && v.iter().all(|&(x, y)| ok(x, y)),
            Shape::Line(a, b, c, d) => ok(*a, *b) && ok(*c, *d),
        }
    }

    #[test]
    fn every_kind_has_shapes_inside_the_tile() {
        for k in [Kind::Vista, Kind::Spin, Kind::Town, Kind::Road, Kind::City, Kind::Explosion, Kind::Dolly, Kind::Flight] {
            let t = tile(k);
            assert!(t.len() >= 2, "{k:?}");
            assert!(t.iter().all(inside), "{k:?}");
        }
    }

    #[test]
    fn every_pack_and_scene_maps_to_a_kind() {
        for p in ALL {
            let _ = kind_of_pack(p);
            for i in 1..=p.scene_names().len() as u32 {
                let _ = kind_of_scene(scene_name(p, i));
            }
        }
        assert_eq!(kind_of_pack(Pack::Explosions), Kind::Explosion);
        assert_eq!(kind_of_scene("city-traffic"), Kind::City);
        assert_eq!(kind_of_scene("unknown"), Kind::Vista);
    }

    #[test]
    fn every_card_capture_is_the_exact_raw_size() {
        for bytes in [ART_FLIGHT_HIGHWAY, ART_CITY_NIGHT, ART_CITY_ROAD, ART_EXPLOSIONS, ART_DRIVE_BRIDGE] {
            assert_eq!(bytes.len(), ART_BYTES, "480 x 270 x 3 bytes");
        }
        assert_eq!(ART_W * ART_H * 3, 388_800);
        // The asset folder holds exactly those five .bgr captures, each the exact size.
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets").join("cards");
        let mut names: Vec<String> = std::fs::read_dir(&dir).expect("assets/cards").flatten().filter_map(|e| e.file_name().into_string().ok()).filter(|n| n.ends_with(".bgr")).collect();
        names.sort();
        assert_eq!(names, ["city-night.bgr", "city-road.bgr", "drive-bridge.bgr", "explosions.bgr", "flight-highway.bgr"]);
        for n in &names {
            let len = std::fs::metadata(dir.join(n)).unwrap().len();
            assert_eq!(len, ART_BYTES as u64, "{n}");
        }
    }

    #[test]
    fn card_art_maps_packs_and_scenes() {
        for p in crate::args::EVERY {
            let a = pack_art(p).unwrap_or_else(|| panic!("pack {p:?} has no card art"));
            assert_eq!((a.w, a.h, a.bytes.len()), (ART_W, ART_H, ART_BYTES));
        }
        assert_eq!(pack_art(Pack::V02).unwrap().bytes, ART_FLIGHT_HIGHWAY);
        assert_eq!(pack_art(Pack::V02Drive).unwrap().bytes, ART_DRIVE_BRIDGE);
        assert_eq!(pack_art(Pack::V02DriveFast).unwrap().bytes, ART_DRIVE_BRIDGE);
        assert_eq!(pack_art(Pack::V02Fx).unwrap().bytes, ART_EXPLOSIONS);
        assert_eq!(pack_art(Pack::Explosions).unwrap().bytes, ART_EXPLOSIONS);
        // Scene table keys and human labels both resolve.
        assert_eq!(scene_art("flight-hwy").unwrap().bytes, ART_FLIGHT_HIGHWAY);
        assert_eq!(scene_art("flight-city-entry").unwrap().bytes, ART_CITY_NIGHT);
        assert_eq!(scene_art("flight-low-square").unwrap().bytes, ART_CITY_ROAD);
        assert_eq!(scene_art("flight hwy").unwrap().bytes, ART_FLIGHT_HIGHWAY);
        assert_eq!(scene_art("drive").unwrap().bytes, ART_DRIVE_BRIDGE);
        assert_eq!(scene_art("Drive").unwrap().bytes, ART_DRIVE_BRIDGE);
        assert_eq!(scene_art("drive-highway-fast").unwrap().bytes, ART_DRIVE_BRIDGE);
        assert_eq!(scene_art("combat").unwrap().bytes, ART_EXPLOSIONS);
        assert_eq!(scene_art("Close explosions").unwrap().bytes, ART_EXPLOSIONS);
        assert_eq!(scene_art("fx-port").unwrap().bytes, ART_EXPLOSIONS);
        // Every scene of every pack resolves.
        for p in crate::args::EVERY {
            for i in 1..=p.scene_names().len() as u32 {
                let name = crate::args::scene_name(p, i);
                assert!(scene_art(name).is_some(), "{p:?} scene {name}");
            }
        }
    }

    #[test]
    fn unknown_scenes_have_no_art_and_flight_fallback_is_deterministic() {
        assert!(scene_art("").is_none());
        assert!(scene_art("unknown").is_none());
        assert!(scene_art("not a scene").is_none());
        let a = scene_art("mystery-flight").expect("flight-ish fallback");
        let b = scene_art("mystery-flight").unwrap();
        assert_eq!(a, b);
        assert!(a.bytes == ART_FLIGHT_HIGHWAY || a.bytes == ART_CITY_NIGHT || a.bytes == ART_CITY_ROAD);
        assert_eq!(scene_art("mystery-flight").unwrap().bytes, a.bytes);
    }
}
