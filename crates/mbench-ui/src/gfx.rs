// SPDX-License-Identifier: GPL-3.0-or-later
//! Direct2D + DirectWrite canvas for the launcher (UI rewrite P1).
//!
//! The canvas draws into a 32-bit DIB section through an `ID2D1DCRenderTarget`
//! and a DirectWrite factory. Window paint copies the DIB to the window DC with
//! `BitBlt`; tests and the screenshot exporter read the same DIB directly.
//! All public coordinates are logical pixels (1120x800 canvas); the render
//! target DPI is 96 * scale so the same numbers produce crisp output at any
//! Windows DPI.
//!
//! The windows crate features enabled for this crate do not include the DXGI
//! common types, so the few Direct2D methods whose signatures mention them
//! (`CreateDCRenderTarget`, `CreateBitmap`) and the methods taking
//! `windows_numerics` vectors (`DrawLine`, `FillEllipse`, `DrawTextLayout`) are
//! called through their stable COM vtable slots with layout-identical C
//! structs. Everything else uses the typed bindings.

use crate::fonts;
use crate::theme::Rc;
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::null_mut;
use windows::core::{w, Error, HRESULT, Interface, BOOL, PCWSTR};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT, D2D1_ROUNDED_RECT, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
    ID2D1Bitmap, ID2D1DCRenderTarget, ID2D1Factory, ID2D1SolidColorBrush, ID2D1StrokeStyle,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_FEATURE, DWRITE_FONT_FEATURE_TAG, DWRITE_FONT_STRETCH_NORMAL,
    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_METRICS,
    DWRITE_TEXT_RANGE, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_TRIMMING_GRANULARITY_NONE,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP, IDWriteFactory, IDWriteFontCollection, IDWriteInlineObject,
    IDWriteTextFormat, IDWriteTextLayout, IDWriteTypography,
};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush, SelectObject, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ, SRCCOPY,
};

/// A logical-pixel position and size for canvas primitives with sub-pixel edges.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct RectF {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl RectF {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> RectF {
        RectF { x, y, w, h }
    }
    pub fn from_rc(r: Rc) -> RectF {
        RectF { x: r.x as f32, y: r.y as f32, w: r.w as f32, h: r.h as f32 }
    }
    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
}

/// Horizontal text alignment inside a given rect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HAlign {
    Left,
    Center,
    Right,
}

/// Vertical text alignment inside a given rect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VAlign {
    Top,
    Middle,
}

/// How a text draw fills its rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TextOpts {
    pub align: HAlign,
    pub valign: VAlign,
    pub wrap: bool,
    /// Single-line draws trim with an ellipsis when the text is wider than the rect.
    pub ellipsis: bool,
}

impl TextOpts {
    /// Left, vertically centred, single line with ellipsis.
    pub const LEFT: TextOpts = TextOpts { align: HAlign::Left, valign: VAlign::Middle, wrap: false, ellipsis: true };
    /// Centred, vertically centred, single line with ellipsis.
    pub const CENTER: TextOpts = TextOpts { align: HAlign::Center, valign: VAlign::Middle, wrap: false, ellipsis: true };
    /// Right, vertically centred, single line with ellipsis.
    pub const RIGHT: TextOpts = TextOpts { align: HAlign::Right, valign: VAlign::Middle, wrap: false, ellipsis: true };
    /// Left, top aligned, word wrapped.
    pub const WRAP: TextOpts = TextOpts { align: HAlign::Left, valign: VAlign::Top, wrap: true, ellipsis: false };
}

/// A font face in logical pixels and a CSS-style weight (400/500/600).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Font {
    pub px: u16,
    pub weight: u16,
    /// Pick the system monospace face when the backend has one (log lines).
    pub mono: bool,
}

impl Font {
    pub const fn new(px: u16, weight: u16) -> Font {
        Font { px, weight, mono: false }
    }
    pub const fn regular(px: u16) -> Font {
        Font { px, weight: 400, mono: false }
    }
    pub const fn medium(px: u16) -> Font {
        Font { px, weight: 500, mono: false }
    }
    pub const fn semibold(px: u16) -> Font {
        Font { px, weight: 600, mono: false }
    }
    pub const fn mono(px: u16) -> Font {
        Font { px, weight: 400, mono: true }
    }
}

/// Stable cache key for an image drawn with [`Canvas::image_cached`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ImageId(pub u64);

impl ImageId {
    pub const LOGO: ImageId = ImageId(1);
}

const D2D_FORMAT_B8G8R8A8_UNORM: i32 = 87;
const D2D_ALPHA_IGNORE: i32 = 3;
const D2D_ALPHA_PREMULTIPLIED: i32 = 1;

