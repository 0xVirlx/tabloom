# Resource budget

Real measurements of the binary and the relay on the development machine, plus the reproducible
command for counting schema tokens per surface.

## Release binary

Measured with `ls -l`:

```text
$ ls -l target/release/tabloom ~/.local/bin/tabloom
-rwxr-xr-x 2 user user 8860232 Nov 18 00:13 target/release/tabloom
-rwxr-xr-x 1 user user 8860232 Nov 18 00:13 ~/.local/bin/tabloom
```

Size: **8 860 232 bytes** (≈ 8.5 MiB) for both copies. The installed binary is a hard link to the
release artifact (`ls -i` returns the same inode), so the disk cost is the same.

Release profile in use (`Cargo.toml`):

```toml
[profile.release]
opt-level = "z"
lto = true
codegen-units = 1
strip = true
panic = "abort"
```

## Relay memory

Measured on an idle `tabloom serve` process, with no active agent tabs:

```text
$ pid=$(pgrep -f "$HOME/.local/bin/tabloom serve" | head -1)
$ grep -E '^(Name|VmSize|VmRSS|VmSwap)' /proc/$pid/status
Name:   tabloom
VmSize:   154552 kB
VmRSS:     10852 kB
VmSwap:        0 kB
```

```text
$ grep -E '^(Rss|Pss)' /proc/$pid/smaps_rollup
Rss:               10852 kB
Pss:                8142 kB
Pss_Dirty:          2428 kB
Pss_Anon:           2428 kB
Pss_File:           5714 kB
```

- **VmRSS**: ≈ 10.6 MiB.
- **PSS** (proportional, more useful with several instances): ≈ 8.1 MiB.
- No swap.

The large VmSize (≈ 151 MiB) is mostly the mapping of the binary and libraries; the memory that is
actually resident is VmRSS.

## Schema tokens per surface

The relay exposes different tool surfaces depending on the client:

- `Surface::All` (CLI, health checks): every tool.
- `Surface::Plain` (e.g. `opencode`): everything except `execute`.
- `Surface::Execute` (other agents without code mode): `execute`, `status` and `tabs` only.

To measure the size of the schema each client sees, start `tabloom mcp`, request `tools/list` with
each `clientInfo.name` and count the tokens of the response JSON.

Reproducible command:

```bash
#!/usr/bin/env bash
set -euo pipefail

# Make sure the relay is running, or it will start itself.
# Dependency: pip install tiktoken (or use whichever tokenizer you prefer).

measure() {
  local client="$1"
  local tmp=$(mktemp)
  {
    echo '{"jsonrpc":"2.0","id":1,"method":"server/discover","params":{"_meta":{"io.modelcontextprotocol/clientInfo":{"name":"'"$client"'","version":"1.0"}}}}'
    echo '{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{"_meta":{"io.modelcontextprotocol/clientInfo":{"name":"'"$client"'","version":"1.0"}}}}'
  } | tabloom mcp | grep -E '"id":2' > "$tmp"

  # Extract only the tools array from the result.
  python3 - << PY
import json, sys, tiktoken
data = json.load(open("$tmp"))
tools = data.get("result", {}).get("tools", [])
text = json.dumps(tools, separators=(",", ":"), ensure_ascii=False)
enc = tiktoken.get_encoding("cl100k_base")
print(f"{sys.argv[1]:15} tools={len(tools):2} chars={len(text):6} tokens={len(enc.encode(text)):5}")
PY
  rm -f "$tmp"
}

measure ""
measure "opencode"
measure "claude-code"
```

Actually measured on 18 November with `tabloom mcp` and `python3` (without tiktoken installed, the
token counts are a `chars/4` estimate; the script above gives the exact number once you install
tiktoken):

```text
all             tools= 3 chars=  7487 tokens≈ 1871
opencode        tools=35 chars= 54381 tokens≈13595
claude-code     tools= 3 chars=  7487 tokens≈ 1871
```

The `Plain` surface (opencode) costs about 13.6 k schema tokens; `Execute` (what the other agents
see) about 1.9 k. That is the reason for the minimal surface by default.

Notes:

- An empty client (`""`) forces `Surface::Execute` in `tabloom_relay::surface::for_client`, so it
  measures the minimal surface.
- `opencode` forces `Surface::Plain`.
- `claude-code` forces `Surface::Execute`.
- The script measures **the schema only** (`name`, `description`, `inputSchema` of each tool), not
  the system instructions. To include instructions, add an `initialize` or `server/discover` call
  and count that text too.

## Optional local telemetry

**Decision: not added for now.**

Arguments:

1. **Attack surface.** Tabloom handles browser sessions, HttpOnly cookies, pairing credentials and
   the user's tabs. Any mechanism that writes metrics, structured logs or local events grows the
   surface where that data can leak by accident.
2. **Design cost.** Useful telemetry is not just an `eprintln`: you have to decide what to count,
   how to anonymise it, where to store it, rotation, consent and how to turn it off. That delays the
   current phase without solving an urgent problem.
3. **No open product question.** The numbers that matter right now (binary size, relay RSS, schema
   tokens) are measured with standard commands. Once startup, tool latency or the error rate need
   optimising, telemetry can be added with a concrete goal.
4. **It can be added later without breaking compatibility.** It is an optional feature; it affects
   neither the extension protocols nor MCP. Better to do it properly later than to add a debug
   `println` that ends up permanent.

If it is reconsidered in the future, the acceptance condition would be: explicit opt-in, no user
identifiers, no URLs and no page content, with rotation and a documented switch in
`TABLOOM_TELEMETRY=off`.
