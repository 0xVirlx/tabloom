# Installing tabloom

Three steps, and there is no fourth:

```bash
git clone https://github.com/0xVirlx/tabloom
cd tabloom
./install.sh
```

`install.sh` builds the workspace, drops the binary in `~/.local/bin/tabloom`, writes the MCP entry
for the agent you name, and finishes by telling you what to do with the extension.

## 1. Requirements

| What | Version | Note |
|---|---|---|
| Rust | 1.85+ (edition 2024) | `cargo build --release` |
| Browser | Chromium-based: Brave, Chrome, Edge, Chromium | 125+, for `chrome.debugger` with sessions |
| System | Linux, macOS, Windows 10/11, or WSL2 with the browser on Windows | see "Windows" and "WSL2" |

No Node, no npm, no extension store: the extension lives in `extension/` and is loaded unpacked.

## 2. Load the extension

1. `brave://extensions` (or `chrome://extensions`).
2. Turn on **developer mode**.
3. **Load unpacked** → pick the `extension/` folder from the repo.
4. The options page opens. Paste the code from:

   ```bash
   tabloom pair
   ```

5. As soon as it connects, `tabloom status` shows the browser and its tabs.

The extension ID is always **`iepdcpfaobncjfglaahoanjdbgkibpbb`**: `manifest.json` carries a `key`
field with the project's public key, so loading it from another path or another machine yields the
same origin. The relay accepts that origin only (plus the upstream extension origin, kept for
backwards compatibility).

## 3. Connect the agent

```bash
tabloom install --agent hermes      # or: claude, codex, opencode… `tabloom install --list` to see
```

It writes the `mcp_servers.tabloom` entry into the agent's configuration. Then, in the agent:

> set up tabloom and check that it works

And the manual check, without an agent:

```bash
tabloom status                                  # relay, browsers, tabs
tabloom navigate https://example.com            # returns a tab id
tabloom snapshot <id>                           # page tree with refs
tabloom screenshot <id> --path /tmp/x/shot.png  # the path must be under a file root
```

## Windows (native)

