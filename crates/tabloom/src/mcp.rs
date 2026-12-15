//! `tabloom mcp`: a stdio MCP server (newline-delimited JSON-RPC 2.0) that forwards to the relay and nothing more. It
//! speaks both protocol eras: a pre-2026 client opens with `initialize` (the newest revision it offers), and a
//! 2026-07-28 client skips the handshake, probes with `server/discover` and then sends the per-request `_meta` envelope
//! on every call. It passes the client's `clientInfo.name` along (tabloom_core::CLIENT_HEADER), and the relay decides
//! the tools and instructions that client gets.
//!
//! A pooled server can serve several agent sessions of a client at once. Tabs are addressed by the ids the relay hands
//! out, so a call works with any tab id or group label it was given. This process is one session (tabloom_core::
//! SESSION_HEADER, or TABLOOM_SESSION): the relay lists a session only its own tabs, so another one's leftovers never
//! crowd its context.

use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use tabloom_core::{ToolCallRequest, ToolOutput};
use serde_json::{Value, json};

use crate::{VERSION, relay};

/// The revision that needs no `initialize`: requests carry their own `_meta` envelope, and every result says
/// `resultType`. A client probes it with `server/discover`; failing that it falls back to `initialize`.
const MODERN: &str = "2026-07-28";
/// What an `initialize` may negotiate (the newest first). A 2026-07-28 client never initializes.
const PROTOCOLS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
/// The per-request `_meta` keys of protocol revision 2026-07-28.
const META_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const META_CLIENT: &str = "io.modelcontextprotocol/clientInfo";
const META_SERVER: &str = "io.modelcontextprotocol/serverInfo";

#[derive(Default)]
struct Running {
    count: Mutex<usize>,
    idle: Condvar,
    /// Tool calls in flight, by their JSON-RPC id (as JSON text).
    calls: Mutex<HashMap<String, Pending>>,
}

struct Pending {
    /// The key the relay knows the call by (tabloom_core::CALL_HEADER).
    key: String,
    /// The client sent `notifications/cancelled` for it, so it gets no answer.
    cancelled: bool,
}

