// SPDX-License-Identifier: GPL-3.0-or-later
//! W4: the picture-compare slider of the Compare view. Pure logic: read the
//! per-scene screenshots a run folder holds (`scene-<n>.png`, written by the
//! launcher's own PNG writer: 8-bit RGB, stored deflate, no filters), join
//! run A and run B, and draw A left of a draggable divider and B right of it.
//! The window code only blits the result. Nothing is read outside the two run
//! folders and nothing leaves the machine.

use std::path::{Path, PathBuf};

/// An RGB picture (3 bytes per pixel, top to bottom).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pic {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u8>,
}

const MAX_SIDE: u32 = 8192;

/// Decode a PNG written by `mbench_sweep::shot::encode_png`. `None` for anything else
/// (compressed, filtered, other colour types): the slider then shows no picture.
pub fn decode_png(b: &[u8]) -> Option<Pic> {
    if b.get(..8)? != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    let (mut i, mut hdr, mut idat) = (8usize, None, Vec::new());
    while i + 8 <= b.len() {
        let len = u32::from_be_bytes(b[i..i + 4].try_into().ok()?) as usize;
        let kind = &b[i + 4..i + 8];
        let body = b.get(i + 8..i + 8 + len)?;
        match kind {
            b"IHDR" if len == 13 => hdr = Some((u32::from_be_bytes(body[0..4].try_into().ok()?), u32::from_be_bytes(body[4..8].try_into().ok()?), body[8], body[9], body[12])),
            b"IDAT" => idat.extend_from_slice(body),
            b"IEND" => break,
            _ => {}
        }
        i += 12 + len;
    }
    let (w, h, depth, color, interlace) = hdr?;
    if depth != 8 || color != 2 || interlace != 0 || w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
        return None;
    }
    // zlib with stored blocks only.
    let mut z = idat.get(2..)?;
    let mut raw = Vec::new();
    loop {
        let head = *z.first()?;
        if head & 6 != 0 {
            return None;
        }
        let (len, nlen) = (u16::from_le_bytes(z.get(1..3)?.try_into().ok()?), u16::from_le_bytes(z.get(3..5)?.try_into().ok()?));
        if len != !nlen {
            return None;
        }
        raw.extend_from_slice(z.get(5..5 + len as usize)?);
        z = &z[5 + len as usize..];
        if head & 1 == 1 {
            break;
        }
    }
    let row = w as usize * 3;
    if raw.len() != (row + 1) * h as usize {
        return None;
    }
    let mut px = Vec::with_capacity(row * h as usize);
    for line in raw.chunks(row + 1) {
        if line[0] != 0 {
            return None;
        }
        px.extend_from_slice(&line[1..]);
    }
    Some(Pic { w, h, px })
}

/// The scene numbers of the screenshots in a run folder, with their paths, in scene order.
pub fn scene_files(run: &Path) -> Vec<(u32, PathBuf)> {
    let Ok(rd) = std::fs::read_dir(run) else { return Vec::new() };
    let mut v: Vec<(u32, PathBuf)> = rd
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            let n = name.strip_prefix("scene-")?.strip_suffix(".png")?.parse::<u32>().ok()?;
            Some((n, e.path()))
        })
        .collect();
    v.sort();
    v
}

/// Scene numbers that both runs have a screenshot for.
pub fn shared_scenes(a: &[(u32, PathBuf)], b: &[(u32, PathBuf)]) -> Vec<u32> {
    a.iter().map(|x| x.0).filter(|n| b.iter().any(|y| y.0 == *n)).collect()
}

/// The divider position (0.0 = all B, 1.0 = all A) for a mouse x over `[x0, x0 + w)`.
pub fn frac_at(x: i32, x0: i32, w: i32) -> f32 {
    if w <= 0 {
        return 0.5;
    }
    ((x - x0) as f32 / w as f32).clamp(0.0, 1.0)
}

