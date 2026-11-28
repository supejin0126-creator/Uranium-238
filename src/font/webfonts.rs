use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};

use fontdue::{Font, FontSettings};

use super::measurer::select_font_with_custom;
use super::{quantize_px, FontAtlas, GlyphEntry, GlyphKey, GlyphQuad};
use crate::engine::css::normalize_font_family_key;

pub const MAX_WEB_FONT_FACES: usize = 1024;
pub const MAX_WEB_FONT_BYTES: usize = 8 * 1024 * 1024;

pub(super) struct WebFontFace {
    pub(super) font_id: u16,
    pub(super) font: Arc<Font>,
    pub(super) ascii_adv: [f32; 128],
    bytes_len: usize,
    content_hash: u64,
}

#[derive(Default)]
struct WebFontStore {
    faces: HashMap<String, [Option<Arc<WebFontFace>>; 2]>,
    by_id: HashMap<u16, Arc<WebFontFace>>,
    face_count: usize,
    next_id: u16,
    total_bytes: usize,
}

/// Thread-safe registry of decoded `@font-face` web fonts shared by `FontAtlas` and `FontTextMeasurer`.
pub struct WebFontRegistry {
    has_custom: AtomicBool,
    store: RwLock<WebFontStore>,
}

impl WebFontRegistry {
    pub fn new() -> Self {
        Self {
            has_custom: AtomicBool::new(false),
            store: RwLock::new(WebFontStore {
                faces: HashMap::new(),
                by_id: HashMap::new(),
                face_count: 0,
                next_id: 1,
                total_bytes: 0,
            }),
        }
    }

    #[inline]
    pub fn has_custom_fonts(&self) -> bool {
        self.has_custom.load(Ordering::Acquire)
    }

    pub(super) fn register(
        &self,
        family: &str,
        bold: bool,
        bytes: &[u8],
        regular: Option<&Font>,
        bold_font: Option<&Font>,
        fallback: Option<&Font>,
    ) -> Result<(u16, bool), String> {
        let family_key = normalize_font_family_key(family);
        if family_key.is_empty() {
            return Err("Empty web font family name".to_string());
        }
        if bytes.is_empty() || bytes.len() > MAX_WEB_FONT_BYTES {
            return Err(format!(
                "Web font payload size {} outside 1..={MAX_WEB_FONT_BYTES}",
                bytes.len()
            ));
        }
        let content_hash = fnv1a_bytes(bytes);
        let slot_idx = usize::from(bold);

        if let Ok(guard) = self.store.read() {
            if let Some(existing) = guard.faces.get(&family_key).and_then(|s| s[slot_idx].as_ref())
            {
                if existing.bytes_len == bytes.len() && existing.content_hash == content_hash {
                    return Ok((existing.font_id, false));
                }
            }
        }

        let font = Font::from_bytes(bytes, FontSettings::default())
            .map_err(|e| format!("Failed decoding web font '{family}': {e}"))?;
        let ascii_adv = compute_face_ascii_adv(&font, regular, bold_font, fallback, bold);
        let font_arc = Arc::new(font);

        let mut guard = self
            .store
            .write()
            .map_err(|_| "WebFontRegistry lock poisoned".to_string())?;

        if let Some(existing) = guard.faces.get(&family_key).and_then(|s| s[slot_idx].as_ref()) {
            if existing.bytes_len == bytes.len() && existing.content_hash == content_hash {
                return Ok((existing.font_id, false));
            }
            let new_total = guard
                .total_bytes
                .saturating_sub(existing.bytes_len)
                .saturating_add(bytes.len());
            if new_total > MAX_WEB_FONT_BYTES {
                return Err(format!(
                    "Web font registry exceeded {MAX_WEB_FONT_BYTES} bytes limit"
                ));
            }
            let fid = existing.font_id;
            let face = Arc::new(WebFontFace {
                font_id: fid,
                font: font_arc,
                ascii_adv,
                bytes_len: bytes.len(),
                content_hash,
            });
            guard.total_bytes = new_total;
            guard.by_id.insert(fid, Arc::clone(&face));
            if let Some(pair) = guard.faces.get_mut(&family_key) {
                pair[slot_idx] = Some(face);
            }
            self.has_custom.store(true, Ordering::Release);
            return Ok((fid, true));
        }

        if guard.face_count >= MAX_WEB_FONT_FACES {
            return Err(format!(
                "Web font registry exceeded {MAX_WEB_FONT_FACES} faces limit"
            ));
        }
        let new_total = guard.total_bytes.saturating_add(bytes.len());
        if new_total > MAX_WEB_FONT_BYTES {
            return Err(format!(
                "Web font registry exceeded {MAX_WEB_FONT_BYTES} bytes limit"
            ));
        }
        let fid = guard.next_id;
        guard.next_id = guard.next_id.saturating_add(1);
        guard.face_count += 1;
        guard.total_bytes = new_total;

        let face = Arc::new(WebFontFace {
            font_id: fid,
            font: font_arc,
            ascii_adv,
            bytes_len: bytes.len(),
            content_hash,
        });
        guard.by_id.insert(fid, Arc::clone(&face));
        guard.faces.entry(family_key).or_insert([None, None])[slot_idx] = Some(face);
        self.has_custom.store(true, Ordering::Release);
        Ok((fid, true))
    }

