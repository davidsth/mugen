# Spike: Taffy layout + cosmic-text text stack

Branch: `spike/taffy-cosmic-text` (local only — not pushed, no PR;
David decides). Base: main @ 07310be. Verified on the Linux VM
(Rust 1.100.1); macOS verification is still David's, per AGENTS.md.

## Verdict up front

**GO, with two conditions** (see Risks): bundle one font for
deterministic metrics before this ships to anyone else, and land
it in the small steps below rather than as one big PR. The spike
compiles clean, all 41 workspace tests pass, clippy is clean with
`-D warnings`, and the four built-in panes render real
proportional text that fits its boxes (screenshots:
`~/workspace/mugen-shots/textfix/before-*.png` vs `after-*.png`).

What changed, in one paragraph: `crates/layout` keeps its public
API (`layout(root, w, h) -> Vec<LaidOut>`, preorder, logical px)
but now builds a Taffy tree from the protocol tree and reads
geometry back out; leaf text sizes come from cosmic-text shaping
in the new `crates/layout/src/text.rs`. `crates/renderer` deleted
its 5x7 bitmap font and now shapes + rasterizes with cosmic-text
(swash) using the *same* metrics constants layout measures with,
so the old 8px-measured vs 12px-painted mismatch is gone by
construction. Protocol crate untouched (zero diff).

## Dependency reasons (per AGENTS.md §7)

### `taffy = "0.16"` (layout crate only)

- **What it replaces:** the hand-rolled two-pass Row/Column/Stack
  engine in `crates/layout/src/lib.rs` (~180 lines of measure/place
  that had no shrink, no overflow handling, no wrapping, Grid
  falling back to horizontal flow, and a history of subtle sizing
  bugs — e.g. the Dec 2 "Auto parent collapses fixed leaves to 0"
  fix). Taffy is the layout engine behind Bevy/Dioxus/Blitz; it
  implements CSS flexbox, grid, and block layout with caching.
- **macOS cost:** pure Rust, no system libraries, no build
  scripts of note. Compiles with the existing stable toolchain.
  No Xcode dependency beyond what winit already needs.
- **v0 or later?** Needed for v0 to look like a real app platform:
  shrink/overflow/wrap are table stakes for any non-trivial app
  tree, and hand-rolling them correctly is a multi-month detour.
  The public API did not change, so this is reversible.

### `cosmic-text = "0.19"` (layout + renderer)

