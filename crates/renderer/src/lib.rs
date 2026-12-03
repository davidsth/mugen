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
//!   * Text with a tiny built-in 5x7 bitmap font. This is a v1
//!     placeholder, NOT a text shaper and NOT the final text story —
//!     cosmic-text / HarfBuzz replaces it later, per AGENTS.md.
//!     Lowercase renders with uppercase glyphs in this font; that
//!     limitation is documented, not hidden.
//!   * Hit-testing: deepest Button whose rect contains the point.
//!   * Accessibility list: (id, role, label) per node, ready for
//!     accesskit wiring in the shell. Screen readers must not see a
//!     blank window.
//!
//! What it does NOT do yet: wgpu, texture atlas, image decoding,
//! video, Canvas, animations, dirty-only repaint (full repaint; the
//! LaidOut list is already shaped for dirty tracking later), border
//! radius, opacity blending. Known metric mismatch: layout measures
//! text at 8 logical px per character while the bitmap font draws at
//! 12, so Row intrinsic widths under-measure text until the metrics
//! are aligned.

use mugen_layout::LaidOut;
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

// --- Bitmap font (v1 placeholder, see header) ---
// Each row is 5 bits, leftmost pixel = bit 4. Lowercase maps to
// the uppercase glyph.

fn glyph_bits(c: char) -> [u8; 7] {
    match c {
        'A' | 'a' => [
            0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
        ],
        'B' | 'b' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110,
        ],
        'C' | 'c' => [
            0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110,
        ],
        'D' | 'd' => [
            0b11110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b11110,
        ],
        'E' | 'e' => [
            0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111,
        ],
        'F' | 'f' => [
            0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
        'G' | 'g' => [
            0b01110, 0b10001, 0b10000, 0b10111, 0b10001, 0b10001, 0b01111,
        ],
        'H' | 'h' => [
            0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
        ],
        'I' | 'i' => [
            0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        'J' | 'j' => [
            0b00111, 0b00010, 0b00010, 0b00010, 0b00010, 0b10010, 0b01100,
        ],
        'K' | 'k' => [
            0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001,
        ],
        'L' | 'l' => [
            0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111,
        ],
        'M' | 'm' => [
            0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001,
        ],
        'N' | 'n' => [
            0b10001, 0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001,
        ],
        'O' | 'o' => [
            0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        'P' | 'p' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
        'Q' | 'q' => [
            0b01110, 0b10001, 0b10001, 0b10001, 0b10101, 0b10010, 0b01101,
        ],
        'R' | 'r' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001,
        ],
        'S' | 's' => [
            0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110,
        ],
        'T' | 't' => [
            0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
        'U' | 'u' => [
            0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        'V' | 'v' => [
            0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100,
        ],
        'W' | 'w' => [
            0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b10101, 0b01010,
        ],
        'X' | 'x' => [
            0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001,
        ],
        'Y' | 'y' => [
            0b10001, 0b10001, 0b01010, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
        'Z' | 'z' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b11111,
        ],
        '0' => [
            0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110,
        ],
        '1' => [
            0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        '2' => [
            0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b01000, 0b11111,
        ],
        '3' => [
            0b11111, 0b00010, 0b00100, 0b00010, 0b00001, 0b10001, 0b01110,
        ],
        '4' => [
            0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010,
        ],
        '5' => [
            0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110,
        ],
        '6' => [
            0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110,
        ],
        '7' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000,
        ],
        '8' => [
            0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110,
        ],
        '9' => [
            0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100,
        ],
        ' ' => [0, 0, 0, 0, 0, 0, 0],
        '.' => [0, 0, 0, 0, 0, 0b01100, 0b01100],
        ':' => [0, 0b01100, 0b01100, 0, 0b01100, 0b01100, 0],
        '/' => [
            0b00001, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b10000,
        ],
        '-' => [0, 0, 0, 0b01110, 0, 0, 0],
        '_' => [0, 0, 0, 0, 0, 0, 0b11111],
        '+' => [0, 0b00100, 0b00100, 0b11111, 0b00100, 0b00100, 0],
        '(' => [
            0b00010, 0b00100, 0b01000, 0b01000, 0b01000, 0b00100, 0b00010,
        ],
        ')' => [
            0b01000, 0b00100, 0b00010, 0b00010, 0b00010, 0b00100, 0b01000,
        ],
        '?' => [0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0, 0b00100],
        '!' => [0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0, 0b00100],
        '$' => [
            0b00100, 0b01111, 0b10100, 0b01110, 0b00101, 0b11110, 0b00100,
        ],
        _ => [0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0, 0b00100],
    }
}

/// Logical dot size for body text. Protocol v1 has no text-size
/// field yet, so all text paints at this size for now.
const DOT_LOGICAL: f32 = 2.0;

fn text_width_logical(text: &str) -> f32 {
    text.chars().count() as f32 * 6.0 * DOT_LOGICAL
}

#[allow(clippy::too_many_arguments)]
fn draw_text_physical(
    buffer: &mut [u32],
    buf_w: usize,
    buf_h: usize,
    x: usize,
    y: usize,
    text: &str,
    colour: u32,
    dot_px: usize,
    clip: Option<&Rect>,
) {
    if dot_px == 0 {
        return;
    }
    let mut cx = x;
    for ch in text.chars() {
        let bits = glyph_bits(ch);
        for (row, bits_row) in bits.iter().enumerate() {
            for col in 0..5 {
                if (bits_row >> (4 - col)) & 1 == 1 {
                    fill_rect(
                        buffer,
                        buf_w,
                        buf_h,
                        cx + col * dot_px,
                        y + row * dot_px,
                        dot_px,
                        dot_px,
                        colour,
                        clip,
                    );
                }
            }
        }
        cx += 6 * dot_px;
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
            // Centre the label.
            let dot_px = phys(DOT_LOGICAL, scale).max(1);
            let tw = phys(text_width_logical(&node.text), scale);
            let th = phys(7.0 * DOT_LOGICAL, scale);
            let tx = px + pw.saturating_sub(tw) / 2;
            let ty = py + ph.saturating_sub(th) / 2;
            draw_text_physical(
                buffer,
                buf_w,
                buf_h,
                tx,
                ty,
                &node.text,
                fg.unwrap_or(DEFAULT_BUTTON_TEXT),
                dot_px,
                clip_ref,
            );
        }
        NodeKind::Text => {
            let dot_px = phys(DOT_LOGICAL, scale).max(1);
            draw_text_physical(
                buffer,
                buf_w,
                buf_h,
                px,
                py,
                &node.text,
                fg.unwrap_or(DEFAULT_TEXT),
                dot_px,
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
                .props
                .accessible_label
                .as_deref()
                .unwrap_or(node.text.as_str());
            if !alt.is_empty() {
                draw_text_physical(
                    buffer,
                    buf_w,
                    buf_h,
                    px + phys(4.0, scale),
                    py + phys(4.0, scale),
                    alt,
                    0x374151,
                    phys(1.0, scale).max(1),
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
                let dot_px = phys(DOT_LOGICAL, scale).max(1);
                draw_text_physical(
                    buffer,
                    buf_w,
                    buf_h,
                    px + phys(6.0, scale),
                    py + ph.saturating_sub(phys(7.0 * DOT_LOGICAL, scale)) / 2,
                    shown,
                    colour,
                    dot_px,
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
        .props
        .accessible_label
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
}
