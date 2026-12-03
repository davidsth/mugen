# Mugen protocol v1

Status: **contract draft for the v0.2 milestone**. As of Step 5 (Dec 3, 2026) the shell implements this contract over WebSocket for Local apps using the JSON development encoding below; the production binary codec, identity/signature system, and AccessKit bridge are not implemented.

## Goals and boundaries

- Rust browser and Crystal app server remain separate processes and repositories.
- The browser owns rendering, layout, input, accessibility, app discovery/lifecycle, permissions, and isolated per-app storage.
- Each app owns its routes, view tree, state, persistence, and business logic.
- No HTML, CSS, JavaScript, WebView, arbitrary URL navigation, embedded Crystal runtime, WASM, or native app-code loading.
- Protocol types are transport-independent. The current protocol crate has no serialization dependency.

## Connection lifecycle

1. The client opens the app's configured WebSocket endpoint.
2. Client sends `Hello { protocol_version, app_id, shell_version }`.
3. Server replies with `Welcome { protocol_version, app_name }`; incompatible protocol versions close with a clear error.
4. Server sends a full `Snapshot { version, root }`.
5. Server sends incremental `Patch { base_version, version, upserts, deletes, moves }` messages.
6. Client sends `Event` messages for user interactions and acknowledges accepted event IDs.
7. On a version gap, reconnect, or failed patch application, client requests a full snapshot using `ResyncRequest`.

The initial implementation may serialize the same typed model as JSON for local development. Do not select postcard, FlatBuffers, or another binary codec until Rust and Crystal golden vectors exist and are checked in.

## Tree model

Every node has a stable, non-zero ID, a closed `NodeKind`, typed `Layout` and `Style`, `Props`, event bindings, and children. The v1 node set is Box, Text, Image, Scroll, Stack, Input, Button, List, Canvas, and Video.

Layout uses typed enums and numeric values only: Row/Column/Stack/Grid, axis, alignment, justification, gap, insets, dimensions, min/max dimensions, grow, and shrink. Style is typed color, border, radius, and opacity. There is no free-form style string and no CSS parser.

Canvas and Video are capability-gated. Their presence in the enum does not grant an app permission to use them. The shell must check granted capabilities before allocating resources or rendering privileged content.

## Events and state ownership

Event kinds are a closed enum: Click, Change, Submit, Focus, Blur, KeyDown, KeyUp, Scroll, Activate. Values are typed (none, boolean, number, text, key/modifiers, scroll offsets). An event carries a unique event ID, the tree version the user interacted with, and the target node ID.

The browser handles immediate local interaction: hover, pressed state, focus traversal, pointer capture, scroll physics, keyboard routing, and text editing. It sends semantic events to the app for business decisions. The app remains authoritative for persistent state and returns patches. Optimistic input is allowed only for transient presentation and must reconcile to the next authoritative patch.

Handlers are symbolic names such as `tasks.add`, never code, expressions, or arbitrary method paths. The app resolves them through its own allowlisted handler registry.

## Patch semantics

- `base_version` must equal the client's current tree version.
- `version` must be greater than `base_version`.
- Apply each patch atomically; never render a partially applied patch.
- Upserts replace or insert complete subtrees; deletes remove IDs; moves change parent while preserving node identity.
- The future tree-store must reject duplicate IDs, conflicting operations, unknown parents, cycles, and references to missing nodes.
- If a patch cannot be applied, keep the last good tree and request a snapshot.

The current protocol crate validates message shape and resource bounds. Full patch application and graph/reference validation belong in the tree-store implementation and are not claimed complete by this milestone.

## Data model and bindings (A2UI-inspired, additive)

Inspired by Google A2UI's separate data model (see
`docs/a2ui-learnings.md` for the adopt/adapt/reject analysis).
Additive and backward-compatible: apps that never bind render
exactly as before.

- `Snapshot` may carry `data`: a typed data-model value
  (`Null | Bool | Number | Text | Array | Object`). `None` means no
  data channel.
- `Props.bind` is an RFC 6901 JSON Pointer (e.g. `/status`,
  `/tasks/0/title`) into the data model. On a Text node the shell
  displays the bound scalar instead of the inline `text`; on an
  Input it seeds `value`. A missing path or non-scalar value keeps
  the inline text (progressive rendering — the value may arrive
  later). Bindings resolve locally in the shell; the app remains
  authoritative for the data.
- `DataUpdate { path, value }` (server → shell) sets one value at a
  JSON Pointer path; `Null` deletes the key; `""`/`"/"` replaces the
  whole model. Application is atomic (validate → clone → apply →
  validate → swap) and does **not** change the tree version — pure
  value changes repaint without a Patch. Invalid paths are rejected
  with the last good model kept on screen.
- Bounds: pointer ≤ 512 bytes, ≤ 32 segments, `~` only as `~0`/`~1`;
  data depth ≤ 32, ≤ 10,000 values, text ≤ 100,000 bytes, finite
  numbers, unique object keys.
- Not included (deliberately): function calls (`@call`), string
  interpolation, two-way input write-back, list templates. Those are
  circle-back items in `docs/a2ui-learnings.md`, not v1 scope.

## Limits and validation

The Rust boundary validates before layout or rendering:
- maximum depth: 64
- maximum nodes per tree: 10,000
- maximum text: 100,000 bytes per text-bearing field
- maximum event text: 16 KiB
- maximum patch operations: 10,000
- non-zero, unique node IDs
- finite, non-negative layout/style numbers and opacity in [0, 1]
- symbolic handler names only
- resource schemes limited to `app://` and `https://`