- **What it replaces:** two things — the renderer's 5x7 bitmap
  font (uppercase only, ~200 lines of glyph tables, no Unicode,
  no proportional widths) and layout's `chars * 8px` text
  estimate. AGENTS.md §4a already mandates this direction ("do
  NOT write a shaper. Use cosmic-text / HarfBuzz underneath");
  cosmic-text is pure Rust (harfrust shaping + swash
  rasterization + fontdb discovery), so it satisfies the rule
  without linking system HarfBuzz.
- **macOS cost:** pure Rust; font discovery via fontdb reads
  system font directories (no fontconfig dependency on macOS —
  fontdb's fontconfig backend is Linux-only). One `FontSystem`
  per crate (layout's for measuring, renderer's for painting);
  both load system fonts at first use (~tens of ms, once).
- **v0 or later?** Needed for v0: without real shaping there is
  no lowercase, no punctuation beyond a handful of glyphs, and
  no text that reliably fits its box. This is the visual ceiling
  the spike was asked to lift.

### Size / build cost (measured on the VM)

- Unique crates in the workspace dep tree: 139 → 144 (+5:
  taffy, cosmic-text, fontdb, harfrust, swash; the rest of their
  transitive deps were already present via winit).
- Release shell binary: 9,044,440 bytes (~8.6 MiB, spike
  build). Debug binaries are not comparable (debuginfo
  dominates: 104MB → 261MB, mostly cosmic-text/taffy debug
  info).
- Layout throughput (release, synthetic 161-node tree of
  rows/text/buttons, 888x580 viewport, VM with 1.5 shared
  CPUs): **26.6ms per `layout()` cold** (every string shaped
  from scratch, two Taffy passes) → **0.22ms warm** with the
  measurement cache + single-pass root sizing described
  below (~120x). The old engine was faster cold (pure
  arithmetic, no shaping), but shaping is the cost of
  correct text; the cache makes the steady state (same tree
  re-laid-out on resize/hit-test) cheaper than the old
  engine's per-call arithmetic at this scale. A Mac will be
  several times faster than this VM on both numbers.

## Protocol -> Taffy mapping

| Protocol | Taffy | Notes |
|---|---|---|
| `Row` | `Display::Flex`, `FlexDirection::Row` | 1:1 |
| `Column` | `Display::Flex`, `FlexDirection::Column` | 1:1 |
| `Stack` | `Display::Grid`, every child placed in cell (1,1) via `grid_row`/`grid_column = line(1)/span(1)` | Cell sizes to largest child; paint order = tree order. Old Stack aligned both axes with one `align` field, so `justify_items` is also set from `align`. |
| `Grid` | `Display::Flex` Row + `FlexWrap::Wrap` | **Protocol gap, not a Taffy limit:** v1 carries no track definitions, so there is nothing faithful to map to CSS grid. Keeps old horizontal-flow behaviour, gains wrapping instead of silent overflow. Real grid needs a protocol addition (track list) — see migration step 4. |
| `Align` | `align_items` (Start/Center/End/Stretch) | 1:1 |
| `Justify` | `justify_content` (incl. SpaceBetween/SpaceAround) | 1:1 |
| `gap` | `gap` (both axes) | Protocol has one gap value; Taffy takes per-axis, both set equal. |
| `padding` (Insets) | `padding` Rect | Border-box sizing (Taffy default, set explicitly) matches old semantics: padding inside the rect. |
| `Length::Auto` | `Dimension::auto()` | 1:1 |
| `Length::Px(v)` | `Dimension::length(v)` | Sanitized (finite, >= 0) as before. |
| `Length::Percent(v)` | `Dimension::percent(v/100)` | Protocol validates 0..=100; clamped again here. |
| `Length::Fill` | `Dimension::percent(1.0)` | Fill and Percent(100) coincide. Old engine resolved Fill against the parent content box; 100% means the same in Taffy. The distinction is lost — flag if a future protocol revision needs "fill remaining space" (that's `grow`, which already exists). |
| `min/max_width/height` | `min_size`/`max_size` | 1:1 |
| `grow`/`shrink` | `flex_grow`/`flex_shrink` | Shrink now actually applies (old engine ignored it). |
| `Axis` | — | Ignored: `LayoutKind` already encodes direction. Old engine only consulted `axis` for Stack/Grid; Stack is grid-overlay now, Grid is row-wrap. If a future kind needs axis, revisit. |
| Text leaf | Taffy measure fn -> cosmic-text | Wrapped at definite available width (`Wrap::Word`). New behaviour: long text wraps instead of overflowing on one line. |
| Button leaf | measure = label + 24x16 padding | Previously measured 0x0 when Auto (only explicit sizes/grow saved it). Now sizes to its label; 36px intrinsic height matches what demo trees request explicitly. |
| Input leaf | measure = value-or-placeholder + 12x16 padding | 6px side inset matches renderer paint. |
| Other leaves | measure = 0x0 | Same as before; explicit sizes still win via Taffy's leaf layout. |

Root contract preserved: the root is measured at max-content,
its own `Length` resolved against the viewport, clamped into
the viewport, then laid out at that definite size. An Auto
root in a large viewport stays content-sized instead of
stretching — existing tests pin this. The max-content pass is
skipped when neither root axis is Auto (Px/Percent/Fill
resolve against the viewport directly), halving shaping work
for the common Fill-root case. Text measurements are cached
by (text, wrap width) with a 4096-entry wholesale-clear cap,
since the same tree is re-laid-out on every resize and
hit-test.

Failure handling: trees are untrusted input. Any Taffy error
degrades to zero-sized rects for every node (shell keeps its
last frame, stays alive); a poisoned font lock degrades to a
0.5em/char estimate. No `unwrap` on tree data. Taffy pixel
rounding is disabled (`disable_rounding()`) to keep float
geometry like the old engine; the renderer rounds at paint.

## Text stack details

- One metrics source: `TEXT_FONT_SIZE = 14.0`,
  `TEXT_LINE_HEIGHT = 20.0` in `mugen-layout::text`, re-exported
  and used by the renderer for shaping, rasterization scale,
  and Button label centring. Line height deliberately unchanged
  from the old engine so vertical rhythm in existing trees does
  not shift.
- Layout measures with `Buffer` + `Shaping::Advanced`,
  `Family::SansSerif`. Renderer shapes the same way and
  rasterizes via `SwashCache::with_pixels`, alpha-blending into
  the softbuffer `u32` buffer with clip support. Colour glyphs
  (emoji) blend per-channel; subpixel masks are skipped by
  cosmic-text's helper (logged upstream) — acceptable for v0.
- HiDPI: layout stays in logical px; paint rasterizes at
  `window.scale_factor()` via `glyph.physical(offset, scale)`,
  so glyphs stay crisp at 2x. The swash cache keys include the
  scaled size, so cache size grows per distinct scale factor —
  fine for a single-window shell.
- Font loading today: `FontSystem::new()` = system fonts via
  fontdb (fontconfig on Linux — VM resolves to Noto Sans;
  system dirs on macOS — resolves to SF/Helvetica-class fonts).
  **Consequence: metrics differ per OS**, so the same tree
  lays out slightly differently on macOS vs Linux. Acceptable
  for a spike, not for shipping — see Risks.
- No-font fallback: if shaping yields zero width for non-empty
  text (headless CI with no fonts), measurement falls back to
  `chars * 7px` (0.5em) with the same line height, so layout
  never collapses text to 0x0. Paint draws nothing in that
  case. The renderer test for glyph rasterization is written
  to pass in both worlds.

## Tests

Workspace: 41 pass (was 30). Layout 15 (was 5), protocol 21
(unchanged), renderer 5 (was 4). Clippy clean with
`-D warnings`; `cargo fmt` applied to the touched crates
(protocol's pre-existing fmt drift was reverted to keep this
diff reviewable — fmt remains non-blocking in CI).

Test changes, each documented in code:
- `row_places_children_sequentially`: exact 8px/char widths
  replaced with invariants (sequential placement, monotonic
  widths, 20px line height) — real shaping has no fixed
  per-char width.
- New: text wrapping under definite width, Auto button sizes
  to label, grow splits free space, percent resolves against
  parent, measured-text-fits-its-rect (the 8-vs-12 regression
  test), plus 5 text-measurement unit tests and a renderer
  glyph-rasterization test.
- Unchanged and still passing: gap/padding arithmetic
  (identical because line height stayed 20), stack overlay,
  auto-parent-sizes-to-fixed-child, invalid viewport,
  all protocol validation, hit-test, a11y list, button/input
  paint.

Screenshots (Xvfb, debug shell, sidebar-click pane switching,
same method as prior verification): `before-tasks/store/
atlas/pulse.png` (bitmap uppercase) vs `after-*.png` (shaped
mixed-case). Verified visually: labels centred in buttons,
tab buttons equal width, card text inside borders with
padding, task rows aligned. Text fits its boxes in all four
panes.

## Migration plan (small, mergeable steps)

1. **Land text measurement only** (`text.rs` + layout measure
   fn still on the old engine): kills the 8-vs-12 mismatch
   with the smallest possible diff. Renderer still bitmap.
   (The spike already proves the combined version; splitting
   is for reviewability, not necessity.)
2. **Land Taffy behind `layout()`** (this spike's layout
   rewrite, tests included). No protocol change, no shell
   change. Watch for: shrink now applying (trees that
   overflowed before will compress instead), Grid wrapping.
3. **Land cosmic-text paint** (renderer rewrite). Delete the
   bitmap font in the same PR so there is never a half-state.
4. **Protocol follow-ups, separately:** grid track
   definitions for `LayoutKind::Grid`; a text-size/style field
   (today everything is 14px — headings and captions cannot
   differ); consider `Length::Fill` vs Percent(100) semantics
   if apps need to distinguish them. Each needs a
   `docs/protocol-v1.md` update + Crystal mirror note.
5. **Bundle a font** (see Risks) and pin it as the default
   family, keeping system fallback for scripts it lacks.
6. **Cache shaped buffers per node** in the renderer (today
   every `paint` re-shapes every text node; fine at demo
   scale, wasteful at app scale) and consider Taffy's
   incremental relayout (`mark_dirty`) once patches land in
   Step 5. (Layout-side measurement caching already landed
   in this spike — see Performance.)

Steps 1-3 are exactly this branch, in one commit each if
David prefers; the branch as-is is also mergeable whole.

## Risks

- **Font determinism (condition #1).** System fonts mean
  macOS and Linux measure differently; golden/screenshot
  tests will flake across OSes, and app authors cannot
  predict exact fits. Mitigation: bundle one OFL font
  (e.g. Inter or Noto Sans, subsetted ~100-300KB) via
  `FontSystem::new_with_fonts` + `include_bytes!`, use it as
  the default family, keep system fonts as fallback for
  uncovered scripts. Do this before any external app author
  depends on pixel-exact layout.
- **Taffy version pinning.** Taffy 0.16's API moved a lot
  across 0.7-0.16 (measure-fn signature, alignment types).
  Pin `taffy = "0.16"` exactly (Cargo.lock already does) and
  budget a small porting cost per minor bump. The mapping
  layer is one file, so the blast radius is contained.
- **cosmic-text maturity.** 0.19 is pre-1.0; `Buffer::set_text`
  dropped its `font_system` parameter in this release, so
  expect similar churn. Contained to `text.rs` + renderer
  paint. Pin `=0.19` via lockfile.
- **Performance.** Cold layout shapes every string once
  (26.6ms for 161 nodes on this VM); the measurement cache
  brings repeat layouts of the same tree to 0.22ms. New or
  changed text still pays full shaping, and the renderer
  re-shapes at every paint (no shaped-buffer cache yet).
  At 10k-node scale (protocol max) with mostly-new text
  this will hurt. Remaining mitigations, in order: cache
  shaped `Buffer`s per node in the renderer, Taffy
  incremental layout (`mark_dirty`) once Step 5 patches
  land. The shell redraws on demand (resize/click), not
  per frame, so v0 has headroom.
- **Behaviour changes apps will see:** shrink applies,
  long text wraps, Auto buttons/inputs size to content,
  Grid wraps. All are improvements toward web-like
  behaviour, but demo trees tuned against the old engine
  (explicit heights everywhere) should be re-checked —
  the four built-in panes were, and look correct.
- **macOS unverified.** Font discovery, HiDPI scale factors,
  and build all need David's Mac pass (`cargo test`,
  `cargo run -p mugen-shell`, eyeball the four panes).
  Nothing in the deps is known to break on macOS, but
  "known" is doing work in that sentence until run there.

## Go / no-go

**GO** for steps 1-3 (this branch) once David has run it on
macOS. **NO-GO** for calling the text stack done until the
bundled-font step (5) lands — system-font metrics are the
one thing here that will bite later if left implicit.
