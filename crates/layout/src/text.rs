//! Shared text measurement for Mugen (spike: taffy-cosmic-text).
//!
//! Single source of truth for text metrics: `mugen-layout` measures
//! with cosmic-text shaping, and `mugen-renderer` paints with the
//! same `FontSystem` settings and the same constants below. This
//! replaces the old split where layout guessed 8 logical px per
//! character while the renderer's bitmap font drew 12 px per
//! character, so Row widths systematically under-measured text.
//!
//! Font strategy (spike): system fonts discovered by fontdb via
//! `FontSystem::new()` (fontconfig on Linux, system font dirs on
//! macOS). No bundled font yet — see SPIKE.md for the
//! determinism-vs-size tradeoff and the recommendation to bundle
//! one OFL font before shipping. If no font matches (headless CI
//! with no fonts installed), measurement falls back to a
//! 0.5em-per-character estimate so layout still produces sane,
//! non-zero geometry instead of collapsing text to 0x0.
//!
//! Protocol v1 has no text-size field, so all text measures at one
//! size for now. `TEXT_LINE_HEIGHT` deliberately stays 20.0, the
//! line height the hand-rolled layout used, so vertical rhythm in
//! existing trees does not change.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping, Wrap};

/// Logical font size for all protocol text (no size field in v1).
pub const TEXT_FONT_SIZE: f32 = 14.0;
/// Logical line height. Matches the pre-Taffy layout's 20px line.
pub const TEXT_LINE_HEIGHT: f32 = 20.0;

/// Fallback advance estimate when no system font is available:
/// 0.5em at `TEXT_FONT_SIZE`. Only used when shaping yields no
/// glyphs for non-empty text (e.g. no fonts installed).
const FALLBACK_CHAR_WIDTH: f32 = TEXT_FONT_SIZE * 0.5;

fn font_system() -> &'static Mutex<FontSystem> {
    static FONT_SYSTEM: OnceLock<Mutex<FontSystem>> = OnceLock::new();
    FONT_SYSTEM.get_or_init(|| Mutex::new(FontSystem::new()))
}

/// Shaping is the expensive part of layout (~0.2ms per string on
/// the VM), and the same tree is re-laid-out on every resize and
/// hit-test, so measurements are cached by (text, wrap width).
/// Fonts never change at runtime in v0, so entries never go
/// stale; the cache is cleared wholesale past a cap instead of
/// growing without bound on adversarial app text.
const MEASURE_CACHE_CAP: usize = 4096;

/// (text, wrap-width bits) -> (width, height), logical px.
type MeasureCache = HashMap<(String, Option<u32>), (f32, f32)>;

fn measure_cache() -> &'static Mutex<MeasureCache> {
    static CACHE: OnceLock<Mutex<MeasureCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cache_get(text: &str, max_width: Option<f32>) -> Option<(f32, f32)> {
    let key = (text.to_string(), max_width.map(f32::to_bits));
    measure_cache().lock().ok()?.get(&key).copied()
}

fn cache_put(text: &str, max_width: Option<f32>, size: (f32, f32)) {
    if let Ok(mut cache) = measure_cache().lock() {
        if cache.len() >= MEASURE_CACHE_CAP {
            cache.clear();
        }
        cache.insert((text.to_string(), max_width.map(f32::to_bits)), size);
    }
}

fn fallback_measure(text: &str, max_width: Option<f32>) -> (f32, f32) {
    if text.is_empty() {
        return (0.0, 0.0);
    }
    let unwrapped = text.chars().count() as f32 * FALLBACK_CHAR_WIDTH;
    match max_width {
        Some(w) if w > 0.0 && unwrapped > w => {
            let lines = (unwrapped / w).ceil().max(1.0);
            (w, lines * TEXT_LINE_HEIGHT)
        }
        _ => (unwrapped, TEXT_LINE_HEIGHT),
    }
}

/// Measure `text` at the shared metrics, optionally wrapping at
/// `max_width` logical px. Returns `(width, height)` in logical
/// pixels. Empty text measures `(0, 0)`, matching the old layout.
pub fn measure_text_wrapped(text: &str, max_width: Option<f32>) -> (f32, f32) {
    if text.is_empty() {
        return (0.0, 0.0);
    }
    if let Some(size) = cache_get(text, max_width) {
        return size;
    }
    let size = measure_uncached(text, max_width);
    cache_put(text, max_width, size);
    size
}

fn measure_uncached(text: &str, max_width: Option<f32>) -> (f32, f32) {
    let Ok(mut font_system) = font_system().lock() else {
        // Poisoned lock = a prior panic while shaping. Degrade to
        // the estimate rather than propagating the panic into the
        // shell; layout must never take the window down.
        return fallback_measure(text, max_width);
    };
    let metrics = Metrics::new(TEXT_FONT_SIZE, TEXT_LINE_HEIGHT);
    let mut buffer = Buffer::new(&mut font_system, metrics);
    if let Some(w) = max_width {
        buffer.set_wrap(Wrap::Word);
        buffer.set_size(Some(w.max(0.0)), None);
    } else {
        buffer.set_wrap(Wrap::None);
    }
    buffer.set_text(
        text,
        &Attrs::new().family(Family::SansSerif),
        Shaping::Advanced,
        None,
    );
    buffer.shape_until_scroll(&mut font_system, false);
    let mut width = 0.0f32;
    let mut height = 0.0f32;
    for run in buffer.layout_runs() {
        width = width.max(run.line_w);
        height += run.line_height;
    }
    if width <= 0.0 {
        // Shaping produced nothing for non-empty text: almost
        // certainly no usable system font. Estimate instead of
        // collapsing the node to zero size.
        return fallback_measure(text, max_width);
    }
    (width, height)
}

/// Measure `text` unwrapped (single line). See
/// [`measure_text_wrapped`].
pub fn measure_text(text: &str) -> (f32, f32) {
    measure_text_wrapped(text, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_text_measures_zero() {
        assert_eq!(measure_text(""), (0.0, 0.0));
    }

    #[test]
    fn single_line_height_is_line_height() {
        let (_, h) = measure_text("Tasks");
        assert_eq!(h, TEXT_LINE_HEIGHT);
    }

    #[test]
    fn wider_text_measures_wider() {
        let (short, _) = measure_text("ab");
        let (long, _) = measure_text("abcdefgh");
        assert!(long > short, "long={long} short={short}");
        assert!(short > 0.0);
    }

    #[test]
    fn wrapping_narrows_and_tallens() {
        let text = "Ship Mugen v0.1 with a really nice web app rendered inside it";
        let (unwrapped_w, unwrapped_h) = measure_text(text);
        let (wrapped_w, wrapped_h) = measure_text_wrapped(text, Some(80.0));
        assert!(wrapped_w <= 80.0, "wrapped_w={wrapped_w}");
        assert!(wrapped_w < unwrapped_w);
        assert!(wrapped_h > unwrapped_h, "wrapped_h={wrapped_h}");
    }

    #[test]
    fn lowercase_and_mixed_case_measure() {
        // The bitmap font could only draw uppercase; shaping must
        // handle real case and punctuation without collapsing.
        let (w, h) = measure_text("Water the plants!");
        assert!(w > 0.0 && h == TEXT_LINE_HEIGHT);
    }
}
