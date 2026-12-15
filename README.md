<p align="center">
  <img src="assets/brand/png/tabloom-banner-1280.png" alt="tabloom — your real browser, your sessions, for any agent" width="100%">
</p>

<p align="center">
  <img alt="version 0.1.0" src="https://img.shields.io/badge/version-0.1.0-5B86FF?style=flat-square&labelColor=141416">
  <img alt="rust 1.85+" src="https://img.shields.io/badge/rust-1.85%2B-2E2E34?style=flat-square&labelColor=141416">
  <img alt="MCP stdio" src="https://img.shields.io/badge/mcp-stdio-2E2E34?style=flat-square&labelColor=141416">
  <img alt="license AGPL-3.0" src="https://img.shields.io/badge/license-AGPL--3.0-2E2E34?style=flat-square&labelColor=141416">
</p>

Tabloom is an MCP server that drives the browser you already have open. Not a headless Chromium,
not a cloned or replayed profile: the Brave, Chrome, Edge or Chromium window where you are signed
in, with your cookies, your extensions and your 2FA already done.

Two pieces and nothing else. An MV3 extension in `extension/` that is the only holder of
`chrome.debugger`, and a Rust relay that speaks MCP on stdio to the agent and a loopback
WebSocket to the extension.

```
  agent (claude code, codex, opencode, hermes, omp, herdr…)
     │  stdio MCP
     ▼
  tabloom mcp ──► tabloom serve          Rust relay
                    │  WebSocket on 127.0.0.1
                    ▼
                  extension               Brave / Chrome / Edge / Chromium
                    │  chrome.debugger
                    ▼
                  your tabs, your profile
```

## Install