/// The size `a` is drawn at inside `w` x `h`, keeping its shape (nearest-neighbour fit).
pub fn fit(src_w: u32, src_h: u32, w: u32, h: u32) -> (u32, u32) {
    if src_w == 0 || src_h == 0 || w == 0 || h == 0 {
        return (0, 0);
    }
    let s = (w as f64 / src_w as f64).min(h as f64 / src_h as f64);
    (((src_w as f64 * s) as u32).max(1), ((src_h as f64 * s) as u32).max(1))
}

/// Where one picture lands inside the `w` x `h` output: (width, height, x offset, y offset).
fn placement(p: &Pic, w: u32, h: u32) -> (u32, u32, i32, i32) {
    let (fw, fh) = fit(p.w, p.h, w, h);
    (fw, fh, (w as i32 - fw as i32) / 2, (h as i32 - fh as i32) / 2)
}

/// One output pixel from `p` placed at `place` (nearest neighbour); `None` in the letterbox.
fn sample(p: &Pic, place: (u32, u32, i32, i32), x: i32, y: i32) -> Option<[u8; 3]> {
    let (fw, fh, ox, oy) = place;
    if fw == 0 || fh == 0 || p.w == 0 || p.h == 0 || x < ox || y < oy || x >= ox + fw as i32 || y >= oy + fh as i32 {
        return None;
    }
    let u = (((x - ox) as u64 * p.w as u64) / fw as u64).min(p.w as u64 - 1) as usize;
    let v = (((y - oy) as u64 * p.h as u64) / fh as u64).min(p.h as u64 - 1) as usize;
    let s = (v * p.w as usize + u).checked_mul(3)?;
    let px = p.px.get(s..s + 3)?;
    Some([px[2], px[1], px[0]])
}

/// The letterbox colour, the theme's sunken background in BGR (Windows DIB order).
fn letterbox_bgr() -> [u8; 3] {
    let c = crate::theme::BG_SUNKEN;
    [(c >> 16) as u8, (c >> 8) as u8, c as u8]
}

