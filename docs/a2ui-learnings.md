# A2UI learnings for Mugen

Status: study + prototype, Dec 3, 2026. Branch `feat/a2ui-data-model`.
Nothing here merges without David's OK. macOS verification is David's;
VM verification only.

## What A2UI actually is (primary sources)

Google's Agent-to-User Interface protocol. An agent sends declarative
JSON naming components from a **catalog the host owns**; the host
renders natively with its own design system. No HTML, no code, no
theme on the wire. "Safe like data, expressive like code."

- Spec v1.0 stable Nov 11, 2026 (v0.8 Dec 15, 2025 → v0.9 Apr 17,
  2026 → v1.0 Nov 11, 2026). Apache 2.0. a2ui.org; repo
  github.com/a2ui-project/a2ui (blog also links github.com/google/A2UI).
- Sources read for this study: a2ui.org Messages reference
  (https://a2ui.org/concepts/messages/), the v1.0 spec file
  `specification/v1_0/docs/a2ui_protocol.md` in the repo, and two
  independent deep dives that ran Google's renderers against real 1.0
  payloads (dev.to A2UI 1.0 deep dive; know.2nth.ai explainer).
  Note: one source still calls v1.0 a release candidate — the
  a2ui.org site and the Nov 11, 2026 announcement treat 1.0 as the
  current release. Either way, message shapes below are from the
  published v1.0 docs, not marketing.

### Message set (v1.0)

Agent → renderer: `createSurface` (surfaceId, catalogId,
sendDataModel, optional inline `components` + `dataModel` in 1.0),
`updateComponents` (flat component list, replace by id),
`updateDataModel` (RFC 6901 JSON Pointer `path` + `value`; `null`
deletes; omitted/`/` path replaces whole model), `deleteSurface`,
plus 1.0 function RPC: `callRendererFunction`, `agentFunctionResponse`.

Renderer → agent: `action` (name + sourceComponentId + context with
bindings resolved at press time), `callAgentFunction`,
`rendererFunctionResponse`, errors.

Key mechanics:

- **Catalog as security boundary.** The renderer only draws
  components it registered. Payloads are schema-validated against the
  catalog before rendering; off-catalog output dies at the boundary.
  Catalog functions declare `allowedCallers`; gesture-gated functions
  (e.g. openUrl) are renderer-only.
- **Flat adjacency list.** Components are a flat list with string
  ids; containers reference children by id; one component is `root`.
  Streaming-friendly: components can arrive in any order, one
  component can be patched without resending the tree.
- **Separate data model + bindings.** Component props accept a
  literal, `{"@path": "/user/name"}` (JSON Pointer, absolute or
  relative inside list templates), or `{"@call": ...}` function
  calls (formatString with `${/path}` interpolation, formatNumber/
  Currency/Date, pluralize; validation: required/email/regex/length/
  numeric via `@checks`). Inputs write back to their bound path
  (two-way). List templates stamp one component per array item with
  `@index()`.
- **Streaming.** Ordered JSON objects over any transport (AG-UI, A2A,
  MCP, SSE, WebSocket). Transport contract: reliable ordered
  delivery, discrete JSON framing, metadata channel (capabilities,
  `sendDataModel` sync). Renderers draw placeholders for data that
  has not arrived yet; unresolved paths are `undefined`, not errors.
- **Capability negotiation.** Renderer advertises supported catalogs
  in metadata; surfaces name a `catalogId`; 1.0 allows per-component
  catalog override.

## Side-by-side: A2UI ↔ Mugen protocol v1

| A2UI | Mugen v1 today | Notes |
|---|---|---|
| Surface (`surfaceId`) | Joined-app pane (one tree per app) | Mugen panes are per-app, identity-first; A2UI surfaces are per-conversation cards. |
| Catalog (host-owned, schema doc) | `NodeKind` closed enum + `validate_snapshot` | Same idea, different granularity: Mugen's catalog is 10 low-level node kinds compiled into Rust; A2UI's is a runtime schema of semantic components. |
| `createSurface` (+inline components/dataModel) | `Snapshot { version, root }` | Direct equivalent. Mugen has no inline data model (prototype adds one). |
| `updateComponents` (replace by id) | `Patch { upserts, deletes, moves }` | Mugen's is stronger: versioned, atomic, moves/deletes explicit. A2UI has no base-version check. |
| `updateDataModel` (JSON Pointer) | **No equivalent** — data is inline in node text/props; every value change is a tree Patch | The gap this prototype closes. |
| `deleteSurface` | Leave/remove app (shell lifecycle) | Shell-owned in Mugen, correct per AGENTS.md boundary. |
| `action` (resolved context) | `Event { event_id, tree_version, node_id, kind, value }` | Mugen's is typed + idempotent + versioned; A2UI resolves bindings into context. |
| Flat adjacency list, string ids | Nested tree, `u64` ids | See verdict below. |
| `@path` / `@call` / `@checks` | Nothing (literals only) | Prototype adopts `@path`-equivalent only. |
| List templates + `@index()` | Crystal SDK reconciler (keyed lists server-side) | Same problem solved server-side in Mugen. |
| Function RPC both ways | Nothing (Events + Patches only) | Reject for now; see below. |
| Catalog capability metadata | `Hello`/`Welcome` version only | Adopt idea: capability list in Hello. |
| No theme on wire | Typed `Style` on wire | Deliberate divergence; see below. |
| Accessibility: host components carry semantics | Typed WAI-ARIA model in protocol, validated | Mugen is ahead here; A2UI delegates a11y to host widgets. |

## Verdicts: adopt / adapt / reject

### (a) Separate data model + bindings — **ADOPT (prototyped here)**

Highest value, lowest risk. Today a status-line change costs a Patch
upserting whole subtrees (the demo upserts header + footer nodes on
every toggle). With a data model, the app sends
`DataUpdate { path: "/status", value: "LIVE - 2 OF 3 DONE" }` and the
shell re-resolves bound nodes locally — smaller messages, no tree
version churn for pure value changes, and the renderer never waits on
the server to repaint a value it already has.

Interplay with shelved Musubi, stated honestly: this is the same
direction as David's Nov 5 correction (template once + data-only
after), but it does **not** un-shelve Musubi. Musubi is a compiled
template + REST actions; this prototype keeps Snapshot/Patch as the
structure channel and adds a data channel beside it. If Musubi
returns, the data model and binding paths carry over unchanged —
they are the shared half of both designs.