    #[inline]
    pub(super) fn resolve_face(&self, family_list: &str, bold: bool) -> Option<Arc<WebFontFace>> {
        if !self.has_custom_fonts() {
            return None;
        }
        let guard = self.store.read().ok()?;
        if !family_list.contains(',') {
            return lookup_family_in_store(&guard, family_list, bold);
        }
        for part in family_list.split(',') {
            if let Some(face) = lookup_family_in_store(&guard, part, bold) {
                return Some(face);
            }
        }
        None
    }

    #[inline]
    pub fn face_count(&self) -> usize {
        self.store.read().map(|g| g.face_count).unwrap_or(0)
    }

    #[inline]
    pub fn total_bytes(&self) -> usize {
        self.store.read().map(|g| g.total_bytes).unwrap_or(0)
    }
}

impl Default for WebFontRegistry {
    fn default() -> Self {
        Self::new()
    }
}

fn lookup_family_in_store(
    store: &WebFontStore,
    raw: &str,
    bold: bool,
) -> Option<Arc<WebFontFace>> {
    let fast_clean = !raw.bytes().any(|b| b.is_ascii_uppercase() || b == b'"' || b == b'\'')
        && raw == raw.trim()
        && !raw.contains("  ");
    let pair = if fast_clean {
        if raw.is_empty() {
            return None;
        }
        store.faces.get(raw)?
    } else {
        let key = normalize_font_family_key(raw);
        if key.is_empty() {
            return None;
        }
        store.faces.get(&key)?
    };
    if bold {
        pair[1].as_ref().or(pair[0].as_ref()).cloned()
    } else {
        pair[0].as_ref().or(pair[1].as_ref()).cloned()
    }
}

fn compute_face_ascii_adv(
    custom: &Font,
    regular: Option<&Font>,
    bold_font: Option<&Font>,
    fallback: Option<&Font>,
    bold: bool,
) -> [f32; 128] {
    let mut table = [if bold { 0.58f32 } else { 0.55f32 }; 128];
    table[b'\n' as usize] = 0.0;
    table[b'\r' as usize] = 0.0;
    for b in 0u8..128 {
        if b == b'\n' || b == b'\r' {
            continue;
        }
        let ch = b as char;
        if let Some(f) = select_font_with_custom(Some(custom), regular, bold_font, fallback, ch, bold)
        {
            table[b as usize] = f.metrics(ch, 100.0).advance_width * 0.01;
        }
    }
    table
}