/// A `w` x `h` picture: the left `frac` of it from `a`, the rest from `b`, each fitted
/// inside the output keeping its own aspect ratio (nearest neighbour, centred) with the
/// leftover letterbox filled with the theme's background black and a 2 px white divider
/// line. Returns BGR bytes (Windows DIB order).
pub fn composite_bgr(a: &Pic, b: &Pic, frac: f32, w: u32, h: u32) -> Vec<u8> {
    let split = (frac.clamp(0.0, 1.0) * w as f32) as u32;
    let mut out = vec![0u8; w as usize * h as usize * 3];
    let (pa, pb) = (placement(a, w, h), placement(b, w, h));
    let box_color = letterbox_bgr();
    for y in 0..h {
        for x in 0..w {
            let line = frac > 0.0 && frac < 1.0 && x + 1 >= split && x <= split;
            let (p, place) = if x < split { (a, pa) } else { (b, pb) };
            let d = ((y * w + x) * 3) as usize;
            let c = if line { [255, 255, 255] } else { sample(p, place, x as i32, y as i32).unwrap_or(box_color) };
            out[d..d + 3].copy_from_slice(&c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pic(w: u32, h: u32, rgb: [u8; 3]) -> Pic {
        Pic { w, h, px: (0..w * h).flat_map(|_| rgb).collect() }
    }

    fn png_of(p: &Pic) -> Vec<u8> {
        mbench_sweep::shot::encode_png(&mbench_sweep::shot::Rgb { w: p.w, h: p.h, px: p.px.clone() })
    }

    #[test]
    fn png_round_trips_the_launcher_writer() {
        let mut p = pic(3, 2, [1, 2, 3]);
        p.px[0..3].copy_from_slice(&[200, 100, 50]);
        assert_eq!(decode_png(&png_of(&p)), Some(p));
        assert_eq!(decode_png(b"not a png"), None);
        let mut bad = png_of(&pic(2, 2, [0, 0, 0]));
        bad[24] = 16; // bit depth
        assert_eq!(decode_png(&bad), None);
    }

    #[test]
    fn divider_shows_a_left_and_b_right() {
        // Same aspect as the 20x4 output so both pictures fill it (no letterbox).
        let (a, b) = (pic(10, 2, [255, 0, 0]), pic(10, 2, [0, 0, 255]));
        let out = composite_bgr(&a, &b, 0.5, 20, 4);
        let at = |x: usize| [out[x * 3], out[x * 3 + 1], out[x * 3 + 2]];
        assert_eq!(at(2), [0, 0, 255], "A is red: BGR order");
        assert_eq!(at(18), [255, 0, 0], "B is blue");
        assert_eq!(at(10), [255, 255, 255], "the divider line");
        let all_b = composite_bgr(&a, &b, 0.0, 20, 4);
        assert_eq!(&all_b[0..3], &[255, 0, 0]);
        let all_a = composite_bgr(&a, &b, 1.0, 20, 4);
        assert_eq!(&all_a[57..60], &[0, 0, 255]);
    }

    #[test]
    fn different_aspect_ratios_are_fitted_and_letterboxed_not_stretched() {
        let box_c = letterbox_bgr();
        // A is 5:1 (fills 20x4), B is 1:1 (fits 4x4, centred at x=8..12).
        let a = pic(10, 2, [255, 0, 0]);
        let b = pic(8, 8, [0, 0, 255]);
        let out = composite_bgr(&a, &b, 0.5, 20, 4);
        let at = |x: usize, y: usize| {
            let i = (y * 20 + x) * 3;
            [out[i], out[i + 1], out[i + 2]]
        };
        assert_eq!(at(2, 0), [0, 0, 255], "A fills the left side");
        assert_eq!(at(8, 2), [0, 0, 255], "still A left of the divider");
        assert_eq!(at(11, 2), [255, 0, 0], "B's square is inside its fitted box (x=11)");
        assert_eq!(at(18, 0), box_c, "right of B's square is letterbox, not stretched pixels");
        assert_eq!(at(18, 3), box_c);
        assert_eq!(at(10, 0), [255, 255, 255], "the divider line");

        // The other way round: A is the square (letterboxed on the left side), B fills.
        let out = composite_bgr(&b, &a, 0.75, 20, 4);
        let at = |x: usize, y: usize| {
            let i = (y * 20 + x) * 3;
            [out[i], out[i + 1], out[i + 2]]
        };
        assert_eq!(at(2, 0), box_c, "left of A's square is letterbox");
        assert_eq!(at(10, 2), [255, 0, 0], "A's square (blue) at x=10");
        assert_eq!(at(18, 2), [0, 0, 255], "B (red) fills the right side");
        assert_eq!(at(15, 0), [255, 255, 255], "divider at 75 %");
    }

    #[test]
    fn drag_position_is_clamped_and_files_are_matched() {
        assert_eq!(frac_at(50, 100, 200), 0.0);
        assert_eq!(frac_at(200, 100, 200), 0.5);
        assert_eq!(frac_at(900, 100, 200), 1.0);
        assert_eq!(frac_at(5, 0, 0), 0.5);
        assert_eq!(fit(1280, 720, 640, 640), (640, 360));
        assert_eq!(fit(0, 720, 640, 640), (0, 0));
        let t = mbench_testkit::temp();
        let (da, db) = (t.path().join("a"), t.path().join("b"));
        for (d, n) in [("a", [0, 1, 2]), ("b", [1, 2, 3])] {
            for i in n {
                mbench_testkit::put(t.path(), &format!("{d}/scene-{i}.png"), b"x");
            }
        }
        mbench_testkit::put(t.path(), "a/scene-x.png", b"x");
        mbench_testkit::put(t.path(), "a/scene-3x.png", b"x");
        let (fa, fb) = (scene_files(&da), scene_files(&db));
        assert_eq!(fa.len(), 3, "sorted, parseable scene numbers only");
        assert_eq!(fa.iter().map(|x| x.0).collect::<Vec<_>>(), vec![0, 1, 2]);
        assert_eq!(shared_scenes(&fa, &fb), vec![1, 2], "in A's scene order");
        assert_eq!(shared_scenes(&fa, &[]), Vec::<u32>::new());
    }
}
