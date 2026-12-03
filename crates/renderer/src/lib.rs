//! Mugen renderer — paints a laid-out protocol tree into pixels.
//!
//! Ported from the Nov 4, 2026 renderer v1 (written against protocol
//! v0) to protocol v1: style now comes from `Node.style` on the wire
//! instead of the old `style_fn`/`default_style` adapter, and geometry
//! comes from the current `mugen-layout` engine.
//!
//! Minimal, dependency-light, and window-free: it paints into a plain
//! `&mut [u32]` pixel buffer (the same format softbuffer uses), so the
//! shell owns the window and this crate stays testable.
//!
//! What it does:
//!   * Paint Box / Text / Button / Input / Image (placeholder rect) /
//!     List / Scroll (clip children to the scroll rect, no scrolling
//!     interaction yet) / Stack, in tree order (parents first, so
//!     children paint on top)
//!   * Text shaped and rasterized with cosmic-text (HarfBuzz-class
//!     shaping via harfrust + swash rasterization), per AGENTS.md's
//!     "do NOT write a shaper" rule. Metrics come from
//!     `mugen_layout::{TEXT_FONT_SIZE, TEXT_LINE_HEIGHT}` — the same
//!     constants layout measures with — so painted text fits the
//!     rects layout assigned. Real case, punctuation, and Unicode
//!     all render; the old 5x7 bitmap font (uppercase only) is gone.
//!   * Hit-testing: deepest Button whose rect contains the point.
//!   * Accessibility list: (id, role, label) per node, ready for
//!     accesskit wiring in the shell. Screen readers must not see a
//!     blank window.
//!
//! What it does NOT do yet: wgpu, texture atlas, image decoding,
//! video, Canvas, animations, dirty-only repaint (full repaint; the
//! LaidOut list is already shaped for dirty tracking later), border
//! radius, opacity blending for boxes (text glyphs do alpha-blend),
//! text wrapping at paint time (layout wraps and sizes the rect;
//! paint draws the shaped lines it is given), subpixel rendering.

use std::sync::{Mutex, OnceLock};

use cosmic_text::{
    Attrs, Buffer, Color as CtColor, Family, FontSystem, Metrics, Shaping, SwashCache,
};
use mugen_layout::{measure_text, LaidOut, TEXT_FONT_SIZE, TEXT_LINE_HEIGHT};
use mugen_protocol::{Color, Node, NodeKind};

#[derive(Debug, Clone)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

fn intersect(a: &Rect, b: &Rect) -> Option<Rect> {
    let x = a.x.max(b.x);
    let y = a.y.max(b.y);
    let x2 = (a.x + a.width).min(b.x + b.width);
    let y2 = (a.y + a.height).min(b.y + b.height);
    if x2 > x && y2 > y {
        Some(Rect {
            x,
            y,
            width: x2 - x,
            height: y2 - y,
        })
    } else {
        None
    }
}

fn find_rect(laid: &[LaidOut], id: u64) -> Option<&LaidOut> {
    laid.iter().find(|l| l.node_id == id)
}

fn colour_u32(c: Color) -> u32 {
    ((c.r as u32) << 16) | ((c.g as u32) << 8) | (c.b as u32)
}

const DEFAULT_TEXT: u32 = 0x111827;
const DEFAULT_BUTTON_BG: u32 = 0x0ea5e9;
const DEFAULT_BUTTON_TEXT: u32 = 0xffffff;
const PLACEHOLDER_GREY: u32 = 0xd1d5db;
const INPUT_BORDER: u32 = 0x9ca3af;
const PLACEHOLDER_TEXT: u32 = 0x6b7280;

