//! Finding and calling the running relay from another process (the MCP proxy, the CLI): where it listens, its
//! token, a health check, and the tool API. A small HTTP/1.1 client over loopback, so callers need no HTTP stack.

use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use tabloom_core::{ToolCallRequest, ToolOutput, ToolSpec};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::paths::Paths;
use crate::port;

/// TABLOOM_RELAY_URL: the relay a caller reaches at another address, for an agent that isn't on the relay's computer.
/// `http://HOST:PORT`, `HOST:PORT` or `http://HOST` (the default port). Set it to `http://127.0.0.1:19988` under WSL2
/// mirrored networking, or to `http://<windows-host-ip>:19988` when the relay runs on Windows and WSL2 is in NAT mode.
pub const RELAY_URL_ENV: &str = "TABLOOM_RELAY_URL";

/// Where a relay listens, as a caller dials it: loopback for the relay on this computer, the address in
/// [RELAY_URL_ENV] for one that runs on another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub host: String,
    pub port: u16,
}

impl Target {
    pub fn loopback(port: u16) -> Self {
        Self { host: "127.0.0.1".into(), port }
    }
    /// The relay this process must talk to: [RELAY_URL_ENV] when it names one, else loopback on `port`.
    pub fn from_env(port: u16) -> Self {
        relay_url().unwrap_or_else(|| Self::loopback(port))
    }
    pub fn is_loopback(&self) -> bool {
        self.host == "127.0.0.1" || self.host == "::1" || self.host.eq_ignore_ascii_case("localhost")
    }
    /// `HOST:PORT`, with an IPv6 literal in brackets: what a `Host` header and a URL carry.
    pub fn authority(&self) -> String {
        if self.host.contains(':') { format!("[{}]:{}", self.host, self.port) } else { format!("{}:{}", self.host, self.port) }
    }
    pub fn url(&self) -> String {
        format!("http://{}", self.authority())
    }
}

/// [RELAY_URL_ENV], parsed. An empty or unreadable value is no relay URL at all: tabloom then talks to this computer.
pub fn relay_url() -> Option<Target> {
    parse_relay_url(&std::env::var(RELAY_URL_ENV).ok()?)
}

/// A relay address as the environment gives it. Only plain HTTP: the relay has no TLS, and a value that names another
/// scheme is a typo, not a relay.
pub fn parse_relay_url(raw: &str) -> Option<Target> {
    let text = raw.trim();
    let text = text.strip_prefix("http://").unwrap_or(text);
    let text = text.trim_end_matches('/');
    if text.is_empty() || text.contains("://") || text.chars().any(char::is_whitespace) {
        return None;
    }
    let (host, port) = if let Some(rest) = text.strip_prefix('[') {
        let (host, tail) = rest.split_once(']')?;
        let port = match tail.is_empty() {
            true => crate::protocol::DEFAULT_PORT,
            false => tail.strip_prefix(':')?.parse().ok().filter(|p| *p > 0)?,
        };
        (host.to_string(), port)
    } else {
        match text.split_once(':') {
            Some((host, port)) => (host.to_string(), port.parse().ok().filter(|p| *p > 0)?),
            None => (text.to_string(), crate::protocol::DEFAULT_PORT),
        }
    };
    (!host.is_empty() && !host.contains('/')).then_some(Target { host, port })
}

#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

impl HttpResponse {
    pub fn json(&self) -> Option<Value> {
        serde_json::from_slice(&self.body).ok()
    }
}

