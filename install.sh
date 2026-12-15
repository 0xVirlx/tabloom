#!/usr/bin/env bash
# Installs tabloom on this machine: builds it, puts the binary on PATH, wires up the agent,
# and ends by telling you exactly what to do with the extension. Idempotent: safe to re-run.
set -euo pipefail

BLUE=$'\033[38;5;105m'; AMBER=$'\033[38;5;179m'; DIM=$'\033[38;5;245m'; OFF=$'\033[0m'
say() { printf '%s%s%s\n' "$DIM" "$*" "$OFF"; }
step() { printf '\n%s▌ %s%s\n' "$BLUE" "$*" "$OFF"; }

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PREFIX="${TABLOOM_PREFIX:-$HOME/.local/bin}"
AGENT="${TABLOOM_AGENT:-}"

step "checking the environment"
command -v cargo >/dev/null || { echo "cargo is missing: install Rust (https://rustup.rs) and try again"; exit 1; }
command -v python3 >/dev/null || say "note: no python3; brand assets will not be regenerated (not needed to install)"
say "rust: $(cargo --version)"

step "building the relay (a couple of minutes the first time)"
cd "$ROOT"
cargo build --release --workspace

step "installing the binary into $PREFIX"
mkdir -p "$PREFIX"
STAGED="$PREFIX/.tabloom.new.$$"
install -Dm755 "$ROOT/target/release/tabloom" "$STAGED"
# Swap in the new binary without touching the inode of a relay that may be running.
mv -f "$STAGED" "$PREFIX/tabloom"
"$PREFIX/tabloom" --version 2>/dev/null || true
case ":$PATH:" in
  *":$PREFIX:"*) ;;
  *) say "note: $PREFIX is not on PATH. Add it to your shell: export PATH=\"$PREFIX:\$PATH\"" ;;
esac

if [ -z "$AGENT" ]; then
  if [ -t 0 ]; then
    read -r -p "$(printf '%s' "$DIM")which agent should I wire the MCP into? [hermes/claude/codex/opencode, enter = none]: $OFF" AGENT || true
  fi
fi
step "wiring the connection without any codes"
# The native messaging host is what makes loading the extension enough: the extension asks it for
# a token for its profile, and the relay that is already running accepts it on the next connection,
# with no restart.
if "$PREFIX/tabloom" install --native-host; then :; else
  say "note: could not register the native host; the 'tabloom pair' code is always available"
fi

if [ -n "$AGENT" ]; then
  step "wiring the MCP into $AGENT"
  if "$PREFIX/tabloom" install --agent "$AGENT" --no-open --no-wait 2>/dev/null; then
    say "done: MCP entry written for $AGENT"
  else
    say "note: 'tabloom install --agent $AGENT' failed; do it by hand: tabloom install --agent $AGENT"
  fi
fi

# Relay as a user service: without it the relay only lives while an agent is using it and the
# extension sits on ERR_CONNECTION_REFUSED until somebody starts one. This runs after wiring the
# agent, and stops any relay that was already running: the one left listening on the port is
# systemd's, never one detached from an earlier install.
UNIT_DIR="$HOME/.config/systemd/user"
if [ "${TABLOOM_NO_SERVICE:-0}" = "1" ]; then
  say "TABLOOM_NO_SERVICE=1: leaving the relay user service alone"
elif command -v systemctl >/dev/null 2>&1 && systemctl --user show-environment >/dev/null 2>&1; then
  mkdir -p "$UNIT_DIR"
  cat > "$UNIT_DIR/tabloom-relay.service" <<EOF
[Unit]
Description=tabloom relay — CDP bridge for the local browser extension
After=network.target
StartLimitIntervalSec=0

[Service]
Type=simple
ExecStart=$PREFIX/tabloom serve
Restart=always
RestartSec=2

[Install]
WantedBy=default.target
EOF
  systemctl --user daemon-reload
  systemctl --user enable tabloom-relay.service >/dev/null 2>&1 || true
  # A relay detached from an earlier install still holds the port: make it let go before systemd
  # starts its own, or the new one dies with "address already in use" and loops.
  "$PREFIX/tabloom" stop 2>/dev/null || true
  if systemctl --user restart tabloom-relay.service; then
    say "tabloom-relay.service is active: it starts with your session and runs the new binary"
  else
    say "note: could not start tabloom-relay.service; check 'systemctl --user status tabloom-relay'"
  fi
else
  say "note: no systemd --user here; the relay will start when an agent uses it"
fi

EXT="$ROOT/extension"
step "loading the extension"
cat <<EOF
  1. Open  brave://extensions  (or chrome://extensions, or edge://extensions)
  2. Turn on developer mode (top right)
  3. "Load unpacked" and pick:

       $EXT

  4. That is all: the extension asks tabloom's native host for its token
     (~/.local/share/tabloom/tabloom-native-host) and pairs itself with the relay.
     If you already had it loaded, reload it (↻) so it sees the host.
EOF

step "verifying"
sleep 1
if "$PREFIX/tabloom" status --json 2>/dev/null | grep -q '"connected": true'; then
  say "connected: $( "$PREFIX/tabloom" status 2>/dev/null | grep -i 'browser' | head -1 )"
else
  printf '%s' "$AMBER"
  cat <<'EOF'
  No browser is connected yet. That is expected if you just loaded the extension: reload it
  (↻) and it pairs itself. If you did that and it still looks like this:

    tabloom status                    # is the relay listening? does the extension show up?
    tabloom install --native-host     # rewrite the native host in every browser
    tabloom pair                      # plan B: a code to paste into Options (expires in 10 minutes)
    tail ~/.local/state/tabloom/logs/relay.log

EOF
  printf '%s' "$OFF"
fi

step "done"
cat <<EOF
  Tell your agent: "configure tabloom and check that it works".
  A quick try from the terminal:

    $PREFIX/tabloom navigate https://example.com
    $PREFIX/tabloom snapshot <the tab it returns>
EOF
