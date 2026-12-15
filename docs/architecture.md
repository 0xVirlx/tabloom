# Architecture

## Pieces

| Crate | Responsibility |
|---|---|
| `tabloom-core` | Shared contracts: `Cdp`, `Browser`, `Tool`, `ToolContext`, `ToolOutput`, wire types. Change it carefully: everything depends on it. |
| `tabloom-relay` | Relay server: WebSocket handshake with the extension, pairing and browser tokens, per-tab CDP routing (with child targets), agent and loaned tab registry, groups and idle cleanup, `handoff`, settings sync, HTTP API (`/version`, `/tools`, `/instructions`, `/tools/call`), which tools each client receives, data paths (XDG) and logging. Tools: `tabs`, `handoff`, `demonstrate`, `status`, `settings`. |
| `tabloom-page` | Page interaction over CDP: isolated worlds, frames, injected script, refs, snapshots, actionability, human input, stealth. Tools: `navigate`, `snapshot`, `click`, `fill`, `type`, `press`, `select`, `hover`, `drag`, `scroll`, `eval`, `wait_for`, `dialog`, `upload`, `emulate`, `webmcp`. |
| `tabloom-capture` | Screenshots (viewport, element, full page, diff), network capture (start/status/stop/cancel, redacted exchanges), page console, video recording (MJPEG → Matroska). |
| `tabloom-script` | `execute` for clients without code mode: QuickJS on its own thread per run, `tabloom.<tool>()` bindings, a `page`/`locator` shim bound to the tab, compatible helpers (`snapshot`, `ref`, `handoff`, per-tab `state`), limits. |
| `tabloom` | The binary: `serve`, `mcp`, `execute`, `install`, `pair`, `update`, `status`, `extension`, plus `tabloom <tool> --arg …`. Agent installation, remote relays and self-update. |

Every crate exposes `pub fn tools() -> Vec<Arc<dyn Tool>>`; the binary concatenates the registries
and hands them to the relay.

## Data paths

```
~/.local/share/tabloom/          persistent state (XDG_DATA_HOME)
  relays/<port>/                  per relay: tabs.json, settings, tokens
  relays/<port>/logs/
~/.config/tabloom/               settings and pairing secrets (XDG_CONFIG_HOME)
~/.local/bin/tabloom             installed binary, updates itself
```

`tabs.json` stores the id, options and group of the agent tabs; the relay reattaches them after a
restart. Idle cleanup (`idleMinutes`) closes them and forgets them.

## Protocols

1. **Extension ⇄ relay**: WebSocket, typed and bounded frames. The extension is the authority over
   the Chrome APIs; the relay can only request permitted methods (allowlist), never dispatch
   arbitrary Chrome calls.
2. **Agent ⇄ relay**: `tabloom mcp` is a thin stdio proxy. It forwards `initialize`, `tools/list`
   and `tools/call` over local HTTP to the relay. There is no process supervisor: the proxy
   reconnects to whichever relay is running.
3. **Pairing**: `tabloom pair` prints a single-use code; the extension redeems it for a token
   derived through PBKDF2+ECDH+HMAC (`lib/crypto.js` mirrors `pairing.rs`). No credential travels
   in the clear and the socket only listens on `127.0.0.1`.
4. **Pages**: per-tab CDP with one isolated world per frame. Tabloom's isolated world is the only
   place where its own code runs; the page sees no globals, bindings or `sourceURL`.

The extension is **Tabloom's own** (MV3 in `extension/`, fixed ID
`chrome-extension://iepdcpfaobncjfglaahoanjdbgkibpbb`), not Sitegeist's or Browse's. The protocol
is v3. The Browse extension origins are still accepted in `allowed_extension_origins()` only so
that old installs do not break; the new product is installed by loading `extension/` unpacked.

## Ownership model

A tab belongs to the agent **only** if the worker explicitly assigned it to its session. Tab groups
are visual organisation, never ownership: neighbours are not adopted by `groupId`, title or opener.
`Ctrl+T` and any tab the user creates stay the user's; a group member without explicit ownership
gets detached.

UI distinction: **current page** (the browser's selection) versus **agent target** (owned by the
task). The user changing tabs does not retarget anything.

## Stealth

- Never `Runtime.enable` or `Console.enable` by default.
- Own code in `Page.createIsolatedWorld`.
- No globals, bindings or `sourceURL` in the page.
- Playwright-style injected script (`injectedScriptSource`, Apache-2.0) for selectors, `getByRole`
  and `ariaSnapshot`.

## Agent pointer

Whoever looks at the tab has to see what the agent does. `tabloom-page/js/pointer.js` paints inside
the page: a cursor with a halo, a reticle over the actionable element, a chip with what is happening
(`navigating`, `click`, `scrolling`, `typing…`), the key being typed and a ripple at the exact click
point. The reticle carries the snapshot `ref` (`e23 · button "Save"`), so what you see matches the
line the agent read.

- It lives in the main frame's Tabloom isolated world: the `shadow root` it adds is real
  — visible — DOM, and its `__tabloomPointer` global is unseen by the page. It honours the Stealth
  rules without exceptions.
- It re-injects itself: every call checks the version and installs it if missing, so a navigation
  does not lose it.
- It never interferes: `pointer-events: none`, and every call is *best effort* with a 250 ms cap —
  a slow page or a changed DOM neither breaks an action nor makes it wait.
- It does not show up in captures: `screenshot` hides it before `Page.captureScreenshot` and
  restores it afterwards; the hiding has its own expiry in case the capture fails halfway.
- The **corner mark** stays in the bottom-right while the agent owns the tab: dim at rest, amber
  pulsing while it works, blue while it waits for a person. It is what lets you tell an agent tab
  apart without Chrome's debugger bar, which cannot be hidden and releases the debugger when
  closed.
- It turns off with `TABLOOM_POINTER=0` in the relay environment, or with `agentCursor off` per
  browser.

## Code mode

`execute` runs in QuickJS, on its own thread per run, with no Node and no network, under CPU,
memory and time limits. Everything that touches the browser goes through the relay tools
(`tabloom.<tool>()`) with the same validation as an MCP client. Every result names the tab to
continue in.
