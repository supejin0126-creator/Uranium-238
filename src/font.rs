use std::collections::HashMap;
use std::fs;
use std::path::Path;

use fontdue::{Font, FontSettings};

pub const ATLAS_SIZE: u32 = 2048;
const GLYPH_PADDING: u32 = 1;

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
    regular: Option<Font>,
    bold: Option<Font>,
    fallback: Option<Font>,
    cache: HashMap<GlyphKey, GlyphEntry>,
    pixels: Vec<u8>,
    cursor_x: u32,
    cursor_y: u32,
    shelf_height: u32,
    dirty_rows: Option<(u32, u32)>,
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

        Self {
            regular,
            bold,
            fallback,
            cache: HashMap::with_capacity(2048),
            pixels: vec![0u8; (ATLAS_SIZE * ATLAS_SIZE) as usize],
            cursor_x: GLYPH_PADDING,
            cursor_y: GLYPH_PADDING,
            shelf_height: 0,
            dirty_rows: None,
        }
    }

    pub fn has_loaded_font(&self) -> bool {
        self.regular.is_some() || self.bold.is_some() || self.fallback.is_some()
    }

    pub fn atlas_data(&self) -> &[u8] {
        &self.pixels
    }

    /// Return `[min_y, max_y)` row span modified since the previous upload, clearing dirty state.
    pub fn take_dirty_rows(&mut self) -> Option<(u32, u32)> {
        self.dirty_rows.take()
    }

    /// Return font ascent for baseline alignment, falling back to `0.8 * font_size`.
    pub fn ascent(&self, font_size: f32, bold: bool) -> f32 {
        let font = if bold {
            self.bold.as_ref().or(self.regular.as_ref())
        } else {
            self.regular.as_ref()
        };
        if let Some(f) = font.or(self.fallback.as_ref()) {
            if let Some(lm) = f.horizontal_line_metrics(font_size.max(1.0)) {
                return lm.ascent;
            }
        }
        font_size * 0.8
    }

    /// Measure horizontal advance width of `text` at `font_size` in logical pixels.
    pub fn measure_text(&mut self, text: &str, font_size: f32, bold: bool) -> f32 {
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

    /// Layout a single-line text run into positioned `GlyphQuad`s at `origin = [x, y]`.
    /// `scale_factor` rasterizes glyphs at physical DPI resolution and snaps quads to physical pixels.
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
        let phys_px = (font_size * scale).max(6.0);
        let ascent = self.ascent(font_size, bold);
        let baseline_y = origin[1] + ascent;
        let mut pen_x = origin[0];

        for ch in text.chars() {
            if ch == '\n' || ch == '\r' {
                continue;
            }
            let entry = self.get_or_rasterize(ch, phys_px, bold);
            let logical_advance = entry.advance / scale;
            if entry.width > 0.0 && entry.height > 0.0 {
                let lw = entry.width / scale;
                let lh = entry.height / scale;
                let phys_gx = (pen_x * scale + entry.xmin).round();
                let phys_gy = (baseline_y * scale - entry.ymin - entry.height).round();

                out.push(GlyphQuad {
                    x: phys_gx / scale,
                    y: phys_gy / scale,
                    w: lw,
                    h: lh,
                    uv: entry.uv,
                });
            }
            pen_x += logical_advance;
        }
    }

    fn get_or_rasterize(&mut self, ch: char, px: f32, bold: bool) -> GlyphEntry {
        let px_clamped = px.clamp(6.0, 128.0);
        let px_halves = (px_clamped * 2.0).round() as u16;
        let key = GlyphKey {
            ch,
            px_halves,
            bold,
        };
        if let Some(&entry) = self.cache.get(&key) {
            return entry;
        }

        let raster_px = (px_halves as f32) * 0.5;
        let entry = self.rasterize_and_pack(ch, raster_px, bold);
        self.cache.insert(key, entry);
        entry
    }

    fn select_font(&self, ch: char, bold: bool) -> Option<&Font> {
        let primary = if bold {
            self.bold.as_ref().or(self.regular.as_ref())
        } else {
            self.regular.as_ref()
        };
        if let Some(f) = primary {
            if f.lookup_glyph_index(ch) != 0 {
                return Some(f);
            }
        }
        if bold {
            if let Some(f) = self.regular.as_ref() {
                if f.lookup_glyph_index(ch) != 0 {
                    return Some(f);
                }
            }
        }
        if let Some(f) = self.fallback.as_ref() {
            if f.lookup_glyph_index(ch) != 0 {
                return Some(f);
            }
        }
        primary.or(self.fallback.as_ref())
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
        let Some(font) = self.select_font(ch, bold) else {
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
            // Atlas full: reset shelf allocator and mark entire atlas dirty to clear stale pixels.
            self.pixels.fill(0);
            self.cache.clear();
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

        let dirty = atlas.take_dirty_rows().expect("rasterizing glyphs marks dirty rows");
        assert!(dirty.1 > dirty.0);
        assert!(dirty.1 < ATLAS_SIZE);
        assert!(atlas.take_dirty_rows().is_none(), "dirty span clears after take");
    }

    #[test]
    fn shelf_overflow_resets_atlas_cleanly() {
        let mut atlas = FontAtlas::new();
        // Force cursor near bottom of atlas so the next glyph triggers shelf overflow reset.
        atlas.cursor_y = ATLAS_SIZE - 10;
        atlas.shelf_height = 8;
        let mut quads = Vec::new();
        atlas.layout_text_run("A", [0.0, 0.0], 32.0, false, 1.0, &mut quads);
        assert_eq!(quads.len(), 1);
        assert!(atlas.cursor_y < 100);
        assert_eq!(atlas.take_dirty_rows(), Some((0, ATLAS_SIZE)));
    }
}
