//! Request interception on a tab: mock, block or fail requests matching URL patterns (port of Sitegeist's
//! `src/browser/routes.ts`, whose header explains the design).
//!
//! Built on the CDP `Fetch` domain rather than `Network.setRequestInterception`: `Fetch` pauses the request
//! before it leaves, which is what makes a stub possible without touching the server.
//!
//! The danger with interception is a hung tab: every paused request MUST be answered, so
//!  - only the patterns the caller asked for are enabled (everything else flows untouched),
//!  - a paused request that matches no live rule is continued, not left pending,
//!  - any error inside the handler falls back to continuing the request.
//!
//! A page that never loads is a worse outcome than a mock that silently failed to apply, so the rule set and
//! what interception actually saw are reported back on every call.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use async_trait::async_trait;
use base64::Engine;
use tabloom_core::{Cdp, Tool, ToolContext, ToolOutput, ToolSpec};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{Mutex, RwLock};

use crate::{RESOURCE_TYPES, arg_bool, bail_user, json_output, respond, tab_schema, target_tab};

const KEY: &str = "tabloom.net";
/// Chrome refuses more than this many patterns on one tab anyway; failing early says why.
const MAX_RULES: usize = 100;

/// One interception rule. `urlPattern` is a CDP glob (`*` and `?`, no regex) over the full URL.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteRule {
    pub url_pattern: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub respond: Option<Respond>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub block: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub abort: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Respond {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// Pre-encoded body for binary stubs (images, protobuf…). Takes precedence over `body`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_base64: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers: Option<BTreeMap<String, String>>,
}

#[derive(Default)]
struct Counters {
    paused: AtomicU64,
    stubbed: AtomicU64,
    blocked: AtomicU64,
    passed: AtomicU64,
    errors: AtomicU64,
    last_error: Mutex<Option<String>>,
}

impl Counters {
    fn bump(&self, which: &AtomicU64) {
        which.fetch_add(1, Ordering::Relaxed);
    }

    async fn fail(&self, error: impl std::fmt::Display) {
        self.bump(&self.errors);
        *self.last_error.lock().await = Some(error.to_string());
    }

    async fn stats(&self) -> Value {
        let mut value = json!({
            "paused": self.paused.load(Ordering::Relaxed),
            "stubbed": self.stubbed.load(Ordering::Relaxed),
            "blocked": self.blocked.load(Ordering::Relaxed),
            "passed": self.passed.load(Ordering::Relaxed),
            "errors": self.errors.load(Ordering::Relaxed),
        });
        if let Some(error) = self.last_error.lock().await.as_deref() {
            value["lastError"] = json!(error);
        }
        value
    }
}

/// A tab's rules and what they did. Held in the tab's state, so it dies with the tab.
#[derive(Default)]
pub struct RouteStore {
    rules: RwLock<Vec<RouteRule>>,
    counters: Counters,
    listener: Mutex<Option<tokio::task::AbortHandle>>,
}

impl RouteStore {
    async fn rules(&self) -> Vec<RouteRule> {
        self.rules.read().await.clone()
    }

    /// Replaces the rule set and restarts the event listener on the current CDP connection, so a
    /// reconnect never leaves paused requests unanswered by an old task.
    async fn replace(self: &Arc<Self>, rules: Vec<RouteRule>, cdp: Arc<dyn Cdp>) {
        *self.rules.write().await = rules;
        let mut listener = self.listener.lock().await;
        if let Some(previous) = listener.take() {
            previous.abort();
        }
        *listener = Some(spawn_listener(cdp, Arc::clone(self)));
    }

    /// Interception is off: no rules, no listener (and the caller disables the domain).
    async fn clear(&self) -> Vec<RouteRule> {
        let mut rules = self.rules.write().await;
        let cleared = std::mem::take(&mut *rules);
        if let Some(listener) = self.listener.lock().await.take() {
            listener.abort();
        }
        cleared
    }

}

/// The per-tab state these tools share.
pub(crate) async fn net_state(ctx: &ToolContext, tab: tabloom_core::TabId) -> anyhow::Result<Arc<RouteStore>> {
    Ok(ctx.state(tab).await?.get_or_insert(KEY, || Arc::new(RouteStore::default())).await)
}