Prototype scope (additive, backward-compatible):
`Props.bind: Option<String>` (JSON Pointer), `Snapshot.data:
Option<DataValue>`, new `ServerMessage::DataUpdate`. Old apps that
never bind render identically. See docs/protocol-v1.md "Data model".

### (b) Semantic catalog components (Card, ChoicePicker, …) — **ADAPT, in the Crystal SDK, not the protocol**

A2UI's 18-component basic catalog (Card, Tabs, ChoicePicker, Slider…)
is where its DX comes from — but it works because the *host* already
has those widgets. Mugen's protocol is deliberately low-level (10
node kinds, typed layout/style) because Mugen **is** the renderer;
there is no host design system underneath to map Card onto.

Putting Card/ChoicePicker in the protocol would freeze product
decisions into the wire and duplicate what the Crystal SDK
reconciler already does server-side. The right layer is the SDK:
semantic components as Crystal functions returning node subtrees
(already the SDK prototype's model), with correct ARIA roles baked
in. Protocol stays small; components evolve without version bumps.
Circle-back item: port the demo app onto SDK components and measure
the line-count/DX win before adding any protocol surface.

### (c) Streaming / JSONL + incremental render — **ADAPT (partially already true)**

Mugen already streams ordered JSON over WebSocket and applies
incremental Patches — the transport half is done. What's missing
from A2UI's playbook: (1) **skeleton-first** — send structure, stream
data after; DataUpdate makes this natural (Snapshot with empty
bindings, then data trickles in). (2) **Unresolved = placeholder,
not error** — prototype follows this: a bound node whose path is
missing keeps its inline text. Rejected: JSONL framing (WebSocket
frames already delimit messages) and A2UI's unversioned stream
(Mugen's base_version check is strictly safer; keep it).

### (d) Catalog capability negotiation — **ADOPT (design now, implement next)**

A2UI renderers advertise catalogs; agents generate against what the
host supports. Mugen's Hello/Welcome negotiates only
`protocol_version`. As node kinds, bindings, and (later) Canvas/Video
capabilities grow, apps need to know what this shell build supports
before sending trees that get rejected. Proposal: `Hello` gains
`capabilities: Vec<String>` (e.g. `"data-bindings"`, `"canvas"`,
`"video"`), `Welcome` echoes the intersection the app will use.
Not prototyped here to keep this change additive-small; tracked as
the next circle-back item. Note AGENTS.md already requires the shell
to check granted capabilities for Canvas/Video — negotiation is the
missing handshake half.

### Rejected, with reasons

- **Flat adjacency list over nested tree.** A2UI needs it because an
  LLM streams components token-by-token in arbitrary order. Mugen
  apps are compiled Crystal programs sending whole trees; nesting
  gives validation (depth, cycles, ownership) for free and matches
  layout/render recursion. Mugen's Patch already gives per-node
  updates. No win, real cost. **Reject.**
- **Function RPC (`@call`, callRendererFunction).** Powerful, but it
  is a code-execution surface pointed at the browser. Mugen's rule
  is "browser never runs app code"; a function registry is one
  allowlist bug away from violating it. Formatting/validation
  functions are the tempting subset — revisit only as a closed,
  shell-owned set (format/validate) with no app-registered
  functions. **Reject for now.**
- **No theme/style on the wire.** A2UI forbids it because the host
  owns the design system. Mugen apps own their in-window look
  (AGENTS.md boundary), so typed Style on the wire is correct for
  Mugen. **Reject** (keep divergence).
- **String ids.** `u64` ids are cheaper, orderable, and already
  validated everywhere. A2UI needs strings because LLM output is
  text. **Reject.**
- **`sendDataModel` full-model sync on every action.** Useful for
  agents that lose state; Mugen apps are authoritative servers that
  already own state. Events stay typed and minimal. **Reject.**

## What Mugen already does better (keep)

Versioned atomic patches with resync, hard validation limits,
idempotent events, typed accessibility with relationship validation,
identity-first join. A2UI's spec has none of the versioning/resync
story — a dropped `updateComponents` silently corrupts the surface.
Do not trade these away for A2UI compatibility; Mugen is not an
agent-chat host and should not become one.

## Circle back next (in order)

1. Capability negotiation in Hello/Welcome (design above).
2. Demo app rebuilt on Crystal SDK semantic components; measure DX.
3. Two-way binding for Input (shell writes local edits to the data
   model, sends Change with resolved value) — needs shell text
   editing first (P1 AccessKit/focus track).
4. Closed formatting-function set (`@call` subset) — only if (1)–(3)
   prove the data channel earns its keep.
