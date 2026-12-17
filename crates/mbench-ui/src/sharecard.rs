// SPDX-License-Identifier: GPL-3.0-or-later
//! R24 S7: the PNG share card (MVP 0, no server). A fixed-size image drawn
//! pixel by pixel with an embedded 5x7 font, from a [`ShareDoc`]: so it can only
//! show what the share file already holds (score, numbers, hardware names).

use mbench_score::share::ShareDoc;
use mbench_sweep::shot::Rgb;

/// Columns of the classic 5x7 font for ' '..='Z' (bit 0 = top row).
const FONT: [[u8; 5]; 59] = [
    [0x00, 0x00, 0x00, 0x00, 0x00],
    [0x00, 0x00, 0x5F, 0x00, 0x00],
    [0x00, 0x07, 0x00, 0x07, 0x00],
    [0x14, 0x7F, 0x14, 0x7F, 0x14],
    [0x24, 0x2A, 0x7F, 0x2A, 0x12],
    [0x23, 0x13, 0x08, 0x64, 0x62],
    [0x36, 0x49, 0x56, 0x20, 0x50],
    [0x00, 0x08, 0x07, 0x03, 0x00],
    [0x00, 0x1C, 0x22, 0x41, 0x00],
    [0x00, 0x41, 0x22, 0x1C, 0x00],
    [0x2A, 0x1C, 0x7F, 0x1C, 0x2A],
    [0x08, 0x08, 0x3E, 0x08, 0x08],
    [0x00, 0x80, 0x70, 0x30, 0x00],
    [0x08, 0x08, 0x08, 0x08, 0x08],
    [0x00, 0x00, 0x60, 0x60, 0x00],
    [0x20, 0x10, 0x08, 0x04, 0x02],
    [0x3E, 0x51, 0x49, 0x45, 0x3E],
    [0x00, 0x42, 0x7F, 0x40, 0x00],
    [0x72, 0x49, 0x49, 0x49, 0x46],
    [0x21, 0x41, 0x49, 0x4D, 0x33],
    [0x18, 0x14, 0x12, 0x7F, 0x10],
    [0x27, 0x45, 0x45, 0x45, 0x39],
    [0x3C, 0x4A, 0x49, 0x49, 0x31],
    [0x41, 0x21, 0x11, 0x09, 0x07],
    [0x36, 0x49, 0x49, 0x49, 0x36],
    [0x46, 0x49, 0x49, 0x29, 0x1E],
    [0x00, 0x00, 0x14, 0x00, 0x00],
    [0x00, 0x40, 0x34, 0x00, 0x00],
    [0x00, 0x08, 0x14, 0x22, 0x41],
    [0x14, 0x14, 0x14, 0x14, 0x14],
    [0x00, 0x41, 0x22, 0x14, 0x08],
    [0x02, 0x01, 0x59, 0x09, 0x06],
    [0x3E, 0x41, 0x5D, 0x59, 0x4E],
    [0x7C, 0x12, 0x11, 0x12, 0x7C],
    [0x7F, 0x49, 0x49, 0x49, 0x36],
    [0x3E, 0x41, 0x41, 0x41, 0x22],
    [0x7F, 0x41, 0x41, 0x41, 0x3E],
    [0x7F, 0x49, 0x49, 0x49, 0x41],
    [0x7F, 0x09, 0x09, 0x09, 0x01],
    [0x3E, 0x41, 0x41, 0x51, 0x73],
    [0x7F, 0x08, 0x08, 0x08, 0x7F],
    [0x00, 0x41, 0x7F, 0x41, 0x00],
    [0x20, 0x40, 0x41, 0x3F, 0x01],
    [0x7F, 0x08, 0x14, 0x22, 0x41],
    [0x7F, 0x40, 0x40, 0x40, 0x40],
    [0x7F, 0x02, 0x1C, 0x02, 0x7F],
    [0x7F, 0x04, 0x08, 0x10, 0x7F],
    [0x3E, 0x41, 0x41, 0x41, 0x3E],
    [0x7F, 0x09, 0x09, 0x09, 0x06],
    [0x3E, 0x41, 0x51, 0x21, 0x5E],
    [0x7F, 0x09, 0x19, 0x29, 0x46],
    [0x26, 0x49, 0x49, 0x49, 0x32],
    [0x03, 0x01, 0x7F, 0x01, 0x03],
    [0x3F, 0x40, 0x40, 0x40, 0x3F],
    [0x1F, 0x20, 0x40, 0x20, 0x1F],
    [0x3F, 0x40, 0x38, 0x40, 0x3F],
    [0x63, 0x14, 0x08, 0x14, 0x63],
    [0x03, 0x04, 0x78, 0x04, 0x03],
    [0x61, 0x59, 0x49, 0x4D, 0x43],
];

