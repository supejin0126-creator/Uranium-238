use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use fontdue::Font;

use super::webfonts::{WebFontFace, WebFontRegistry};
use crate::engine::TextMeasurer;

const MAX_UNICODE_ADV_CACHE: usize = 16_384;

/// Thread-safe (`Send + Sync`) font advance measurer backed by `FontAtlas`'s loaded system fonts
/// and shared dynamic `@font-face` registry.
pub struct FontTextMeasurer {
    regular: Option<Arc<Font>>,
    bold: Option<Arc<Font>>,
    fallback: Option<Arc<Font>>,
    ascii_adv_reg: [f32; 128],
    ascii_adv_bold: [f32; 128],
    unicode_adv_cache: RwLock<HashMap<(char, bool), f32>>,
    web_fonts: Arc<WebFontRegistry>,
}

impl FontTextMeasurer {
    pub(super) fn from_fonts(
        regular: Option<Arc<Font>>,
        bold: Option<Arc<Font>>,
        fallback: Option<Arc<Font>>,
        web_fonts: Arc<WebFontRegistry>,
    ) -> Self {
        let mut ascii_adv_reg = [0.55f32; 128];
        let mut ascii_adv_bold = [0.58f32; 128];
        ascii_adv_reg[b'\n' as usize] = 0.0;
        ascii_adv_reg[b'\r' as usize] = 0.0;
        ascii_adv_bold[b'\n' as usize] = 0.0;
        ascii_adv_bold[b'\r' as usize] = 0.0;

        for b in 0u8..128 {
            if b == b'\n' || b == b'\r' {
                continue;
            }
            let ch = b as char;
            ascii_adv_reg[b as usize] = compute_advance_per_px(
                regular.as_deref(),
                bold.as_deref(),
                fallback.as_deref(),
                ch,
                false,
            );
            ascii_adv_bold[b as usize] = compute_advance_per_px(
                regular.as_deref(),
                bold.as_deref(),
                fallback.as_deref(),
                ch,
                true,
            );
        }

        Self {
            regular,
            bold,
            fallback,
            ascii_adv_reg,
            ascii_adv_bold,
            unicode_adv_cache: RwLock::new(HashMap::with_capacity(512)),
            web_fonts,
        }
    }

    #[inline]
    fn unicode_advance_per_px(&self, ch: char, bold: bool) -> f32 {
        if let Ok(guard) = self.unicode_adv_cache.read() {
            if let Some(&adv) = guard.get(&(ch, bold)) {
                return adv;
            }
        }
        let adv = compute_advance_per_px(
            self.regular.as_deref(),
            self.bold.as_deref(),
            self.fallback.as_deref(),
            ch,
            bold,
        );
        if let Ok(mut guard) = self.unicode_adv_cache.write() {
            if guard.len() < MAX_UNICODE_ADV_CACHE {
                guard.insert((ch, bold), adv);
            }
        }
        adv
    }

    #[inline]
    fn char_advance_with_face(&self, face: &WebFontFace, ch: char, sz: f32, bold: bool) -> f32 {
        if ch == '\n' || ch == '\r' {
            return 0.0;
        }
        let code = ch as u32;
        if code < 128 {
            return face.ascii_adv[code as usize] * sz;
        }
        if face.font.lookup_glyph_index(ch) != 0 {
            return face.font.metrics(ch, 100.0).advance_width * 0.01 * sz;
        }
        self.unicode_advance_per_px(ch, bold) * sz
    }
}

impl TextMeasurer for FontTextMeasurer {
    #[inline]
    fn char_advance(&self, ch: char, font_size: f32, bold: bool) -> f32 {
        if ch == '\n' || ch == '\r' {
            return 0.0;
        }
        let sz = font_size.max(1.0);
        let code = ch as u32;
        if code < 128 {
            let table = if bold {
                &self.ascii_adv_bold
            } else {
                &self.ascii_adv_reg
            };
            return table[code as usize] * sz;
        }
        self.unicode_advance_per_px(ch, bold) * sz
    }