#[inline]
fn fnv1a_bytes(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325_u64;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

pub(super) fn load_first_font<'a>(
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

#[inline]
pub(super) fn push_glyph_quad(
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

impl FontAtlas {
    /// Decode and register a dynamic `@font-face` font, invalidating cached glyphs/metrics for its slot.
    /// Returns `Ok(true)` if newly registered or updated, `Ok(false)` if identical bytes were already loaded.
    pub fn register_web_font(
        &mut self,
        family: &str,
        bold: bool,
        bytes: &[u8],
    ) -> Result<bool, String> {
        let (font_id, changed) = self.web_fonts.register(
            family,
            bold,
            bytes,
            self.regular.as_deref(),
            self.bold.as_deref(),
            self.fallback.as_deref(),
        )?;
        if changed {
            self.cache.retain(|k, _| k.font_id != font_id);
            self.ascii_cache.retain(|t| t.2 != font_id);
            self.ascent_cache.retain(|&(_, _, fid, _)| fid != font_id);
        }
        Ok(changed)
    }

    #[inline]
    pub(super) fn resolve_font_slot(
        &self,
        family: Option<&str>,
        bold: bool,
    ) -> (u16, Option<Arc<Font>>) {
        let Some(fam) = family else {
            return (0, None);
        };
        if let Some(face) = self.web_fonts.resolve_face(fam, bold) {
            (face.font_id, Some(Arc::clone(&face.font)))
        } else {
            (0, None)
        }
    }

    /// Return font ascent for `family` (or system default when `None`/unloaded).
    pub fn ascent_with_family(&self, font_size: f32, bold: bool, family: Option<&str>) -> f32 {
        let (font_id, custom) = self.resolve_font_slot(family, bold);
        let px_halves = quantize_px(font_size);
        for &(k_px, k_bold, k_fid, asc) in &self.ascent_cache {
            if k_px == px_halves && k_bold == bold && k_fid == font_id {
                return asc;
            }
        }
        self.compute_ascent_with_font(font_size, bold, custom.as_deref())
    }

    /// Measure horizontal advance width of `text` using optional custom `font-family`.
    pub fn measure_text_with_family(
        &mut self,
        text: &str,
        font_size: f32,
        bold: bool,
        family: Option<&str>,
    ) -> f32 {
        let (font_id, custom) = self.resolve_font_slot(family, bold);
        let px_halves = quantize_px(font_size);
        let mut slot = self.ensure_ascii_slot(px_halves, bold, font_id);
        let mut width = 0.0f32;
        for ch in text.chars() {
            if ch == '\n' || ch == '\r' {
                continue;
            }
            let code = ch as u32;
            let entry = if code < 128 {
                match self.ascii_cache[slot].3[code as usize] {
                    Some(e) => e,
                    None => {
                        let e = self.get_or_rasterize(
                            ch,
                            font_size,
                            bold,
                            font_id,
                            custom.as_deref(),
                        );
                        slot = self.ensure_ascii_slot(px_halves, bold, font_id);
                        e
                    }
                }
            } else {
                let e = self.get_or_rasterize(ch, font_size, bold, font_id, custom.as_deref());
                slot = self.ensure_ascii_slot(px_halves, bold, font_id);
                e
            };
            width += entry.advance;
        }
        width
    }

    /// Family-aware pre-warming for parallel cached glyph shaping.
    pub fn prewarm_text_run_with_family(
        &mut self,
        text: &str,
        font_size: f32,
        bold: bool,
        scale_factor: f32,
        family: Option<&str>,
    ) {
        let (font_id, custom) = self.resolve_font_slot(family, bold);
        let scale = scale_factor.max(1.0);
        let phys_px = (font_size * scale).max(6.0);
        let _ = self.ascent_cached(font_size, bold, font_id, custom.as_deref());
        let px_halves = quantize_px(phys_px);
        let mut slot = self.ensure_ascii_slot(px_halves, bold, font_id);
        for ch in text.chars() {
            if ch == '\n' || ch == '\r' {
                continue;
            }
            let code = ch as u32;
            let missing = if code < 128 {
                self.ascii_cache[slot].3[code as usize].is_none()
            } else {
                !self.cache.contains_key(&GlyphKey {
                    ch,
                    px_halves,
                    bold,
                    font_id,
                })
            };
            if missing {
                let _ = self.get_or_rasterize(ch, phys_px, bold, font_id, custom.as_deref());
                slot = self.ensure_ascii_slot(px_halves, bold, font_id);
            }
        }
    }

    /// Family-aware lock-free read-only shaping pass for pre-warmed glyphs.
    #[allow(clippy::too_many_arguments)]
    pub fn layout_text_run_cached_with_family(
        &self,
        text: &str,
        origin: [f32; 2],
        font_size: f32,
        bold: bool,
        scale_factor: f32,
        family: Option<&str>,
        out: &mut Vec<GlyphQuad>,
    ) {
        let (font_id, custom) = self.resolve_font_slot(family, bold);
        let scale = scale_factor.max(1.0);
        let inv_scale = 1.0 / scale;
        let phys_px = (font_size * scale).max(6.0);
        let px_halves = quantize_px(phys_px);
        let ascent = self
            .ascent_cache
            .iter()
            .find(|&&(k_px, k_b, k_f, _)| k_px == px_halves && k_b == bold && k_f == font_id)
            .map(|&(_, _, _, a)| a)
            .unwrap_or_else(|| self.compute_ascent_with_font(font_size, bold, custom.as_deref()));
        let baseline_y = origin[1] + ascent;
        let mut pen_x = origin[0];
        let ascii_table = self.find_ascii_table(px_halves, bold, font_id);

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
                self.cache
                    .get(&GlyphKey {
                        ch,
                        px_halves,
                        bold,
                        font_id,
                    })
                    .copied()
            };
            if let Some(entry) = entry {
                push_glyph_quad(entry, pen_x, baseline_y, scale, inv_scale, out);
                pen_x += entry.advance * inv_scale;
            }
        }
    }

    /// Family-aware text run shaping into positioned `GlyphQuad`s at `origin = [x, y]`.
    #[allow(clippy::too_many_arguments)]
    pub fn layout_text_run_with_family(
        &mut self,
        text: &str,
        origin: [f32; 2],
        font_size: f32,
        bold: bool,
        scale_factor: f32,
        family: Option<&str>,
        out: &mut Vec<GlyphQuad>,
    ) {
        let (font_id, custom) = self.resolve_font_slot(family, bold);
        let scale = scale_factor.max(1.0);
        let inv_scale = 1.0 / scale;
        let phys_px = (font_size * scale).max(6.0);
        let px_halves = quantize_px(phys_px);
        let ascent = self.ascent_cached(font_size, bold, font_id, custom.as_deref());
        let baseline_y = origin[1] + ascent;
        let mut pen_x = origin[0];
        let mut slot = self.ensure_ascii_slot(px_halves, bold, font_id);

        for ch in text.chars() {
            if ch == '\n' || ch == '\r' {
                continue;
            }
            let code = ch as u32;
            let entry = if code < 128 {
                match self.ascii_cache[slot].3[code as usize] {
                    Some(e) => e,
                    None => {
                        let e =
                            self.get_or_rasterize(ch, phys_px, bold, font_id, custom.as_deref());
                        slot = self.ensure_ascii_slot(px_halves, bold, font_id);
                        e
                    }
                }
            } else {
                let e = self.get_or_rasterize(ch, phys_px, bold, font_id, custom.as_deref());
                slot = self.ensure_ascii_slot(px_halves, bold, font_id);
                e
            };
            push_glyph_quad(entry, pen_x, baseline_y, scale, inv_scale, out);
            pen_x += entry.advance * inv_scale;
        }
    }
}