/// Answers paused requests until the tab goes away or the rules are replaced.
fn spawn_listener(cdp: Arc<dyn Cdp>, store: Arc<RouteStore>) -> tokio::task::AbortHandle {
    let mut events = cdp.events();
    let task = tokio::spawn(async move {
        loop {
            match events.recv().await {
                Ok(event) => {
                    if event.method != "Fetch.requestPaused" {
                        continue;
                    }
                    handle_paused(&cdp, &store, event.session_id.as_deref(), &event.params).await;
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });
    task.abort_handle()
}

/// CDP's glob is not a regex: `*` spans anything, `?` is one character. Compared lowercased, like Sitegeist.
pub(crate) fn glob_match(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().flat_map(char::to_lowercase).collect();
    let text: Vec<char> = text.chars().flat_map(char::to_lowercase).collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star: Option<usize> = None;
    let mut resume = 0usize;
    while ti < text.len() {
        if pi < pattern.len() && (pattern[pi] == '?' || pattern[pi] == text[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < pattern.len() && pattern[pi] == '*' {
            star = Some(pi);
            pi += 1;
            resume = ti;
        } else if let Some(at) = star {
            pi = at + 1;
            resume += 1;
            ti = resume;
        } else {
            return false;
        }
    }
    while pi < pattern.len() && pattern[pi] == '*' {
        pi += 1;
    }
    pi == pattern.len()
}

/// Chrome's `Network.ErrorReason`, spelled as the protocol wants it. Callers may write the short
/// lowercase name; anything outside the list is refused when the rule is set.
const REASONS: &[(&str, &str)] = &[
    ("failed", "Failed"),
    ("aborted", "Aborted"),
    ("timedout", "TimedOut"),
    ("accessdenied", "AccessDenied"),
    ("connectionclosed", "ConnectionClosed"),
    ("connectionreset", "ConnectionReset"),
    ("connectionrefused", "ConnectionRefused"),
    ("connectionaborted", "ConnectionAborted"),
    ("connectionfailed", "ConnectionFailed"),
    ("namenotresolved", "NameNotResolved"),
    ("internetdisconnected", "InternetDisconnected"),
    ("addressunreachable", "AddressUnreachable"),
    ("blockedbyclient", "BlockedByClient"),
    ("blockedbyresponse", "BlockedByResponse"),
];

fn norm_reason(reason: Option<&str>) -> String {
    let raw = reason.unwrap_or("failed").trim().to_lowercase();
    let raw = raw.strip_prefix("net::").unwrap_or(&raw).to_string();
    REASONS.iter().find(|(short, _)| *short == raw).map(|(_, long)| (*long).to_string()).unwrap_or(raw)
}

fn is_known_reason(reason: &str) -> bool {
    let raw = reason.trim().to_lowercase();
    let raw = raw.strip_prefix("net::").unwrap_or(&raw).to_string();
    REASONS.iter().any(|(short, _)| *short == raw)
}

fn match_rule(rules: &[RouteRule], url: &str, method: &str) -> Option<RouteRule> {
    rules.iter().find(|rule| {
        if !glob_match(&rule.url_pattern, url) {
            return false;
        }
        match &rule.method {
            Some(wanted) => wanted.eq_ignore_ascii_case(method),
            None => true,
        }
    }).cloned()
}

async fn handle_paused(cdp: &Arc<dyn Cdp>, store: &Arc<RouteStore>, session: Option<&str>, params: &Value) {
    store.counters.bump(&store.counters.paused);
    let Some(request_id) = params.get("requestId").and_then(Value::as_str) else { return };
    let url = params.pointer("/request/url").and_then(Value::as_str).unwrap_or_default();
    let method = params.pointer("/request/method").and_then(Value::as_str).unwrap_or("GET");
    let rule = match_rule(&store.rules().await, url, method);
    let Some(rule) = rule else {
        store.counters.bump(&store.counters.passed);
        let _ = cdp.send("Fetch.continueRequest", json!({ "requestId": request_id }), session).await;
        return;
    };
    if rule.block || rule.abort.is_some() {
        match cdp
            .send(
                "Fetch.failRequest",
                json!({ "requestId": request_id, "errorReason": norm_reason(rule.abort.as_deref()) }),
                session,
            )
            .await
        {
            Ok(_) => store.counters.bump(&store.counters.blocked),
            Err(error) => {
                // The safety net (let it through) must not hide a malformed rule: count it.
                store.counters.fail(format!("{error}")).await;
                store.counters.bump(&store.counters.passed);
                let _ = cdp.send("Fetch.continueRequest", json!({ "requestId": request_id }), session).await;
            }
        }
        return;
    }
    let Some(respond) = rule.respond else {
        store.counters.bump(&store.counters.passed);
        let _ = cdp.send("Fetch.continueRequest", json!({ "requestId": request_id }), session).await;
        return;
    };
    let mut headers: Vec<Value> = Vec::new();
    if let Some(content_type) = respond.content_type.as_deref() {
        headers.push(json!({ "name": "content-type", "value": content_type }));
    }
    for (name, value) in respond.headers.iter().flatten() {
        headers.push(json!({ "name": name, "value": value }));
    }
    let body = match (respond.body_base64.as_deref(), respond.body.as_deref()) {
        (Some(encoded), _) => encoded.to_string(),
        (None, Some(text)) => base64::engine::general_purpose::STANDARD.encode(text.as_bytes()),
        (None, None) => String::new(),
    };
    let payload = json!({
        "requestId": request_id,
        "responseCode": respond.status.unwrap_or(200),
        "responseHeaders": headers,
        "body": body,
    });
    match cdp.send("Fetch.fulfillRequest", payload, session).await {
        Ok(_) => store.counters.bump(&store.counters.stubbed),
        Err(error) => {
            store.counters.fail(format!("{error}")).await;
            store.counters.bump(&store.counters.passed);
            let _ = cdp.send("Fetch.continueRequest", json!({ "requestId": request_id }), session).await;
        }
    }
}

fn parse_rules(args: &Value) -> anyhow::Result<Vec<RouteRule>> {
    let Some(value) = args.get("rules") else {
        bail_user!("route needs `rules`: an array of {{\"urlPattern\": …, \"respond\"|\"block\"|\"abort\": …}} (rules: [] clears them), or `list: true` to see what is in force")
    };
    let items = match value {
        Value::Array(items) => items,
        _ => bail_user!("rules must be an array"),
    };
    if items.len() > MAX_RULES {
        bail_user!("at most {MAX_RULES} rules per tab (got {})", items.len());
    }
    let mut rules = Vec::with_capacity(items.len());
    for item in items {
        let mut rule: RouteRule = serde_json::from_value(item.clone())
            .map_err(|error| anyhow::Error::new(crate::UserError(format!("a rule is malformed: {error}"))))?;
        rule.url_pattern = rule.url_pattern.trim().to_string();
        if rule.url_pattern.is_empty() {
            bail_user!("every route needs a urlPattern");
        }
        if rule.respond.is_none() && !rule.block && rule.abort.is_none() {
            bail_user!("route {} needs one of respond, block or abort", rule.url_pattern);
        }
        if let Some(resource_type) = rule.resource_type.as_deref()
            && !RESOURCE_TYPES.contains(&resource_type)
        {
            bail_user!(
                "route {}: unknown resourceType {:?} (one of: {})",
                rule.url_pattern,
                resource_type,
                RESOURCE_TYPES.join(", ")
            );
        }
        if let Some(abort) = rule.abort.as_deref()
            && !is_known_reason(abort)
        {
            let names: Vec<&str> = REASONS.iter().map(|(short, _)| *short).collect();
            bail_user!("route {}: unknown abort reason {abort:?} (try: {})", rule.url_pattern, names.join(", "));
        }
        rules.push(rule);
    }
    Ok(rules)
}

pub struct RouteTool;

#[async_trait]
impl Tool for RouteTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "route".into(),
            description: "Mock or block requests on a tab: intercept them with a stub response, block them, or fail them with a CDP error reason. Patterns are CDP globs over the full URL (* and ? only, no regex). `rules` REPLACES the tab's whole rule set, so `rules: []` clears it and interception stops; pass `list: true` to see the rules in force and what they actually caught (paused/stubbed/blocked/passed/errors). Stubs stay in force across navigations until cleared or the tab's debugger detaches. A rule that never pauses anything shows up as paused: 0 — the page kept loading the real content.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "tab": tab_schema(),
                    "rules": {
                        "type": "array",
                        "maxItems": MAX_RULES,
                        "items": {
                            "type": "object",
                            "properties": {
                                "urlPattern": { "type": "string", "description": "CDP glob over the full URL, e.g. *api.example.com/v1/user* (case-insensitive)." },
                                "method": { "type": "string", "description": "Only requests with this HTTP method." },
                                "resourceType": { "type": "string", "enum": RESOURCE_TYPES, "description": "Only this kind of request (Fetch.enable's requestStage filter)." },
                                "respond": {
                                    "type": "object",
                                    "description": "Stub the response instead of letting it reach the network.",
                                    "properties": {
                                        "status": { "type": "integer", "description": "HTTP status, default 200." },
                                        "contentType": { "type": "string", "description": "Content-Type header, e.g. application/json." },
                                        "body": { "type": "string", "description": "Response body as text." },
                                        "bodyBase64": { "type": "string", "description": "Response body already base64-encoded, for binary stubs; takes precedence over body." },
                                        "headers": { "type": "object", "additionalProperties": { "type": "string" }, "description": "Extra response headers." }
                                    },
                                    "additionalProperties": false
                                },
                                "block": { "type": "boolean", "description": "Fail the request as Chrome fails a blocked one." },
                                "abort": { "type": "string", "enum": ["failed", "aborted", "timedout", "accessdenied", "connectionclosed", "connectionreset", "connectionrefused", "connectionaborted", "connectionfailed", "namenotresolved", "internetdisconnected", "addressunreachable", "blockedbyclient", "blockedbyresponse"], "description": "Fail the request with this reason." }
                            },
                            "required": ["urlPattern"],
                            "additionalProperties": false
                        }
                    },
                    "list": { "type": "boolean", "description": "Return the rules in force and their counters instead of setting them." }
                },
                "required": ["tab"],
                "additionalProperties": false
            }),
        }
    }

    async fn call(&self, ctx: ToolContext, args: Value) -> anyhow::Result<ToolOutput> {
        respond(async {
            let tab = target_tab(&args)?;
            let store = net_state(&ctx, tab).await?;
            if arg_bool(&args, "list")? == Some(true) {
                let routes = store.rules().await;
                return json_output(&json!({ "routes": routes, "stats": store.counters.stats().await }));
            }
            let rules = parse_rules(&args)?;
            if rules.is_empty() {
                let cleared = store.clear().await;
                let cdp = ctx.browser.cdp(tab).await?;
                let _ = cdp.send("Fetch.disable", json!({}), None).await;
                return json_output(&json!({
                    "routes": [],
                    "count": 0,
                    "cleared": cleared.len(),
                    "stats": store.counters.stats().await,
                }));
            }
            let cdp = ctx.browser.cdp(tab).await?;
            // The listener goes up before the domain is enabled: a request paused before anyone is
            // listening would never be answered, and the tab would look hung.
            store.replace(rules.clone(), Arc::clone(&cdp)).await;
            let patterns: Vec<Value> = rules
                .iter()
                .map(|rule| {
                    let mut pattern = json!({ "urlPattern": rule.url_pattern, "requestStage": "Request" });
                    if let Some(method) = rule.method.as_deref() {
                        pattern["requestMethod"] = json!(method.to_uppercase());
                    }
                    if let Some(resource_type) = rule.resource_type.as_deref() {
                        pattern["resourceType"] = json!(resource_type);
                    }
                    pattern
                })
                .collect();
            cdp.send("Fetch.enable", json!({ "patterns": patterns, "handleAuthRequests": false }), None).await?;
            json_output(&json!({
                "routes": rules,
                "count": rules.len(),
                "stats": store.counters.stats().await,
            }))
        }
        .await)
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs_match_like_cdp() {
        assert!(glob_match("*", "https://example.com/anything"));
        assert!(glob_match("*api.example.com/v1/*", "https://API.example.com/v1/user?x=1"));
        assert!(glob_match("https://example.com/?.json", "https://example.com/a.json"));
        assert!(!glob_match("https://example.com/?.json", "https://example.com/ab.json"));
        assert!(!glob_match("*api.example.com*", "https://other.example.org/"));
        assert!(glob_match("*/ads/*", "https://cdn.test/x/ads/banner.png"));
        assert!(glob_match("*", ""));
        assert!(!glob_match("x", ""));
    }

    #[test]
    fn reasons_are_normalised_and_validated() {
        assert_eq!(norm_reason(None), "Failed");
        assert_eq!(norm_reason(Some("blockedbyclient")), "BlockedByClient");
        assert_eq!(norm_reason(Some("net::BlockedByClient")), "BlockedByClient");
        assert!(is_known_reason("aborted"));
        assert!(!is_known_reason("blockedbyagent"));
    }

    #[test]
    fn rules_are_validated() {
        let ok = json!([{ "urlPattern": "*api*", "respond": { "body": "{}" } }]);
        assert_eq!(parse_rules(&json!({ "rules": ok })).unwrap().len(), 1);
        assert!(parse_rules(&json!({})).is_err());
        assert!(parse_rules(&json!({ "rules": [{ "urlPattern": " " }] })).is_err());
        assert!(parse_rules(&json!({ "rules": [{ "urlPattern": "*" }] })).is_err());
        assert!(parse_rules(&json!({ "rules": [{ "urlPattern": "*", "abort": "nonsense" }] })).is_err());
        assert!(parse_rules(&json!({ "rules": [{ "urlPattern": "*", "block": true, "resourceType": "Nope" }] })).is_err());
    }

    #[test]
    fn the_first_matching_rule_wins_and_methods_filter() {
        let rules = vec![
            RouteRule { url_pattern: "*api*".into(), method: Some("POST".into()), resource_type: None, respond: None, block: true, abort: None },
            RouteRule { url_pattern: "*api*".into(), method: None, resource_type: None, respond: Some(Respond { status: Some(204), content_type: None, body: None, body_base64: None, headers: None }), block: false, abort: None },
        ];
        assert!(match_rule(&rules, "https://a.test/api/x", "POST").unwrap().block);
        assert!(match_rule(&rules, "https://a.test/api/x", "get").unwrap().respond.is_some());
        assert!(match_rule(&rules, "https://a.test/other", "GET").is_none());
    }
}
