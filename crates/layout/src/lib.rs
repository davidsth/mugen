//! Taffy-backed layout for Mugen protocol trees
//! (spike: taffy-cosmic-text).
//!
//! Same public API as the hand-rolled engine it replaces —
//! `layout(root, width, height) -> Vec<LaidOut>` in preorder,
//! logical pixels — but the geometry now comes from Taffy
//! (flexbox/grid/block) instead of a bespoke Row/Column/Stack
//! pass, and leaf text sizes come from cosmic-text shaping via
//! [`text`] instead of an 8px-per-character guess. The renderer
//! paints with the same metrics, so measured and painted text
//! agree by construction.
//!
//! Protocol -> Taffy mapping (see SPIKE.md for the full table):
//! - Row/Column -> flex row/column. Grid -> flex row with wrap
//!   (protocol v1 has no track definitions yet — a documented
//!   protocol gap, not a Taffy limit). Stack -> single-cell CSS
//!   grid with every child placed in cell (1,1), which sizes the
//!   cell to the largest child exactly like the old overlay pass.
//! - Align -> align_items (+ justify_items for Stack, whose old
//!   semantics aligned both axes). Justify -> justify_content.
//! - Length: Auto -> auto, Px -> length, Percent(v) ->
//!   percent(v/100), Fill -> percent(100%). Fill and
//!   Percent(100) therefore coincide; the old engine resolved
//!   Fill against the parent's content box, which is what 100%
//!   means in Taffy too.
//! - gap/padding/min/max/grow/shrink map 1:1. Box sizing is
//!   border-box, matching the old engine (padding inside the
//!   node's rect).
//! - Root sizing preserves the old contract: the root is first
//!   measured at max-content, its own Length is resolved against
//!   the viewport, clamped to the viewport, then laid out at
//!   that definite size. An Auto root in a big viewport stays
//!   content-sized instead of stretching to fill.
//!
//! Failure handling: protocol trees are untrusted input. Any
//! Taffy error (or a poisoned text lock) degrades to zero-sized
//! rects for every node — the shell keeps its last frame and
//! stays alive — rather than panicking. No `unwrap` on tree
//! data anywhere in this crate.

pub mod text;

pub use text::{measure_text, measure_text_wrapped, TEXT_FONT_SIZE, TEXT_LINE_HEIGHT};

use mugen_protocol::{Align, Justify, LayoutKind, Length, Node, NodeKind};
use taffy::prelude::*;
use taffy::style::{AlignItems, BoxSizing, Display, FlexDirection, FlexWrap};
use taffy::tree::{LayoutInput, LayoutOutput};
use taffy::TaffyTree;

/// Computed geometry for a protocol node, in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LaidOut {
    pub node_id: u64,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// Intrinsic content carried for leaf measurement. Only leaves
/// (childless nodes) get a context; containers are sized by
/// Taffy from their children.
enum NodeContext {
    Text(String),
    Button(String),
    Input(String),
    Empty,
}

/// Extra intrinsic padding baked into control leaves, matching
/// how the renderer paints them (label centred in the rect,
/// input text inset 6px). Heights: line height + 16 = 36, the
/// height demo trees already request explicitly.
const BUTTON_PAD_X: f32 = 24.0;
const BUTTON_PAD_Y: f32 = 16.0;
const INPUT_PAD_X: f32 = 12.0;
const INPUT_PAD_Y: f32 = 16.0;

/// Layout a tree within a logical-pixel viewport.
///
/// The root is constrained to the viewport, with its own
/// explicit/min/max sizing applied. Nodes are emitted in
/// preorder. Invalid viewport values are treated as zero to
/// keep layout deterministic and avoid propagating NaNs.
pub fn layout(root: &Node, width: f32, height: f32) -> Vec<LaidOut> {
    let viewport = Size {
        width: sane(width),
        height: sane(height),
    };
    match try_layout(root, viewport) {
        Some(out) => out,
        None => zero_fallback(root),
    }
}

fn sane(v: f32) -> f32 {
    if v.is_finite() && v >= 0.0 {
        v
    } else {
        0.0
    }
}

fn clamp(v: f32, min: Option<f32>, max: Option<f32>) -> f32 {
    let lo = min.map(sane).unwrap_or(0.0);
    let hi = max.map(sane).unwrap_or(f32::MAX).max(lo);
    sane(v).max(lo).min(hi)
}