#[repr(C)]
#[derive(Clone, Copy)]
struct Vec2Raw {
    x: f32,
    y: f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct PixelFormatRaw {
    format: i32,
    alpha_mode: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RtPropsRaw {
    kind: i32,
    pixel_format: PixelFormatRaw,
    dpi_x: f32,
    dpi_y: f32,
    usage: i32,
    min_level: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct BitmapPropsRaw {
    pixel_format: PixelFormatRaw,
    dpi_x: f32,
    dpi_y: f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SizeURaw {
    width: u32,
    height: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct EllipseRaw {
    x: f32,
    y: f32,
    rx: f32,
    ry: f32,
}

type FnCreateDcTarget = unsafe extern "system" fn(*mut c_void, *const RtPropsRaw, *mut *mut c_void) -> HRESULT;
type FnCreateBitmap = unsafe extern "system" fn(*mut c_void, SizeURaw, *const c_void, u32, *const BitmapPropsRaw, *mut *mut c_void) -> HRESULT;
type FnDrawLine = unsafe extern "system" fn(*mut c_void, Vec2Raw, Vec2Raw, *mut c_void, f32, *mut c_void);
type FnFillEllipse = unsafe extern "system" fn(*mut c_void, *const EllipseRaw, *mut c_void);
type FnDrawTextLayout = unsafe extern "system" fn(*mut c_void, Vec2Raw, *mut c_void, *mut c_void, i32);

unsafe fn vtable_of<T: Interface>(obj: &T) -> *const *const c_void {
    let this = Interface::as_raw(obj);
    unsafe { *(this as *const *const *const c_void) }
}

fn point_in_poly(pts: &[(f32, f32)], x: f32, y: f32) -> bool {
    let mut inside = false;
    let mut j = pts.len() - 1;
    for i in 0..pts.len() {
        let (xi, yi) = pts[i];
        let (xj, yj) = pts[j];
        if (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn color_f(color: u32) -> D2D1_COLOR_F {
    let a = color >> 24;
    let a = if a == 0 { 255 } else { a };
    D2D1_COLOR_F {
        r: ((color & 0xFF) as f32) / 255.0,
        g: (((color >> 8) & 0xFF) as f32) / 255.0,
        b: (((color >> 16) & 0xFF) as f32) / 255.0,
        a: (a as f32) / 255.0,
    }
}

fn rect_f(r: Rc) -> D2D_RECT_F {
    D2D_RECT_F { left: r.x as f32, top: r.y as f32, right: (r.x + r.w) as f32, bottom: (r.y + r.h) as f32 }
}

fn rect_f_from_f(x: f32, y: f32, w: f32, h: f32) -> D2D_RECT_F {
    D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }
}

fn weight_face(weight: u16) -> i32 {
    if weight >= 600 {
        600
    } else if weight >= 500 {
        500
    } else {
        400
    }
}

const fn opentype_tag(b: [u8; 4]) -> u32 {
    u32::from_le_bytes(b)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct FmtKey {
    font: Font,
    align: HAlign,
    valign: VAlign,
    wrap: bool,
    ellipsis: bool,
}

struct FmtEntry {
    format: IDWriteTextFormat,
    _trim: Option<IDWriteInlineObject>,
}

struct Dib {
    hdc: HDC,
    hbmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
}

impl Drop for Dib {
    fn drop(&mut self) {
        // SAFETY: these handles were created in Backend::new and are freed once.
        unsafe {
            if !self.hdc.0.is_null() {
                if !self.old.0.is_null() {
                    SelectObject(self.hdc, self.old);
                }
                if !self.hbmp.0.is_null() {
                    let _ = DeleteObject(self.hbmp.into());
                }
                let _ = DeleteDC(self.hdc);
            }
        }
    }
}

struct Backend {
    formats: RefCell<HashMap<FmtKey, FmtEntry>>,
    brushes: RefCell<HashMap<u32, ID2D1SolidColorBrush>>,
    images: RefCell<HashMap<ImageId, CachedImage>>,
    measure_cache: RefCell<HashMap<(String, Font), (f32, f32)>>,
    typo_body: Option<IDWriteTypography>,
    typo_num: Option<IDWriteTypography>,
    family: String,
    /// The system monospace family used by `Font::mono` (falls back to `family`).
    mono_family: String,
    /// Custom collection built from the embedded Inter faces; `None` when the
    /// system collection is in use.
    collection: Option<IDWriteFontCollection>,
    target: ID2D1DCRenderTarget,
    _factory: ID2D1Factory,
    dwrite: IDWriteFactory,
    dib: Dib,
}

struct CachedImage {
    w: u32,
    h: u32,
    bmp: ID2D1Bitmap,
}

fn family_available(dwrite: &IDWriteFactory, name: &str) -> bool {
    let mut coll: Option<IDWriteFontCollection> = None;
    // SAFETY: valid factory; out pointer is local.
    if unsafe { dwrite.GetSystemFontCollection(&mut coll, false) }.is_err() {
        return false;
    }
    let Some(coll) = coll else { return false };
    let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    let mut index = 0u32;
    let mut exists = BOOL(0);
    // SAFETY: wide is NUL terminated; out pointers are local.
    let r = unsafe { coll.FindFamilyName(PCWSTR(wide.as_ptr()), &mut index, &mut exists) };
    r.is_ok() && exists.as_bool()
}

fn make_typography(dwrite: &IDWriteFactory, numeric: bool) -> Option<IDWriteTypography> {
    let typo = unsafe { dwrite.CreateTypography().ok()? };
    let mut features = vec![
        DWRITE_FONT_FEATURE_TAG(opentype_tag(*b"ss01")),
        DWRITE_FONT_FEATURE_TAG(opentype_tag(*b"cv11")),
    ];
    if numeric {
        features.push(DWRITE_FONT_FEATURE_TAG(opentype_tag(*b"tnum")));
    }
    for tag in features {
        let feature = DWRITE_FONT_FEATURE { nameTag: tag, parameter: 1 };
        // SAFETY: valid typography object; feature by value.
        unsafe {
            let _ = typo.AddFontFeature(feature);
        }
    }
    Some(typo)
}

impl Backend {
    fn new(px_w: u32, px_h: u32, scale: f64) -> Result<Backend, Error> {
        Self::build(px_w, px_h, scale, fonts::embedded)
    }

    /// The font family the backend actually resolved.
    fn family(&self) -> &str {
        &self.family
    }

    /// Builds the backend with the embedded collection when available (tests
    /// pass `None` here to force the system fallback).
    #[cfg(test)]
    fn new_with_embedded(px_w: u32, px_h: u32, scale: f64, embedded: Option<&fonts::EmbeddedFonts>) -> Result<Backend, Error> {
        Self::build(px_w, px_h, scale, || embedded)
    }

    fn build<'a>(px_w: u32, px_h: u32, scale: f64, embedded: impl FnOnce() -> Option<&'a fonts::EmbeddedFonts>) -> Result<Backend, Error> {
        // SAFETY: factory creation with plain options; both factories are plain COM objects.
        let factory: ID2D1Factory = unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }?;
        // SAFETY: shared DirectWrite factory; the collection comes from DirectWrite itself.
        let dwrite: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }?;
        let embedded = embedded().filter(|e| fonts::has_family(e.collection(), fonts::INTER_FAMILY));
        let (family, collection): (String, Option<IDWriteFontCollection>) = if let Some(e) = embedded {
            let coll: IDWriteFontCollection = e.collection().clone().into();
            (fonts::INTER_FAMILY.to_string(), Some(coll))
        } else {
            let mut fam = fonts::fallback_family().to_string();
            if !family_available(&dwrite, &fam) {
                for alt in ["Segoe UI Variable Text", "Segoe UI", "Arial"] {
                    if family_available(&dwrite, alt) {
                        fam = alt.to_string();
                        break;
                    }
                }
            }
            (fam, None)
        };
        let dpi = 96.0 * scale as f32;
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: px_w as i32,
                biHeight: -(px_h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = null_mut();
        // SAFETY: valid BITMAPINFO and out pointer; the DIB is freed by Dib::drop.
        let hbmp = unsafe { CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) }?;
        // SAFETY: memory DC for the DIB.
        let hdc = unsafe { CreateCompatibleDC(None) };
        if hdc.0.is_null() {
            // SAFETY: hbmp was just created.
            unsafe {
                let _ = DeleteObject(hbmp.into());
            }
            return Err(Error::from_hresult(HRESULT(-2147467257i32)));
        }
        // SAFETY: selects the DIB into the memory DC.
        let old = unsafe { SelectObject(hdc, hbmp.into()) };
        let dib = Dib { hdc, hbmp, old, bits: bits.cast::<u8>() };
        if bits.is_null() {
            return Err(Error::from_hresult(HRESULT(-2147467257i32)));
        }
        let props = RtPropsRaw {
            kind: 0,
            pixel_format: PixelFormatRaw { format: D2D_FORMAT_B8G8R8A8_UNORM, alpha_mode: D2D_ALPHA_IGNORE },
            dpi_x: dpi,
            dpi_y: dpi,
            usage: 0,
            min_level: D2D1_FEATURE_LEVEL_DEFAULT.0,
        };
        // SAFETY: calls the ID2D1Factory::CreateDCRenderTarget vtable slot (index 16).
        let target: ID2D1DCRenderTarget = unsafe {
            let this = Interface::as_raw(&factory);
            let vtbl = vtable_of(&factory);
            let f: FnCreateDcTarget = std::mem::transmute(*vtbl.add(16));
            let mut out: *mut c_void = null_mut();
            let hr = f(this, &props, &mut out);
            hr.ok()?;
            if out.is_null() {
                return Err(Error::from_hresult(HRESULT(-2147467257i32)));
            }
            Interface::from_raw(out)
        };
        let bounds = RECT { left: 0, top: 0, right: px_w as i32, bottom: px_h as i32 };
        // SAFETY: binds the target to the live DIB memory DC (field `dib` outlives `target`).
        unsafe {
            target.BindDC(dib.hdc, &bounds)?;
            target.SetDpi(dpi, dpi);
            target.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        }
        let mono_family = ["Consolas", "Courier New"].iter().find(|n| family_available(&dwrite, n)).map_or_else(|| family.clone(), |n| (*n).to_string());
        let typo_body = make_typography(&dwrite, false);
        let typo_num = make_typography(&dwrite, true);
        Ok(Backend {
            formats: RefCell::new(HashMap::new()),
            brushes: RefCell::new(HashMap::new()),
            images: RefCell::new(HashMap::new()),
            measure_cache: RefCell::new(HashMap::new()),
            typo_body,
            typo_num,
            family,
            mono_family,
            collection,
            target,
            _factory: factory,
            dwrite,
            dib,
        })
    }

    fn brush(&self, color: u32) -> Option<ID2D1SolidColorBrush> {
        if let Some(b) = self.brushes.borrow().get(&color) {
            return Some(b.clone());
        }
        let c = color_f(color);
        // SAFETY: valid render target; brush owned by the cache.
        let b = unsafe { self.target.CreateSolidColorBrush(&c, None) }.ok()?;
        self.brushes.borrow_mut().insert(color, b.clone());
        Some(b)
    }

    fn fmt_key(font: Font, opts: TextOpts) -> FmtKey {
        FmtKey { font, align: opts.align, valign: opts.valign, wrap: opts.wrap, ellipsis: opts.ellipsis }
    }

    fn format(&self, key: FmtKey) -> Option<IDWriteTextFormat> {
        if let Some(e) = self.formats.borrow().get(&key) {
            return Some(e.format.clone());
        }
        let (fam_name, coll) = if key.font.mono { (self.mono_family.as_str(), None) } else { (self.family.as_str(), self.collection.as_ref()) };
        let mut fam: Vec<u16> = fam_name.encode_utf16().collect();
        fam.push(0);
        let weight = weight_face(key.font.weight);
        // SAFETY: valid factory; family is a live NUL-terminated buffer and the
        // collection is the embedded custom collection or the system default.
        let format = unsafe {
            self.dwrite
                .CreateTextFormat(PCWSTR(fam.as_ptr()), coll, DWRITE_FONT_WEIGHT(weight), DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, key.font.px as f32, w!("en-us"))
                .ok()?
        };
        let align = match key.align {
            HAlign::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
            HAlign::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
            HAlign::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
        };
        let valign = match key.valign {
            VAlign::Top => DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
            VAlign::Middle => DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        };
        let trim = unsafe {
            let _ = format.SetTextAlignment(align);
            let _ = format.SetParagraphAlignment(valign);
            let _ = format.SetWordWrapping(if key.wrap { DWRITE_WORD_WRAPPING_WRAP } else { DWRITE_WORD_WRAPPING_NO_WRAP });
            if !key.wrap && key.ellipsis {
                if let Ok(sign) = self.dwrite.CreateEllipsisTrimmingSign(&format) {
                    let tr = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
                    let _ = format.SetTrimming(&tr, &sign);
                    Some(sign)
                } else {
                    None
                }
            } else {
                let tr = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_NONE, delimiter: 0, delimiterCount: 0 };
                let _ = format.SetTrimming(&tr, None::<&IDWriteInlineObject>);
                None
            }
        };
        self.formats.borrow_mut().insert(key, FmtEntry { format: format.clone(), _trim: trim });
        Some(format)
    }

    fn layout(&self, utf16: &[u16], format: &IDWriteTextFormat, max_w: f32, max_h: f32, numeric: bool) -> Option<IDWriteTextLayout> {
        // SAFETY: valid factory and format; utf16 is a live slice.
        let layout = unsafe { self.dwrite.CreateTextLayout(utf16, format, max_w.max(1.0), max_h.max(1.0)) }.ok()?;
        let range = DWRITE_TEXT_RANGE { startPosition: 0, length: utf16.len() as u32 };
        if let Some(coll) = self.collection.as_ref() {
            // SAFETY: valid layout and collection; range covers the whole text.
            unsafe {
                let _ = layout.SetFontCollection(coll, range);
            }
        }
        let typo = if numeric { self.typo_num.as_ref() } else { self.typo_body.as_ref() };
        if let Some(t) = typo {
            // SAFETY: valid layout and typography object.
            unsafe {
                let _ = layout.SetTypography(t, range);
            }
        }
        Some(layout)
    }

    fn layout_metrics(&self, layout: &IDWriteTextLayout) -> (f32, f32) {
        let mut m = DWRITE_TEXT_METRICS::default();
        // SAFETY: valid layout; metrics struct is local.
        let ok = unsafe { layout.GetMetrics(&mut m) }.is_ok();
        if !ok {
            (0.0, 0.0)
        } else {
            (m.width, m.height)
        }
    }

    fn measure_text(&self, s: &str, font: Font) -> (f32, f32) {
        if s.is_empty() {
            return (0.0, 0.0);
        }
        let key = (s.to_string(), font);
        if let Some(v) = self.measure_cache.borrow().get(&key) {
            return *v;
        }
        let opts = TextOpts { align: HAlign::Left, valign: VAlign::Top, wrap: false, ellipsis: false };
        let fk = Self::fmt_key(font, opts);
        let v = match self.format(fk) {
            Some(format) => {
                let utf16: Vec<u16> = s.encode_utf16().collect();
                match self.layout(&utf16, &format, 1_000_000.0, 1_000_000.0, s.bytes().any(|b| b.is_ascii_digit())) {
                    Some(l) => {
                        let mut m = DWRITE_TEXT_METRICS::default();
                        // SAFETY: valid layout; local metrics.
                        if unsafe { l.GetMetrics(&mut m) }.is_ok() {
                            (m.widthIncludingTrailingWhitespace.max(m.width), m.height)
                        } else {
                            (0.0, 0.0)
                        }
                    }
                    None => (0.0, 0.0),
                }
            }
            None => (0.0, 0.0),
        };
        let mut cache = self.measure_cache.borrow_mut();
        if cache.len() > 1024 {
            cache.clear();
        }
        cache.insert(key, v);
        v
    }

    fn measure_wrapped(&self, s: &str, font: Font, max_w: f32) -> (f32, f32) {
        if s.is_empty() {
            return (0.0, 0.0);
        }
        let opts = TextOpts::WRAP;
        let fk = Self::fmt_key(font, opts);
        let Some(format) = self.format(fk) else { return (0.0, 0.0) };
        let utf16: Vec<u16> = s.encode_utf16().collect();
        let Some(l) = self.layout(&utf16, &format, max_w, 1_000_000.0, s.bytes().any(|b| b.is_ascii_digit())) else {
            return (0.0, 0.0);
        };
        self.layout_metrics(&l)
    }

    fn draw_text(&self, r: Rc, s: &str, font: Font, color: u32, opts: TextOpts) {
        if s.is_empty() || r.w <= 0 || r.h <= 0 {
            return;
        }
        let Some(brush) = self.brush(color) else { return };
        let fk = Self::fmt_key(font, opts);
        let Some(format) = self.format(fk) else { return };
        let utf16: Vec<u16> = s.encode_utf16().collect();
        let numeric = s.bytes().any(|b| b.is_ascii_digit());
        let Some(layout) = self.layout(&utf16, &format, r.w as f32, r.h as f32, numeric) else { return };
        // SAFETY: draws the valid layout through the ID2D1RenderTarget vtable slot (index 28).
        unsafe {
            let this = Interface::as_raw(&self.target);
            let vtbl = vtable_of(&self.target);
            let f: FnDrawTextLayout = std::mem::transmute(*vtbl.add(28));
            let origin = Vec2Raw { x: r.x as f32, y: r.y as f32 };
            let layout_raw = Interface::as_raw(&layout);
            let brush_raw = Interface::as_raw(&brush);
            f(this, origin, layout_raw, brush_raw, D2D1_DRAW_TEXT_OPTIONS_CLIP.0);
        }
    }

    fn fill_rect(&self, r: Rc, color: u32) {
        if r.w <= 0 || r.h <= 0 {
            return;
        }
        let Some(brush) = self.brush(color) else { return };
        let rf = rect_f(r);
        // SAFETY: valid target and brush.
        unsafe {
            self.target.FillRectangle(&rf, &brush);
        }
    }

    fn fill_round_rect(&self, r: Rc, radius: f32, color: u32) {
        if r.w <= 0 || r.h <= 0 {
            return;
        }
        let Some(brush) = self.brush(color) else { return };
        let rad = radius.max(0.0).min((r.w as f32).min(r.h as f32) / 2.0);
        let rr = D2D1_ROUNDED_RECT { rect: rect_f(r), radiusX: rad, radiusY: rad };
        // SAFETY: valid target and brush.
        unsafe {
            self.target.FillRoundedRectangle(&rr, &brush);
        }
    }

    fn stroke_round_rect(&self, r: Rc, radius: f32, color: u32, width: f32) {
        if r.w <= 0 || r.h <= 0 || width <= 0.0 {
            return;
        }
        let Some(brush) = self.brush(color) else { return };
        let half = width / 2.0;
        let inset = RectF { x: r.x as f32 + half, y: r.y as f32 + half, w: r.w as f32 - width, h: r.h as f32 - width };
        if inset.w <= 0.0 || inset.h <= 0.0 {
            return;
        }
        let rad = (radius - half).max(0.0).min(inset.w.min(inset.h) / 2.0);
        let rr = D2D1_ROUNDED_RECT {
            rect: rect_f_from_f(inset.x, inset.y, inset.w, inset.h),
            radiusX: rad,
            radiusY: rad,
        };
        // SAFETY: valid target and brush.
        unsafe {
            self.target.DrawRoundedRectangle(&rr, &brush, width, None::<&ID2D1StrokeStyle>);
        }
    }

    fn line(&self, x1: f32, y1: f32, x2: f32, y2: f32, color: u32, width: f32) {
        let Some(brush) = self.brush(color) else { return };
        // SAFETY: calls the ID2D1RenderTarget::DrawLine vtable slot (index 15).
        unsafe {
            let this = Interface::as_raw(&self.target);
            let vtbl = vtable_of(&self.target);
            let f: FnDrawLine = std::mem::transmute(*vtbl.add(15));
            let brush_raw = Interface::as_raw(&brush);
            f(this, Vec2Raw { x: x1, y: y1 }, Vec2Raw { x: x2, y: y2 }, brush_raw, width.max(0.5), null_mut());
        }
    }

    fn ellipse(&self, r: Rc, color: u32) {
        if r.w <= 0 || r.h <= 0 {
            return;
        }
        let Some(brush) = self.brush(color) else { return };
        let e = EllipseRaw { x: r.x as f32 + r.w as f32 / 2.0, y: r.y as f32 + r.h as f32 / 2.0, rx: r.w as f32 / 2.0, ry: r.h as f32 / 2.0 };
        // SAFETY: calls the ID2D1RenderTarget::FillEllipse vtable slot (index 21).
        unsafe {
            let this = Interface::as_raw(&self.target);
            let vtbl = vtable_of(&self.target);
            let f: FnFillEllipse = std::mem::transmute(*vtbl.add(21));
            f(this, &e, Interface::as_raw(&brush));
        }
    }

    fn push_clip(&self, r: Rc) {
        let rf = rect_f(r);
        // SAFETY: valid target; PopAxisAlignedClip balances this call.
        unsafe {
            self.target.PushAxisAlignedClip(&rf, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }
    }

    fn pop_clip(&self) {
        // SAFETY: balances an earlier PushAxisAlignedClip.
        unsafe {
            self.target.PopAxisAlignedClip();
        }
    }

    fn clear(&self, color: u32) {
        let c = color_f(color);
        // SAFETY: valid target, local colour.
        unsafe {
            self.target.Clear(Some(&c));
        }
    }

    fn create_bitmap(&self, bgra: &[u8], w: u32, h: u32) -> Option<ID2D1Bitmap> {
        if w == 0 || h == 0 || bgra.len() < (w as usize) * (h as usize) * 4 {
            return None;
        }
        let props = BitmapPropsRaw {
            pixel_format: PixelFormatRaw { format: D2D_FORMAT_B8G8R8A8_UNORM, alpha_mode: D2D_ALPHA_PREMULTIPLIED },
            dpi_x: 96.0,
            dpi_y: 96.0,
        };
        // SAFETY: calls ID2D1RenderTarget::CreateBitmap vtable slot (index 4) on the live target.
        unsafe {
            let this = Interface::as_raw(&self.target);
            let vtbl = vtable_of(&self.target);
            let f: FnCreateBitmap = std::mem::transmute(*vtbl.add(4));
            let mut out: *mut c_void = null_mut();
            let hr = f(this, SizeURaw { width: w, height: h }, bgra.as_ptr().cast(), w * 4, &props, &mut out);
            if hr.is_err() || out.is_null() {
                return None;
            }
            Some(Interface::from_raw(out))
        }
    }

    fn draw_bitmap(&self, bmp: &ID2D1Bitmap, dst: RectF) {
        let dest = rect_f_from_f(dst.x, dst.y, dst.w, dst.h);
        // SAFETY: valid target, bitmap and rect.
        unsafe {
            self.target.DrawBitmap(bmp, Some(&dest), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
        }
    }

    fn image(&self, dst: RectF, bgra: &[u8], w: u32, h: u32) {
        if let Some(bmp) = self.create_bitmap(bgra, w, h) {
            self.draw_bitmap(&bmp, dst);
        }
    }

    fn image_cached(&self, id: ImageId, dst: RectF, bgra: &[u8], w: u32, h: u32) {
        let hit = self.images.borrow().get(&id).filter(|c| c.w == w && c.h == h).map(|c| c.bmp.clone());
        let bmp = match hit {
            Some(b) => b,
            None => {
                let Some(b) = self.create_bitmap(bgra, w, h) else { return };
                self.images.borrow_mut().insert(id, CachedImage { w, h, bmp: b.clone() });
                b
            }
        };
        self.draw_bitmap(&bmp, dst);
    }
}

/// The launcher's Direct2D + DirectWrite canvas bound to an off-screen DIB.
pub struct Canvas {
    logical_w: i32,
    logical_h: i32,
    /// The exact DIB dimensions allocated by `Backend::new` (never recomputed
    /// from the logical size, which could round one pixel past the DIB).
    px_w: u32,
    px_h: u32,
    scale: f64,
    clip_depth: i32,
    inner: Option<Backend>,
}

impl Canvas {
    /// Creates a canvas of `px_w` x `px_h` device pixels at `scale` (1.0 = 96 dpi).
    /// If Direct2D cannot be created the canvas stays usable as a no-op surface.
    pub fn new(px_w: u32, px_h: u32, scale: f64) -> Canvas {
        let scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
        let px_w = px_w.max(1);
        let px_h = px_h.max(1);
        let logical_w = ((px_w as f64) / scale).round() as i32;
        let logical_h = ((px_h as f64) / scale).round() as i32;
        let inner = Backend::new(px_w, px_h, scale).ok();
        Canvas { logical_w, logical_h, px_w, px_h, scale, clip_depth: 0, inner }
    }

    pub fn has_backend(&self) -> bool {
        self.inner.is_some()
    }
    pub fn logical_size(&self) -> (i32, i32) {
        (self.logical_w, self.logical_h)
    }
    pub fn scale(&self) -> f64 {
        self.scale
    }
    /// The DIB size in device pixels; always equals the allocated DIB.
    pub fn px_size(&self) -> (u32, u32) {
        (self.px_w, self.px_h)
    }
    /// The font family the text backend actually resolved: "Inter" when the
    /// embedded DirectWrite collection is active, else the system fallback.
    pub fn font_family(&self) -> &str {
        match self.inner.as_ref() {
            Some(b) => b.family(),
            None => fonts::family(),
        }
    }
    pub fn clip_depth(&self) -> i32 {
        self.clip_depth
    }

    /// Starts a frame: resets clip state, begins Direct2D drawing and clears to `clear`.
    pub fn begin_frame(&mut self, clear: u32) {
        while self.clip_depth > 0 {
            self.pop_clip();
        }
        if let Some(b) = self.inner.as_ref() {
            // SAFETY: balanced with end_frame.
            unsafe {
                b.target.BeginDraw();
                b.target.SetDpi(96.0 * self.scale as f32, 96.0 * self.scale as f32);
                b.target.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                b.target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            }
            b.clear(clear);
        }
    }

    /// Ends a frame and flushes Direct2D into the DIB.
    pub fn end_frame(&mut self) {
        while self.clip_depth > 0 {
            self.pop_clip();
        }
        if let Some(b) = self.inner.as_ref() {
            // SAFETY: balanced with begin_frame.
            unsafe {
                let _ = b.target.EndDraw(None, None);
            }
        }
    }

    /// Clears the whole target to a solid colour (call between begin_frame and end_frame).
    pub fn clear(&mut self, color: u32) {
        if let Some(b) = self.inner.as_ref() {
            b.clear(color);
        }
    }

    /// Copies the DIB into a window DC at (0, 0), clipped to `cw` x `ch`.
    pub fn present(&self, dc: HDC, cw: i32, ch: i32) {
        let Some(b) = self.inner.as_ref() else { return };
        let (pw, ph) = self.px_size();
        let w = cw.min(pw as i32);
        let h = ch.min(ph as i32);
        if w <= 0 || h <= 0 {
            return;
        }
        // SAFETY: both DCs are valid for the call.
        unsafe {
            let _ = BitBlt(dc, 0, 0, w, h, Some(b.dib.hdc), 0, 0, SRCCOPY);
        }
    }

    /// A copy of the raw DIB pixels (B, G, R, A; top-down rows).
    pub fn snapshot_bgra(&self) -> Vec<u8> {
        let Some(b) = self.inner.as_ref() else { return Vec::new() };
        let (pw, ph) = self.px_size();
        let len = (pw as usize) * (ph as usize) * 4;
        let mut v = vec![0u8; len];
        // SAFETY: the DIB memory was allocated by CreateDIBSection with this size.
        unsafe {
            let _ = GdiFlush();
            if !b.dib.bits.is_null() && len > 0 {
                std::ptr::copy_nonoverlapping(b.dib.bits, v.as_mut_ptr(), len);
            }
        }
        v
    }

    /// A 32-bit top-down BMP file image of the current DIB.
    pub fn snapshot_bmp(&self) -> Vec<u8> {
        let (w, h) = self.px_size();
        let mut px = self.snapshot_bgra();
        // BMP BI_RGB with 32 bits has no alpha contract; the canvas is opaque.
        for p in px.as_chunks_mut::<4>().0 {
            p[3] = 0xFF;
        }
        let mut f = Vec::with_capacity(54 + px.len());
        f.extend_from_slice(b"BM");
        f.extend_from_slice(&(54u32.wrapping_add(px.len() as u32)).to_le_bytes());
        f.extend_from_slice(&[0, 0, 0, 0, 54, 0, 0, 0, 40, 0, 0, 0]);
        f.extend_from_slice(&(w as i32).to_le_bytes());
        f.extend_from_slice(&(-(h as i32)).to_le_bytes());
        f.extend_from_slice(&[1, 0, 32, 0, 0, 0, 0, 0]);
        f.extend_from_slice(&(px.len() as u32).to_le_bytes());
        f.extend_from_slice(&[0; 16]);
        f.extend_from_slice(&px);
        f
    }

    /// Fills a rectangle with a solid colour.
    pub fn fill_rect(&mut self, r: Rc, color: u32) {
        if let Some(b) = self.inner.as_ref() {
            b.fill_rect(r, color);
        }
    }

    /// Fills a rounded rectangle.
    pub fn fill_round_rect(&mut self, r: Rc, radius: f32, color: u32) {
        if let Some(b) = self.inner.as_ref() {
            b.fill_round_rect(r, radius, color);
        }
    }

    /// Strokes a rounded rectangle; the stroke is kept inside `r`.
    pub fn stroke_round_rect(&mut self, r: Rc, radius: f32, color: u32, width: f32) {
        if let Some(b) = self.inner.as_ref() {
            b.stroke_round_rect(r, radius, color, width);
        }
    }

    /// Draws a straight line.
    pub fn line(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, color: u32, width: f32) {
        if let Some(b) = self.inner.as_ref() {
            b.line(x1, y1, x2, y2, color, width);
        }
    }

    /// Draws a connected polyline (straight segments).
    pub fn polyline(&mut self, pts: &[(f32, f32)], color: u32, width: f32) {
        if pts.len() < 2 {
            return;
        }
        for w in pts.windows(2) {
            self.line(w[0].0, w[0].1, w[1].0, w[1].1, color, width);
        }
    }

    /// Fills an ellipse inside `r`.
    pub fn ellipse(&mut self, r: Rc, color: u32) {
        if let Some(b) = self.inner.as_ref() {
            b.ellipse(r, color);
        }
    }

    /// Pushes an axis-aligned clip rectangle (logical coordinates).
    pub fn push_clip(&mut self, r: Rc) {
        if let Some(b) = self.inner.as_ref() {
            b.push_clip(r);
        }
        self.clip_depth += 1;
    }

    /// Pops the most recent clip rectangle.
    pub fn pop_clip(&mut self) {
        if self.clip_depth > 0 {
            if let Some(b) = self.inner.as_ref() {
                b.pop_clip();
            }
            self.clip_depth -= 1;
        }
    }

    /// Fills a polygon (logical points) with a solid colour. Rasterised with
    /// 4x supersampling into a small BGRA image so it blends with the canvas.
    pub fn polygon(&mut self, pts: &[(f32, f32)], color: u32) {
        if pts.len() < 3 {
            return;
        }
        let (mut min_x, mut max_x) = (f32::MAX, f32::MIN);
        let (mut min_y, mut max_y) = (f32::MAX, f32::MIN);
        for &(x, y) in pts {
            if !x.is_finite() || !y.is_finite() {
                return;
            }
            min_x = min_x.min(x);
            max_x = max_x.max(x);
            min_y = min_y.min(y);
            max_y = max_y.max(y);
        }
        let w = max_x - min_x;
        let h = max_y - min_y;
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let s = self.scale as f32;
        let pw = ((w * s).ceil() as usize).max(1);
        let ph = ((h * s).ceil() as usize).max(1);
        if pw * ph > 2_000_000 {
            return;
        }
        let sx = w / pw as f32;
        let sy = h / ph as f32;
        let cr = ((color & 0xFF) as f32) / 255.0;
        let cg = (((color >> 8) & 0xFF) as f32) / 255.0;
        let cb = (((color >> 16) & 0xFF) as f32) / 255.0;
        let ca = {
            let a = color >> 24;
            if a == 0 {
                1.0
            } else {
                (a as f32) / 255.0
            }
        };
        let mut buf = vec![0u8; pw * ph * 4];
        let samples = [(0.25f32, 0.25f32), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)];
        for y in 0..ph {
            for x in 0..pw {
                let mut hit = 0u32;
                for &(ox, oy) in &samples {
                    let px = min_x + (x as f32 + ox) * sx;
                    let py = min_y + (y as f32 + oy) * sy;
                    if point_in_poly(pts, px, py) {
                        hit += 1;
                    }
                }
                if hit > 0 {
                    let a = ca * (hit as f32 / 4.0);
                    let i = (y * pw + x) * 4;
                    buf[i] = (cb * a * 255.0) as u8;
                    buf[i + 1] = (cg * a * 255.0) as u8;
                    buf[i + 2] = (cr * a * 255.0) as u8;
                    buf[i + 3] = (a * 255.0) as u8;
                }
            }
        }
        self.image(RectF::new(min_x, min_y, w, h), &buf, pw as u32, ph as u32);
    }

    /// Draws text inside `r` according to `opts`.
    pub fn draw_text(&mut self, r: Rc, s: &str, font: Font, color: u32, opts: TextOpts) {
        if let Some(b) = self.inner.as_ref() {
            b.draw_text(r, s, font, color, opts);
        }
    }

    /// Natural single-line size of `s` in `font` (logical pixels).
    pub fn measure_text(&self, s: &str, font: Font) -> (f32, f32) {
        match self.inner.as_ref() {
            Some(b) => b.measure_text(s, font),
            None => {
                if s.is_empty() {
                    (0.0, 0.0)
                } else {
                    (s.chars().count() as f32 * font.px as f32 * 0.56, font.px as f32 * 1.28)
                }
            }
        }
    }

    /// Wrapped size of `s` in `font` at `max_w` logical pixels.
    pub fn measure_wrapped(&self, s: &str, font: Font, max_w: f32) -> (f32, f32) {
        match self.inner.as_ref() {
            Some(b) => b.measure_wrapped(s, font, max_w),
            None => {
                let (w, h) = self.measure_text(s, font);
                let lines = ((w / max_w.max(1.0)).ceil()).max(1.0);
                (w.min(max_w), h * lines)
            }
        }
    }

    /// Draws raw BGRA pixels stretched into `dst` (no cache).
    pub fn image(&mut self, dst: RectF, bgra: &[u8], w: u32, h: u32) {
        if let Some(b) = self.inner.as_ref() {
            b.image(dst, bgra, w, h);
        }
    }

    /// Draws raw BGRA pixels stretched into `dst`, cached per `id` until size changes.
    pub fn image_cached(&mut self, id: ImageId, dst: RectF, bgra: &[u8], w: u32, h: u32) {
        if let Some(b) = self.inner.as_ref() {
            b.image_cached(id, dst, bgra, w, h);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme;

    fn canvas(w: u32, h: u32) -> Canvas {
        let mut c = Canvas::new(w, h, 1.0);
        c.begin_frame(theme::BG);
        c
    }

    #[test]
    fn offscreen_canvas_draws_solid_and_rounded_shapes() {
        let mut c = canvas(120, 80);
        assert!(c.has_backend(), "Direct2D DC render target must be available");
        c.fill_rect(Rc::new(10, 10, 40, 20), theme::ACCENT);
        c.fill_round_rect(Rc::new(60, 10, 40, 40), 8.0, theme::OK);
        c.end_frame();
        let px = c.snapshot_bgra();
        assert_eq!(px.len(), 120 * 80 * 4);
        let at = |x: usize, y: usize| {
            let i = (y * 120 + x) * 4;
            (px[i + 2], px[i + 1], px[i])
        };
        assert_eq!(at(20, 20), (0xFF, 0x7A, 0x4D), "accent rect");
        assert_eq!(at(80, 30), (0x52, 0xC0, 0x8A), "rounded rect centre");
        assert_eq!(at(0, 0), (0x0D, 0x0C, 0x0B), "background");
        // The rounded corner is blended with the background, not the fill colour.
        assert_ne!(at(60, 10), (0x52, 0xC0, 0x8A));
    }

    #[test]
    fn text_measures_and_draws_without_crashing_on_empty_strings() {
        let mut c = canvas(300, 80);
        let f = Font::regular(14);
        assert_eq!(c.measure_text("", f), (0.0, 0.0));
        c.draw_text(Rc::new(4, 4, 200, 20), "", f, theme::FG, TextOpts::LEFT);
        let (w, h) = c.measure_text("Medusa Bench 123", f);
        assert!(w > 60.0 && w < 220.0, "measured width {w}");
        assert!(h > 10.0 && h < 26.0, "measured height {h}");
        let (w2, _) = c.measure_text("Medusa Bench 123", Font::semibold(14));
        assert!(w2 >= w - 1.0, "semibold is not narrower than regular");
        let (ww, wh) = c.measure_wrapped("one two three four five six seven eight nine ten eleven twelve", f, 80.0);
        assert!(ww <= 80.5 && wh > h, "wrapped {ww} x {wh}");
        c.draw_text(Rc::new(4, 4, 250, 24), "Medusa Bench 123", f, theme::FG, TextOpts::LEFT);
        c.end_frame();
        let px = c.snapshot_bgra();
        // Some glyph pixels differ from the background.
        let bg = [px[0], px[1], px[2]];
        let changed = px.as_chunks::<4>().0.iter().any(|p| [p[0], p[1], p[2]] != bg);
        assert!(changed, "text made no pixels");
    }

    #[test]
    fn clip_and_images_work() {
        let mut c = canvas(80, 60);
        c.push_clip(Rc::new(0, 0, 40, 60));
        c.fill_rect(Rc::new(0, 0, 80, 60), theme::ACCENT);
        c.pop_clip();
        assert_eq!(c.clip_depth(), 0);
        // 2x2 image: red, green / blue, white in BGRA.
        let bgra = [0u8, 0, 255, 255, 0, 255, 0, 255, 255, 0, 0, 255, 255, 255, 255, 255];
        c.image_cached(ImageId(9), RectF::new(40.0, 0.0, 40.0, 40.0), &bgra, 2, 2);
        c.end_frame();
        let px = c.snapshot_bgra();
        let at = |x: usize, y: usize| {
            let i = (y * 80 + x) * 4;
            (px[i + 2], px[i + 1], px[i])
        };
        assert_eq!(at(20, 30), (0xFF, 0x7A, 0x4D), "inside clip");
        assert_eq!(at(75, 55), (0x0D, 0x0C, 0x0B), "outside clip and image kept background");
        let (r, g, b) = at(50, 10);
        assert!(r > 200 && g < 30 && b < 30, "image top-left red: {r},{g},{b}");
        let (r, g, b) = at(70, 30);
        assert!(r > 200 && g > 200 && b > 200, "image bottom-right white: {r},{g},{b}");
    }

    #[test]
    fn polygon_fills_its_interior_only() {
        let mut c = canvas(60, 60);
        c.polygon(&[(10.0, 10.0), (50.0, 10.0), (50.0, 50.0), (10.0, 50.0)], theme::SAND);
        c.end_frame();
        let px = c.snapshot_bgra();
        let at = |x: usize, y: usize| {
            let i = (y * 60 + x) * 4;
            (px[i + 2], px[i + 1], px[i])
        };
        assert_eq!(at(30, 30), (0xCD, 0xBF, 0xAE));
        assert_eq!(at(2, 2), (0x0D, 0x0C, 0x0B));
        assert_eq!(at(58, 58), (0x0D, 0x0C, 0x0B));
    }

    #[test]
    fn bmp_header_is_well_formed() {
        let mut c = canvas(16, 8);
        c.fill_rect(Rc::new(0, 0, 16, 8), theme::LINE_STRONG);
        c.end_frame();
        let bmp = c.snapshot_bmp();
        assert_eq!(&bmp[..2], b"BM");
        assert_eq!(u32::from_le_bytes(bmp[2..6].try_into().unwrap()) as usize, bmp.len());
        assert_eq!(i32::from_le_bytes(bmp[18..22].try_into().unwrap()), 16);
        assert_eq!(i32::from_le_bytes(bmp[22..26].try_into().unwrap()), -8);
        assert_eq!(u16::from_le_bytes(bmp[28..30].try_into().unwrap()), 32);
    }

    #[test]
    fn px_size_snapshots_and_bmp_agree_with_the_dib() {
        for (w, h, s) in [(102u32, 100u32, 1.25f64), (1402, 900, 1.25), (1123, 801, 1.5), (1, 1, 1.0)] {
            let mut c = Canvas::new(w, h, s);
            assert!(c.has_backend(), "{w}x{h}@{s}: backend");
            let (pw, ph) = c.px_size();
            assert!(pw <= w && ph <= h, "{w}x{h}@{s}: px_size {pw}x{ph} exceeds the DIB");
            assert_eq!((pw, ph), (w.max(1), h.max(1)), "{w}x{h}@{s}: px_size matches the allocated DIB");
            // A caller comparing px_size with the requested size sees no change,
            // so ensure_canvas does not recreate the canvas every frame.
            assert_eq!(c.px_size(), (w.max(1), h.max(1)));
            c.begin_frame(theme::BG);
            c.fill_rect(Rc::new(0, 0, 1, 1), theme::ACCENT);
            c.end_frame();
            let bgra = c.snapshot_bgra();
            assert_eq!(bgra.len(), (pw as usize) * (ph as usize) * 4, "{w}x{h}@{s}");
            let bmp = c.snapshot_bmp();
            assert_eq!(i32::from_le_bytes(bmp[18..22].try_into().unwrap()) as u32, pw, "{w}x{h}@{s}");
            assert_eq!((-i32::from_le_bytes(bmp[22..26].try_into().unwrap())) as u32, ph, "{w}x{h}@{s}");
            assert_eq!(bmp.len(), 54 + bgra.len(), "{w}x{h}@{s}");
            assert_eq!(u32::from_le_bytes(bmp[2..6].try_into().unwrap()) as usize, bmp.len(), "{w}x{h}@{s}");
        }
    }

    #[test]
    fn embedded_inter_collection_is_active_and_layouts_use_it() {
        let c = Canvas::new(300, 80, 1.0);
        assert!(c.has_backend(), "Direct2D backend");
        assert_eq!(c.font_family(), "Inter", "the backend must resolve Inter from the embedded collection");
        let b = c.inner.as_ref().unwrap();
        let coll = b.collection.as_ref().expect("custom embedded font collection is active");
        let wide: Vec<u16> = fonts::INTER_FAMILY.encode_utf16().chain(Some(0)).collect();
        let mut index = 0u32;
        let mut exists = BOOL(0);
        // SAFETY: wide is NUL terminated; out pointers are local.
        unsafe {
            coll.FindFamilyName(PCWSTR(wide.as_ptr()), &mut index, &mut exists).unwrap();
        }
        assert!(exists.as_bool(), "the active custom collection resolves Inter");
        // Build a layout the way measure/draw do and check it carries the custom collection.
        let format = b.format(Backend::fmt_key(Font::regular(14), TextOpts::LEFT)).expect("text format");
        let utf16: Vec<u16> = "Medusa Bench 123".encode_utf16().collect();
        let layout = b.layout(&utf16, &format, 260.0, 24.0, true).expect("text layout");
        let mut got: Option<IDWriteFontCollection> = None;
        let mut range = DWRITE_TEXT_RANGE::default();
        // SAFETY: valid layout; out pointers are local.
        unsafe {
            layout.GetFontCollection(0, &mut got, Some(&mut range)).unwrap();
        }
        let got = got.expect("layout font collection");
        assert_eq!(Interface::as_raw(&got), Interface::as_raw(coll), "layout must use the embedded collection");
        assert_eq!(range.startPosition, 0);
        assert_eq!(range.length as usize, utf16.len());
        let mut fidx = 0u32;
        let mut fexists = BOOL(0);
        // SAFETY: wide is NUL terminated; out pointers are local.
        unsafe {
            got.FindFamilyName(PCWSTR(wide.as_ptr()), &mut fidx, &mut fexists).unwrap();
        }
        assert!(fexists.as_bool(), "the layout collection resolves Inter");
    }

    #[test]
    fn fallback_family_is_used_when_the_embedded_collection_is_unavailable() {
        let b = Backend::new_with_embedded(240, 60, 1.0, None).expect("Direct2D backend with system fonts");
        assert!(["Segoe UI Variable Text", "Segoe UI", "Arial"].contains(&b.family()), "fallback family {}", b.family());
        assert!(b.collection.is_none(), "fallback uses the system collection");
        let format = b.format(Backend::fmt_key(Font::regular(14), TextOpts::LEFT)).expect("fallback text format");
        let utf16: Vec<u16> = "Fallback text 123".encode_utf16().collect();
        let layout = b.layout(&utf16, &format, 220.0, 20.0, true).expect("fallback layout");
        let mut m = DWRITE_TEXT_METRICS::default();
        // SAFETY: valid layout; local metrics.
        unsafe {
            layout.GetMetrics(&mut m).unwrap();
        }
        assert!(m.width > 40.0 && m.height > 8.0, "fallback measured {} x {}", m.width, m.height);
    }
}