Rust 1.85+ ([rustup](https://rustup.rs)) and a Chrome-family browser.

```bash
git clone https://github.com/0xVirlx/tabloom && cd tabloom
./install.sh          # build, install the binary, start the relay, register the agent
```

Then load the extension: `brave://extensions` → developer mode → **Load unpacked** → the
`extension/` folder. There is no token to paste. `install.sh` registered the native messaging host
`io.github.0xvirlx.tabloom` in every browser it found, the extension asks that host for a token,
and the relay accepts it without a restart. `tabloom pair` still exists for a machine with no
native host, or a second browser.

Now tell your agent: **"set up tabloom and check that it works"**. Problems and their fixes are in
[docs/install.md](docs/install.md).

## Checking it by hand

```bash
tabloom status                                   # relay, connected browser, open tabs
tabloom navigate https://example.com             # returns a tab id
tabloom snapshot <id>                            # the page with refs to click
tabloom screenshot <id> --path /tmp/x/shot.png   # real pixels
tabloom tools                                    # full catalog with schemas
```

## Running it

The relay is a user service (`tabloom-relay.service`): it starts with the session and is not meant
to be launched by hand. `./install.sh` after a `git pull` rebuilds and replaces the binary without
touching the inode of the running relay. The extension reloads itself from the relay over an
internal API — a POST with a token, not a URL you open:

```bash
curl -X POST -H "Authorization: Bearer $(cat ~/.local/share/tabloom/relay-token)" \
     http://127.0.0.1:19988/extension/reload

tabloom pair            # new pairing code, valid for 10 minutes
tabloom pair --list     # which browsers are paired
tabloom uninstall       # agents, relay and files, removed
```

## How it behaves

**Your profile, not a copy.** Cookies, signed-in sessions, installed extensions and finished second
factors are whatever your browser already holds. Nothing is replayed into a fresh profile.

**Tabs, not sessions.** `navigate` opens an agent tab and returns its id; every later call names a
tab. Tabs the agent did not open are not addressable. Ids survive a relay restart (`tabs.json`).

**Work continues in the background.** Agent tabs are driven over CDP without taking focus, so a
run keeps going while you use the machine. `recording` can start a screencast on a background tab
when you want to see what happened off screen.

**Output stays bounded.** Each client gets its own MCP session, tab ownership and tool surface.
Results are paged — `snapshot` deltas, `read_all` offsets, one file per screenshot — so a long run
does not fill the context window.

**Interception you can count.** `route` fulfils, blocks or fails requests through CDP `Fetch` and
reports what it actually saw, so an SPA can be tested against a mocked API without touching the
server. `state` reads and writes cookies (HttpOnly included), localStorage and sessionStorage,
scoped to the tab's hosts.

**People, when only a person will do.** `handoff` asks for the thing and waits for a real click on
**Continue** in the extension's side panel. `demonstrate` records your actions so the agent can
replay them.

**Ownership you can see.** Agent tabs sit in a `tabloom` tab group, carry an amber corner mark
(blue when they need you) and show their own cursor over the target element. The side panel keeps
your page separate from the agent's target.

**Code mode.** `execute` runs JavaScript in QuickJS with CPU, memory and time limits, plus a
Playwright-shaped `page`/`locator` shim. Clients without code mode get the individual tools
instead.

**Platforms.** Native on Linux and Windows. In WSL2 the Windows browser reaches the relay inside
the distro over `localhostForwarding`, and the native host is written into the adjacent Windows
registry. One MV3 extension with a fixed manifest key covers Brave, Chrome, Edge and Chromium, so
its origin survives a reload or a change of machine.

**Several agents, one relay.** `tabloom install --agent <name>` writes a separate MCP entry per
client — Claude Code, Codex, OpenCode, Hermes and others — and they run side by side against the
same relay.

## Tools

| Lifecycle | Navigation and input | Reading | Network and state | Capture | Code |
|---|---|---|---|---|---|
| `status` `tabs` `handoff` `demonstrate` `settings` | `navigate` `click` `fill` `type` `press` `select` `hover` `drag` `scroll` `upload` `dialog` `wait_for` `emulate` | `snapshot` `read_page` `read_all` `find` `text` `html` `pdf` | `route` `state` `request` `network` | `screenshot` `screenshot_diff` `console` `recording` | `execute` |

Origin and status of each tool in [docs/tools.md](docs/tools.md). Phases in [ROADMAP.md](ROADMAP.md).

## Status, and what does not work yet

`0.1.0`, working end to end in Brave on Linux: relay as a user service, in-repo MV3 extension,
uninstall → install → pair → reload with no zombie sockets, and real browsing on signed-in sites
with scrolling and several profiles. `route` and `state` are tested against real requests.

Not verified or not there:

- A clean browser profile and a clean machine. Both are on the roadmap, not done.
- Several browsers or several accounts paired to one relay at the same time.
- `downloads`: Chrome rejects `setDownloadBehavior` over `chrome.debugger`, so it is blocked.
- Remote relay and auto-update: the code exists (`remote.rs`, `update.rs`) and is tested locally
  only.
- npm package and Web Store listing: unpublished. `install.sh` / `install.ps1` is the only
  supported path.

## Security

- The agent touches the tabs it opened or that you handed it. It never adopts a neighbouring tab by
  group, title or opener.
- Per-host permissions, `ask` mode by default. `tabloom allow <host>` when you trust one.
- Credentials are redacted in network capture; cookies and storage are scoped to the tab's hosts.
  `Network.deleteCookies`, `Browser.close` and their neighbours are refused by the relay rather
  than trusted to the agent.
- The socket binds to `127.0.0.1` and only allowlisted extension origins may open it.
- `execute` runs in QuickJS with no Node and no network.

## Brand

Mark, palette, type and every asset (SVG, PNG, `.ico`) live in
[assets/brand](assets/brand/README.md). A tab rail, the warp it carries, one cobalt weft crossing
it and an amber signal at the end; square corners, one structural accent, and nothing that needs a
gradient to read at 16 px.

## Credits and upstream origins

Tabloom is AGPL-3.0-or-later and stands on two projects that did the hard part. Full notices in
[THIRD-PARTY.md](THIRD-PARTY.md).

- **[anomalyco/browse](https://github.com/anomalyco/browse)** (MIT) — the Rust workspace under
  `crates/`: relay, page automation, capture, QuickJS code mode, handoff, recording. Vendored,
  renamed to `tabloom-*` and rebranded; the copyright notice is kept in
  [`LICENSES/anomalyco-browse-MIT.txt`](LICENSES/anomalyco-browse-MIT.txt).
- **Sitegeist** (AGPL-3.0) — the tool catalog, the MV3 extension and the v2 bridge protocol:
  network mocking, its own HTTP session with profile cookies, tab state, reading with refs, PDF.
- **Playwright** `injectedScriptSource` (Apache-2.0) — the injected script behind selectors,
  `getByRole` and `ariaSnapshot`.

The combined work is AGPL-3.0-or-later; see [LICENSE](LICENSE).