pub const W: u32 = 960;
pub const H: u32 = 540;
const BG: [u8; 3] = [18, 20, 26];
const PANEL: [u8; 3] = [28, 31, 40];
const FG: [u8; 3] = [236, 238, 244];
const DIM: [u8; 3] = [140, 146, 160];
const ACCENT: [u8; 3] = [110, 190, 255];
const WARN: [u8; 3] = [240, 190, 90];

fn put(img: &mut Rgb, x: i32, y: i32, c: [u8; 3]) {
    if x >= 0 && y >= 0 && (x as u32) < img.w && (y as u32) < img.h {
        let i = (y as usize * img.w as usize + x as usize) * 3;
        img.px[i..i + 3].copy_from_slice(&c);
    }
}

fn rect(img: &mut Rgb, x: i32, y: i32, w: i32, h: i32, c: [u8; 3]) {
    for yy in y..y + h {
        for xx in x..x + w {
            put(img, xx, yy, c);
        }
    }
}

/// Draw `s` (upper-cased; unknown characters become `?`) with its top-left at (x, y).
fn text(img: &mut Rgb, mut x: i32, y: i32, s: &str, scale: i32, c: [u8; 3]) {
    for ch in s.chars().map(|c| c.to_ascii_uppercase()) {
        let g = if (' '..='Z').contains(&ch) { FONT[ch as usize - 0x20] } else { FONT[(b'?' - 0x20) as usize] };
        for (col, bits) in g.iter().enumerate() {
            for row in 0..8 {
                if bits >> row & 1 == 1 {
                    rect(img, x + col as i32 * scale, y + row * scale, scale, scale, c);
                }
            }
        }
        x += 6 * scale;
    }
}

fn opt<T: std::fmt::Display>(v: &Option<T>) -> String {
    v.as_ref().map_or("N/A".into(), |x| x.to_string())
}