Scheme validation is not authorization. The resource broker must additionally enforce app origin, granted permissions, redirect policy, byte limits, and per-app isolation. Unknown node kinds from a future decoder should be handled as unsupported content, not as a panic.

## Delivery and reliability

Input events should use a reliable, ordered control path distinct from coalescible visual updates. Event IDs support deduplication; the app should retain a bounded recent-ID window and make handlers idempotent. Patches can be coalesced to roughly one per frame (16 ms), but must not starve input or accessibility updates. Reconnect starts with version negotiation and a fresh snapshot unless bounded replay is explicitly added later.

## Accessibility — first-class protocol requirement

Accessibility is a core product requirement and a release-blocking acceptance criterion, not a later polish pass. Every component and interaction must be designed accessibly from its first implementation.

- **WAI-ARIA alignment:** the component semantic model must support applicable WAI-ARIA roles, accessible-name computation, states, properties, and relationships. Follow the WAI-ARIA specification and WAI-ARIA Authoring Practices Guide (APG) patterns for composite widgets and interaction behavior. Use native-equivalent semantics by default; do not require app authors to manually recreate semantics inherent to a component.
- **Typed semantics, not arbitrary attributes:** expose a validated, typed accessibility model in the protocol (role, accessible name/description, states, properties, relationships such as labelled-by/described-by/controls/owns, and live-region settings). Support relevant `aria-*` concepts without accepting arbitrary strings or allowing contradictory role/state combinations. Validate ID references and ensure they resolve within the app's tree and permitted scope.
- **Native accessibility bridge:** the Rust renderer must map the semantic model into AccessKit and platform accessibility APIs (for example, UI Automation on Windows, NSAccessibility on macOS, and AT-SPI on Linux). WAI-ARIA is the semantic compatibility contract; it is not a requirement to embed a browser or expose a DOM.
- **Keyboard and focus:** every interactive component must have a documented keyboard interaction model, logical focus order, visible focus indication, correct disabled/expanded/selected/checked states, and predictable focus restoration after updates. Composite widgets must implement the relevant APG keyboard pattern.
- **Names and announcements:** interactive controls must have meaningful accessible names; non-text content needs appropriate alternatives; status changes and validation errors must be announced through suitable live-region/status semantics without excessive duplicate announcements.
- **No pointer-only features:** all functionality must be operable with keyboard and assistive technology. Do not communicate state by color, shape, position, or animation alone; respect reduced-motion and text scaling where applicable.
- **Testing gate:** each component needs semantic-tree tests and keyboard/focus tests. End-to-end acceptance must include screen-reader testing on supported desktop platforms. A feature that cannot be represented and operated correctly through the accessibility tree is not complete.

## JSON development encoding (Step 5)

The shell (`crates/shell/src/wire.rs`) and the Crystal demo app serialize the typed model as JSON so messages can be inspected with curl and in logs. This is a development encoding, not the production binary codec.

- Every message is an object with a `"type"` field: `Hello`, `Welcome`, `Snapshot`, `Patch`, `DataUpdate`, `Event`, `ResyncRequest`, `EventAck`, `EventError`, `Ping`, `Pong`. `Snapshot` may include `"data": {…}`; `DataUpdate` is `{"type":"DataUpdate","path":"/status","value":<any>}` (`null` deletes). Node `props` may include `"bind": "/status"`.
- Field names are snake_case mirrors of the Rust types. Enums are strings (e.g. `"kind": "Button"`, `"event": "Click"`). `Length` is `"Auto"`, `"Fill"`, `{"Px": 120.0}`, or `{"Percent": 50.0}`. `Color` is `{"r":…,"g":…,"b":…,"a":…}`. `Event` values are tagged: `{"kind":"None"}` / `{"kind":"Text","value":"…"}` / etc.
- Node sub-objects (`layout`, `style`, `props`, `accessibility`) may be omitted; missing fields take protocol defaults. Decoders must reject malformed input without panicking and cap message size (shell: 4 MiB).
- Patch application (shell `tree_store`): `base_version` must equal the current tree version; upserts replace a node in place (root id replaces the root; a new id is appended as a child of the root), deletes remove subtrees, moves reparent. Application is atomic — validate, apply to a clone, validate the result, swap only on success. On a version gap or invalid patch the shell keeps the last good tree and sends `ResyncRequest`.
- Reconnect: the first `Snapshot` on a new connection always replaces the tree after validation, even at a lower version (a restarted server resets its version). This is the interim hot-reload story.
- Golden vectors: `docs/golden/*.json` (Hello, Welcome, demo Snapshot, toggle Patch, click Event, ResyncRequest, DataUpdate) are the shared Rust↔Crystal reference. Rust tests decode each into protocol types and re-encode client messages equivalently; the Crystal demo emits/accepts the same shapes. Change the wire format only by changing the goldens and both implementations together.

## Explicit non-goals for v0.2

No complete renderer/layout engine (Grid, shrink/overflow, scroll-aware layout, and renderer-backed text metrics remain incomplete), no Crystal SDK implementation in this repository, no production binary codec, no app identity/signature system, no text editing or keyboard/focus model in the shell, and no AccessKit bridge are delivered by this milestone. The WebSocket connection and JSON encoding above are implemented for Local apps only.
