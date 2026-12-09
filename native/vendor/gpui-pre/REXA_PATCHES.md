# gpui-pre 0.3.12 — RexaDB patches

Vendored from crates.io `gpui-pre` 0.3.12 (zed@d2a4fb6) and wired in via
`[patch.crates-io]` in `native/Cargo.toml`. Examples, benches and tests were
dropped (and their targets removed from `Cargo.toml`). Everything else is
upstream except the changes below, all marked `RexaDB patch` in the source.

Goal: make the whole app usable by UI agents (macOS Accessibility / computer
use) and screen readers without hand-labelling every element. Upstream only
reports elements with an explicit `.role()` and never reports plain text, so
RexaDB's ~850 click handlers were invisible.

- `src/elements/div.rs` — `Interactivity::implicit_a11y_role`/`is_clickable`:
  a div with `on_click` (or `on_mouse_down` + pointer cursor) and no explicit
  role is reported as `Role::Button` with a `Click` action. GPUI's existing
  fallback turns an accessible Click into a mouse down/up at the node center.
- `src/elements/text.rs` — `&str`, `SharedString` and `StyledText` report
  their text during prepaint (`A11y::add_text`).
- `src/window/a11y.rs` — text inside a button-like node without a label names
  it (web-style name-from-contents, capped at 160 chars); elsewhere it becomes
  a `Label` leaf. Unnamed icon-only controls fall back to their humanized
  element id (`tables-refresh` → "Tables refresh").
- `src/element.rs` — string element ids are exposed as the accessibility
  identifier (`AXIdentifier` on macOS), e.g. `new-table`.

To upgrade gpui-pre: re-vendor the new version and re-apply these hunks
(`grep -rn "RexaDB patch" vendor/gpui-pre/src`).
