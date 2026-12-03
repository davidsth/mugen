# AGENTS.md — How to work on Mugen (browser repo)

Read this before changing anything. It is the contract for any agent
(Muse, Claude Code, or a human contributor) working in this repo.

## 1. What Mugen is

Mugen (Japanese: infinite / limitless) is a desktop browser replacement.

- The **Mugen browser** is a Rust desktop app with a custom rendering
  engine. No HTML, CSS, or JavaScript — ever, in the browser or in apps.
- **Apps are separate web applications**, written in Crystal by their
  creators and hosted like current web apps are hosted. A Crystal
  server sends a UI tree to the browser. The browser renders it. The
  browser never runs app code.
- Users **join apps**, like joining a server list. They do not type URLs.
- Mugen's core promises, in order: no URLs, ad/popup free, one single
  account/profile for all apps, no JavaScript bloat, accessibility first.
  Accessibility is release-blocking: align component semantics with WAI-ARIA
  and APG, and expose them through AccessKit/native platform APIs.

If a change would require HTML, a URL bar, a third-party script, an
ad/popup node type, or running untrusted code inside the browser,
stop and ask. That is a product change, not an implementation detail.

## 2. The boundary — this is the most important section

### This repo is the browser ONLY
This repo contains only the Rust browser. It contains no apps, no
Crystal code, no app SDK, and no `app-kit/` or `apps/` folders.
Those belonged to an earlier monorepo layout and were removed.

Apps live in **separate repositories**, because realistically they
are made by other people. Example (proposed, not yet on GitHub):
`git@github.com:davidsth/mugen-demo-app.git` — a Crystal demo app
that runs its own local web server.

### The browser owns ONLY:
- Discovery, join, leave/remove of apps
- The joined-app list and switching between apps
- App lifecycle: suspend/resume, snapshot switching
- Auth tokens and the single user profile
- Per-app permissions and per-app storage (isolated by app ID)
- Rendering, layout, input, accessibility

### Each app owns everything inside its window:
- Its own navigation, layout, state, database, and real-time logic
- Its own routes/views — the browser does not impose a channel,
  guild, or page model on it

### Explicitly NOT core concepts:
No guild/channel model, no member list, no presence, no roles,
no DMs, no chat model, no unread/message system in the shell.
The Discord comparison applies ONLY to "a list of joined apps".
Do not reintroduce those concepts as shell features. An app may
implement chat internally; the shell must not know about it.

### Two separate processes, two separate repos:
```
mugen (this repo)     — Rust browser. Ships as a desktop binary.
mugen-demo-app        — Crystal demo app. Ships as a web server.
                        Its own repo, its own shard, its own deployment.
                        NOT part of the browser binary, NOT loaded
                        into the browser process.
```
Never import Crystal code into Rust, never `dlopen` an app, and
never embed an app into the browser binary. The only connection
between browser and app is the protocol in §4, over a network
transport. A crash in an app must not crash the browser.

### Adding an app locally, by IP:port
Like developing a local web app: spin up the app's server, then tell
Mugen its IP and port. The browser accepts this in v0.1 via:

```sh
cargo run -p mugen-shell -- --app 127.0.0.1:4000
cargo run -p mugen-shell -- --app=127.0.0.1:4000
MUGEN_LOCAL_APP=127.0.0.1:4000 cargo run -p mugen-shell
```

The shell logs `http://<endpoint>/manifest` and
`ws://<endpoint>/ws` and adds a sidebar icon. See §9 for the honest
v0.1 limitation: registration is implemented, Snapshot rendering
over WebSocket is not yet.

## 3. Architecture at a glance

```
User
  │
  ▼
crates/shell     winit + softbuffer window (v0.1),
                         joined-app list, click-to-switch,
                         --app IP:port parsing
  │  (layout + renderer wired: built-in demo trees render; live app trees pending Step 5)
  ▼
crates/layout            initial typed layout pass (Row/Column/Stack; Grid is incomplete)
  ▼
crates/renderer  wgpu display list, atlas, culling (Step 3)
  ▼
crates/protocol  Snapshot / Patch / Event, validation
  │
  ══ WebSocket ══  (Step 5: shell actually connects and renders)
  │
Separate app repo       Crystal web server, e.g. 127.0.0.1:4000
  GET /manifest, GET /health, WebSocket /ws
  Snapshot on connect, Patch on state change, Events idempotent
```

Identity, not URL (v1, after v0 renders):
- App identity = hash of the publisher's public key.
- Signed manifest: name, icon, version, permissions, endpoints.
  Endpoints are hints only — they can move without changing identity.
- The client pins the key on first verified join and shows a preview
  card (name, publisher, requested permissions) BEFORE first render.
- The published-apps directory distributes manifests; it does not
  issue identity. A compromised directory cannot fake an app without
  its private key. Never commit a private/signing key (see .gitignore).

