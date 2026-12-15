# Changelog

Format: [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Semantic Versioning.

## [0.1.0-dev] — 2026-11-17

First baseline: the anomalyco/browse Rust workspace, vendored, renamed and rebranded. There is no
installable product yet.

### Added

- `cargo` workspace with `tabloom-core`, `tabloom-relay`, `tabloom-page`, `tabloom-capture`,
  `tabloom-script` and the `tabloom` binary.
- 26 tools working over the relay protocol (table in `docs/tools.md`).
- `execute` code mode (QuickJS, Playwright-style `page`, CPU/memory/time limits).
- Agent tabs persisted in `tabs.json` and reattached after a relay restart.
- `handoff` with Continue validated by a real click, and `demonstrate` to record flows.
- Capture: `screenshot`, `screenshot_diff`, `network`, `console`, `recording`.
- Complete brand: SVG/PNG/ICO icons, banner, lockup, brand guide.
- **Corner mark**: an amber diamond in the bottom-right corner of the page while the agent owns
  it — dim at rest, pulsing while it works, blue when it is waiting for you. It is how you know
  "tabloom is driving this tab" without relying on Chrome's debugger bar (which cannot be
  removed) or on watching the tab group. It is composited by the host alongside capture and
  obeys `agentCursor`.
- **Agent pointer**: cursor, halo, reticle, status chip, keystroke and ripple painted inside the
  page (`tabloom-page/js/pointer.js`), so anyone looking at the tab sees where it points, what it
  clicks, what it types and what it is doing. It lives in tabloom's isolated world (real DOM, a
  global the page cannot see), re-injects itself after every navigation, and its reticle carries
  the snapshot `ref` over the element. Screenshots hide it. `TABLOOM_POINTER=0` turns it off.
- Tab groups: agent tabs go into a Chrome group titled `tabloom` (orange), one row in the user's
  tab strip instead of loose tabs mixed in with theirs. A group the user already collapsed stays
  collapsed.
- `agentCursor` setting (on/off) for the pointer: `tabloom settings set agentCursor off` or
  `TABLOOM_POINTER=0` in the relay. All six settings can also be changed on the extension options
  page (no relay restart, no reload).
- The corner mark turns blue while `handoff` waits for a person.
- Extension **side panel** (`sidepanel.html/js`): current page versus agent target, the list of
  agent tabs with their state and open/hand-back buttons, the `handoff` card with a real-click
  Continue, the tool catalog and the allowed origin. Opened from the popup button. The data lives
  in the service worker, which notifies the panel on every state change.
- Fixed: the relay sends `pageStatus.set` with a `{state, owner, message, handoffId}` object and
  the extension treated it as a string (`[obj` badge, handoff card with no message).
- **Demonstrate card** in the panel: the relay notifies on recording start and stop
  (`{method:"demonstrate", params:{tabId, active, id}}`) and the panel shows the real state. No stop
  button was added: recording already ends with Continue in the handoff.
- **CI** (`.forgejo/workflows/ci.yml`): build, install chromium-headless-shell and fail if the
  browser tests are silently skipped. Written, not yet run on a runner.
- **Measured budget** (`docs/budget.md`): 8.5 MiB binary, ~10.6 MiB relay RSS, ~13.6 k schema
  tokens on `Plain` versus ~1.9 k on `Execute`. Local telemetry: decided against adding it.
- `install.sh` replaces the binary with an atomic `mv` so the running relay is not killed.
- Documented `tabloom-relay.service` user service: the relay starts with the session and restarts
  2 s after a crash. Verified with `kill -9`: new PID, `/version` 200 and the extension
  reconnected with no intervention.
- Documentation: architecture, tool catalog, roadmap, security, third parties.

### Changed

- Crates `browse-*` → `tabloom-*`; identifiers, data paths (`~/.local/share/tabloom`),
  environment variables (`TABLOOM_*`), the `tabloom` binary and the `execute` namespace
  (`tabloom.*`).

### Fixed

- **Reloading the extension in `brave://extensions` left the card and the popup in an error state
  ("Extension replaced", `!` badge) even though the relay link was alive.** The new worker called
  `connect()` twice (once on module load, once from `onInstalled`) before either opened a socket:
  the relay dropped the first link and that zombie's `close` overwrote the good state with the
  error, which never recovered. There is now an in-flight connection guard, the `close` of a
  replaced socket is ignored, and `scheduleReconnect` does not stomp on a live link. Verified with
  a Node harness that simulates the reload: before, 2 sockets and
  `connected: false, error: "Extension replaced"`; after, 1 socket, `connected: true` and a clean
  badge; reconnecting after the relay dies still works.

### License

- AGPL-3.0-or-later (because of the Sitegeist extension), with the MIT and Apache-2.0 attributions
  for the vendored code.
