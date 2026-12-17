// SPDX-License-Identifier: GPL-3.0-or-later
//! R32 M3/M4/M8: screenshot luma statistics from the mid-window stills
//! (`scene-<n>.png`, written by the launcher's own PNG writer: 8-bit RGB,
//! stored deflate blocks, no row filters). Pure and dependency-free: the
//! decoder accepts exactly that format (what the launcher writes) and returns
//! `None` for anything else, so a missing or foreign still is only a missing
//! statistic. No paths, no pixels ever leave this module: only numbers.

use serde::{Deserialize, Serialize};

/// Largest side accepted (the launcher writes at most 1280 px wide).
const MAX_SIDE: u32 = 8192;

/// An RGB picture (3 bytes per pixel, rows top to bottom).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pic {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u8>,
}

/// Decode a PNG written by `mbench_sweep::shot::encode_png`. `None` for
/// anything else (compressed, filtered, other colour types or sizes).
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

/// R32 M3: luma and bright/dark pixel shares of one still.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StillStats {
    /// Mean luma, 0..255 (BT.601: 0.299 R + 0.587 G + 0.114 B).
    pub mean_luma: f64,
    /// Share (0..1) of pixels with luma below 8.
    pub frac_lt8: f64,
    /// Share (0..1) of pixels with luma above 250.
    pub frac_gt250: f64,
    /// Share (0..1) of saturated-bright pixels: brightest channel >= 200 and chroma
    /// (max channel - min channel) >= 64.
    pub frac_saturated_bright: f64,
    /// R32 M8: the frame-generation state of the run that took the still
    /// (`None` when the run did not record `FrameGen.FGOutput`).
    #[serde(default)]
    pub frame_gen_on: Option<bool>,
}

/// R32 M3 thresholds (catalog section 1.2/4, warning-only).
pub const NIGHT_BLIND_MEAN_LUMA: f64 = 10.0;
pub const NIGHT_BLIND_DARK_FRAC: f64 = 0.95;
pub const NIGHT_CLIPPED_BRIGHT_FRAC: f64 = 0.20;
pub const DAY_TOO_DARK_MEAN_LUMA: f64 = 25.0;
/// Saturated-bright definition (brightest channel and chroma thresholds).
pub const SAT_BRIGHT_MIN_VALUE: f64 = 200.0;
pub const SAT_BRIGHT_MIN_CHROMA: f64 = 64.0;

fn r2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn r4(v: f64) -> f64 {
    (v * 10_000.0).round() / 10_000.0
}

/// Luma statistics of a decoded picture. An empty picture gives zero shares.
pub fn luma_stats(p: &Pic) -> StillStats {
    let n = p.px.len() / 3;
    if n == 0 {
        return StillStats { mean_luma: 0.0, frac_lt8: 0.0, frac_gt250: 0.0, frac_saturated_bright: 0.0, frame_gen_on: None };
    }
    let (mut sum, mut dark, mut bright, mut sat) = (0.0f64, 0u64, 0u64, 0u64);
    for rgb in p.px.as_chunks::<3>().0 {
        let (r, g, b) = (f64::from(rgb[0]), f64::from(rgb[1]), f64::from(rgb[2]));
        let luma = 0.299 * r + 0.587 * g + 0.114 * b;
        sum += luma;
        if luma < 8.0 {
            dark += 1;
        }
        if luma > 250.0 {
            bright += 1;
        }
        let max = f64::from(rgb[0].max(rgb[1]).max(rgb[2]));
        let min = f64::from(rgb[0].min(rgb[1]).min(rgb[2]));
        if max >= SAT_BRIGHT_MIN_VALUE && max - min >= SAT_BRIGHT_MIN_CHROMA {
            sat += 1;
        }
    }
    let n = n as f64;
    StillStats { mean_luma: r2(sum / n), frac_lt8: r4(dark as f64 / n), frac_gt250: r4(bright as f64 / n), frac_saturated_bright: r4(sat as f64 / n), frame_gen_on: None }
}

/// Decode a PNG and compute its luma statistics (`None` for any other PNG).
pub fn stats_from_png(b: &[u8]) -> Option<StillStats> {
    decode_png(b).map(|p| luma_stats(&p))
}