fn resolve_length(length: Length, available: f32, intrinsic: f32) -> f32 {
    match length {
        Length::Auto => intrinsic,
        Length::Px(v) => sane(v),
        Length::Percent(v) => available * sane(v) / 100.0,
        Length::Fill => available,
    }
}

/// Every node at the origin with zero size. Used only if Taffy
/// rejects the tree; keeps the shell alive on hostile input.
fn zero_fallback(root: &Node) -> Vec<LaidOut> {
    let mut out = Vec::new();
    collect_zero(root, &mut out);
    out
}

fn collect_zero(node: &Node, out: &mut Vec<LaidOut>) {
    out.push(LaidOut {
        node_id: node.id,
        x: 0.0,
        y: 0.0,
        width: 0.0,
        height: 0.0,
    });
    for child in &node.children {
        collect_zero(child, out);
    }
}

fn dimension(length: Length) -> Dimension {
    match length {
        Length::Auto => Dimension::auto(),
        Length::Px(v) => Dimension::length(sane(v)),
        // Protocol validates Percent to 0..=100; clamp anyway so
        // an unvalidated tree cannot produce absurd geometry.
        Length::Percent(v) => Dimension::percent((sane(v) / 100.0).min(1.0)),
        Length::Fill => Dimension::percent(1.0),
    }
}

fn min_max(value: Option<f32>) -> LengthPercentageAuto {
    match value {
        Some(v) => LengthPercentageAuto::length(sane(v)),
        None => LengthPercentageAuto::auto(),
    }
}

fn align_items(align: Align) -> AlignItems {
    match align {
        Align::Start => AlignItems::START,
        Align::Center => AlignItems::CENTER,
        Align::End => AlignItems::END,
        Align::Stretch => AlignItems::STRETCH,
    }
}

fn justify_content(justify: Justify) -> JustifyContent {
    match justify {
        Justify::Start => JustifyContent::START,
        Justify::Center => JustifyContent::CENTER,
        Justify::End => JustifyContent::END,
        Justify::SpaceBetween => JustifyContent::SPACE_BETWEEN,
        Justify::SpaceAround => JustifyContent::SPACE_AROUND,
    }
}

fn taffy_style(node: &Node, parent_is_stack: bool) -> Style {
    let l = &node.layout;
    let mut style = Style {
        box_sizing: BoxSizing::BorderBox,
        size: Size {
            width: dimension(l.width),
            height: dimension(l.height),
        },
        min_size: Size {
            width: min_max(l.min_width),
            height: min_max(l.min_height),
        },
        max_size: Size {
            width: min_max(l.max_width),
            height: min_max(l.max_height),
        },
        padding: Rect {
            left: LengthPercentage::length(sane(l.padding.left)),
            right: LengthPercentage::length(sane(l.padding.right)),
            top: LengthPercentage::length(sane(l.padding.top)),
            bottom: LengthPercentage::length(sane(l.padding.bottom)),
        },
        gap: Size {
            width: LengthPercentage::length(sane(l.gap)),
            height: LengthPercentage::length(sane(l.gap)),
        },
        align_items: align_items(l.align),
        justify_content: justify_content(l.justify),
        flex_grow: sane(l.grow),
        flex_shrink: sane(l.shrink),
        ..Style::default()
    };
    match l.kind {
        LayoutKind::Row => {
            style.display = Display::Flex;
            style.flex_direction = FlexDirection::Row;
        }
        LayoutKind::Column => {
            style.display = Display::Flex;
            style.flex_direction = FlexDirection::Column;
        }
        LayoutKind::Stack => {
            // Overlay via a single implicit grid cell: every
            // child is placed at (1,1) below, so the cell sizes
            // to the largest child and children paint on top of
            // each other in tree order, as before.
            style.display = Display::Grid;
            // Old Stack aligned children on both axes with the
            // single `align` field; grid needs justify_items
            // for the inline axis.
            style.justify_items = align_items(l.align);
        }
        LayoutKind::Grid => {
            // Protocol v1 carries no grid track definitions, so
            // there is nothing faithful to map to CSS grid yet.
            // Keep the old behaviour (horizontal flow) but let
            // Taffy wrap lines instead of overflowing silently.
            style.display = Display::Flex;
            style.flex_direction = FlexDirection::Row;
            style.flex_wrap = FlexWrap::Wrap;
        }
    }
    if parent_is_stack {
        style.grid_row = Line {
            start: line(1),
            end: span(1),
        };
        style.grid_column = Line {
            start: line(1),
            end: span(1),
        };
    }
    style
}

