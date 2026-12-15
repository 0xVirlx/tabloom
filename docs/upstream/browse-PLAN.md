# geist in Rust

A rewrite of the geist CLI/relay (`cli/`) in Rust. The Chrome extension (`src/`) stays as is and
the Rust relay must speak its exact protocol, so the store extension keeps working unchanged.

## Decisions

- **No Playwright; plain tools for OpenCode.** OpenCode has code mode, so it gets plain, typed tools and composes
  them itself. Other MCP clients get `execute` (plus `status` and `tabs`) instead: JavaScript run in an embedded
  QuickJS (`geist-script`) that calls the same tools in-process, with a Playwright-style `page` shim on top. The
  relay picks by the client's `clientInfo.name`, which the MCP proxy forwards in the `OpenCode-Browser-Client`
  header on `/tools`, `/instructions` and `/tools/call` (`GEIST_TOOLS=plain|execute|all` overrides,
  relay-side).
- **Tabs are the handle; there are no sessions.** `navigate` without `tab` (or `tabs new`) opens a background agent
  tab and returns its id; every other page and capture tool requires `tab`. Options are fixed when a tab opens:
  `group` (the Chrome tab group's title and a handle for bulk close), `allowedOrigins`, `readOnly`, `keepVisible`,
  `browser`; popups a page opens become agent tabs with the opener's options. A tab is either opened by geist (an
  agent tab) or lent by the user (toolbar button); agents can't touch any other tab. Everything tools keep (refs,
  captures, emulation, execute `state`, busy flags, handoffs, focus) is per tab. No caller identity is needed, so
  every client behaves the same and the MCP proxy is a dumb pipe; calls are still tagged with the client pid so a
  dead client's calls and handoffs stop. Agent tabs (ids, options, group) persist in `<data>/relays/<port>/tabs.json`
  and are reattached after a relay restart.
- **Talk CDP directly** through the extension's chrome.debugger relay. Inject Playwright's in-page script
  (`injectedScriptSource`, Apache-2.0, from `cli/node_modules/patchright-core`) into an isolated world for selectors,
  `getByRole`-style lookups and `ariaSnapshot`, so snapshot quality matches today.
- **Stealth like Patchright:** never call `Runtime.enable` or `Console.enable` by default; run geist code in
  `Page.createIsolatedWorld` worlds; leave no globals, bindings or `sourceURL` markers in the page.
- **The MCP server is a thin proxy.** `geist mcp` is a stdio MCP server that forwards `initialize` (instructions),
  `tools/list` and `tools/call` to the relay over local HTTP (`GET /instructions`, `GET /tools`, `POST /tools/call`
  with `geist_core::ToolCallRequest`). No update supervisor process: the proxy reconnects to whatever relay is
  running.
- **Goals:** small binary (single-digit MB), low memory (a few MB per MCP proxy, tens of MB for the relay).
- `geist install` configures the agents the TypeScript installer did (OpenCode by default, plus Claude Code, Codex,
  Cursor and the rest in `agents.rs`, chosen with a picker or `--agent`), since non-OpenCode clients get `execute`. It
  keeps one geist per computer: the install script's binary and npx/bunx copies live in `~/.local/bin` and update
  themselves; global package installs are left to their package manager and agents run its `geist` shim.

## Layout (`rust/`, cargo workspace)

| Crate | Owns |
|---|---|
| `geist-core` | Shared contracts: `Cdp`, `Browser`, `Tool`, `ToolContext`, `ToolOutput`, wire types. Change only with care; other crates depend on it. |
| `geist-relay` | Relay server: extension WebSocket protocol and handshake, pairing and browser tokens, CDP routing per tab (incl. child targets), agent and lent tabs and their registry, tab groups and idle cleanup, handoff, settings sync, the HTTP API (`/version`, `/tools`, `/instructions`, `/tools/call`) and which tools and instructions each client gets, data paths (XDG), relay logging. Implements `Browser`, `Cdp`. Tools: tabs, handoff, demonstrate, status, settings. |
| `geist-page` | Page interaction over CDP: isolated worlds, frames, injected script, refs, snapshots, actionability, human-like input, stealth. Tools: navigate, snapshot, click, fill, type, press, select, hover, drag, scroll, eval, wait_for, dialog, upload, emulate, webmcp. |
| `geist-capture` | Screenshots (labels, ref, full page, diff), network capture (start/status/stop/cancel, redacted exchanges), page console capture, screen recording (MJPEG → Matroska). |
| `geist-script` | The `execute` tool for non-OpenCode clients: QuickJS on its own thread per run, `geist.<tool>()` bindings, a Playwright-style `page`/`locator` shim bound to the `tab` passed in (or opened by its first `goto`), TS-compatible helpers (`snapshot`, `ref`, `handoff`, `files`, `state` kept per tab, ...), CPU/memory/time limits. Every result names the tab to continue in. |
| `geist` | The binary: CLI commands (`serve`, `mcp`, `execute`, `install`, `uninstall`, `pair`, `set hostname`, `update`, `status`, `extension`, and `geist <tool> --arg ...` for any tool, `--tab <id>` to name the tab), the MCP stdio proxy (forwards the client name; the relay decides its tools), starting the relay on demand, agent setup (`install.rs`, `agents.rs`, `picker.rs`), remote relays (`remote.rs`), self-update (from the release service, or with the package manager of a global install). |

Each crate exposes `pub fn tools() -> Vec<Arc<dyn geist_core::Tool>>`. The binary concatenates them and passes the
registry to the relay.

## Reference

The TypeScript implementation is the spec: `cli/src/**` (relay, cdp, snapshot, execute helpers, network capture,
recording, setup, update) and `src/background/**` + `src/agent-relay/**` (the extension side of the protocol).
