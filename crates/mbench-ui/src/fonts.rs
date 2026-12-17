// SPDX-License-Identifier: GPL-3.0-or-later
//! Embedded Inter 4.1 faces (SIL OFL 1.1) and the DirectWrite custom collection.
//!
//! GDI registration (`AddFontResourceExW` with `FR_PRIVATE`) is invisible to
//! DirectWrite's font collection on Windows 11, so the launcher hands the
//! embedded TTF slices to DirectWrite in memory instead: an
//! `IDWriteInMemoryFontFileLoader` makes font file references over the static
//! `include_bytes!` buffers, an `IDWriteFontSetBuilder` gathers the three faces
//! into a font set, and `IDWriteFactory5::CreateFontCollectionFromFontSet`
//! builds a private `IDWriteFontCollection`. Nothing is written to disk.
//!
//! If any step fails (an older Windows without `IDWriteFactory5`, a loader or
//! builder error, or a collection without the "Inter" family) the backend uses
//! the system font collection and the fallback Segoe UI Variable Text, Segoe
//! UI, then Arial, so headless runs and tests never crash.

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::OnceLock;
use windows::core::{IUnknown, Interface, BOOL, PCWSTR};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, DWRITE_FACTORY_TYPE_SHARED, IDWriteFactory, IDWriteFactory5, IDWriteFontCollection, IDWriteFontCollection1,
    IDWriteInMemoryFontFileLoader,
};

/// The three embedded Inter faces (weights 400, 500, 600).
pub const INTER_REGULAR: &[u8] = include_bytes!("../assets/fonts/Inter-Regular.ttf");
pub const INTER_MEDIUM: &[u8] = include_bytes!("../assets/fonts/Inter-Medium.ttf");
pub const INTER_SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/Inter-SemiBold.ttf");
/// The OFL 1.1 licence text shipped and embedded with the faces.
pub const INTER_LICENSE: &str = include_str!("../assets/fonts/LICENSE.txt");

/// The embedded faces and their labels, regular first.
pub const INTER_FILES: [(&str, &[u8]); 3] = [
    ("Inter-Regular.ttf", INTER_REGULAR),
    ("Inter-Medium.ttf", INTER_MEDIUM),
    ("Inter-SemiBold.ttf", INTER_SEMIBOLD),
];

/// The DirectWrite family name of the embedded faces.
pub const INTER_FAMILY: &str = "Inter";

/// A private DirectWrite font collection built from the embedded faces.
pub struct EmbeddedFonts {
    collection: IDWriteFontCollection1,
    // Keeps the in-memory loader alive alongside the collection it serves.
    _loader: IDWriteInMemoryFontFileLoader,
}

impl EmbeddedFonts {
    pub fn collection(&self) -> &IDWriteFontCollection1 {
        &self.collection
    }
}

/// Builds a custom DirectWrite collection from in-memory TTF faces. Returns
/// `None` when any DirectWrite step fails or a face slice is empty. The slices
/// must stay alive while the collection exists (the embedded ones are static).
pub fn build_collection(factory: &IDWriteFactory, faces: &[(&str, &'static [u8])]) -> Option<EmbeddedFonts> {
    if faces.is_empty() {
        return None;
    }
    // SAFETY: every COM call returns a checked Result; the static face slices
    // outlive the loader, the font file references and the collection.
    unsafe {
        let factory5: IDWriteFactory5 = factory.cast().ok()?;
        let loader = factory5.CreateInMemoryFontFileLoader().ok()?;
        factory.RegisterFontFileLoader(&loader).ok()?;
        let builder = factory5.CreateFontSetBuilder().ok()?;
        for (_, bytes) in faces {
            if bytes.is_empty() {
                return None;
            }
            let file = loader
                .CreateInMemoryFontFileReference(factory, bytes.as_ptr().cast::<c_void>(), bytes.len() as u32, None::<&IUnknown>)
                .ok()?;
            builder.AddFontFile(&file).ok()?;
        }
        let set = builder.CreateFontSet().ok()?;
        let collection = factory5.CreateFontCollectionFromFontSet(&set).ok()?;
        Some(EmbeddedFonts { collection, _loader: loader })
    }
}

/// True when `collection` holds a font family called `name`.
pub fn has_family(collection: &IDWriteFontCollection, name: &str) -> bool {
    let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    let mut index = 0u32;
    let mut exists = BOOL(0);
    // SAFETY: wide is NUL terminated; the out pointers are local.
    let r = unsafe { collection.FindFamilyName(PCWSTR(wide.as_ptr()), &mut index, &mut exists) };
    r.is_ok() && exists.as_bool()
}

/// The process-wide embedded collection, built once on first use and only when
/// DirectWrite resolves the "Inter" family from it.
pub fn embedded() -> Option<&'static EmbeddedFonts> {
    static BUILT: OnceLock<Option<EmbeddedFonts>> = OnceLock::new();
    BUILT
        .get_or_init(|| {
            // SAFETY: shared DirectWrite factory; plain COM object.
            let factory: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }.ok()?;
            let built = build_collection(&factory, &INTER_FILES)?;
            if has_family(&built.collection, INTER_FAMILY) { Some(built) } else { None }
        })
        .as_ref()
}

