# Roadmap

Rule: every phase ends with a real test against a real browser, not with "it compiles".

## Phase 0 — vendored baseline ✅

- [x] anomalyco/browse Rust workspace (MIT) vendored into `crates/`, renamed to `tabloom-*`.
- [x] `cargo build --workspace` green; `tabloom` binary with a working `--help` and `tools`.
- [x] Brand, banner, icons (SVG/PNG/ICO) and documentation.
- [x] AGPL-3.0-or-later license (because of the Sitegeist extension) plus MIT/Apache-2.0
  attributions.

## Phase 1 — native bridge in Rust (Sitegeist protocol)

Goal: make the Rust relay speak the v2 protocol of the Sitegeist extension (native messaging /
Unix socket, bounded frames) and run the current 28 tools from Rust, replacing `sitegeist mcp`
(Node).

- [ ] `tabloom-bridge` crate: framing, handshake, reconnection, frame limits (60 MiB ext→host,
  900 KiB host→ext).
- [ ] Port `cli/src/browser-tools.ts` to Rust tools (1:1, same schemas).
- [ ] `SITEGEIST_CLIENT_NAME` / `SITEGEIST_SESSION` equivalents: `TABLOOM_CLIENT_NAME`,
  `TABLOOM_SESSION`.
- [ ] Acceptance: an agent over MCP navigates, clicks and screenshots in the real browser through
  the Sitegeist extension, with the Rust binary and Node turned off.
- Cut criterion: behavioural parity with `sitegeist mcp` across the 28 tools; whatever cannot be
  tested stays flagged.

## Phase 2 — what only Sitegeist had, inside the relay

- [x] `route`: mock, block and `fulfill` through CDP `Fetch`, with counters and per-pattern rules
  (`tabloom-net` crate, tested against a real fetch).
- [x] `request`: own HTTP session with the profile cookies (with `tab`), crossing CSP/CORS.
- [x] `state`: cookies (HttpOnly included), localStorage and sessionStorage of the tab, read and
  write scoped to the site (`tabloom-net` crate).
- [x] `read_page` / `read_all` / `find` / `text` / `html`: reading with stable refs, offsets and
  caps.
- [ ] `downloads`: blocked, see docs/tools.md (Chrome rejects `setDownloadBehavior` over
  `chrome.debugger`).
- [x] PDF: per-page extraction in Rust (`pdf-extract`), no pdf.js.
- [ ] Acceptance: a mocked API through `route` feeds a real SPA without touching the server; a
  download is captured by `match`; a 20-page PDF is read in chunks.

## Phase 3 — own extension

- [x] MV3 extension that speaks the Rust relay protocol, with no inherited bridge.
- [x] `chrome.debugger` as the only path to CDP; method allowlist.
- [x] Side panel: current page versus agent target, per-host permissions, agent tab list.
- [x] `handoff` card (Continue validated by a real click → `outcome: continued`).
- [x] `demonstrate` card (real recording state; it ends with Continue, no fake button).
- [x] Icons from `assets/brand/png` (16/32/48/128).
- [ ] Acceptance in a **clean** browser and a handoff of a real login: not tested on a fresh
  profile.

## Phase 4 — distribution

- [x] `tabloom install` writes the MCP entry into the clients it detects, with a picker and
  `--agent`.
- [x] One-time-code pairing (ECDH), verified live. Multi-account and several browsers at once:
  untested.
- [ ] Remote relay and auto-update: implemented in code (`remote.rs`, `update.rs`), tested locally
  only.
- [ ] npm package and Web Store: unpublished. The old npm scope is kept because `method.rs` and
  its suite detect that name; changing it only breaks detection of global installs. Details in
  `docs/distribution.md`.
- [ ] Acceptance on a clean machine: untested.

## Phase 5 — polish and quality parity

- [ ] Forgejo CI: workflow written (`.forgejo/workflows/ci.yml`) with an explicit check that
  Chromium was not skipped, but **not run on a runner**.
- [x] Measured budget: 8.5 MiB binary, relay ~10.6 MiB RSS / 8.1 MiB PSS (`docs/budget.md`).
- [x] Schema tokens per surface measured: `Plain` ≈ 13.6 k, `Execute` ≈ 1.9 k.
- [x] Local telemetry: **decided against adding it** (argument in `docs/budget.md`).

## Merge matrix

| Capability | Sitegeist | browse | tabloom |
|---|---|---|---|
| Host/relay | Node | Rust | **Rust** |
| Tabs persist across restarts | no | yes | yes |
| Code mode (QuickJS) | no | yes | yes |
| `handoff` / `demonstrate` | no | yes | yes |
| Video recording, `screenshot_diff`, `emulate`, WebMCP | no | yes | yes |
| Network mock/block (`Fetch`) | yes | no | phase 2 |
| HTTP session with cookies | yes | no | phase 2 |
| Tab state (cookies/storage) | yes | partial | phase 2 |
| Reading with refs + PDF + downloads | yes | partial | phase 2 |
| Panel with its own agent | yes | no | phase 3 |
| Multi-agent install, pairing, auto-update | partial | yes | phase 4 |
| License | AGPL-3.0 | MIT | AGPL-3.0 |
