//! The tab site's own state: cookies (HttpOnly included), localStorage and sessionStorage, readable and writable
//! (port of Sitegeist's `src/browser/state.ts`).
//!
//! Cookies go through CDP because page script can't see HttpOnly ones; storage goes through the page's own
//! `localStorage`/`sessionStorage`, which is what site script actually reads back.
//!
//! Scoping is the relay's, not ours: `guardrails` only lets `Network.setCookie` name the tab's own page hosts and
//! it trims cookie reads to them, so this can never plant or read credentials for a site the user isn't looking at.
//! Removal is a `Network.setCookie` with an epoch expiry because the relay blocks `Network.deleteCookies` outright.

use std::collections::BTreeMap;

use async_trait::async_trait;
use tabloom_core::{Cdp, Tool, ToolContext, ToolOutput, ToolSpec};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{bail_user, json_output, respond, tab_schema, target_tab};

const MAX_VALUE: usize = 2000;
const MAX_KEYS: usize = 200;

fn truncate(value: &str) -> (String, bool) {
    if value.chars().count() <= MAX_VALUE {
        return (value.to_string(), false);
    }
    let cut: String = value.chars().take(MAX_VALUE).collect();
    (format!("{cut}…"), true)
}

async fn evaluate(cdp: &std::sync::Arc<dyn Cdp>, expression: &str) -> anyhow::Result<Value> {
    let result = cdp
        .send(
            "Runtime.evaluate",
            json!({ "expression": expression, "returnByValue": true, "awaitPromise": true, "userGesture": false }),
            None,
        )
        .await?;
    if let Some(details) = result.get("exceptionDetails") {
        let text = details
            .pointer("/exception/description")
            .and_then(Value::as_str)
            .or_else(|| details.get("text").and_then(Value::as_str))
            .unwrap_or("the page threw while running the script");
        bail_user!("{text}");
    }
    Ok(result.pointer("/result/value").cloned().unwrap_or(Value::Null))
}

/// The tab's URL and origin as the page itself sees them.
async fn page_location(cdp: &std::sync::Arc<dyn Cdp>) -> anyhow::Result<(String, String)> {
    let value = evaluate(cdp, "({ href: location.href, origin: location.origin })").await?;
    let href = value.get("href").and_then(Value::as_str).unwrap_or_default().to_string();
    let origin = value.get("origin").and_then(Value::as_str).unwrap_or_default().to_string();
    if !href.starts_with("http://") && !href.starts_with("https://") {
        bail_user!("this tab isn't on an http(s) page ({href}), so it has no site state to read or write");
    }
    Ok((href, origin))
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CookieOut {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub path: String,
    pub secure: bool,
    pub http_only: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub same_site: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires: Option<f64>,
}

async fn read_cookies(cdp: &std::sync::Arc<dyn Cdp>, url: &str) -> anyhow::Result<(Vec<CookieOut>, bool)> {
    let _ = cdp.send("Network.enable", json!({}), None).await;
    let jar = cdp.send("Network.getCookies", json!({ "urls": [url] }), None).await?;
    let mut truncated = false;
    let mut cookies = Vec::new();
    for raw in jar.get("cookies").and_then(Value::as_array).cloned().unwrap_or_default() {
        let (value, cut) = truncate(raw.get("value").and_then(Value::as_str).unwrap_or_default());
        truncated |= cut;
        cookies.push(CookieOut {
            name: raw.get("name").and_then(Value::as_str).unwrap_or_default().to_string(),
            value,
            domain: raw.get("domain").and_then(Value::as_str).unwrap_or_default().to_string(),
            path: raw.get("path").and_then(Value::as_str).unwrap_or("/").to_string(),
            secure: raw.get("secure").and_then(Value::as_bool).unwrap_or(false),
            http_only: raw.get("httpOnly").and_then(Value::as_bool).unwrap_or(false),
            same_site: raw.get("sameSite").and_then(Value::as_str).map(|s| s.to_lowercase()),
            expires: raw.get("expires").and_then(|v| v.as_f64()).filter(|v| *v > 0.0),
        });
    }
    Ok((cookies, truncated))
}

/// `{ local: {...}, session: {...} }`, values truncated, a store that throws (sandboxed frame) comes back empty.
const DUMP_STORAGE: &str = r#"(() => {
  const dump = (store) => {
    const items = {};
    try {
      const keys = Object.keys(store);
      for (let i = 0; i < Math.min(keys.length, __MAX_KEYS__); i++) items[keys[i]] = store.getItem(keys[i]) || "";
    } catch (e) {
      return { ok: false, error: String((e && e.message) || e) };
    }
    return { ok: true, items };
  };
  return { local: dump(localStorage), session: dump(sessionStorage) };
})()"#;

