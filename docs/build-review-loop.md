# Build → review → circle back (Mugen working loop)

David's standing process for building Mugen (Dec 3, 2026): follow the
plan, build, review, circle back, and self-improve the process to
meet the project's goals. This is the short, practical version.
AGENTS.md remains the contract; this file is the loop that enforces it.

## The loop

1. **Plan from the priorities.** Start from
   `~/workspace/mugen-priorities-*.md` (newest wins). Pick the
   highest-priority item that fits in one branch. Write the scope
   down before coding: what changes, in which crate/repo, what is
   explicitly out. Protocol changes follow AGENTS.md §6 order:
   protocol types + validation → app (demo/SDK) → browser.
2. **Build the smallest crate that owns the problem.** protocol for
   messages/validation, layout for sizing, renderer for painting,
   shell for lifecycle/transport, app repo for app behavior. No
   drive-by refactors in the same branch.
3. **Test as you go.** Failing test first for validation changes.
   Before calling anything done:
   `cargo test --workspace --locked`,
   `cargo clippy --workspace --all-targets --locked -- -D warnings`,
   `cargo fmt` on touched crates. Crystal: `crystal spec`.
   Golden vectors updated whenever the wire changes — both sides.
4. **Vision review (standing rule).** Re-read the diff against
   AGENTS.md: browser-only Rust, no HTML/CSS/JS/WebView/URL bar, no
   app code in the browser, identity-first join, no ads/popups,
   accessibility release-blocking, no new deps without a stated
   reason, no `unwrap()` on untrusted input. Flag drift before PR,
   not after merge.
5. **Evidence, not claims.** Headless run + screenshots/logs for
   anything visual or interactive. State plainly what was verified
   on the VM vs what still needs David's Mac.
6. **PR with honest limits.** Branch + PR; body states what changed,
   dep reasons, verification evidence, and what is NOT done.
   Nothing merges without David's explicit OK.
7. **Circle back.** After merge (or rejection): update the
   priorities file (done/next), protocol/docs if the contract moved,
   and memory with the durable facts (branch, merge commit, CI run,
   open follow-ups). If the loop itself caused friction, fix this
   file in the same pass — that is the self-improvement step.

## Anti-patterns (learned the hard way)

- Handing over generated code without compile-verifying it here when
  a toolchain exists (Crystal/Rust are on the VM — use them).
- Landing a browser feature only one app uses without naming the
  protocol gap.
- Describing planned features as built in README/PR text.
- Re-asking a settled decision (shelved/stopped means stopped until
  David re-opens it).
