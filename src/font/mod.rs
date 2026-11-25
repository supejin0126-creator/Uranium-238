mod measurer;

pub use measurer::FontTextMeasurer;

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use fontdue::{Font, FontSettings};

use measurer::select_font_ref;

pub const ATLAS_SIZE: u32 = 2048;
const GLYPH_PADDING: u32 = 1;

type AsciiGlyphTable = (u16, bool, Box<[Option<GlyphEntry>; 128]>);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct GlyphKey {
    ch: char,
    px_halves: u16,
    bold: bool,
}

/// Cached glyph metrics and normalized UV coordinates inside the R8 atlas texture.
#[derive(Debug, Clone, Copy)]
pub struct GlyphEntry {
    pub uv: [f32; 4], // [u0, v0, u1, v1]
    pub width: f32,
    pub height: f32,
    pub xmin: f32,
    pub ymin: f32,
    pub advance: f32,
}

/// Positioned glyph quad in pixel coordinates ready for GPU instancing.
#[derive(Debug, Clone, Copy)]
pub struct GlyphQuad {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub uv: [f32; 4],
}

/// Shelf-packed R8 glyph texture atlas backed by `fontdue`.
pub struct FontAtlas {
    regular: Option<Arc<Font>>,
    bold: Option<Arc<Font>>,
    fallback: Option<Arc<Font>>,
    cache: HashMap<GlyphKey, GlyphEntry>,
    ascii_cache: Vec<AsciiGlyphTable>,
    ascent_cache: Vec<(u16, bool, f32)>,
    measurer: Arc<FontTextMeasurer>,
    pixels: Vec<u8>,
    cursor_x: u32,
    cursor_y: u32,
    shelf_height: u32,
    dirty_rows: Option<(u32, u32)>,
    reset_count: u64,
}