## 4. Protocol v1 — typed UI and interaction contract

The current Rust protocol crate is v1. See `docs/protocol-v1.md` for message semantics, typed properties, event delivery, validation limits, accessibility semantics, and explicit non-goals. See `docs/interaction-model.md` for the browser/app responsibility split, event round trip, and accessibility-first component requirements. `docs/protocol-v0.md` is historical context only.

**Accessibility is a first-class requirement.** Components must follow applicable WAI-ARIA roles, names, states, properties, relationships, and APG keyboard patterns. The Rust browser maps these semantics through AccessKit to native platform accessibility APIs; do not add a DOM/WebView. Every component requires keyboard, focus, semantic-tree, and screen-reader testing. A feature inaccessible to assistive technology is unfinished.

Protocol changes must update the v1 spec and keep the Crystal mirror in its separate repository synchronized. Do not add Crystal code or an SDK to this repository.

## 4a. Protocol v0 — historical compatibility notes (superseded by v1)

Transport: WebSocket. Production encoding is binary (postcard or
FlatBuffers — pick one before the first demo; do NOT use JSON on the
hot path for production). The demo server uses JSON for now, so its
Snapshot/Patch can be inspected with curl and in logs — that is a
deliberate demo simplification, not the production encoding.

- `Hello { protocol_version, app_id, shell_version }` — version
  negotiation on connect. Unknown node types are ignored, never crash.
- `Snapshot { version, root }` — on connect / reconnect / resume.
- `Patch { base_version, upserts, deletes, moves }` — diffs only,
  coalesced to ~one per frame tick (16 ms).
- `Event { event_id, node_id, kind, payload }` — shell -> app,
  idempotent. Retries must not double-apply.
- Separate streams for UI patches vs. live data, so a data flood
  cannot block an input event.

Node types (the complete v0 set — do not add one without a protocol
version bump and a reason in the PR description):
`Box, Text, Image, Scroll, Stack, Input, Button, List, Canvas, Video`

- Layout and style are typed enums/numbers only. No CSS, no string
  style language. If you find yourself parsing a style string, you
  are doing it wrong.
- `Canvas` is a privileged, opt-in capability, not the default API.
  Declarative nodes first, so theming, hit-testing, and accessibility
  stay intact.
- Text: do NOT write a shaper. Use cosmic-text / HarfBuzz underneath.
- Accessibility: historical v0 note; the normative v1 requirements are
  in `docs/protocol-v1.md` and `docs/interaction-model.md`. Use AccessKit
  and platform accessibility APIs; WAI-ARIA/APG alignment is mandatory.

Validation, hard, in Rust, before layout (see
`crates/protocol/src/lib.rs`):
max tree depth, max node count, max text length, max image size,
no duplicate node IDs. An app must never be able to DoS or crash
the renderer. Reject, log, and keep the shell alive.

## 5. Commands (macOS + VS Code, the primary dev setup)

Prerequisites, once:
```sh
xcode-select --install
brew install rustup
rustup toolchain install stable
```

Browser (Rust workspace is at the repository root):
```sh
cargo test --workspace --locked
cargo run -p mugen-shell
cargo run -p mugen-shell -- --app 127.0.0.1:4000
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
```

Demo app (separate repo — Crystal, stdlib only, no external shards):
```sh
cd mugen-demo-app
crystal run src/server.cr
# or: crystal build src/server.cr -o demo-app && ./demo-app
```

CI for this repo runs on `ubuntu-latest` and checks the Rust workspace.
`cargo fmt --all -- --check` is currently non-blocking (`continue-on-error`),
while `cargo test --workspace --locked` and
`cargo clippy --workspace --all-targets --locked -- -D warnings` are blocking.
There is no Crystal job in this repo — Crystal lives in app repos,
each with their own CI if they want one.

## 6. How to work on each side

### Working on the browser (this repo)
1. Change the smallest crate that owns the problem:
   `protocol` for message/validation, `layout` for sizing/placement,
   `renderer` for painting, `shell` for list/lifecycle/local-adding.
2. Keep the public protocol unchanged unless the task explicitly
   says to bump it. If you bump it, update `docs/protocol-v1.md`
   and note that every app repo must mirror the change — do not
   claim app repos are updated until their owners update them.
3. Prefer a failing test in `mugen-protocol` first for validation
   changes. A tree that should be rejected must have a test proving it.
4. Do not add Crystal code, an app, or an app SDK to this repo.
   If a task needs app-side work, it belongs in that app's repo.

### Building a new app (in its own repo, NOT here)
1. Create a new repository for the app (do not add it to this repo).
   Copy the demo-app repo as a template, do not copy browser code.