    #[inline]
    fn measure_text(&self, text: &str, font_size: f32, bold: bool) -> f32 {
        let sz = font_size.max(1.0);
        if text.is_ascii() {
            let table = if bold {
                &self.ascii_adv_bold
            } else {
                &self.ascii_adv_reg
            };
            let mut sum = 0.0f32;
            for &b in text.as_bytes() {
                sum += table[b as usize];
            }
            return sum * sz;
        }
        let mut width = 0.0f32;
        for ch in text.chars() {
            width += self.char_advance(ch, sz, bold);
        }
        width
    }

    #[inline]
    fn char_advance_family(
        &self,
        ch: char,
        font_size: f32,
        bold: bool,
        family: Option<&str>,
    ) -> f32 {
        let Some(fam) = family else {
            return self.char_advance(ch, font_size, bold);
        };
        if !self.web_fonts.has_custom_fonts() {
            return self.char_advance(ch, font_size, bold);
        }
        let Some(face) = self.web_fonts.resolve_face(fam, bold) else {
            return self.char_advance(ch, font_size, bold);
        };
        self.char_advance_with_face(&face, ch, font_size.max(1.0), bold)
    }

    #[inline]
    fn measure_text_family(
        &self,
        text: &str,
        font_size: f32,
        bold: bool,
        family: Option<&str>,
    ) -> f32 {
        let Some(fam) = family else {
            return self.measure_text(text, font_size, bold);
        };
        if !self.web_fonts.has_custom_fonts() {
            return self.measure_text(text, font_size, bold);
        }
        let Some(face) = self.web_fonts.resolve_face(fam, bold) else {
            return self.measure_text(text, font_size, bold);
        };
        let sz = font_size.max(1.0);
        if text.is_ascii() {
            let mut sum = 0.0f32;
            for &b in text.as_bytes() {
                sum += face.ascii_adv[b as usize];
            }
            return sum * sz;
        }
        let mut width = 0.0f32;
        for ch in text.chars() {
            width += self.char_advance_with_face(&face, ch, sz, bold);
        }
        width
    }
}

pub(super) fn select_font_ref<'a>(
    regular: Option<&'a Font>,
    bold_font: Option<&'a Font>,
    fallback: Option<&'a Font>,
    ch: char,
    bold: bool,
) -> Option<&'a Font> {
    let primary = if bold { bold_font.or(regular) } else { regular };
    if let Some(f) = primary {
        if f.lookup_glyph_index(ch) != 0 {
            return Some(f);
        }
    }
    if bold {
        if let Some(f) = regular {
            if f.lookup_glyph_index(ch) != 0 {
                return Some(f);
            }
        }
    }
    if let Some(f) = fallback {
        if f.lookup_glyph_index(ch) != 0 {
            return Some(f);
        }
    }
    primary.or(fallback)
}

pub(super) fn select_font_with_custom<'a>(
    custom: Option<&'a Font>,
    regular: Option<&'a Font>,
    bold_font: Option<&'a Font>,
    fallback: Option<&'a Font>,
    ch: char,
    bold: bool,
) -> Option<&'a Font> {
    if let Some(cf) = custom {
        if cf.lookup_glyph_index(ch) != 0 {
            return Some(cf);
        }
    }
    select_font_ref(regular, bold_font, fallback, ch, bold)
}

fn compute_advance_per_px(
    regular: Option<&Font>,
    bold_font: Option<&Font>,
    fallback: Option<&Font>,
    ch: char,
    bold: bool,
) -> f32 {
    if let Some(font) = select_font_ref(regular, bold_font, fallback, ch, bold) {
        return font.metrics(ch, 100.0).advance_width * 0.01;
    }
    if (ch as u32) < 128 {
        if bold { 0.58 } else { 0.55 }
    } else {
        1.0
    }
}
