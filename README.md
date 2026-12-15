<p align="center">
  <img src="assets/brand/png/tabloom-banner-1280.png" alt="tabloom" width="100%">
</p>

<p align="center">
  <img alt="version" src="https://img.shields.io/badge/version-0.1.0-6D95FF?style=flat-square">
  <img alt="rust" src="https://img.shields.io/badge/rust-1.85%2B-0D0D0F?style=flat-square&logo=rust&logoColor=E0A53F">
  <img alt="MCP" src="https://img.shields.io/badge/MCP-stdio-141416?style=flat-square&labelColor=141416&color=E0A53F">
  <img alt="license" src="https://img.shields.io/badge/license-AGPL--3.0-19191B?style=flat-square">
</p>

Tabloom lends your real browser — the Brave, Chrome, Edge or Chromium window where your sessions
are already signed in — to any AI agent, over **MCP**. Two pieces and nothing else: an
**extension** in `extension/` and a **Rust relay** that speaks CDP to it and keeps track of agent
tabs.

It is not a headless browser. It is not Playwright driving a cloned profile. Your profile, your
cookies, your logins, your 2FA already solved.

```
  agent (claude code, codex, opencode, hermes, omp, herdr…)
     │  stdio MCP
     ▼
  tabloom mcp ───────────────────► tabloom serve   (Rust relay)
                                     │  WebSocket
                                     ▼
                               tabloom extension  (Brave / Chrome / Edge / Chromium)
                                     │  chrome.debugger
                                     ▼
                               your tabs, your sessions
```

## Install