type StorageRead = (BTreeMap<String, String>, BTreeMap<String, String>, bool, Option<String>);

/// The two stores, and why they couldn't be read when they couldn't: an unreadable store is reported, never
/// silently presented as an empty one.
async fn read_storage(cdp: &std::sync::Arc<dyn Cdp>) -> StorageRead {
    let script = DUMP_STORAGE.replace("__MAX_KEYS__", &MAX_KEYS.to_string());
    let value = match evaluate(cdp, &script).await {
        Ok(value) => value,
        Err(error) => return (BTreeMap::new(), BTreeMap::new(), false, Some(format!("{error:#}"))),
    };
    let mut truncated = false;
    let mut failures: Vec<String> = Vec::new();
    let mut pick = |key: &str| -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        let store = value.get(key);
        if store.and_then(|s| s.get("ok")).and_then(Value::as_bool) != Some(true) {
            let error = store.and_then(|s| s.get("error")).and_then(Value::as_str).unwrap_or("the page didn't return a value");
            failures.push(format!("{key}Storage: {error}"));
            return out;
        }
        for (name, raw) in store.and_then(|s| s.get("items")).and_then(Value::as_object).cloned().unwrap_or_default() {
            let (text, cut) = truncate(raw.as_str().unwrap_or_default());
            truncated |= cut;
            out.insert(name, text);
        }
        out
    };
    let local = pick("local");
    let session = pick("session");
    let error = (!failures.is_empty()).then(|| failures.join("; "));
    (local, session, truncated, error)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CookieWrite {
    op: String,
    name: String,
    #[serde(default)]
    value: Option<String>,
    #[serde(default)]
    domain: Option<String>,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    secure: Option<bool>,
    #[serde(default)]
    http_only: Option<bool>,
    #[serde(default)]
    same_site: Option<String>,
    #[serde(default)]
    expires: Option<f64>,
}

fn capitalise(value: &str) -> String {
    let lower = value.trim().to_lowercase();
    let mut chars = lower.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => lower,
    }
}

fn cookie_params(cookie: &CookieWrite, url: &str) -> Value {
    let mut params = json!({ "name": cookie.name, "url": url });
    params["value"] = json!(cookie.value.clone().unwrap_or_default());
    if let Some(domain) = &cookie.domain {
        params["domain"] = json!(domain);
    }
    if let Some(path) = &cookie.path {
        params["path"] = json!(path);
    }
    if let Some(secure) = cookie.secure {
        params["secure"] = json!(secure);
    }
    if let Some(http_only) = cookie.http_only {
        params["httpOnly"] = json!(http_only);
    }
    if let Some(same_site) = &cookie.same_site {
        params["sameSite"] = json!(capitalise(same_site));
    }
    if let Some(expires) = cookie.expires {
        params["expires"] = json!(expires);
    }
    params
}

pub struct StateTool;