/// One request to the relay, `Connection: close`.
pub async fn request(target: &Target, method: &str, path: &str, headers: &[(&str, &str)], body: Option<&[u8]>, timeout: Duration) -> anyhow::Result<HttpResponse> {
    tokio::time::timeout(timeout, async {
        let mut stream = TcpStream::connect((target.host.as_str(), target.port)).await?;
        let authority = target.authority();
        let mut head = format!("{method} {path} HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\nAccept: application/json\r\n");
        for (name, value) in headers {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
        if let Some(body) = body {
            head.push_str(&format!("Content-Type: application/json\r\nContent-Length: {}\r\n", body.len()));
        }
        head.push_str("\r\n");
        stream.write_all(head.as_bytes()).await?;
        if let Some(body) = body {
            stream.write_all(body).await?;
        }
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).await?;
        parse_response(&raw)
    })
    .await
    .map_err(|_| anyhow!("the relay at {} didn't answer within {} ms", target.authority(), timeout.as_millis()))?
}

fn parse_response(raw: &[u8]) -> anyhow::Result<HttpResponse> {
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").context("malformed HTTP response")?;
    let head = String::from_utf8_lossy(&raw[..split]);
    let mut lines = head.split("\r\n");
    let status = lines.next().and_then(|line| line.split_whitespace().nth(1)).and_then(|s| s.parse().ok()).context("malformed status line")?;
    let chunked = lines.any(|line| line.to_ascii_lowercase().starts_with("transfer-encoding:") && line.to_ascii_lowercase().contains("chunked"));
    let mut body = raw[split + 4..].to_vec();
    if chunked {
        body = dechunk(&body)?;
    }
    Ok(HttpResponse { status, body })
}

fn dechunk(mut data: &[u8]) -> anyhow::Result<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let end = data.windows(2).position(|w| w == b"\r\n").context("malformed chunk")?;
        let size = usize::from_str_radix(String::from_utf8_lossy(&data[..end]).split(';').next().unwrap_or("").trim(), 16)?;
        data = &data[end + 2..];
        if size == 0 {
            return Ok(out);
        }
        if data.len() < size {
            bail!("truncated chunk");
        }
        out.extend_from_slice(&data[..size]);
        data = data.get(size + 2..).unwrap_or(&[]);
    }
}

/// The relay's open /version answer, when a tabloom relay answers at `target`.
pub async fn version(target: &Target, timeout: Duration) -> Option<Value> {
    let response = request(target, "GET", "/version", &[], None, timeout).await.ok()?;
    let body = response.json()?;
    (response.status == 200 && body.get("version").is_some_and(Value::is_string) && body.get("instanceId").is_some_and(Value::is_string)).then_some(body)
}

/// Where the running relay is and how to authenticate with it.
#[derive(Debug, Clone)]
pub struct Endpoint {
    pub host: String,
    pub port: u16,
    pub token: String,
    pub instance_id: String,
    pub version: String,
}

impl Endpoint {
    pub fn target(&self) -> Target {
        Target { host: self.host.clone(), port: self.port }
    }
    pub fn url(&self) -> String {
        self.target().url()
    }
}

/// The running relay, proven by its /version (and relay.json when it moved to a fallback port), with this install's
/// relay token. None when no relay answers.
pub async fn resolve(paths: &Paths) -> Option<Endpoint> {
    let configured = port::configured_port();
    let live = port::read_relay_state(paths, configured).filter(|s| crate::util::process_alive(s.pid));
    let port = port::env_port().or(live.as_ref().map(|s| s.port)).unwrap_or(crate::protocol::DEFAULT_PORT);
    let target = Target::from_env(port);
    let answer = version(&target, Duration::from_secs(3)).await?;
    let instance_id = answer["instanceId"].as_str()?.to_string();
    // relay.json describes the relay on this computer: it says nothing about one TABLOOM_RELAY_URL names elsewhere.
    if target.is_loopback()
        && let Some(live) = live.filter(|s| s.port == target.port)
            && live.instance_id != instance_id {
                return None;
            }
    Some(Endpoint { host: target.host, port: target.port, token: crate::secrets::relay_token(paths).ok()?, instance_id, version: answer["version"].as_str()?.to_string() })
}

/// Whether a relay answers and accepts this install's token.
pub async fn health(endpoint: &Endpoint) -> bool {
    let auth = format!("Bearer {}", endpoint.token);
    matches!(request(&endpoint.target(), "GET", "/tools", &[("Authorization", &auth)], None, Duration::from_secs(3)).await, Ok(r) if r.status == 200)
}