2. Define the app's UI as a tree (Snapshot/Patch), never HTML.
   Serve `GET /manifest`, `GET /health`, and WebSocket `/ws`.
3. Run the app as its own web server process, e.g. `127.0.0.1:4000`.
   Test it with curl first, then add it to Mugen with
   `--app 127.0.0.1:4000`.
4. The app must work with zero browser changes. If it needs a browser
   change, that is a protocol gap — name it explicitly.
5. Publish: sign a manifest with the publisher key. The browser
   verifies the signature and key before rendering (v1). Never ship
   the private key with the app, in the repo, or in a container image.

### Adding a feature that touches both sides
Land it in this order, in separate repos/commits if possible:
protocol types + validation -> app repo (demo) -> browser
rendering/shell. Never land a browser feature that only one app uses
unless it is a general node/capability with a protocol version.

## 7. Conventions

- Rust: `cargo fmt`, clippy clean, no `unwrap()` on untrusted input
  (protocol data, network data, app trees). `unwrap()` is only for
  programmer errors in tests/dev paths, with a comment if non-obvious.
- No new dependencies without a reason in the PR: what it replaces,
  what it costs on macOS, and whether it is needed for v0 or can wait.
- Keep diffs small and repo-scoped: a browser PR should not also
  rewrite an app, and vice versa, unless the protocol changed.
- Documentation lives with the code it describes: protocol changes
  update `docs/protocol-v1.md`, interaction changes update
  `docs/interaction-model.md`, and browser changes update `README.md`.

## 8. What NOT to do (v1)

- No HTML/CSS/JS anywhere. No WebView, no embedded browser engine.
- No general address bar, no arbitrary URL entry in the browser UI.
  Local IP:port adding is a developer join path, not a URL bar:
  it registers a known local server, it does not browse the web.
- No dlopen/native plugin loading of apps. No WASM runtime for apps.
- No hand-written GPU backend, no hand-written text shaper.
- No ads, popups, trackers, or third-party scripts — there is no
  node type for them, and there must not become one by accident
  (e.g. a generic "embed" node that can load arbitrary content).
- No cross-app data access. Storage, tokens, and profile data are
  keyed by app ID, and an app can only reach its own data via the
  shell's storage broker.
- No committing keys, tokens, `.env` files, or `Cargo.lock` removal.
  (Cargo.lock IS committed — this ships a binary.)
- No adding apps, app SDKs, or Crystal code back into this repo.

## 9. Current status — be honest about it in every PR description

- v0.1 browser: real winit + softbuffer window, joined-app sidebar,
  click-to-switch, local-app registration via `--app` / env var.
  The protocol crate contains typed v1 models and boundary validation.
  `mugen-layout` now provides a deterministic initial Row/Column/Stack
  layout pass with typed lengths, gaps, padding, alignment, basic grow/
  justify, and regression tests. Grid still falls back to horizontal
  flow; shrink, overflow, scroll-aware layout, renderer-backed text
  metrics, and caching remain unimplemented. Layout output is wired
  into the shell: each pane renders a built-in protocol v1 demo tree
  through `mugen-layout` + `mugen-renderer` (softbuffer paint, bitmap
  text placeholder, Button hit-testing, accessibility list). wgpu
  painting and the AccessKit bridge are not implemented, and no live
  app tree is rendered yet.
- Step 5 landed (Dec 3, 2026): the shell connects to
  `ws://<ip:port>/ws` for Local apps, renders the server's Snapshot,
  sends Click Events, and applies Patches atomically (version-checked;
  a gap or invalid patch keeps the last good tree and requests a
  resync). Reconnect uses backoff, and the first Snapshot on a new
  connection always replaces the tree — a restarted server's version
  reset is accepted (the interim hot-reload story). The wire encoding
  is JSON for development (see docs/protocol-v1.md and docs/golden/);
  the production binary codec is still future work. Text editing,
  keyboard/focus handling, and the AccessKit bridge are NOT done —
  do not describe Step 5 as a complete interactive browser.
- The demo app repo is a separate, stdlib-only Crystal web server
  (manifest, health, WebSocket Snapshot/Patch for a task list).
  It is a local development server, not a published app.
- Nothing here is a finished browser yet. Do not describe it as one
  in READMEs, landing pages, or PR titles. Say "early development" /
  "planned" where a feature is not yet built.
- First builds are verified on macOS (the maintainer's machine).
  This repo's CI is macOS-only, Rust-only, for that reason.
- This workspace's VM has no Rust/Crystal toolchain, so no build
  was run here. macOS verification is the source of truth.

## 10. If you are unsure

Ask, with the specific tradeoff, rather than guessing and landing a
large change. In particular, ask before: changing the protocol,
adding a node type, adding a permission, changing identity/key
handling, adding a dependency, or adding anything app-related back
into this repo. A short question now is cheaper than a protocol
break later.