fn leaf_context(node: &Node) -> NodeContext {
    match node.kind {
        NodeKind::Text => NodeContext::Text(node.text.clone()),
        NodeKind::Button => NodeContext::Button(node.text.clone()),
        NodeKind::Input => {
            let shown = match node.props.value.as_deref() {
                Some(v) if !v.is_empty() => v,
                _ => node.props.placeholder.as_deref().unwrap_or(""),
            };
            NodeContext::Input(shown.to_string())
        }
        _ => NodeContext::Empty,
    }
}

fn build_tree(
    tree: &mut TaffyTree<NodeContext>,
    node: &Node,
    parent_is_stack: bool,
) -> Option<NodeId> {
    let style = taffy_style(node, parent_is_stack);
    if node.children.is_empty() {
        tree.new_leaf_with_context(style, leaf_context(node)).ok()
    } else {
        let is_stack = node.layout.kind == LayoutKind::Stack;
        let mut child_ids = Vec::with_capacity(node.children.len());
        for child in &node.children {
            child_ids.push(build_tree(tree, child, is_stack)?);
        }
        tree.new_with_children(style, &child_ids).ok()
    }
}

fn measure_leaf(
    input: LayoutInput,
    _node_id: NodeId,
    context: Option<&mut NodeContext>,
    style: &Style,
) -> LayoutOutput {
    // Taffy calls this INSTEAD of its own leaf layout, so style
    // sizing (Px/Percent/min/max/padding) must be applied by
    // wrapping `compute_leaf_layout` and supplying only the
    // intrinsic content size from cosmic-text. Returning a bare
    // size here would silently ignore every explicit Px size.
    let (text, pad_x, pad_y) = match context {
        Some(NodeContext::Text(t)) => (Some(t.clone()), 0.0, 0.0),
        Some(NodeContext::Button(t)) => (Some(t.clone()), BUTTON_PAD_X, BUTTON_PAD_Y),
        Some(NodeContext::Input(t)) => (Some(t.clone()), INPUT_PAD_X, INPUT_PAD_Y),
        _ => (None, 0.0, 0.0),
    };
    taffy::compute_leaf_layout(
        input,
        style,
        |_, _| 0.0,
        |known, available| {
            let Some(t) = &text else {
                return Size::ZERO;
            };
            // `available` is content-box (protocol padding already
            // subtracted by Taffy); `known` is border-box. Prefer
            // the definite available width for wrapping.
            let avail_w = match available.width {
                AvailableSpace::Definite(w) => Some(w),
                _ => None,
            };
            let max_text_w = avail_w.or(known.width).map(|w| (w - pad_x).max(0.0));
            let (tw, th) = text::measure_text_wrapped(t, max_text_w);
            Size {
                width: tw + pad_x,
                height: th + pad_y,
            }
        },
    )
}

fn try_layout(root: &Node, viewport: Size<f32>) -> Option<Vec<LaidOut>> {
    let mut tree: TaffyTree<NodeContext> = TaffyTree::new();
    // Keep float geometry like the old engine; Taffy's default
    // pixel rounding would change every rect by <1px for no
    // benefit at this stage (the renderer rounds at paint).
    tree.disable_rounding();
    let root_id = build_tree(&mut tree, root, false)?;

    // Pass 1: intrinsic root size at max-content. Only needed
    // when an axis is Auto — Px/Percent/Fill resolve against
    // the viewport without it, and skipping the pass halves
    // text shaping for the common Fill-root case.
    let needs_intrinsic = root.layout.width == Length::Auto || root.layout.height == Length::Auto;
    let intrinsic = if needs_intrinsic {
        tree.compute_layout_with_measure(
            root_id,
            Size {
                width: AvailableSpace::MaxContent,
                height: AvailableSpace::MaxContent,
            },
            measure_leaf,
        )
        .ok()?;
        tree.layout(root_id).ok()?.size
    } else {
        Size::ZERO
    };

    // Resolve the root's own Length against the viewport, then
    // clamp into it — the old engine's root contract.
    let root_w = clamp(
        resolve_length(root.layout.width, viewport.width, intrinsic.width),
        root.layout.min_width,
        root.layout.max_width,
    )
    .min(viewport.width);
    let root_h = clamp(
        resolve_length(root.layout.height, viewport.height, intrinsic.height),
        root.layout.min_height,
        root.layout.max_height,
    )
    .min(viewport.height);

    // Pass 2: definite root size, full layout.
    let mut root_style = taffy_style(root, false);
    root_style.size = Size {
        width: Dimension::length(root_w),
        height: Dimension::length(root_h),
    };
    tree.set_style(root_id, root_style).ok()?;
    tree.compute_layout_with_measure(
        root_id,
        Size {
            width: AvailableSpace::Definite(viewport.width),
            height: AvailableSpace::Definite(viewport.height),
        },
        measure_leaf,
    )
    .ok()?;

    let mut out = Vec::new();
    collect(&tree, root, root_id, 0.0, 0.0, &mut out)?;
    Some(out)
}