#[allow(clippy::too_many_arguments)]
fn fill_rect(
    buffer: &mut [u32],
    buf_w: usize,
    buf_h: usize,
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    colour: u32,
    clip: Option<&Rect>,
) {
    // Clip in physical pixels is handled by the caller converting
    // logical rects; here we clip to the buffer and to `clip` if
    // given (clip is already in physical pixels).
    let (mut x0, mut y0, mut x1, mut y1) = (x, y, x + w, y + h);
    if let Some(c) = clip {
        x0 = x0.max(c.x as usize);
        y0 = y0.max(c.y as usize);
        x1 = x1.min((c.x + c.width) as usize);
        y1 = y1.min((c.y + c.height) as usize);
    }
    let x_end = x1.min(buf_w);
    let y_end = y1.min(buf_h);
    if x0 >= x_end || y0 >= y_end {
        return;
    }
    for py in y0..y_end {
        for px in x0..x_end {
            buffer[py * buf_w + px] = colour;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn stroke_rect(
    buffer: &mut [u32],
    buf_w: usize,
    buf_h: usize,
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    thickness: usize,
    colour: u32,
    clip: Option<&Rect>,
) {
    if w == 0 || h == 0 || thickness == 0 {
        return;
    }
    let t = thickness.min(w).min(h);
    fill_rect(buffer, buf_w, buf_h, x, y, w, t, colour, clip);
    fill_rect(buffer, buf_w, buf_h, x, y + h - t, w, t, colour, clip);
    fill_rect(buffer, buf_w, buf_h, x, y, t, h, colour, clip);
    fill_rect(buffer, buf_w, buf_h, x + w - t, y, t, h, colour, clip);
}

// --- Text (cosmic-text) ---
//
// One FontSystem + SwashCache for the process, behind a Mutex.
// `paint` is called from the shell's single UI thread today; the
// lock keeps it sound if that changes, and a poisoned lock (prior
// panic while shaping) degrades to "no text this frame" instead
// of taking the window down. Shaping happens per draw call —
// correct first, cache shaped buffers per node later.

struct TextPainter {
    font_system: FontSystem,
    cache: SwashCache,
}

fn text_painter() -> &'static Mutex<TextPainter> {
    static PAINTER: OnceLock<Mutex<TextPainter>> = OnceLock::new();
    PAINTER.get_or_init(|| {
        Mutex::new(TextPainter {
            font_system: FontSystem::new(),
            cache: SwashCache::new(),
        })
    })
}

fn blend_pixel(dst: u32, src_rgb: u32, alpha: u32) -> u32 {
    if alpha == 0 {
        return dst;
    }
    if alpha >= 255 {
        return src_rgb & 0x00ff_ffff;
    }
    let inv = 255 - alpha;
    let r = (((src_rgb >> 16) & 0xff) * alpha + ((dst >> 16) & 0xff) * inv) / 255;
    let g = (((src_rgb >> 8) & 0xff) * alpha + ((dst >> 8) & 0xff) * inv) / 255;
    let b = ((src_rgb & 0xff) * alpha + (dst & 0xff) * inv) / 255;
    (r << 16) | (g << 8) | b
}

/// Draw `text` with its line-box top-left at physical pixel
/// (`x_px`, `y_px`). Shaping uses the shared logical metrics;
/// rasterization happens at `scale` so HiDPI stays crisp.
#[allow(clippy::too_many_arguments)]
fn draw_text(
    buffer: &mut [u32],
    buf_w: usize,
    buf_h: usize,
    x_px: i32,
    y_px: i32,
    text: &str,
    colour: u32,
    scale: f32,
    clip: Option<&Rect>,
) {
    if text.is_empty() || scale <= 0.0 || !scale.is_finite() {
        return;
    }
    let Ok(mut painter) = text_painter().lock() else {
        return;
    };
    // Split the borrow: shaping needs the font system, glyph
    // rasterization needs both the cache and the font system.
    let TextPainter { font_system, cache } = &mut *painter;
    let metrics = Metrics::new(TEXT_FONT_SIZE, TEXT_LINE_HEIGHT);
    let mut shaped = Buffer::new(font_system, metrics);
    shaped.set_text(
        text,
        &Attrs::new().family(Family::SansSerif),
        Shaping::Advanced,
        None,
    );
    shaped.shape_until_scroll(font_system, false);
    let base = CtColor(colour & 0x00ff_ffff);
    // Collect glyph placements first: `with_pixels` borrows the
    // cache mutably while `shaped` borrows nothing of the
    // painter, but layout_runs borrows `shaped` — collecting
    // (cache_key, x, y) up front keeps the borrows simple.
    let mut glyphs: Vec<(cosmic_text::CacheKey, i32, i32)> = Vec::new();
    for run in shaped.layout_runs() {
        for glyph in run.glyphs {
            let physical = glyph.physical((x_px as f32, y_px as f32 + run.line_y * scale), scale);
            glyphs.push((physical.cache_key, physical.x, physical.y));
        }
    }
    for (cache_key, gx, gy) in glyphs {
        cache.with_pixels(font_system, cache_key, base, |x, y, color| {
            let px = gx + x;
            let py = gy + y;
            if px < 0 || py < 0 {
                return;
            }
            let (px, py) = (px as usize, py as usize);
            if px >= buf_w || py >= buf_h {
                return;
            }
            if let Some(c) = clip {
                if (px as f32) < c.x
                    || (py as f32) < c.y
                    || (px as f32) >= c.x + c.width
                    || (py as f32) >= c.y + c.height
                {
                    return;
                }
            }
            let alpha = color.0 >> 24;
            let idx = py * buf_w + px;
            buffer[idx] = blend_pixel(buffer[idx], color.0 & 0x00ff_ffff, alpha);
        });
    }
}

/// Paint a laid-out tree into a softbuffer-style buffer at a physical
/// pixel offset. `scale` converts logical layout units to physical
/// pixels (window.scale_factor() in the shell). Background is NOT
/// cleared here — the shell clears to its app background first, then
/// calls this, so a transparent Box really is transparent.
#[allow(clippy::too_many_arguments)]
pub fn paint(
    root: &Node,
    laid: &[LaidOut],
    buffer: &mut [u32],
    buf_w: usize,
    buf_h: usize,
    offset_x: usize,
    offset_y: usize,
    scale: f32,
) {
    paint_node(
        root, laid, buffer, buf_w, buf_h, offset_x, offset_y, scale, None,
    );
}

fn phys(v: f32, scale: f32) -> usize {
    (v * scale).round().max(0.0) as usize
}

#[allow(clippy::too_many_arguments)]
fn paint_node(
    node: &Node,
    laid: &[LaidOut],
    buffer: &mut [u32],
    buf_w: usize,
    buf_h: usize,
    offset_x: usize,
    offset_y: usize,
    scale: f32,
    clip: Option<Rect>,
) {
    let Some(rect) = find_rect(laid, node.id) else {
        return;
    };
    let px = offset_x + phys(rect.x, scale);
    let py = offset_y + phys(rect.y, scale);
    let pw = phys(rect.width, scale);
    let ph = phys(rect.height, scale);
    let node_rect = Rect {
        x: px as f32,
        y: py as f32,
        width: pw as f32,
        height: ph as f32,
    };
    // Children of a Scroll are clipped to the scroll rect.
    let child_clip = if node.kind == NodeKind::Scroll {
        Some(node_rect.clone())
    } else {
        clip.clone()
    };
    let effective_clip = match (&clip, &child_clip) {
        (Some(a), Some(b)) => intersect(a, b),
        (Some(a), None) => Some(a.clone()),
        (None, Some(b)) => Some(b.clone()),
        (None, None) => None,
    };
    let clip_ref = effective_clip.as_ref();
    let bg = node.style.background.map(colour_u32);
    let fg = node.style.foreground.map(colour_u32);
    let border = node.style.border.map(colour_u32);
    let border_px = phys(node.style.border_width.max(1.0), scale).max(1);
    let line_h_px = phys(TEXT_LINE_HEIGHT, scale) as i32;

    match node.kind {
        NodeKind::Box | NodeKind::List | NodeKind::Scroll | NodeKind::Stack => {
            if let Some(bg) = bg {
                fill_rect(buffer, buf_w, buf_h, px, py, pw, ph, bg, clip_ref);
            }
            if let Some(border) = border {
                stroke_rect(
                    buffer, buf_w, buf_h, px, py, pw, ph, border_px, border, clip_ref,
                );
            }
        }
        NodeKind::Button => {
            fill_rect(
                buffer,
                buf_w,
                buf_h,
                px,
                py,
                pw,
                ph,
                bg.unwrap_or(DEFAULT_BUTTON_BG),
                clip_ref,
            );
            if let Some(border) = border {
                stroke_rect(
                    buffer, buf_w, buf_h, px, py, pw, ph, border_px, border, clip_ref,
                );
            }
            // Centre the label using the same measurement layout
            // used to size the button.
            let (tw_logical, _) = measure_text(&node.text);
            let tw = phys(tw_logical, scale) as i32;
            let tx = px as i32 + (pw as i32 - tw).max(0) / 2;
            let ty = py as i32 + (ph as i32 - line_h_px).max(0) / 2;
            draw_text(
                buffer,
                buf_w,
                buf_h,
                tx,
                ty,
                &node.text,
                fg.unwrap_or(DEFAULT_BUTTON_TEXT),
                scale,
                clip_ref,
            );
        }
        NodeKind::Text => {
            draw_text(
                buffer,
                buf_w,
                buf_h,
                px as i32,
                py as i32,
                &node.text,
                fg.unwrap_or(DEFAULT_TEXT),
                scale,
                clip_ref,
            );
        }
        NodeKind::Image | NodeKind::Video | NodeKind::Canvas => {
            // Placeholder rect. Decoding is a later step.
            fill_rect(
                buffer,
                buf_w,
                buf_h,
                px,
                py,
                pw,
                ph,
                bg.unwrap_or(PLACEHOLDER_GREY),
                clip_ref,
            );
            let alt = node
                .accessibility
                .name
                .as_deref()
                .unwrap_or(node.text.as_str());
            if !alt.is_empty() {
                draw_text(
                    buffer,
                    buf_w,
                    buf_h,
                    px as i32 + phys(4.0, scale) as i32,
                    py as i32 + phys(4.0, scale) as i32,
                    alt,
                    0x374151,
                    scale,
                    clip_ref,
                );
            }
        }
        NodeKind::Input => {
            fill_rect(
                buffer,
                buf_w,
                buf_h,
                px,
                py,
                pw,
                ph,
                bg.unwrap_or(0xffffff),
                clip_ref,
            );
            stroke_rect(
                buffer,
                buf_w,
                buf_h,
                px,
                py,
                pw,
                ph,
                border_px,
                border.unwrap_or(INPUT_BORDER),
                clip_ref,
            );
            let (shown, colour) = match node.props.value.as_deref() {
                Some(v) if !v.is_empty() => (v, fg.unwrap_or(DEFAULT_TEXT)),
                _ => (
                    node.props.placeholder.as_deref().unwrap_or(""),
                    PLACEHOLDER_TEXT,
                ),
            };
            if !shown.is_empty() {
                let ty = py as i32 + (ph as i32 - line_h_px).max(0) / 2;
                draw_text(
                    buffer,
                    buf_w,
                    buf_h,
                    px as i32 + phys(6.0, scale) as i32,
                    ty,
                    shown,
                    colour,
                    scale,
                    clip_ref,
                );
            }
        }
    }

    for child in &node.children {
        paint_node(
            child,
            laid,
            buffer,
            buf_w,
            buf_h,
            offset_x,
            offset_y,
            scale,
            child_clip.clone(),
        );
    }
}

/// Deepest Button containing (x, y) in logical units, or None.
/// Paint order is tree order, so the last matching Button in
/// preorder wins — that is the topmost one the user sees.
pub fn hit_test(root: &Node, laid: &[LaidOut], x: f32, y: f32) -> Option<u64> {
    let mut found = None;
    hit_test_node(root, laid, x, y, &mut found);
    found
}

fn hit_test_node(node: &Node, laid: &[LaidOut], x: f32, y: f32, found: &mut Option<u64>) {
    let Some(rect) = find_rect(laid, node.id) else {
        return;
    };
    if node.kind == NodeKind::Button
        && x >= rect.x
        && x < rect.x + rect.width
        && y >= rect.y
        && y < rect.y + rect.height
    {
        *found = Some(node.id);
    }
    for child in &node.children {
        hit_test_node(child, laid, x, y, found);
    }
}

#[derive(Debug, Clone)]
pub struct A11yNode {
    pub id: u64,
    pub role: &'static str,
    pub label: String,
}

/// Flat accessibility list, in tree order. The shell wires this to
/// accesskit later; this proves the list exists and is correct, so a
/// screen reader never has to guess from pixels.
pub fn accessibility_tree(root: &Node) -> Vec<A11yNode> {
    let mut out = Vec::new();
    collect_a11y(root, &mut out);
    out
}

fn collect_a11y(node: &Node, out: &mut Vec<A11yNode>) {
    let label = node
        .accessibility
        .name
        .clone()
        .unwrap_or_else(|| node.text.clone());
    let (role, label) = match node.kind {
        NodeKind::Button => ("button", label),
        NodeKind::Text => ("text", label),
        NodeKind::Image => ("image", label),
        NodeKind::Input => ("textbox", label),
        _ => ("group", label),
    };
    // Groups with no label are structural; keep them only if they
    // have children, so the list stays useful, not noisy.
    if role != "group" || !node.children.is_empty() {
        out.push(A11yNode {
            id: node.id,
            role,
            label,
        });
    }
    for child in &node.children {
        collect_a11y(child, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mugen_layout::layout;
    use mugen_protocol::{Length, Node, NodeKind};

    fn tasks_tree() -> Node {
        let mut root = Node::new(1, NodeKind::Box);
        let mut btn = Node::new(3, NodeKind::Button);
        btn.text = "Add".to_string();
        btn.layout.height = Length::Px(32.0);
        root.children.push(Node::text(2, "Tasks"));
        root.children.push(btn);
        root
    }

    #[test]
    fn paint_button_fills_its_rect() {
        let root = tasks_tree();
        let laid = layout(&root, 200.0, 200.0);
        let mut buf = vec![0u32; 200 * 200];
        paint(&root, &laid, &mut buf, 200, 200, 0, 0, 1.0);
        let btn = laid.iter().find(|l| l.node_id == 3).unwrap();
        let px = (btn.x as usize) + 1;
        let py = (btn.y as usize) + 1;
        assert_eq!(buf[py * 200 + px], DEFAULT_BUTTON_BG);
    }

    #[test]
    fn hit_test_finds_button_not_background() {
        let root = tasks_tree();
        let laid = layout(&root, 200.0, 200.0);
        let btn = laid.iter().find(|l| l.node_id == 3).unwrap();
        assert_eq!(hit_test(&root, &laid, btn.x + 2.0, btn.y + 2.0), Some(3));
        assert_eq!(hit_test(&root, &laid, 199.0, 199.0), None);
    }

    #[test]
    fn a11y_lists_button_and_text() {
        let root = tasks_tree();
        let tree = accessibility_tree(&root);
        assert!(tree.iter().any(|n| n.role == "button" && n.label == "Add"));
        assert!(tree.iter().any(|n| n.role == "text" && n.label == "Tasks"));
    }

    #[test]
    fn paint_input_shows_placeholder() {
        let mut root = Node::new(1, NodeKind::Box);
        let mut input = Node::new(2, NodeKind::Input);
        input.props.placeholder = Some("New task".into());
        input.layout.height = Length::Px(32.0);
        input.layout.width = Length::Px(160.0);
        root.children.push(input);
        let laid = layout(&root, 200.0, 100.0);
        let mut buf = vec![0u32; 200 * 100];
        paint(&root, &laid, &mut buf, 200, 100, 0, 0, 1.0);
        // Border pixel at the input's top-left corner.
        let rect = laid.iter().find(|l| l.node_id == 2).unwrap();
        let px = rect.x as usize;
        let py = rect.y as usize;
        assert_eq!(buf[py * 200 + px], INPUT_BORDER);
    }

    // NEW (taffy-cosmic-text spike): shaped text must actually
    // rasterize pixels inside its layout rect — the bitmap font
    // is gone, so this proves the cosmic-text path draws.
    // Skipped silently if the host has no fonts (CI without
    // fontconfig fonts), where layout falls back to estimates
    // and paint legitimately draws nothing.
    #[test]
    fn paint_text_rasterizes_glyphs() {
        let mut root = Node::new(1, NodeKind::Box);
        root.children.push(Node::text(2, "Tasks"));
        let laid = layout(&root, 200.0, 100.0);
        let rect = laid.iter().find(|l| l.node_id == 2).unwrap();
        let mut buf = vec![0xffffffu32; 200 * 100];
        paint(&root, &laid, &mut buf, 200, 100, 0, 0, 1.0);
        let inked = buf.iter().filter(|&&p| p != 0xffffff).count();
        if measure_text("Tasks").0 > 0.0 && rect.width > 0.0 {
            // Only assert when fonts exist on this host; the
            // fallback-estimate path also returns width > 0, so
            // check ink only if a font actually shaped (width
            // differs from the 0.5em fallback estimate).
            let fallback_w = 5.0 * (TEXT_FONT_SIZE * 0.5);
            if (measure_text("Tasks").0 - fallback_w).abs() > 0.01 {
                assert!(inked > 0, "no glyph pixels painted");
            }
        }
    }
}