pub async fn list_tools(endpoint: &Endpoint) -> anyhow::Result<Vec<ToolSpec>> {
    let auth = format!("Bearer {}", endpoint.token);
    let response = request(&endpoint.target(), "GET", "/tools", &[("Authorization", &auth)], None, Duration::from_secs(10)).await?;
    if response.status != 200 {
        bail!("the relay answered {} for /tools: {}", response.status, String::from_utf8_lossy(&response.body));
    }
    Ok(serde_json::from_slice(&response.body)?)
}

/// Calls a tool. Long calls (handoffs wait for the user) get no deadline.
pub async fn call_tool(endpoint: &Endpoint, name: &str, arguments: Value) -> anyhow::Result<ToolOutput> {
    let auth = format!("Bearer {}", endpoint.token);
    let pid = std::process::id().to_string();
    let body = serde_json::to_vec(&ToolCallRequest { name: name.into(), arguments })?;
    let headers = [("Authorization", auth.as_str()), ("OpenCode-Browser-Client-Pid", pid.as_str())];
    let response = request(&endpoint.target(), "POST", "/tools/call", &headers, Some(&body), Duration::from_secs(24 * 3600)).await?;
    if response.status != 200 {
        let message = response.json().and_then(|v| v["error"].as_str().map(str::to_string)).unwrap_or_else(|| String::from_utf8_lossy(&response.body).into());
        bail!("{message}");
    }
    Ok(serde_json::from_slice(&response.body)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_relay_url_carries_the_address_a_wsl_agent_dials() {
        let target = |host: &str, port: u16| Target { host: host.into(), port };
        // Mirrored networking: Windows' localhost is WSL's too.
        assert_eq!(parse_relay_url("http://127.0.0.1:19988"), Some(target("127.0.0.1", 19988)));
        // NAT mode: the Windows host by name or by its vEthernet address, with the scheme or without it.
        assert_eq!(parse_relay_url("http://windows-host:19988"), Some(target("windows-host", 19988)));
        assert_eq!(parse_relay_url("192.168.1.5:19988"), Some(target("192.168.1.5", 19988)));
        assert_eq!(parse_relay_url("  http://desktop.mshome.net:19990/  "), Some(target("desktop.mshome.net", 19990)));
        // No port is tabloom's own.
        assert_eq!(parse_relay_url("http://10.0.0.2"), Some(target("10.0.0.2", crate::protocol::DEFAULT_PORT)));
        // An IPv6 literal has to be bracketed, as anywhere else.
        assert_eq!(parse_relay_url("http://[fd00::1]:19988"), Some(target("fd00::1", 19988)));
        assert_eq!(parse_relay_url("[::1]"), Some(target("::1", crate::protocol::DEFAULT_PORT)));
    }

    #[test]
    fn a_url_that_is_not_a_relay_is_no_url() {
        for value in ["", "   ", "https://10.0.0.2:19988", "::1", "http://", "10.0.0.2:0", "http://a b:19988", "http://[fd00::1", "10.0.0.2:port"] {
            assert_eq!(parse_relay_url(value), None, "{value:?} names no relay");
        }
    }

    #[test]
    fn a_target_says_how_it_is_dialled() {
        assert_eq!(Target::loopback(19988).url(), "http://127.0.0.1:19988");
        assert!(Target::loopback(19988).is_loopback());
        assert!(Target { host: "localhost".into(), port: 19988 }.is_loopback());
        assert_eq!(Target { host: "127.0.0.1".into(), port: 19988 }.authority(), "127.0.0.1:19988");
        // An IPv6 literal is bracketed in a Host header and in a URL.
        assert_eq!(Target { host: "fd00::1".into(), port: 19988 }.url(), "http://[fd00::1]:19988");
        assert!(!Target { host: "192.168.1.5".into(), port: 19988 }.is_loopback());
    }
}