Requirements: Rust 1.85+ ([rustup](https://rustup.rs)) and a Chrome-family browser (Brave,
Chrome, Edge or Chromium).

```bash
git clone https://github.com/0xVirlx/tabloom && cd tabloom
./install.sh          # builds, installs the binary, starts the relay, wires the agent
```

Then load the extension: `brave://extensions` → developer mode → **Load unpacked** → the
`extension/` folder. There is no code to paste: `install.sh` registered the Tabloom native
messaging host (`io.github.0xvirlx.tabloom`) in every browser it found, the extension asks the
host for its token and the relay accepts it without a restart. `tabloom pair` is still there as
plan B (another machine, or a browser with no host).

Now tell your agent: **"set up tabloom and check that it works"**. Details and common problems
in [docs/install.md](docs/install.md).

Checking without an agent:

```bash
tabloom status                                   # relay, connected browser, tabs
tabloom navigate https://example.com             # returns a tab id
tabloom snapshot <id>                            # the page, with refs to click
tabloom screenshot <id> --path /tmp/x/shot.png   # real pixels
```

## Maintaining it

The relay runs as a **user service** (`tabloom-relay.service`): it comes up with the session and
never has to be started by hand. After a `git pull`, `./install.sh` rebuilds and replaces the
binary without touching the inode of the running relay. The extension reloads itself from the
relay — it is an internal API, a **POST with a token**, not a URL you open in the browser:

```bash
curl -X POST -H "Authorization: Bearer $(cat ~/.local/share/tabloom/relay-token)" \
     http://127.0.0.1:19988/extension/reload
```

```bash
tabloom pair            # fresh pairing code (expires after 10 minutes)
tabloom pair --list     # which browsers are paired
tabloom uninstall       # tear it all down: agents, relay, files
```

## What makes it different

- **Your real browser profile, 2FA included.** Cookies, signed-in session, installed extensions,
  second factors already handled. No proxy login, no re-auth dance.
- **Tabs, not sessions.** `navigate` opens an agent tab and returns its id; everything happens
  there. Tabs the agent did not open do not exist for it. They survive a relay restart
  (`tabs.json`).
- **Workspace stays in the background.** Agent tabs are driven over CDP without stealing focus,
  so a run keeps going while you use the machine. `recording` can kickstart a screencast on a
  background tab to watch what happens off-screen.
- **Session isolation and MCP context hygiene.** Each agent client gets its own session, tab
  ownership and surface; tool output is bounded and paged (`snapshot` deltas, `read_all` offsets,
  per-tab screenshot artifacts) so one long run does not blow up the context window.
- **Zero-friction Native Messaging auto-pair.** Install once, load unpacked, done: the extension
  asks the native host for a token and pairs itself. Pairing codes remain only for machines
  without a host.
- **Multi-profile agents.** Claude Code, Codex, OpenCode, Hermes and friends each register their
  own MCP entry with `tabloom install --agent <name>` and run side by side against one relay.
- **Linux, Windows and WSL2.** Native on Linux and Windows; inside WSL2 the Windows browser
  reaches the relay in the distro over `localhostForwarding`, with the native host written into
  the adjacent Windows registry.
- **Brave, Chrome, Edge and Chromium.** One MV3 extension with a fixed key, so a reload or a
  different machine keeps the same origin.
- **A network you can lie to.** `route` intercepts requests through CDP `Fetch`: answer with a
  stub, block or fail them, and count what the interception really saw. An SPA gets tested
  against a mocked API without touching the server.
- **Site state.** `state` reads and writes cookies (HttpOnly included), localStorage and
  sessionStorage, scoped to the tab's site.
- **Human in the loop, first class.** `handoff` asks for the things only a person can do and
  waits for a real click on **Continue** (the button lives in the extension side panel).
  `demonstrate` records what you do so the agent can replay it.
- **You always know who is driving the tab.** Agent tabs sit in a `tabloom` tab group, carry an
  amber corner mark (blue when they need you) and their own cursor with a reticle over the
  target element. The side panel keeps your current page separate from the agent's target.
- **Code mode.** Clients without code mode get `execute`, `status` and `tabs`; inside `execute`
  runs embedded JS (QuickJS, with CPU, memory and time limits), plus a Playwright-style
  `page`/`locator` shim.
- **Discreet with the page.** Never `Runtime.enable` or `Console.enable` by default; code runs in
  isolated worlds and leaves no globals behind.

## Tools

```bash
tabloom tools        # full catalog, with descriptions and schemas
```

| Lifecycle | Navigation and input | Reading | Network and state | Capture | Code |
|---|---|---|---|---|---|
| `status` `tabs` `handoff` `demonstrate` `settings` | `navigate` `click` `fill` `type` `press` `select` `hover` `drag` `scroll` `upload` `dialog` `wait_for` `emulate` | `snapshot` `read_page` `read_all` `find` `text` `html` `pdf` | `route` `state` `request` `network` | `screenshot` `screenshot_diff` `console` `recording` | `execute` |

Origin and state of each one in [docs/tools.md](docs/tools.md). The phased plan is in
[ROADMAP.md](ROADMAP.md).

## Status

`0.1.0`, working end to end in Brave: Rust relay as a user service, in-repo MV3 extension, a
clean reinstall cycle (uninstall → install → pair → extension reload with no zombie sockets) and
real browsing on signed-in sites, with scrolling and multiple profiles. `route` and `state` are
tested against real requests. What is missing is listed in the roadmap, not hidden here.

## Security

- The agent only acts on tabs it opened or that you lend it; it never adopts neighbours by group,
  title or opener.
- Per-host permissions (`ask` mode by default); `tabloom allow <host>` when you trust one.
- Credentials redacted in network capture; cookies and storage limited to the tab's hosts;
  `Network.deleteCookies`, `Browser.close` and friends are blocked in the relay instead of being
  trusted to the agent.
- The socket binds to `127.0.0.1` and only allowlisted extension origins may open it.
- `execute` code is isolated in QuickJS with no Node and no network.

## Brand

Mark, palette, typefaces and assets (SVG + PNG + `.ico`) in
[assets/brand](assets/brand/README.md). A window, its tab strip and the agent inside: square
corners and a single accent.

## Credits and upstream origins

Tabloom is AGPL-3.0-or-later and stands on two projects that did the hard part. Full attributions
in [THIRD-PARTY.md](THIRD-PARTY.md).

- **[anomalyco/browse](https://github.com/anomalyco/browse)** (MIT) — the Rust workspace
  foundation: relay, page automation, capture, QuickJS code mode, handoff and recording.
  Vendored, renamed to `tabloom-*` and rebranded; the copyright notice is preserved in
  [`LICENSES/anomalyco-browse-MIT.txt`](LICENSES/anomalyco-browse-MIT.txt).
- **Sitegeist** (AGPL-3.0) — the tool catalog model and the MV3 extension bridge architecture:
  network mocking, own HTTP session with cookies, site state, refs-based reading, PDF, and the
  v2 extension protocol.
- **Playwright** `injectedScriptSource` (Apache-2.0) — the injected script behind selectors,
  `getByRole` and `ariaSnapshot`.

The combined work stays under AGPL-3.0-or-later; see [LICENSE](LICENSE).
