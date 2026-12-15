# Tool catalog

Status: **inherited** = already working in the Rust relay · **port** = comes from Sitegeist and is
pending · **absorb** = covered by another tool · **drop**.

## Lifecycle and tabs

| Tool | Origin | Status | Notes |
|---|---|---|---|
| `status` | browse | inherited | relay, connected browsers, pairing, tabs |
| `tabs` | browse | inherited | list, open, close; absorbs `new_tab`/`close_tab` |
| `handoff` | browse | inherited | login/2FA/captcha/payment plus **Continue** with a real click |
| `demonstrate` | browse | inherited | records a human flow and returns it as a recipe |
| `settings` | browse | inherited | window, grouping, `idleMinutes`, human input |
| `show_tab` | sitegeist | port | bring a tab to the foreground (explicit focus) |
| `select_tab` | sitegeist | absorb | `tabs` already lists, and `tab` names one |

## Navigation and input

| Tool | Origin | Status | Notes |
|---|---|---|---|
| `navigate` | browse | inherited | opens an agent tab when no `tab` is given |
| `click` `fill` `type` `press` `select` `hover` `drag` `scroll` | browse | inherited | trusted input plus optional human input |
| `wait_for` | browse | inherited | text, url (glob/regex), ref state, load event |
| `dialog` | browse | inherited | `alert`/`confirm`/`prompt` |
| `upload` | browse | inherited | sets files without opening the picker |
| `emulate` | browse | inherited | viewport, UA, color scheme, geolocation, offline |
| `browser_actions` | sitegeist | absorb | a batch of steps is already written in `execute` |

## Reading

| Tool | Origin | Status | Notes |
|---|---|---|---|
| `snapshot` | browse | inherited | compact outline plus refs per interactive element. Returns the **delta** by default (`auto`: only the lines added/removed since the previous snapshot of the same tab; a navigation brings the whole tree), capped at **8 KB**; `full: true` forces the complete outline with no cap |
| `eval` | browse | inherited | JS in the page, JSON result; absorbs `browser_js` |
| `webmcp` | browse | inherited | tools the page itself offers (WebMCP) |
| `read_page` | sitegeist | **inherited (Rust)** | visible reading with structure (headings, lists, tables, forms) and refs; cut by `maxChars` |
| `read_all` | sitegeist | **inherited (Rust)** | whole document with `offset`/`nextOffset` paging |
| `find` | sitegeist | **inherited (Rust)** | searches text or /regex/ in the last snapshot, with context and valid refs |
| `text` / `html` | sitegeist | **inherited (Rust)** | plain text and outerHTML of the page or of a `selector` |
| `pdf` | sitegeist | **inherited (Rust)** | no pdf.js: fetches the bytes over CDP and parses with `pdf-extract`, page by page |

## Capture

| Tool | Origin | Status | Notes |
|---|---|---|---|
| `screenshot` | browse | inherited | viewport, full page, element or clip. By default it stores a **temporary per-tab artifact** and returns only its handle (`tab`, `artifact`, `path`, size, format): the next capture of that tab replaces it and it disappears on navigation or close; `inline: true` attaches the image (JPEG of ≤1280 px per side unless `fullRes`) and `path` stores it wherever you say |
| `screenshot_diff` | browse | inherited | compares against a PNG baseline |
| `network` | browse | inherited | traffic capture with redacted credentials |
| `console` | browse | inherited | messages and uncaught errors (opt-in) |
| `recording` | browse | inherited | video over CDP screencast (MJPEG → Matroska) |
| `downloads` | sitegeist | **dropped for now** | Chrome rejects `Browser/Page.setDownloadBehavior` over `chrome.debugger`; it needs the own extension to speak downloads |

## Network and state (what only Sitegeist had)

| Tool | Origin | Status | Notes |
|---|---|---|---|
| `route` | sitegeist | **inherited (Rust)** | mock, block and `fail` with CDP `Fetch` plus counters (`paused`/`stubbed`/`blocked`/`passed`/`errors`); tested against a real fetch |
| `request` | sitegeist | **inherited (Rust)** | own HTTP with the profile cookies when `tab` is passed; crosses CSP/CORS; tested against a real echo |
| `state` | sitegeist | **inherited (Rust)** | cookies (HttpOnly included), localStorage and sessionStorage; site-scoped writes, `remove` through `setCookie` with an epoch expiry because the relay blocks `Network.deleteCookies` |

## Code mode

| Tool | Origin | Status | Notes |
|---|---|---|---|
| `execute` | browse | inherited | QuickJS with `page`/`locator`, `tabloom.*`, CPU/memory/time limits |

`execute` is the default lane for every client that is not OpenCode: the relay picks the surface
from `clientInfo.name` (`TABLOOM_TOOLS=plain|execute|all` forces the choice).