/// Render the card. Pure: the same document always gives the same pixels.
pub fn render(d: &ShareDoc) -> Rgb {
    let mut img = Rgb { w: W, h: H, px: BG.iter().copied().cycle().take((W * H * 3) as usize).collect() };
    rect(&mut img, 24, 24, W as i32 - 48, H as i32 - 48, PANEL);
    text(&mut img, 48, 44, "MEDUSA BENCH", 4, ACCENT);
    text(&mut img, 48, 96, &format!("{} {}", opt(&d.date), if d.result.partial { "PARTIAL RESULT" } else { "" }), 2, DIM);
    let score = d.result.score.map_or("NO SCORE".to_string(), |s| format!("{s:.1}"));
    text(&mut img, 48, 130, &score, 12, FG);
    text(&mut img, 48, 232, &format!("100 = {:.0} FPS IN EVERY SCENE", d.result.reference_fps), 2, DIM);
    let fps = |v: Option<f64>| v.map_or("N/A".to_string(), |f| format!("{f:.1}"));
    text(&mut img, 48, 262, &format!("RENDERED FPS {}   1% LOW {}", fps(d.result.rendered_fps), fps(d.result.low1_fps)), 3, FG);
    let hw = &d.hw;
    let lines = [
        format!("GPU {}", opt(&hw.gpu_name)),
        format!("CPU {}  RAM {} GB", opt(&hw.cpu_model), opt(&hw.ram_gb)),
        format!("{} {}  {}", opt(&d.settings.resolution), if d.settings.preset.as_deref() == Some(mbench_score::record::PERSONAL_PRESET) { "MY SETTINGS (PERSONAL)".to_string() } else { opt(&d.settings.preset) }, fg_caption(d)),
        format!("RUNTIME {} {}", opt(&d.runtime.family), opt(&d.runtime.version)),
        format!("PACK {}", opt(&d.pack.pack_id)),
    ];
    for (i, l) in lines.iter().enumerate() {
        text(&mut img, 48, 312 + i as i32 * 26, &l.chars().take(70).collect::<String>(), 2, DIM);
    }
    // Per-scene bars on the right: width follows the scene's fps (capped at 120).
    text(&mut img, 560, 96, "SCENES (FPS)", 2, DIM);
    for (i, s) in d.result.scenes.iter().take(8).enumerate() {
        let y = 130 + i as i32 * 38;
        let f = s.rendered_fps.unwrap_or(s.fps_median);
        text(&mut img, 560, y + 4, &format!("{}", s.scene + 1), 2, FG);
        rect(&mut img, 592, y, 300, 24, BG);
        rect(&mut img, 592, y, (300.0 * (f / 120.0).clamp(0.0, 1.0)) as i32, 24, ACCENT);
        text(&mut img, 600, y + 4, &format!("{f:.0}"), 2, FG);
    }
    let (note, c) = if d.validity.valid { ("VALID  UNVERIFIED SELF-REPORTED", DIM) } else { ("NOT VALID  UNVERIFIED SELF-REPORTED", WARN) };
    text(&mut img, 48, 470, note, 2, c);
    img
}

/// cardfix: the card's frame-generation words: ON only when the run had it on (the render
/// config, through the share key), OFF when off, UNKNOWN when the run could not tell.
pub fn fg_caption(d: &ShareDoc) -> &'static str {
    match mbench_score::share::doc_frame_gen_state(d) {
        Some(true) => "FRAME GEN ON",
        Some(false) => "FRAME GEN OFF",
        None => "FRAME GEN UNKNOWN",
    }
}

pub fn png(d: &ShareDoc) -> Vec<u8> {
    mbench_sweep::shot::encode_png(&render(d))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc() -> ShareDoc {
        let fake = mbench_testkit::FakeProfile::new();
        let dir = fake.runs_root().join("2026-12-14").join("director-1797250334161");
        fake.assert_under(&dir);
        let run = mbench_score::load::load_run(&dir, None);
        mbench_score::share::from_card(&mbench_score::build_card(&[run], None), "0123456789abcdef0123456789abcdef")
    }

    /// cardfix: the caption follows the run's frame-generation state, not the layer label.
    #[test]
    fn fg_caption_follows_the_share_key() {
        let mut d = doc();
        for (key, flag, want) in [
            (Some("c3|k3|x|fg=off|fgg=fsr|r|1|2|3|nofg"), false, "FRAME GEN OFF"),
            (Some("c3|k3|x|fg=on|fgg=xefg|r|1|2|3|fg"), true, "FRAME GEN ON"),
            (Some("c3|k3|x|fg=|fgg=|r|1|2|3|"), false, "FRAME GEN UNKNOWN"),
            (Some("c2|k2|x|r|1|2|fg"), true, "FRAME GEN ON"),
            (None, false, "FRAME GEN OFF"),
        ] {
            d.validity.comparability_key = key.map(String::from);
            d.settings.frame_gen_on = flag;
            assert_eq!(fg_caption(&d), want, "{key:?}");
        }
    }

    #[test]
    fn card_is_deterministic_and_a_png() {
        let d = doc();
        let (a, b) = (png(&d), png(&d));
        assert_eq!(a, b);
        assert_eq!(&a[..8], b"\x89PNG\r\n\x1a\n");
        assert!(render(&d).px.contains(&236), "text was drawn");
    }
}