/// The file-presence fallback candidate (Segoe UI Variable Text, then Segoe UI).
pub(crate) fn fallback_family() -> &'static str {
    let fonts_dir = std::env::var_os("WINDIR").map(|w| PathBuf::from(w).join("Fonts"));
    crate::pages::font_face(crate::pages::variable_font_present(fonts_dir.as_deref()))
}

/// The family the canvas asks for: Inter only when DirectWrite actually
/// resolved it from the embedded collection, else the system fallback.
pub fn family() -> &'static str {
    if embedded().is_some() {
        return INTER_FAMILY;
    }
    fallback_family()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shared_factory() -> IDWriteFactory {
        // SAFETY: shared DirectWrite factory; plain COM object.
        unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }.expect("DirectWrite factory")
    }

    #[test]
    fn embedded_faces_are_well_formed_ttf_files() {
        for (name, bytes) in INTER_FILES {
            assert!(bytes.len() > 100_000, "{name}");
            // TrueType sfnt version 1.0 or the `true` tag.
            assert!(bytes.starts_with(&[0, 1, 0, 0]) || bytes.starts_with(b"true"), "{name}: {:?}", &bytes[..4]);
        }
        assert_eq!(INTER_REGULAR.len(), 411_640);
        assert_eq!(INTER_MEDIUM.len(), 417_300);
        assert_eq!(INTER_SEMIBOLD.len(), 419_744);
        assert!(INTER_LICENSE.contains("SIL Open Font License"));
        assert!(INTER_LICENSE.contains("Version 1.1"));
    }

    #[test]
    fn embedded_collection_resolves_inter_family() {
        let factory = shared_factory();
        let built = build_collection(&factory, &INTER_FILES).expect("custom DirectWrite collection from the embedded faces");
        assert!(has_family(&built.collection, INTER_FAMILY), "the embedded collection must resolve Inter");
        // SAFETY: valid collection object.
        let families = unsafe { built.collection.GetFontFamilyCount() };
        assert!(families >= 1, "family count {families}");
        assert!(has_family(&built.collection, "IntEr"), "family lookup is case-insensitive");
        assert!(!has_family(&built.collection, "Definitely Not A Font"));
        // The collection holds only the embedded faces, not the system families.
        assert!(!has_family(&built.collection, "Arial"), "custom collection must not be the system collection");
    }

    #[test]
    fn invalid_face_bytes_fail_the_collection_build() {
        let factory = shared_factory();
        let bad: [(&str, &'static [u8]); 1] = [("bad.ttf", b"not a font")];
        assert!(build_collection(&factory, &bad).is_none(), "broken faces must not build a collection");
        assert!(build_collection(&factory, &[]).is_none(), "an empty face list must not build a collection");
    }

    #[test]
    fn family_is_inter_or_a_known_fallback() {
        let f = family();
        assert!(["Inter", "Segoe UI Variable Text", "Segoe UI"].contains(&f), "{f}");
        // The second call hits the OnceLock and gives the same answer.
        assert_eq!(family(), f);
        // The family claim agrees with the DirectWrite resolution: Inter is
        // only reported when the embedded collection is actually usable.
        assert_eq!(f == INTER_FAMILY, embedded().is_some());
    }
}