fn collect(
    tree: &TaffyTree<NodeContext>,
    node: &Node,
    taffy_id: NodeId,
    parent_x: f32,
    parent_y: f32,
    out: &mut Vec<LaidOut>,
) -> Option<()> {
    let laid = tree.layout(taffy_id).ok()?;
    let x = parent_x + laid.location.x;
    let y = parent_y + laid.location.y;
    out.push(LaidOut {
        node_id: node.id,
        x,
        y,
        width: laid.size.width,
        height: laid.size.height,
    });
    let child_ids = tree.children(taffy_id).ok()?;
    if child_ids.len() != node.children.len() {
        return None;
    }
    for (child, child_id) in node.children.iter().zip(child_ids.iter()) {
        collect(tree, child, *child_id, x, y, out)?;
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mugen_protocol::{Insets, Layout};

    fn node(id: u64, kind: LayoutKind, children: Vec<Node>) -> Node {
        let mut n = Node::new(id, NodeKind::Box);
        n.layout = Layout {
            kind,
            axis: mugen_protocol::Axis::Vertical,
            align: Align::Start,
            justify: Justify::Start,
            gap: 0.0,
            padding: Insets::ZERO,
            width: Length::Auto,
            height: Length::Auto,
            min_width: None,
            min_height: None,
            max_width: None,
            max_height: None,
            grow: 0.0,
            shrink: 1.0,
        };
        n.children = children;
        n
    }
    fn get(items: &[LaidOut], id: u64) -> LaidOut {
        *items.iter().find(|x| x.node_id == id).unwrap()
    }

    // CHANGED (taffy-cosmic-text spike): the old test asserted
    // exact 8px/char widths ("ab" = 16.0). Real shaping has no
    // fixed per-char width, so this now asserts the invariants
    // that actually matter: sequential placement with no gap,
    // monotonic widths, and the shared 20px line height.
    #[test]
    fn row_places_children_sequentially() {
        let root = node(
            1,
            LayoutKind::Row,
            vec![Node::text(2, "ab"), Node::text(3, "abc")],
        );
        let result = layout(&root, 100.0, 40.0);
        assert_eq!(get(&result, 2).x, 0.0);
        assert!(get(&result, 2).width > 0.0);
        assert_eq!(get(&result, 3).x, get(&result, 2).width);
        assert!(get(&result, 3).width > get(&result, 2).width);
        assert_eq!(get(&result, 2).height, TEXT_LINE_HEIGHT);
    }

    // Unchanged expectations: line height stayed 20px by design,
    // so gap/padding arithmetic is identical to the old engine.
    #[test]
    fn column_respects_gap_and_padding() {
        let mut root = node(
            1,
            LayoutKind::Column,
            vec![Node::text(2, "a"), Node::text(3, "b")],
        );
        root.layout.gap = 5.0;
        root.layout.padding = Insets {
            top: 3.0,
            right: 0.0,
            bottom: 0.0,
            left: 4.0,
        };
        let result = layout(&root, 100.0, 100.0);
        assert_eq!(get(&result, 2).x, 4.0);
        assert_eq!(get(&result, 2).y, 3.0);
        assert_eq!(get(&result, 3).y, 28.0);
    }

    #[test]
    fn stack_overlays_children() {
        let root = node(
            1,
            LayoutKind::Stack,
            vec![Node::text(2, "a"), Node::text(3, "b")],
        );
        let result = layout(&root, 100.0, 40.0);
        assert_eq!(get(&result, 2).x, get(&result, 3).x);
        assert_eq!(get(&result, 2).y, get(&result, 3).y);
    }

    #[test]
    fn auto_parent_sizes_to_fixed_child() {
        let mut child = Node::new(2, NodeKind::Input);
        child.layout.width = Length::Px(160.0);
        child.layout.height = Length::Px(32.0);
        let root = node(1, LayoutKind::Column, vec![child]);
        let result = layout(&root, 200.0, 100.0);
        assert_eq!(get(&result, 1).width, 160.0);
        assert_eq!(get(&result, 1).height, 32.0);
        assert_eq!(get(&result, 2).width, 160.0);
        assert_eq!(get(&result, 2).height, 32.0);
    }

    #[test]
    fn invalid_viewport_is_sanitized() {
        let root = Node::new(1, NodeKind::Box);
        let result = layout(&root, f32::NAN, -10.0);
        assert_eq!(result[0].width, 0.0);
        assert_eq!(result[0].height, 0.0);
    }

    // NEW: the old engine never wrapped text (single line,
    // overflow). Cosmic-text wrapping under a definite width is
    // intentional new behaviour.
    #[test]
    fn long_text_wraps_in_narrow_column() {
        let mut root = node(
            1,
            LayoutKind::Column,
            vec![Node::text(
                2,
                "Ship Mugen v0.1 with a really nice web app rendered inside it",
            )],
        );
        root.layout.width = Length::Px(90.0);
        let result = layout(&root, 200.0, 400.0);
        let text = get(&result, 2);
        assert!(text.width <= 90.0, "width={}", text.width);
        assert!(text.height > TEXT_LINE_HEIGHT, "height={}", text.height);
    }

    // NEW: buttons previously measured 0 wide when Auto (leaf
    // intrinsic was 0x0) and only worked via explicit sizes or
    // grow. They now size to their shaped label plus padding.
    #[test]
    fn auto_button_sizes_to_label() {
        let mut btn = Node::new(2, NodeKind::Button);
        btn.text = "Add".to_string();
        let root = node(1, LayoutKind::Row, vec![btn]);
        let result = layout(&root, 300.0, 100.0);
        let (label_w, _) = measure_text("Add");
        let laid = get(&result, 2);
        assert!(
            laid.width >= label_w,
            "width={} label={label_w}",
            laid.width
        );
        assert_eq!(laid.height, TEXT_LINE_HEIGHT + BUTTON_PAD_Y);
    }

    #[test]
    fn grow_splits_free_space() {
        let mut a = Node::new(2, NodeKind::Box);
        a.layout.grow = 1.0;
        a.layout.height = Length::Px(40.0);
        let mut b = Node::new(3, NodeKind::Box);
        b.layout.grow = 1.0;
        b.layout.height = Length::Px(40.0);
        let mut root = node(1, LayoutKind::Row, vec![a, b]);
        root.layout.width = Length::Fill;
        root.layout.height = Length::Fill;
        let result = layout(&root, 200.0, 100.0);
        assert_eq!(get(&result, 2).width, 100.0);
        assert_eq!(get(&result, 3).width, 100.0);
        assert_eq!(get(&result, 3).x, 100.0);
    }

    #[test]
    fn percent_width_resolves_against_parent() {
        let mut child = Node::new(2, NodeKind::Box);
        child.layout.width = Length::Percent(50.0);
        child.layout.height = Length::Px(10.0);
        let mut root = node(1, LayoutKind::Column, vec![child]);
        root.layout.width = Length::Fill;
        root.layout.height = Length::Fill;
        root.layout.align = Align::Start;
        let result = layout(&root, 200.0, 100.0);
        assert_eq!(get(&result, 2).width, 100.0);
    }

    #[test]
    fn measured_text_fits_its_rect() {
        // The core 8-vs-12 regression test: the rect layout
        // assigns a Text node must be at least as wide as the
        // shaped text the renderer will paint into it.
        let label = "Water the plants";
        let root = node(1, LayoutKind::Row, vec![Node::text(2, label)]);
        let result = layout(&root, 400.0, 100.0);
        let (text_w, _) = measure_text(label);
        assert!(get(&result, 2).width >= text_w);
    }
}