pub fn run() -> anyhow::Result<()> {
    let out = Arc::new(Mutex::new(std::io::stdout()));
    let running = Arc::new(Running::default());
    // This server is one agent session: the tabs its calls open are only listed back to it, so a session never sees
    // another one's leftovers. TABLOOM_SESSION names it (and shares its tabs) for a client that restarts its servers.
    let session = std::env::var("TABLOOM_SESSION").ok().map(|id| id.trim().to_string()).filter(|id| tabloom_core::valid_session_id(id)).unwrap_or_else(|| {
        format!("{:016x}{:016x}", crate::session::random_u64(), crate::session::random_u64())
    });
    let mut client = String::new();
    let mut modern = false;
    let mut line = String::new();
    let mut stdin = std::io::stdin().lock();
    loop {
        line.clear();
        if stdin.read_line(&mut line)? == 0 {
            break;
        }
        let Ok(message) = serde_json::from_str::<Value>(line.trim()) else {
            if !line.trim().is_empty() {
                write(&out, &json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": "Parse error"}}));
            }
            continue;
        };
        let Some(id) = message.get("id").cloned() else {
            // Notifications need no answer; a cancelled call is stopped in the relay.
            if message.get("method").and_then(Value::as_str) == Some("notifications/cancelled")
                && let Some(request) = message.pointer("/params/requestId")
            {
                cancel(&running, request);
            }
            continue;
        };
        let method = message.get("method").and_then(Value::as_str).unwrap_or_default();
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        // A 2026-07-28 request carries its identity with it: the client's name and the revision it speaks. Learning
        // them from any request keeps a pooled connection's tools right after `server/discover`.
        if let Some(meta) = params.get("_meta") {
            if let Some(name) = meta.get(META_CLIENT).and_then(|info| info.get("name")).and_then(Value::as_str) {
                client = name.to_string();
            }
            if meta.get(META_VERSION).and_then(Value::as_str) == Some(MODERN) || method == "server/discover" {
                modern = true;
            }
        }
        match method {
            "initialize" => {
                // The handshake is the older era's: whatever probe came before, this connection's results keep the
                // initialize shape from here on.
                modern = false;
                let asked = params.get("protocolVersion").and_then(Value::as_str).unwrap_or_default();
                let version = PROTOCOLS.iter().find(|v| **v == asked).unwrap_or(&PROTOCOLS[0]);
                client = params.pointer("/clientInfo/name").and_then(Value::as_str).unwrap_or_default().to_string();
                reply(&out, id, json!({
                    "protocolVersion": version,
                    "capabilities": {"tools": {"listChanged": false}},
                    "serverInfo": {"name": "tabloom", "version": VERSION},
                    "instructions": relay::instructions(&client),
                }));
            }
            // The 2026-07-28 probe: this is what tells a client the server speaks the modern era, and what it lists
            // as the tools, instructions and capabilities a pooled connection gets.
            "server/discover" => {
                modern = true;
                reply(&out, id, json!({
                    "resultType": "complete",
                    "supportedVersions": [MODERN, PROTOCOLS[0], PROTOCOLS[1], PROTOCOLS[2], PROTOCOLS[3]],
                    "capabilities": {"tools": {}},
                    "instructions": relay::instructions(&client),
                    "ttlMs": 0,
                    "cacheScope": "private",
                    "_meta": { META_SERVER: {"name": "tabloom", "version": VERSION} },
                }));
            }
            "ping" => reply(&out, id, if modern { json!({ "resultType": "complete" }) } else { json!({}) }),
            "tools/list" => {
                let tools = relay::specs(Some(&client));
                reply(&out, id, if modern { listed(json!({ "tools": tools })) } else { json!({ "tools": tools }) });
            }
            "tools/call" => {
                let (out, running, client, session) = (out.clone(), running.clone(), client.clone(), session.clone());
                *running.count.lock().unwrap() += 1;
                let key = format!("{:016x}{:016x}", crate::session::random_u64(), crate::session::random_u64());
                running.calls.lock().unwrap().insert(id.to_string(), Pending { key: key.clone(), cancelled: false });
                std::thread::spawn(move || {
                    let result = call(&params, &client, &key, &session);
                    let cancelled = running.calls.lock().unwrap().remove(&id.to_string()).is_some_and(|p| p.cancelled);
                    // A cancelled request gets no response (MCP cancellation).
                    if !cancelled {
                        let mut value = serde_json::to_value(result).unwrap_or(Value::Null);
                        if modern && let Value::Object(object) = &mut value {
                            object.insert("resultType".into(), json!("complete"));
                        }
                        reply(&out, id, value);
                    }
                    let mut count = running.count.lock().unwrap();
                    *count -= 1;
                    running.idle.notify_all();
                });
            }
            "resources/list" => reply(&out, id, if modern { listed(json!({ "resources": [] })) } else { json!({ "resources": [] }) }),
            "prompts/list" => reply(&out, id, if modern { listed(json!({ "prompts": [] })) } else { json!({ "prompts": [] }) }),
            _ => write(&out, &json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": format!("Method not found: {method}")}})),
        }
    }
    // stdin closed: nobody reads the answers anymore, so give quick calls a moment and exit. The relay stops the calls
    // of a client process that is gone.
    let count = running.count.lock().unwrap();
    let _ = running.idle.wait_timeout_while(count, Duration::from_secs(2), |n| *n > 0);
    Ok(())
}

/// A 2026-07-28 list result: the era's `resultType` plus the cache hints its schema requires.
fn listed(mut value: Value) -> Value {
    if let Value::Object(object) = &mut value {
        object.insert("resultType".into(), json!("complete"));
        object.insert("ttlMs".into(), json!(0));
        object.insert("cacheScope".into(), json!("private"));
    }
    value
}

/// Stops the call the client cancelled, in the background: the relay ends it (and a handoff it waits on), and its
/// answer is dropped.
fn cancel(running: &Running, request: &Value) {
    let key = {
        let mut calls = running.calls.lock().unwrap();
        let Some(pending) = calls.get_mut(&request.to_string()) else { return };
        pending.cancelled = true;
        pending.key.clone()
    };
    std::thread::spawn(move || {
        let _ = relay::cancel(&key);
    });
}

fn call(params: &Value, client: &str, key: &str, session: &str) -> ToolOutput {
    let name = params.get("name").and_then(Value::as_str).unwrap_or_default().to_owned();
    let arguments = params.get("arguments").cloned().filter(Value::is_object).unwrap_or_else(|| json!({}));
    relay::call_keyed(&ToolCallRequest { name: name.clone(), arguments }, Some(client), Some(key), Some(session))
        .unwrap_or_else(|error| ToolOutput::error(format!("{name} failed: {error:#}")))
}

fn reply(out: &Mutex<std::io::Stdout>, id: Value, result: Value) {
    write(out, &json!({ "jsonrpc": "2.0", "id": id, "result": result }));
}

fn write(out: &Mutex<std::io::Stdout>, message: &Value) {
    let mut text = message.to_string();
    text.push('\n');
    let mut out = out.lock().unwrap();
    let _ = out.write_all(text.as_bytes()).and_then(|_| out.flush());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modern_lists_carry_the_era_fields() {
        let value = listed(json!({ "tools": [] }));
        assert_eq!(value["resultType"], "complete");
        assert_eq!(value["ttlMs"], 0);
        assert_eq!(value["cacheScope"], "private");
    }
}
