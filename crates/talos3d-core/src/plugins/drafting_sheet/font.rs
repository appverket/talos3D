//! Glyph coverage for drafting text in the live viewport.
//!
//! The live drawing uses Bevy's default UI font, a small Fira Mono subset that
//! lacks common drafting characters such as the superscript two in `m²`. The
//! fallback below is appended after that font in a [`FontSource::List`], so
//! the default face keeps rendering everything it already covers and the
//! fallback fills only the missing glyphs. The font bytes come from the egui
//! default font set that is already linked into every build (native and web),
//! so no system font is required and no new asset is bundled.
//!
//! Resolution happens once at startup; the font is attached to text entities
//! only when the cached drawing scene is rebuilt, never per frame.

use bevy::{prelude::*, text::Font, text::FontSource};

/// Characters drafting labels commonly use beyond ASCII: superscripts for area
/// and volume, degree, plus-minus, multiplication, diameter and micro.
pub const DRAFTING_GLYPHS: &str = "\u{b2}\u{b3}\u{b0}\u{b1}\u{d7}\u{2205}\u{b5}";

/// Name of the egui default font used as the drafting fallback face.
const FALLBACK_FONT_NAME: &str = "Hack";

/// Font source for live drafting text: Bevy's default face, then the fallback.
#[derive(Resource, Clone, Debug)]
pub struct DraftingTextFont(pub FontSource);

/// Raw bytes of the fallback face, if the egui default font set carries it.
#[must_use]
pub fn fallback_font_bytes() -> Option<Vec<u8>> {
    let definitions = bevy_egui::egui::FontDefinitions::default();
    definitions
        .font_data
        .get(FALLBACK_FONT_NAME)
        .map(|data| data.font.to_vec())
}

/// Register the fallback face and publish [`DraftingTextFont`].
pub(super) fn install_drafting_text_font(
    mut commands: Commands,
    fonts: Option<ResMut<Assets<Font>>>,
) {
    let Some(mut fonts) = fonts else {
        return;
    };
    let Some(bytes) = fallback_font_bytes() else {
        warn!("drafting fallback font '{FALLBACK_FONT_NAME}' unavailable; extended glyphs may not render");
        return;
    };
    let fallback = fonts.add(Font::from_bytes(bytes));
    commands.insert_resource(DraftingTextFont(FontSource::list([
        FontSource::Handle(Handle::default()),
        FontSource::Handle(fallback),
    ])));
}

/// A sheet whose room tag carries every drafting glyph, for export tests.
#[cfg(test)]
pub(super) fn drafting_glyph_sheet() -> super::sheet::DraftingSheet {
    use super::sheet::{DraftingSheet, SheetBounds};
    use crate::plugins::drafting::{DimPrimitive, TextAnchor};
    use bevy::math::Vec2;

    let mut sheet = DraftingSheet::new(50.0);
    sheet.annotations.push(vec![DimPrimitive::Text {
        anchor: Vec2::new(10.0, 2.0),
        content: format!("24.00 m\u{b2} {DRAFTING_GLYPHS}"),
        height_mm: 2.5,
        rotation_rad: 0.0,
        anchor_mode: TextAnchor::Center,
        font_family: "Helvetica".to_string(),
        color_hex: "#444444".to_string(),
    }]);
    sheet.bounds = SheetBounds {
        min: Vec2::ZERO,
        max: Vec2::new(100.0, 50.0),
    };
    sheet
}

#[cfg(test)]
mod tests {
    use super::*;

    fn be16(d: &[u8], o: usize) -> Option<usize> {
        Some(u16::from_be_bytes(d.get(o..o + 2)?.try_into().ok()?) as usize)
    }

    fn be32(d: &[u8], o: usize) -> Option<usize> {
        Some(u32::from_be_bytes(d.get(o..o + 4)?.try_into().ok()?) as usize)
    }

    /// Whether a TrueType font's Unicode `cmap` (format 4 or 12) maps `ch` to a
    /// real glyph. Independent of any renderer so the assertion cannot be
    /// satisfied by a fallback hiding inside the shaping stack.
    fn font_has_glyph(font: &[u8], ch: char) -> bool {
        let code = ch as usize;
        let tables = be16(font, 4).unwrap_or(0);
        let Some(cmap) = (0..tables).find_map(|i| {
            let rec = 12 + i * 16;
            (font.get(rec..rec + 4)? == b"cmap").then(|| be32(font, rec + 8))?
        }) else {
            return false;
        };
        let subtables = be16(font, cmap + 2).unwrap_or(0);
        (0..subtables).any(|i| {
            let rec = cmap + 4 + i * 8;
            let (Some(platform), Some(offset)) = (be16(font, rec), be32(font, rec + 4)) else {
                return false;
            };
            if platform != 0 && platform != 3 {
                return false;
            }
            let sub = cmap + offset;
            match be16(font, sub) {
                Some(4) => {
                    let segs = be16(font, sub + 6).unwrap_or(0) / 2;
                    let ends = sub + 14;
                    let starts = ends + segs * 2 + 2;
                    let deltas = starts + segs * 2;
                    let ranges = deltas + segs * 2;
                    (0..segs).any(|s| {
                        let (Some(end), Some(start)) =
                            (be16(font, ends + s * 2), be16(font, starts + s * 2))
                        else {
                            return false;
                        };
                        if code < start || code > end {
                            return false;
                        }
                        let range = be16(font, ranges + s * 2).unwrap_or(0);
                        let delta = be16(font, deltas + s * 2).unwrap_or(0);
                        let glyph = if range == 0 {
                            (code + delta) & 0xffff
                        } else {
                            let at = ranges + s * 2 + range + (code - start) * 2;
                            match be16(font, at) {
                                Some(0) | None => 0,
                                Some(g) => (g + delta) & 0xffff,
                            }
                        };
                        glyph != 0
                    })
                }
                Some(12) => {
                    let groups = be32(font, sub + 12).unwrap_or(0);
                    (0..groups).any(|g| {
                        let at = sub + 16 + g * 12;
                        matches!(
                            (be32(font, at), be32(font, at + 4)),
                            (Some(start), Some(end)) if (start..=end).contains(&code)
                        )
                    })
                }
                _ => false,
            }
        })
    }

    /// The fallback bytes themselves must cover every drafting glyph.
    #[test]
    fn fallback_font_covers_drafting_glyphs() {
        let bytes = fallback_font_bytes().expect("egui default fonts include the fallback");
        assert!(font_has_glyph(&bytes, 'm'), "cmap reader sanity check");
        for ch in DRAFTING_GLYPHS.chars() {
            assert!(
                font_has_glyph(&bytes, ch),
                "fallback lacks U+{:04X}",
                ch as u32
            );
        }
    }

    /// The live text path must be handed the fallback list, not the bare default.
    #[test]
    fn install_publishes_default_then_fallback_list() {
        let mut app = App::new();
        app.init_resource::<Assets<Font>>()
            .add_systems(Startup, install_drafting_text_font);
        app.update();
        let font = app.world().resource::<DraftingTextFont>();
        let FontSource::List(sources) = &font.0 else {
            panic!("expected a font list, got {:?}", font.0);
        };
        assert_eq!(sources.len(), 2);
        assert!(sources
            .iter()
            .all(|source| matches!(source, FontSource::Handle(_))));
    }
}