impl FontAtlas {
    /// Load Windows system fonts (`malgun.ttf` / `segoeui.ttf` + bold variants) with fallbacks.
    pub fn new() -> Self {
        let (regular, regular_path) = load_first_font(
            &[
                r"C:\Windows\Fonts\malgun.ttf",
                r"C:\Windows\Fonts\segoeui.ttf",
                r"C:\Windows\Fonts\arial.ttf",
                r"C:\Windows\Fonts\consola.ttf",
                "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
                "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            ],
            None,
        );
        let (bold, _) = load_first_font(
            &[
                r"C:\Windows\Fonts\malgunbd.ttf",
                r"C:\Windows\Fonts\segoeuib.ttf",
                r"C:\Windows\Fonts\arialbd.ttf",
                r"C:\Windows\Fonts\consolab.ttf",
                "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
            ],
            None,
        );
        let (fallback, _) = load_first_font(
            &[
                r"C:\Windows\Fonts\segoeui.ttf",
                r"C:\Windows\Fonts\malgun.ttf",
                r"C:\Windows\Fonts\seguisym.ttf",
                r"C:\Windows\Fonts\arial.ttf",
            ],
            regular_path,
        );

        let regular = regular.map(Arc::new);
        let bold = bold.map(Arc::new);
        let fallback = fallback.map(Arc::new);
        let measurer = Arc::new(FontTextMeasurer::from_fonts(
            regular.clone(),
            bold.clone(),
            fallback.clone(),
        ));

        Self {
            regular,
            bold,
            fallback,
            cache: HashMap::with_capacity(2048),
            ascii_cache: Vec::with_capacity(16),
            ascent_cache: Vec::with_capacity(16),
            measurer,
            pixels: vec![0u8; (ATLAS_SIZE * ATLAS_SIZE) as usize],
            cursor_x: GLYPH_PADDING,
            cursor_y: GLYPH_PADDING,
            shelf_height: 0,
            dirty_rows: None,
            reset_count: 0,
        }
    }

    pub fn has_loaded_font(&self) -> bool {
        self.regular.is_some() || self.bold.is_some() || self.fallback.is_some()
    }

    /// Returns a lock-free ASCII / cached Unicode `TextMeasurer` sharing this atlas's loaded fonts.
    pub fn text_measurer(&self) -> Arc<FontTextMeasurer> {
        Arc::clone(&self.measurer)
    }

    pub fn atlas_data(&self) -> &[u8] {
        &self.pixels
    }

    /// Number of times the glyph atlas overflowed and cleared cached UVs.
    pub fn reset_count(&self) -> u64 {
        self.reset_count
    }

    /// Return `[min_y, max_y)` row span modified since the previous upload, clearing dirty state.
    pub fn take_dirty_rows(&mut self) -> Option<(u32, u32)> {
        self.dirty_rows.take()
    }

    /// Return font ascent for baseline alignment, falling back to `0.8 * font_size`.
    pub fn ascent(&self, font_size: f32, bold: bool) -> f32 {
        let px_halves = quantize_px(font_size);
        for &(k_px, k_bold, asc) in &self.ascent_cache {
            if k_px == px_halves && k_bold == bold {
                return asc;
            }
        }
        self.compute_ascent(font_size, bold)
    }

    fn ascent_cached(&mut self, font_size: f32, bold: bool) -> f32 {
        let px_halves = quantize_px(font_size);
        for &(k_px, k_bold, asc) in &self.ascent_cache {
            if k_px == px_halves && k_bold == bold {
                return asc;
            }
        }
        let asc = self.compute_ascent(font_size, bold);
        if self.ascent_cache.len() < 64 {
            self.ascent_cache.push((px_halves, bold, asc));
        }
        asc
    }

    fn compute_ascent(&self, font_size: f32, bold: bool) -> f32 {
        let font = if bold {
            self.bold.as_deref().or(self.regular.as_deref())
        } else {
            self.regular.as_deref()
        };
        if let Some(f) = font.or(self.fallback.as_deref()) {
            if let Some(lm) = f.horizontal_line_metrics(font_size.max(1.0)) {
                return lm.ascent;
            }
        }
        font_size * 0.8
    }

    /// Measure horizontal advance width of `text` at `font_size` in logical pixels.
    pub fn measure_text(&mut self, text: &str, font_size: f32, bold: bool) -> f32 {
        if text.is_ascii() {
            let px_halves = quantize_px(font_size);
            let mut slot = self.ensure_ascii_slot(px_halves, bold);
            let mut width = 0.0f32;
            for &b in text.as_bytes() {
                if b == b'\n' || b == b'\r' {
                    continue;
                }
                let entry = match self.ascii_cache[slot].2[b as usize] {
                    Some(e) => e,
                    None => {
                        let e = self.get_or_rasterize(b as char, font_size, bold);
                        slot = self.ensure_ascii_slot(px_halves, bold);
                        e
                    }
                };
                width += entry.advance;
            }
            return width;
        }
        let mut width = 0.0f32;
        for ch in text.chars() {
            if ch == '\n' || ch == '\r' {
                continue;
            }
            let entry = self.get_or_rasterize(ch, font_size, bold);
            width += entry.advance;
        }
        width
    }

    /// Pre-rasterizes all glyphs in `text` so parallel read-only `layout_text_run_cached` hits 100% cache.
    pub fn prewarm_text_run(&mut self, text: &str, font_size: f32, bold: bool, scale_factor: f32) {
        let scale = scale_factor.max(1.0);
        let phys_px = (font_size * scale).max(6.0);
        let _ = self.ascent_cached(font_size, bold);
        let px_halves = quantize_px(phys_px);
        let mut slot = self.ensure_ascii_slot(px_halves, bold);
        if text.is_ascii() {
            for &b in text.as_bytes() {
                if b == b'\n' || b == b'\r' {
                    continue;
                }
                if self.ascii_cache[slot].2[b as usize].is_none() {
                    let _ = self.get_or_rasterize(b as char, phys_px, bold);
                    slot = self.ensure_ascii_slot(px_halves, bold);
                }
            }
            return;
        }
        for ch in text.chars() {
            if ch == '\n' || ch == '\r' {
                continue;
            }
            let code = ch as u32;
            if code < 128 {
                if self.ascii_cache[slot].2[code as usize].is_none() {
                    let _ = self.get_or_rasterize(ch, phys_px, bold);
                    slot = self.ensure_ascii_slot(px_halves, bold);
                }
            } else {
                let key = GlyphKey { ch, px_halves, bold };
                if !self.cache.contains_key(&key) {
                    let _ = self.get_or_rasterize(ch, phys_px, bold);
                    slot = self.ensure_ascii_slot(px_halves, bold);
                }
            }
        }
    }

    /// Lock-free read-only shaping pass for glyphs already warmed via `prewarm_text_run`.
    pub fn layout_text_run_cached(
        &self,
        text: &str,
        origin: [f32; 2],
        font_size: f32,
        bold: bool,
        scale_factor: f32,
        out: &mut Vec<GlyphQuad>,
    ) {
        let scale = scale_factor.max(1.0);
        let inv_scale = 1.0 / scale;
        let phys_px = (font_size * scale).max(6.0);
        let px_halves = quantize_px(phys_px);
        let ascent = self.ascent(font_size, bold);
        let baseline_y = origin[1] + ascent;
        let mut pen_x = origin[0];
        let ascii_table = self.find_ascii_table(px_halves, bold);

        if text.is_ascii() {
            if let Some(table) = ascii_table {
                for &b in text.as_bytes() {
                    if b == b'\n' || b == b'\r' {
                        continue;
                    }
                    if let Some(entry) = table[b as usize] {
                        push_glyph_quad(entry, pen_x, baseline_y, scale, inv_scale, out);
                        pen_x += entry.advance * inv_scale;
                    }
                }
            }
            return;
        }

        for ch in text.chars() {
            if ch == '\n' || ch == '\r' {
                continue;
            }
            let code = ch as u32;
            let entry = if code < 128 {
                ascii_table.and_then(|t| t[code as usize])
            } else {
                self.cache.get(&GlyphKey { ch, px_halves, bold }).copied()
            };
            if let Some(entry) = entry {
                push_glyph_quad(entry, pen_x, baseline_y, scale, inv_scale, out);
                pen_x += entry.advance * inv_scale;
            }
        }
    }

    /// Layout a single-line text run into positioned `GlyphQuad`s at `origin = [x, y]`.
    pub fn layout_text_run(
        &mut self,
        text: &str,
        origin: [f32; 2],
        font_size: f32,
        bold: bool,
        scale_factor: f32,
        out: &mut Vec<GlyphQuad>,
    ) {
        let scale = scale_factor.max(1.0);
        let inv_scale = 1.0 / scale;
        let phys_px = (font_size * scale).max(6.0);
        let px_halves = quantize_px(phys_px);
        let ascent = self.ascent_cached(font_size, bold);
        let baseline_y = origin[1] + ascent;
        let mut pen_x = origin[0];
        let mut slot = self.ensure_ascii_slot(px_halves, bold);

        if text.is_ascii() {
            for &b in text.as_bytes() {
                if b == b'\n' || b == b'\r' {
                    continue;
                }
                let entry = match self.ascii_cache[slot].2[b as usize] {
                    Some(e) => e,
                    None => {
                        let e = self.get_or_rasterize(b as char, phys_px, bold);
                        slot = self.ensure_ascii_slot(px_halves, bold);
                        e
                    }
                };
                push_glyph_quad(entry, pen_x, baseline_y, scale, inv_scale, out);
                pen_x += entry.advance * inv_scale;
            }
            return;
        }

        for ch in text.chars() {
            if ch == '\n' || ch == '\r' {
                continue;
            }
            let code = ch as u32;
            let entry = if code < 128 {
                match self.ascii_cache[slot].2[code as usize] {
                    Some(e) => e,
                    None => {
                        let e = self.get_or_rasterize(ch, phys_px, bold);
                        slot = self.ensure_ascii_slot(px_halves, bold);
                        e
                    }
                }
            } else {
                let e = self.get_or_rasterize(ch, phys_px, bold);
                slot = self.ensure_ascii_slot(px_halves, bold);
                e
            };
            push_glyph_quad(entry, pen_x, baseline_y, scale, inv_scale, out);
            pen_x += entry.advance * inv_scale;
        }
    }

    #[inline]
    fn find_ascii_table(&self, px_halves: u16, bold: bool) -> Option<&[Option<GlyphEntry>; 128]> {
        for (k_px, k_bold, table) in &self.ascii_cache {
            if *k_px == px_halves && *k_bold == bold {
                return Some(table);
            }
        }
        None
    }

    fn ensure_ascii_slot(&mut self, px_halves: u16, bold: bool) -> usize {
        for (idx, (k_px, k_bold, _)) in self.ascii_cache.iter().enumerate() {
            if *k_px == px_halves && *k_bold == bold {
                return idx;
            }
        }
        self.ascii_cache
            .push((px_halves, bold, Box::new([None; 128])));
        self.ascii_cache.len() - 1
    }

    fn get_or_rasterize(&mut self, ch: char, px: f32, bold: bool) -> GlyphEntry {
        let px_halves = quantize_px(px);
        let code = ch as u32;
        if code < 128 {
            if let Some(entry) = self
                .find_ascii_table(px_halves, bold)
                .and_then(|t| t[code as usize])
            {
                return entry;
            }
        } else {
            let key = GlyphKey { ch, px_halves, bold };
            if let Some(&entry) = self.cache.get(&key) {
                return entry;
            }
        }

        let raster_px = (px_halves as f32) * 0.5;
        let entry = self.rasterize_and_pack(ch, raster_px, bold);
        if code < 128 {
            let slot = self.ensure_ascii_slot(px_halves, bold);
            self.ascii_cache[slot].2[code as usize] = Some(entry);
        } else {
            self.cache.insert(GlyphKey { ch, px_halves, bold }, entry);
        }
        entry
    }

    fn mark_dirty_rows(&mut self, start_y: u32, end_y: u32) {
        let clamped_start = start_y.min(ATLAS_SIZE);
        let clamped_end = end_y.min(ATLAS_SIZE);
        if clamped_end <= clamped_start {
            return;
        }
        self.dirty_rows = Some(match self.dirty_rows {
            Some((min_y, max_y)) => (min_y.min(clamped_start), max_y.max(clamped_end)),
            None => (clamped_start, clamped_end),
        });
    }

    fn rasterize_and_pack(&mut self, ch: char, px: f32, bold: bool) -> GlyphEntry {
        let Some(font) = select_font_ref(
            self.regular.as_deref(),
            self.bold.as_deref(),
            self.fallback.as_deref(),
            ch,
            bold,
        ) else {
            return GlyphEntry {
                uv: [0.0; 4],
                width: 0.0,
                height: 0.0,
                xmin: 0.0,
                ymin: 0.0,
                advance: px * 0.5,
            };
        };

        let (metrics, bitmap) = font.rasterize(ch, px);
        if metrics.width == 0 || metrics.height == 0 {
            return GlyphEntry {
                uv: [0.0; 4],
                width: 0.0,
                height: 0.0,
                xmin: metrics.xmin as f32,
                ymin: metrics.ymin as f32,
                advance: metrics.advance_width,
            };
        }

        let gw = metrics.width as u32;
        let gh = metrics.height as u32;
        if gw + GLYPH_PADDING * 2 > ATLAS_SIZE || gh + GLYPH_PADDING * 2 > ATLAS_SIZE {
            return GlyphEntry {
                uv: [0.0; 4],
                width: 0.0,
                height: 0.0,
                xmin: 0.0,
                ymin: 0.0,
                advance: metrics.advance_width,
            };
        }

        if self.cursor_x + gw + GLYPH_PADDING > ATLAS_SIZE {
            self.cursor_x = GLYPH_PADDING;
            self.cursor_y += self.shelf_height + GLYPH_PADDING;
            self.shelf_height = 0;
        }
        if self.cursor_y + gh + GLYPH_PADDING > ATLAS_SIZE {
            self.pixels.fill(0);
            self.cache.clear();
            self.ascii_cache.clear();
            self.reset_count = self.reset_count.wrapping_add(1);
            self.cursor_x = GLYPH_PADDING;
            self.cursor_y = GLYPH_PADDING;
            self.shelf_height = 0;
            self.mark_dirty_rows(0, ATLAS_SIZE);
        }

        let dst_x = self.cursor_x;
        let dst_y = self.cursor_y;
        for row in 0..gh {
            let src_start = (row * gw) as usize;
            let dst_start = ((dst_y + row) * ATLAS_SIZE + dst_x) as usize;
            self.pixels[dst_start..dst_start + gw as usize]
                .copy_from_slice(&bitmap[src_start..src_start + gw as usize]);
        }

        self.cursor_x += gw + GLYPH_PADDING;
        self.shelf_height = self.shelf_height.max(gh);
        self.mark_dirty_rows(dst_y, dst_y + gh);

        let inv = 1.0 / (ATLAS_SIZE as f32);
        GlyphEntry {
            uv: [
                dst_x as f32 * inv,
                dst_y as f32 * inv,
                (dst_x + gw) as f32 * inv,
                (dst_y + gh) as f32 * inv,
            ],
            width: gw as f32,
            height: gh as f32,
            xmin: metrics.xmin as f32,
            ymin: metrics.ymin as f32,
            advance: metrics.advance_width,
        }
    }
}

impl Default for FontAtlas {
    fn default() -> Self {
        Self::new()
    }
}

#[inline]
fn quantize_px(px: f32) -> u16 {
    (px.clamp(6.0, 128.0) * 2.0).round() as u16
}

#[inline]
fn push_glyph_quad(
    entry: GlyphEntry,
    pen_x: f32,
    baseline_y: f32,
    scale: f32,
    inv_scale: f32,
    out: &mut Vec<GlyphQuad>,
) {
    if entry.width > 0.0 && entry.height > 0.0 {
        let lw = entry.width * inv_scale;
        let lh = entry.height * inv_scale;
        let phys_gx = (pen_x * scale + entry.xmin).round();
        let phys_gy = (baseline_y * scale - entry.ymin - entry.height).round();
        out.push(GlyphQuad {
            x: phys_gx * inv_scale,
            y: phys_gy * inv_scale,
            w: lw,
            h: lh,
            uv: entry.uv,
        });
    }
}

fn load_first_font<'a>(
    candidates: &[&'a str],
    skip_path: Option<&str>,
) -> (Option<Font>, Option<&'a str>) {
    for &path_str in candidates {
        if skip_path == Some(path_str) {
            continue;
        }
        let path = Path::new(path_str);
        if path.exists() {
            if let Ok(bytes) = fs::read(path) {
                if let Ok(font) = Font::from_bytes(bytes, FontSettings::default()) {
                    return (Some(font), Some(path_str));
                }
            }
        }
    }
    (None, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::TextMeasurer;

    #[test]
    fn loads_system_font_and_rasterizes_korean_and_ascii() {
        let mut atlas = FontAtlas::new();
        assert!(atlas.has_loaded_font(), "expected Windows font to load");
        assert!(atlas.take_dirty_rows().is_none(), "fresh atlas starts clean");

        let mut quads = Vec::new();
        atlas.layout_text_run("Hello 한글 tWFWB!", [10.0, 20.0], 16.0, false, 1.25, &mut quads);
        assert!(quads.len() >= 10);
        let width = atlas.measure_text("세계에서 가장 빠른 웹 브라우저", 16.0, true);
        assert!(width > 50.0);

        let measurer = atlas.text_measurer();
        let ascii_atlas = atlas.measure_text("Hello tWFWB 12345", 16.0, false);
        let ascii_fast = measurer.measure_text("Hello tWFWB 12345", 16.0, false);
        assert!(
            (ascii_atlas - ascii_fast).abs() < 0.25,
            "ASCII measurer mismatch: atlas={ascii_atlas}, fast={ascii_fast}"
        );
        let ko_fast = measurer.measure_text("세계에서 가장 빠른 웹 브라우저", 16.0, true);
        assert!(
            (width - ko_fast).abs() < 0.5,
            "Korean measurer mismatch: atlas={width}, fast={ko_fast}"
        );

        atlas.prewarm_text_run("Hello 한글 tWFWB!", 16.0, false, 1.25);
        let mut cached_quads = Vec::new();
        atlas.layout_text_run_cached(
            "Hello 한글 tWFWB!",
            [10.0, 20.0],
            16.0,
            false,
            1.25,
            &mut cached_quads,
        );
        assert_eq!(quads.len(), cached_quads.len());
        assert!((quads[0].x - cached_quads[0].x).abs() < 0.001);

        let dirty = atlas.take_dirty_rows().expect("rasterizing glyphs marks dirty rows");
        assert!(dirty.1 > dirty.0);
        assert!(dirty.1 < ATLAS_SIZE);
        assert!(atlas.take_dirty_rows().is_none(), "dirty span clears after take");
    }

    #[test]
    fn shelf_overflow_resets_atlas_cleanly() {
        let mut atlas = FontAtlas::new();
        atlas.cursor_y = ATLAS_SIZE - 10;
        atlas.shelf_height = 8;
        let resets_before = atlas.reset_count();
        let mut quads = Vec::new();
        atlas.layout_text_run("A", [0.0, 0.0], 32.0, false, 1.0, &mut quads);
        assert_eq!(quads.len(), 1);
        assert!(atlas.cursor_y < 100);
        assert_eq!(atlas.reset_count(), resets_before + 1);
        assert_eq!(atlas.take_dirty_rows(), Some((0, ATLAS_SIZE)));
    }
}