/// R32 M3: warning codes of one still, given the scene's day/night period.
/// `None` period (unclassified clock or older packs) still applies the dark /
/// clipped checks (except `DAY_TOO_DARK`, which needs a known day pin).
pub fn still_warnings(s: &StillStats, night_or_unknown: bool, day: bool) -> Vec<&'static str> {
    let mut out = Vec::new();
    if night_or_unknown && (s.mean_luma < NIGHT_BLIND_MEAN_LUMA || s.frac_lt8 > NIGHT_BLIND_DARK_FRAC) {
        out.push("NIGHT_BLIND");
    }
    if night_or_unknown && s.frac_gt250 > NIGHT_CLIPPED_BRIGHT_FRAC {
        out.push("NIGHT_CLIPPED");
    }
    if day && s.mean_luma < DAY_TOO_DARK_MEAN_LUMA {
        out.push("DAY_TOO_DARK");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crc32(data: &[u8]) -> u32 {
        let mut c = 0xFFFF_FFFFu32;
        for &b in data {
            c ^= u32::from(b);
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            }
        }
        !c
    }

    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]) {
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        let mut c = Vec::with_capacity(4 + body.len());
        c.extend_from_slice(kind);
        c.extend_from_slice(body);
        out.extend_from_slice(&c);
        out.extend_from_slice(&crc32(&c).to_be_bytes());
    }

    /// Test-only copy of the launcher's stored-block PNG writer.
    fn png(w: u32, h: u32, px: &[u8]) -> Vec<u8> {
        let row = w as usize * 3;
        let mut raw = Vec::new();
        for y in 0..h as usize {
            raw.push(0);
            raw.extend_from_slice(&px[y * row..(y + 1) * row]);
        }
        let mut z = vec![0x78, 0x01];
        for b in raw.chunks(65535) {
            z.push(1);
            z.extend_from_slice(&(b.len() as u16).to_le_bytes());
            z.extend_from_slice(&(!(b.len() as u16)).to_le_bytes());
            z.extend_from_slice(b);
        }
        let (mut a, mut s) = (1u32, 0u32);
        for &b in &raw {
            a = (a + u32::from(b)) % 65521;
            s = (s + a) % 65521;
        }
        z.extend_from_slice(&((s << 16) | a).to_be_bytes());
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&w.to_be_bytes());
        ihdr.extend_from_slice(&h.to_be_bytes());
        ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
        chunk(&mut out, b"IHDR", &ihdr);
        chunk(&mut out, b"IDAT", &z);
        chunk(&mut out, b"IEND", &[]);
        out
    }

    #[test]
    fn decodes_and_measures_dark_bright_and_saturated_pixels() {
        // 2x2: black, white, saturated red, mid grey (128,128,128).
        let px = [0, 0, 0, 255, 255, 255, 255, 0, 0, 128, 128, 128];
        let p = decode_png(&png(2, 2, &px)).unwrap();
        assert_eq!((p.w, p.h, p.px.len()), (2, 2, 12));
        let s = luma_stats(&p);
        // Luma: 0, 255, 76.245, 128.
        assert!((s.mean_luma - (((0.0f64 + 255.0 + 76.245 + 128.0) / 4.0) * 100.0).round() / 100.0).abs() < 1e-9, "{s:?}");
        assert_eq!(s.frac_lt8, 0.25);
        assert_eq!(s.frac_gt250, 0.25);
        assert_eq!(s.frac_saturated_bright, 0.25, "only the red pixel is bright and saturated");
        assert_eq!(s.frame_gen_on, None);
    }

    #[test]
    fn near_black_full_white_and_bad_pngs() {
        let black = stats_from_png(&png(4, 4, &[0u8; 48])).unwrap();
        assert_eq!(black.mean_luma, 0.0);
        assert_eq!(black.frac_lt8, 1.0);
        assert_eq!(black.frac_gt250, 0.0);
        let white = stats_from_png(&png(4, 4, &[255u8; 48])).unwrap();
        assert_eq!(white.mean_luma, 255.0);
        assert_eq!(white.frac_gt250, 1.0);
        assert_eq!(white.frac_saturated_bright, 0.0, "white has no chroma");
        assert!(stats_from_png(b"not a png").is_none());
        assert!(stats_from_png(b"\x89PNG\r\n\x1a\n").is_none());
        let mut bad = png(2, 1, &[1, 2, 3, 4, 5, 6]);
        let n = bad.len();
        bad[n - 1] ^= 0xff; // corrupt IEND CRC only (ignored structurally)
        assert!(decode_png(&bad).is_some());
        let mut wrong_filter = png(1, 1, &[10, 20, 30]);
        // zlib header (2) + stored block header (5) + filter byte: the 8th byte of the IDAT body.
        let pos = wrong_filter.windows(4).position(|w| w == b"IDAT").unwrap() + 4 + 7;
        assert_eq!(wrong_filter[pos], 0, "filter byte of the stored row");
        wrong_filter[pos] = 1;
        assert!(decode_png(&wrong_filter).is_none(), "filtered rows are refused");
    }

    #[test]
    fn warning_thresholds_are_strict() {
        let st = |mean, lt8, gt250| StillStats { mean_luma: mean, frac_lt8: lt8, frac_gt250: gt250, frac_saturated_bright: 0.0, frame_gen_on: None };
        assert_eq!(still_warnings(&st(10.0, 0.0, 0.0), true, false), Vec::<&str>::new(), "mean 10 is not blind");
        assert_eq!(still_warnings(&st(9.99, 0.0, 0.0), true, false), vec!["NIGHT_BLIND"]);
        assert_eq!(still_warnings(&st(50.0, 0.96, 0.0), true, false), vec!["NIGHT_BLIND"]);
        assert_eq!(still_warnings(&st(50.0, 0.95, 0.0), true, false), Vec::<&str>::new(), "0.95 is not over");
        assert_eq!(still_warnings(&st(50.0, 0.0, 0.21), true, false), vec!["NIGHT_CLIPPED"]);
        assert_eq!(still_warnings(&st(50.0, 0.0, 0.20), true, false), Vec::<&str>::new());
        assert_eq!(still_warnings(&st(24.9, 0.0, 0.0), false, true), vec!["DAY_TOO_DARK"]);
        assert_eq!(still_warnings(&st(25.0, 0.0, 0.0), false, true), Vec::<&str>::new());
        // A white day still is not NIGHT_CLIPPED even with frac_gt250 1.0.
        assert_eq!(still_warnings(&st(255.0, 0.0, 1.0), false, true), Vec::<&str>::new());
        // Unknown period: dark checks apply, DAY_TOO_DARK never does.
        assert_eq!(still_warnings(&st(5.0, 0.99, 0.5), true, false), vec!["NIGHT_BLIND", "NIGHT_CLIPPED"]);
    }
}