#[async_trait]
impl Tool for StateTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "state".into(),
            description: "Read and write the tab site's own state: cookies (HttpOnly ones included, which page script can't see), localStorage and sessionStorage. With no arguments it returns everything for the tab's origin. To change things pass `cookies: [{op: \"set\"|\"remove\", name, value?, domain?, path?, secure?, httpOnly?, sameSite?, expires?}]` and/or `localStorage`/`sessionStorage` `{set: {...}, remove: [...], clear: true}`; writes are scoped to the tab's own site and the response is the state after the change. Cookies and storage are what make a site think it's you, so prefer clearing what you set when you're done.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "tab": tab_schema(),
                    "cookies": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "op": { "type": "string", "enum": ["set", "remove"] },
                                "name": { "type": "string" },
                                "value": { "type": "string" },
                                "domain": { "type": "string", "description": "Defaults to the tab's host; must be it or an ancestor of it." },
                                "path": { "type": "string" },
                                "secure": { "type": "boolean" },
                                "httpOnly": { "type": "boolean" },
                                "sameSite": { "type": "string", "enum": ["strict", "lax", "none"] },
                                "expires": { "type": "number", "description": "Unix seconds." }
                            },
                            "required": ["op", "name"],
                            "additionalProperties": false
                        }
                    },
                    "localStorage": { "$ref": "#/definitions/storage" },
                    "sessionStorage": { "$ref": "#/definitions/storage" }
                },
                "required": ["tab"],
                "additionalProperties": false,
                "definitions": {
                    "storage": {
                        "type": "object",
                        "description": "Changes to apply to one store; any key value pair is written as a string.",
                        "properties": {
                            "set": { "type": "object", "additionalProperties": true, "description": "key/value pairs to write." },
                            "remove": { "type": "array", "items": { "type": "string" } },
                            "clear": { "type": "boolean" }
                        },
                        "additionalProperties": false
                    }
                }
            }),
        }
    }

    async fn call(&self, ctx: ToolContext, args: Value) -> anyhow::Result<ToolOutput> {
        respond(async {
            let tab = target_tab(&args)?;
            let cdp = ctx.browser.cdp(tab).await?;
            let wants_cookies = args.get("cookies").is_some_and(|v| !v.is_null());
            let wants_local = args.get("localStorage").is_some_and(|v| !v.is_null());
            let wants_session = args.get("sessionStorage").is_some_and(|v| !v.is_null());
            let writing = wants_cookies || wants_local || wants_session;

            let mut changes = json!({ "cookiesSet": 0, "cookiesRemoved": 0 });

            if writing {
                let (url, _) = page_location(&cdp).await?;
                let writes: Vec<CookieWrite> = match args.get("cookies") {
                    Some(value) if !value.is_null() => serde_json::from_value(value.clone())
                        .map_err(|error| anyhow::Error::new(crate::UserError(format!("cookies is malformed: {error}"))))?,
                    _ => Vec::new(),
                };
                let mut set = 0u64;
                let mut removed = 0u64;
                for cookie in &writes {
                    let name = cookie.name.trim();
                    if name.is_empty() {
                        bail_user!("each cookie change needs a name");
                    }
                    let mut params = cookie_params(cookie, &url);
                    params["name"] = json!(name);
                    match cookie.op.as_str() {
                        "remove" => {
                            // `Network.deleteCookies` is blocked by the relay; an epoch expiry is the same thing
                            // to the browser and goes through the same host scoping as a set.
                            params["value"] = json!("");
                            params["expires"] = json!(1);
                            cdp.send("Network.setCookie", params, None).await?;
                            removed += 1;
                        }
                        "set" => {
                            if cookie.value.is_none() {
                                bail_user!("cookie {name:?} needs a value to set");
                            }
                            cdp.send("Network.setCookie", params, None).await?;
                            set += 1;
                        }
                        other => bail_user!("cookie {name:?}: op must be set or remove, not {other:?}"),
                    }
                }
                let storage_plan = json!({
                    "local": args.get("localStorage").filter(|v| !v.is_null()).cloned(),
                    "session": args.get("sessionStorage").filter(|v| !v.is_null()).cloned(),
                });
                if wants_local || wants_session {
                    let script = format!(
                        r#"(() => {{
  const plan = {plan};
  const apply = (store, spec) => {{
    if (!spec) return;
    if (spec.clear) store.clear();
    for (const key of spec.remove || []) store.removeItem(key);
    for (const key of Object.keys(spec.set || {{}})) store.setItem(key, String(spec.set[key]));
  }};
  try {{
    apply(localStorage, plan.local);
    apply(sessionStorage, plan.session);
  }} catch (e) {{
    return {{ error: String((e && e.message) || e) }};
  }}
  return {{ ok: true }};
}})()"#,
                        plan = serde_json::to_string(&storage_plan)?
                    );
                    let outcome = evaluate(&cdp, &script).await?;
                    if let Some(error) = outcome.get("error").and_then(Value::as_str) {
                        bail_user!("the page refused the storage change: {error}");
                    }
                }
                changes = json!({ "cookiesSet": set, "cookiesRemoved": removed });
            }

            let (url, origin) = page_location(&cdp).await?;
            let (cookies, cookies_truncated) = read_cookies(&cdp, &url).await?;
            let (local, session, storage_truncated, storage_error) = read_storage(&cdp).await;
            let mut answer = json!({
                "origin": origin,
                "url": url,
                "cookies": cookies,
                "localStorage": local,
                "sessionStorage": session,
            });
            if writing {
                answer["changes"] = changes;
            }
            if cookies_truncated || storage_truncated {
                answer["truncated"] = json!(true);
            }
            if let Some(error) = storage_error {
                answer["storageError"] = json!(error);
            }
            json_output(&answer)
        }
        .await)
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_truncated_to_the_cap() {
        let short = truncate("abc");
        assert_eq!(short, ("abc".to_string(), false));
        let long = "x".repeat(MAX_VALUE + 5);
        let (text, cut) = truncate(&long);
        assert!(cut);
        assert_eq!(text.chars().count(), MAX_VALUE + 1);
        assert!(text.ends_with('…'));
    }

    #[test]
    fn same_site_is_capitalised_for_cdp() {
        assert_eq!(capitalise("lax"), "Lax");
        assert_eq!(capitalise(" STRICT "), "Strict");
        assert_eq!(capitalise(""), "");
    }
}