Requirements: Rust 1.85+ ([rustup](https://rustup.rs)), Windows 10/11, and Brave, Chrome, Chromium
or Edge 125+.

```powershell
git clone https://github.com/0xVirlx/tabloom
cd tabloom
.\install.ps1 -Agent claude        # without -Agent it asks; -SkipBuild reuses target\release
```

If PowerShell refuses to run the script (`… cannot be loaded because running scripts is
disabled`):

```powershell
powershell -ExecutionPolicy Bypass -File .\install.ps1 -Agent claude
```

`install.ps1` builds the workspace, leaves the binary in `%LOCALAPPDATA%\tabloom\tabloom.exe`, adds
that folder to the user PATH and registers the native messaging host: it writes
`%LOCALAPPDATA%\tabloom\tabloom-native-host.cmd` and
`%LOCALAPPDATA%\tabloom\io.github.0xvirlx.tabloom.json`, and points to that manifest from all four
`HKCU` keys:

| Browser | Registry key |
|---|---|
| Chrome | `HKCU\Software\Google\Chrome\NativeMessagingHosts\io.github.0xvirlx.tabloom` |
| Brave | `HKCU\Software\BraveSoftware\Brave-Browser\NativeMessagingHosts\io.github.0xvirlx.tabloom` |
| Chromium | `HKCU\Software\Chromium\NativeMessagingHosts\io.github.0xvirlx.tabloom` |
| Edge | `HKCU\Software\Microsoft\Edge\NativeMessagingHosts\io.github.0xvirlx.tabloom` |

Loading the extension unpacked is enough: `brave://extensions` → developer mode → "Load unpacked"
→ the repo's `extension\` folder. The extension asks the native host for the token and pairs
itself, with no code. If it was already loaded, reload it (↻).

The relay starts when an agent uses it (`tabloom serve` in the foreground to watch it). The files
are the same as on Linux, under `%USERPROFILE%`: `%USERPROFILE%\.local\share\tabloom` (tokens),
`%USERPROFILE%\.local\state\tabloom\logs\relay.log` (log), and temporary captures in
`%LOCALAPPDATA%\tabloom\artifacts`.

Uninstall: `tabloom uninstall` (removes the MCP entries and the four registry keys), then delete
`%LOCALAPPDATA%\tabloom` and `%USERPROFILE%\.local\{share,state,cache}\tabloom`.

## WSL2 with the browser on Windows

WSL2 forwards Windows' `127.0.0.1` into the distribution (`localhostForwarding`), so the Windows
browser reaches the relay running inside WSL with nothing to configure. Two ways; the first needs
no pairing code and no token copying.

### A. Everything inside WSL2 (recommended)

```bash
cd tabloom && ./install.sh
```

`tabloom install --native-host` detects WSL (`WSL_DISTRO_NAME`, or `microsoft`/`wsl` in the kernel).
Because `cmd.exe`, `reg.exe` and `wslpath` are on the PATH when interoperability is enabled, it
writes the registry of the **adjacent Windows** instead of a Linux manifest:

- `%LOCALAPPDATA%\tabloom\tabloom-native-host.cmd`

  ```bat
  @echo off
  wsl.exe -d <distro> -- "/home/your-user/.local/bin/tabloom" native-host %*
  ```

- `%LOCALAPPDATA%\tabloom\io.github.0xvirlx.tabloom.json`, with `"path"` pointing at that `.cmd`.
- the four `HKCU\Software\…\NativeMessagingHosts\io.github.0xvirlx.tabloom` keys above.

Loading the extension in the Windows Brave/Chrome/Edge pairs itself: the extension asks the native
host for the token, the `.cmd` enters `wsl.exe`, and Windows forwards
`ws://127.0.0.1:19988/extension` to the distribution. No codes.

`tabloom uninstall` inside WSL removes the four keys, the `.cmd` and the `.json`.

### B. The relay on Windows and the agent inside WSL2

```powershell
.\install.ps1 -Agent none
tabloom serve                        # the relay listens on Windows; the browser is Windows'
```

Inside WSL, the agent points at the Windows relay with `TABLOOM_RELAY_URL`:

- **Mirrored mode** (Windows 11 22H2+; `%USERPROFILE%\.wslconfig` with `[wsl2]` and
  `networkingMode=mirrored`): `export TABLOOM_RELAY_URL=http://127.0.0.1:19988`.
- **NAT (default)**: the relay has to listen on all interfaces and the firewall has to let the port
  through.

  ```powershell
  tabloom set hostname 0.0.0.0
  New-NetFirewallRule -DisplayName tabloom -Direction Inbound -LocalPort 19988 -Protocol TCP -Action Allow
  ```

  ```bash
  export TABLOOM_RELAY_URL=http://$(ip route show default | awk '{print $3}'):19988
  ```

Copy the Windows relay token into WSL's `~/.local/share/tabloom/relay-token`, or the agent gets a
401:

```powershell
Get-Content $env:USERPROFILE\.local\share\tabloom\relay-token
```

With `TABLOOM_RELAY_URL` set, tabloom does not start a local relay: either the one at that address
answers or it fails and says so (so nobody ends up with two relays and two tokens). A relay opened
to the network only accepts its own keys and private ranges, and still demands the token on every
call: do not expose it to the internet.

## Common problems

| Symptom | Cause and fix |
|---|---|
| `tabloom status` says "not paired" | The code expired (10 min) or was used. Run `tabloom pair` again and paste it in Options |
| The relay does not show up | `tabloom serve` in the foreground to see the error, or `tail ~/.local/state/tabloom/logs/relay.log` |
| "port in use" | The relay uses 19988; if it is busy it tries 19990–19997. The extension walks them by itself |
| The browser disconnects every so often | The MV3 service worker goes to sleep: the extension reconnects with backoff. If it persists, check `relay.log` |
| `ERR_CONNECTION_REFUSED` in the extension console | The relay was not listening when it retried. With the user service below, it comes up on its own within 2 s |
| "Tab N is gone (the user dismissed the browser's debugging bar)" | That Chrome bar kills the CDP session if you close it. Leave it alone |
| A `screenshot --path` fails | It only writes under the *file roots* (`/tmp` by default, in a private subdirectory). Extend them with `TABLOOM_FILE_ROOTS` |
| On Windows the browser does not pair | Run `tabloom install --native-host` again and reload the extension. Check that `%LOCALAPPDATA%\tabloom\io.github.0xvirlx.tabloom.json` exists and its `path` is the `.cmd` |
| On WSL2 the native host does not show up | Interoperability is off (`cmd.exe`/`reg.exe` do not answer): `tabloom install --native-host` cannot write the Windows registry. Enable it in `/etc/wsl.conf` (`[interop] enabled=true`) and repeat, or use plan B with `TABLOOM_RELAY_URL` |
| `Invalid Host header` from WSL | The relay listens on `127.0.0.1` only: `tabloom set hostname 0.0.0.0` on the Windows side |

## Relay as a user service (recommended)

Without a service the relay only lives while an agent is using it; when it dies, the extension logs
`WebSocket connection … ERR_CONNECTION_REFUSED` until it comes back. To avoid that:

```bash
mkdir -p ~/.config/systemd/user
cat > ~/.config/systemd/user/tabloom-relay.service <<'EOF'
[Unit]
Description=tabloom relay — CDP bridge for the local browser extension
After=network.target
StartLimitIntervalSec=0

[Service]
Type=simple
ExecStart=%h/.local/bin/tabloom serve
Restart=always
RestartSec=2

[Install]
WantedBy=default.target
EOF
systemctl --user daemon-reload
systemctl --user enable --now tabloom-relay.service
```

Verified: killing the process with `kill -9` brings up a new one within 2 s, `/version` answers 200
and the extension reconnects by itself. The console error no longer repeats; it can only appear
during that 2 s gap.

## Uninstall

```bash
tabloom stop                     # stops the relay
rm ~/.local/bin/tabloom          # the binary
# the extension: brave://extensions → remove
rm -rf ~/.config/tabloom ~/.local/share/tabloom ~/.local/state/tabloom ~/.cache/tabloom
```
