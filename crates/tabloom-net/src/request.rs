//! Requests with the tab's credentials, from the relay rather than from page script (port of Sitegeist's
//! `src/browser/request.ts`, whose header explains the design).
//!
//! Why this exists: a lot of real work behind a login is an API, not a page. Doing it with `fetch` inside the page
//! inherits that page's CSP `connect-src` and same-origin rules; doing it here is an ordinary HTTP client, so the only
//! thing it adds is the caller's cookies — and only when they ask for them by passing `tab`.
//!
//! Security shape, all of it deliberate:
//!  - no `tab`, no cookies: the request is anonymous and the tool description says so,
//!  - with `tab`, cookies come from `Network.getCookies {urls: [url]}` and the relay trims that read to the tab's page
//!    hosts, so this can never lift credentials for a site the user isn't looking at,
//!  - cookies are attached to this one request and never written back to the browser,
//!  - only http(s) is allowed in or out (redirects included): `file:`, `data:`, `blob:` and the browser's own schemes
//!    are refused before a socket is opened.
//!
//! Sizes are of the decoded body (gzip/brotli/deflate are transparent), and an oversized body is cut at `maxBytes`
//! with `truncated: true` instead of failing: half an answer the agent can act on beats an error.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use tabloom_core::{Cdp, Tool, ToolContext, ToolOutput, ToolSpec};
use reqwest::header::{CONTENT_TYPE, COOKIE, HeaderMap, HeaderName, HeaderValue};
use serde_json::{Value, json};
use url::Url;

use crate::{UserError, bail_user, json_output, respond};

const DEFAULT_TIMEOUT_MS: u64 = 20_000;
const MAX_TIMEOUT_MS: u64 = 120_000;
/// Below a second the timeout is almost always a typo rather than intent.
const MIN_TIMEOUT_MS: u64 = 1_000;

const DEFAULT_MAX_BYTES: u64 = 2_097_152;
const MAX_MAX_BYTES: u64 = 8_388_608;
const MIN_MAX_BYTES: u64 = 1_024;

/// A redirect chain longer than this is a loop or a consent maze; either way the answer is "no".
const MAX_REDIRECTS: usize = 5;

/// Never buffer more than this, whatever the server claims: without it one huge download would sit in the relay's
/// memory while the agent waits. `maxBytes` only decides how much of it is returned.
const READ_CEILING: usize = 64 * 1024 * 1024;

/// The browser would send a Chrome UA; servers that gate on it (many do) should see the same thing here rather than
/// `reqwest/0.12`, which reads as "a bot" and gets a CAPTCHA.
const USER_AGENT: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";

fn number_arg(args: &Value, name: &str) -> anyhow::Result<Option<u64>> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => match value.as_u64() {
            Some(number) => Ok(Some(number)),
            None => bail_user!("{name} must be a positive integer (got {value})"),
        },
    }
}

fn clamp(value: Option<u64>, default: u64, min: u64, max: u64) -> u64 {
    value.unwrap_or(default).clamp(min, max)
}

/// Only http(s) reaches the client: `file:`, `data:`, `blob:` and browser-internal schemes have no business here and
/// must fail with an explanation, not with a transport error from deep inside reqwest.
fn request_url(raw: &str) -> anyhow::Result<Url> {
    let raw = raw.trim();
    if raw.is_empty() {
        bail_user!("request needs `url`");
    }
    let url = Url::parse(raw).map_err(|error| anyhow::Error::new(UserError(format!("url is not a valid absolute URL: {error}"))))?;
    match url.scheme() {
        "http" | "https" => Ok(url),
        other => bail_user!(
            "request can only fetch http(s) URLs, not {other}: {raw}. Page-only schemes (file:, data:, blob:, chrome:) \
             are refused before anything is sent. Use the browser tools when the page itself has to do the work"
        ),
    }
}

/// A response body is worth showing as text only for the types a human could read. `+json`/`+xml` suffixes count
/// (`application/ld+json`, `image/svg+xml`), as do scripts and form posts; everything else is reported by size.
fn is_textual(content_type: &str) -> bool {
    let essence = content_type.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
    if essence.is_empty() {
        return false;
    }
    // Structured suffixes (`application/ld+json`, `image/svg+xml`) are readable whatever the top-level type is.
    if essence.starts_with("text/") || essence.starts_with("multipart/") || essence.ends_with("+json") || essence.ends_with("+xml") {
        return true;
    }
    let Some(subtype) = essence.strip_prefix("application/") else { return false };
    matches!(
        subtype,
        "json" | "x-www-form-urlencoded" | "xml" | "graphql" | "graphql+json" | "javascript" | "x-javascript" | "ecmascript"
    )
}

/// A body with no `Content-Type` may still be JSON or XML; the first non-space byte is the cheapest honest guess.
fn sniffs_textual(head: &[u8]) -> bool {
    let start = head.iter().position(|byte| !byte.is_ascii_whitespace());
    matches!(start.and_then(|at| head.get(at)), Some(b'{') | Some(b'[') | Some(b'<'))
}

/// The prefix actually returned, and whether the server sent more than that.
fn take_within(head: &[u8], max_bytes: usize) -> (&[u8], bool) {
    if head.len() > max_bytes { (&head[..max_bytes], true) } else { (head, false) }
}

/// Headers as the caller wrote them, plus the JSON body's content type. Building this separately from sending keeps
/// the argument rules testable without a socket.
#[derive(Debug)]
struct Prepared {
    headers: HeaderMap,
    body: Option<Vec<u8>>,
}

fn prepare(headers: &[(String, String)], body: Option<&str>, json_body: Option<&Value>) -> anyhow::Result<Prepared> {
    let mut map = HeaderMap::new();
    let mut has_content_type = false;
    for (name, value) in headers {
        let header = HeaderName::from_bytes(name.trim().as_bytes())
            .map_err(|error| anyhow::Error::new(UserError(format!("header name {name:?} is not valid: {error}"))))?;
        let value = HeaderValue::from_str(value)
            .map_err(|error| anyhow::Error::new(UserError(format!("header {name:?} has an unusable value: {error}"))))?;
        if header == CONTENT_TYPE {
            has_content_type = true;
        }
        map.insert(header, value);
    }

    // `json` wins over `body` (as in the original): a caller that sent both meant the object.
    let body = match (json_body, body) {
        (Some(value), _) => {
            if !has_content_type {
                map.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
            }
            Some(serde_json::to_vec(value)?)
        }
        (None, Some(text)) => Some(text.as_bytes().to_vec()),
        (None, None) => None,
    };
    // The client would send this anyway, but naming it makes a string body's encoding explicit to the server.
    if body.is_some() && map.get(CONTENT_TYPE).is_none() {
        map.insert(CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"));
    }
    Ok(Prepared { headers: map, body })
}

/// `name=value` pairs from CDP's cookie list, skipping nameless entries (they can't be sent).
fn cookie_pairs(cookies: &[Value]) -> Vec<(String, String)> {
    cookies
        .iter()
        .filter_map(|cookie| {
            let name = cookie.get("name").and_then(Value::as_str)?.to_string();
            let value = cookie.get("value").and_then(Value::as_str).unwrap_or_default().to_string();
            (!name.is_empty()).then_some((name, value))
        })
        .collect()
}

fn cookie_header(pairs: &[(String, String)]) -> Option<String> {
    (!pairs.is_empty()).then(|| pairs.iter().map(|(name, value)| format!("{name}={value}")).collect::<Vec<_>>().join("; "))
}

/// Cookies only ever fill a hole: an explicit `Cookie` header from the caller is left alone.
fn attach_cookie(headers: &mut HeaderMap, cookie: Option<&str>) -> usize {
    let Some(cookie) = cookie.filter(|cookie| !cookie.is_empty()) else { return 0 };
    if headers.contains_key(COOKIE) {
        return 0;
    }
    match HeaderValue::from_str(cookie) {
        Ok(value) => {
            let count = cookie.split("; ").count();
            headers.insert(COOKIE, value);
            count
        }
        // A cookie value that can't be a header value is dropped rather than failing the request: reading the API
        // without that one cookie is more useful than no answer at all.
        Err(_) => 0,
    }
}

/// The tab's cookies for `url`, as a single `Cookie` header. The relay scopes this read to the tab's page hosts, so a
/// URL on another host comes back empty instead of leaking somebody else's session.
async fn site_cookies(cdp: &Arc<dyn Cdp>, url: &str) -> anyhow::Result<Option<String>> {
    let _ = cdp.send("Network.enable", json!({}), None).await;
    let jar = cdp.send("Network.getCookies", json!({ "urls": [url] }), None).await?;
    let cookies = jar.get("cookies").and_then(Value::as_array).cloned().unwrap_or_default();
    Ok(cookie_header(&cookie_pairs(&cookies)))
}

fn redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= MAX_REDIRECTS {
            return attempt.error(format!("more than {MAX_REDIRECTS} redirects"));
        }
        match attempt.url().scheme() {
            "http" | "https" => attempt.follow(),
            other => {
                let scheme = other.to_string();
                attempt.error(format!("a redirect to {scheme}: which this tool never follows"))
            }
        }
    })
}

fn client(timeout: Duration) -> anyhow::Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(timeout)
        .redirect(redirect_policy())
        .user_agent(USER_AGENT)
        .build()
        .map_err(|error| anyhow::Error::new(UserError(format!("could not start the HTTP client: {error}"))))
}

/// Response headers as one flat object: repeated names (several `set-cookie`s) are joined the way HTTP readers expect.
fn header_map_object(headers: &HeaderMap) -> BTreeMap<String, String> {
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    for (name, value) in headers.iter() {
        let value = String::from_utf8_lossy(value.as_bytes()).into_owned();
        out.entry(name.as_str().to_string())
            .and_modify(|existing| {
                existing.push_str(", ");
                existing.push_str(&value);
            })
            .or_insert(value);
    }
    out
}

/// `true` when the chain ended somewhere other than where it started. Compared as parsed URLs: `https://a.test` and
/// `https://a.test/` are the same resource, not a redirect.
fn was_redirected(original: &Url, final_url: &Url) -> bool {
    original.as_str() != final_url.as_str()
}

pub struct RequestTool;

#[async_trait]
impl Tool for RequestTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "request".into(),
            description: "Make an HTTP request from the relay, outside the page: not bound by the page's CSP or CORS, and \
usable when the work behind a login is an API rather than a UI. Without `tab` the request carries NO cookies — it is \
anonymous. Pass `tab` to attach that tab's cookies for the target URL (the relay only reads cookies for the hosts of \
that tab's own pages, so a URL on another site gets none); cookies are sent with this request and never written back \
to the browser. Only http(s) URLs are allowed and redirects stop at 5, never crossing to another scheme. `json` is \
serialised and sets content-type when you didn't; `json` wins over `body`. GET/HEAD can't carry a body. Text, JSON, XML \
and JS bodies come back as `bodyText` (plus `json` when it parses); anything else is reported only as `byteLength` with \
a note. Bodies are cut at `maxBytes` (default 2 MiB) and flagged `truncated`."
                .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "url": { "type": "string", "description": "Absolute http(s) URL to fetch." },
                    "tab": {
                        "type": ["integer", "string"],
                        "description": "Optional. The tab whose cookies this request should use: the id navigate or tabs new returned, or a chosen id like `work-mail`. Leave it out for an anonymous request."
                    },
                    "method": { "type": "string", "description": "HTTP method, default GET. GET and HEAD cannot carry a body." },
                    "headers": { "type": "object", "additionalProperties": { "type": "string" }, "description": "Request headers; names are case-insensitive. `Cookie` is not needed when you pass `tab`." },
                    "body": { "type": "string", "description": "Raw request body." },
                    "json": { "type": "object", "description": "Request body as an object; serialised to JSON and given content-type application/json unless you set one. Takes precedence over body." },
                    "timeoutMs": { "type": "integer", "minimum": MIN_TIMEOUT_MS, "maximum": MAX_TIMEOUT_MS, "description": "Give up after this long, default 20000." },
                    "maxBytes": { "type": "integer", "minimum": MIN_MAX_BYTES, "maximum": MAX_MAX_BYTES, "description": "Return at most this many body bytes, default 2097152." }
                },
                "required": ["url"],
                "additionalProperties": false
            }),
        }
    }

    async fn call(&self, ctx: ToolContext, args: Value) -> anyhow::Result<ToolOutput> {
        respond(async {
            let url = request_url(args.get("url").and_then(Value::as_str).unwrap_or_default())?;
            let method = args
                .get("method")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|method| !method.is_empty())
                .unwrap_or("GET")
                .to_ascii_uppercase();
            let method = reqwest::Method::from_bytes(method.as_bytes())
                .map_err(|error| anyhow::Error::new(UserError(format!("{method:?} is not a valid HTTP method: {error}"))))?;

            let headers: Vec<(String, String)> = match args.get("headers") {
                None | Some(Value::Null) => Vec::new(),
                Some(Value::Object(map)) => map
                    .iter()
                    .map(|(name, value)| match value.as_str() {
                        Some(value) => Ok((name.clone(), value.to_string())),
                        None => bail_user!("header {name:?} must be a string (got {value})"),
                    })
                    .collect::<anyhow::Result<_>>()?,
                Some(other) => bail_user!("headers must be an object of name to string (got {other})"),
            };
            let json_body = args.get("json").filter(|value| !value.is_null());
            if let Some(value) = json_body.filter(|value| !value.is_object()) {
                bail_user!("json must be an object, not {value}");
            }
            let raw_body = args.get("body").and_then(Value::as_str);
            if raw_body.is_some() && matches!(method, reqwest::Method::GET | reqwest::Method::HEAD) {
                bail_user!("{method} cannot carry a body; use POST/PUT/PATCH or put the data in the URL");
            }
            let mut prepared = prepare(&headers, raw_body, json_body)?;

            let timeout_ms = clamp(number_arg(&args, "timeoutMs")?, DEFAULT_TIMEOUT_MS, MIN_TIMEOUT_MS, MAX_TIMEOUT_MS);
            let timeout = Duration::from_millis(timeout_ms);
            let max_bytes = clamp(number_arg(&args, "maxBytes")?, DEFAULT_MAX_BYTES, MIN_MAX_BYTES, MAX_MAX_BYTES) as usize;

            // A tab is optional and used for nothing but its cookies: the request itself never touches the browser's
            // network stack or the page's origin.
            let tab = match args.get("tab").filter(|value| !value.is_null()) {
                None => None,
                Some(value) => Some(ctx.browser.resolve_tab(value).map_err(|error| anyhow::Error::new(UserError(format!("{error:#}"))))?),
            };
            let mut cookies_attached = 0usize;
            if let Some(tab) = tab {
                let cdp = ctx.browser.cdp(tab).await?;
                let cookie = site_cookies(&cdp, url.as_str()).await?;
                if let Some(cookie) = cookie.as_deref() {
                    cookies_attached = attach_cookie(&mut prepared.headers, Some(cookie));
                }
            }

            let started = Instant::now();
            let client = client(timeout)?;
            let mut request = client.request(method.clone(), url.clone()).headers(prepared.headers);
            if let Some(body) = prepared.body {
                request = request.body(body);
            }
            let mut response = match request.send().await {
                Ok(response) => response,
                Err(error) => {
                    // reqwest's own Display drops the cause, so name the two failures an agent can act on itself.
                    let reason = if error.is_timeout() {
                        format!("timed out after {timeout_ms} ms")
                    } else if error.is_redirect() {
                        format!("stopped after {MAX_REDIRECTS} redirects: the URL loops or bounces through a consent page")
                    } else {
                        format!("{error}")
                    };
                    bail_user!(
                        "request failed: {reason}. If the site blocks this client, run the fetch from the execute tool \
                         instead so the page's own CSP and origin apply"
                    );
                }
            };

            let status = response.status();
            let final_url = response.url().clone();
            let response_headers = header_map_object(response.headers());
            let content_type = response_headers.get("content-type").cloned().unwrap_or_default();

            // Keep at most maxBytes, but read to the end so the reported length is the server's, not ours.
            let mut head: Vec<u8> = Vec::new();
            let mut total = 0usize;
            let mut ceiling_hit = false;
            loop {
                let chunk = response
                    .chunk()
                    .await
                    .map_err(|error| anyhow::Error::new(UserError(format!("request failed while reading the body: {error}"))))?;
                let Some(chunk) = chunk else { break };
                total += chunk.len();
                if head.len() < max_bytes {
                    let room = max_bytes - head.len();
                    head.extend_from_slice(&chunk[..room.min(chunk.len())]);
                }
                // The rest of the body is counted but discarded: `byteLength` is what the server actually sent, not
                // just what fit, and memory stays at maxBytes. READ_CEILING is the point where even counting is not
                // worth the bandwidth.
                if total > READ_CEILING {
                    ceiling_hit = true;
                    break;
                }
            }
            let truncated = total > max_bytes;
            let (body, _) = take_within(&head, max_bytes);
            let textual = is_textual(&content_type) || (content_type.is_empty() && !body.is_empty() && sniffs_textual(body));
            let duration_ms = started.elapsed().as_millis() as u64;

            let mut answer = json!({
                "status": status.as_u16(),
                "statusText": status.canonical_reason().unwrap_or_default(),
                "url": final_url.as_str(),
                "redirected": was_redirected(&url, &final_url),
                "headers": response_headers,
                "contentType": content_type,
                "byteLength": total,
                "truncated": truncated,
                "durationMs": duration_ms,
            });
            if tab.is_some() {
                answer["cookiesAttached"] = json!(cookies_attached);
            }

            if textual {
                let text = String::from_utf8_lossy(body).into_owned();
                // Only parse what could be JSON: a successful parse of some other body would be a coincidence, not data.
                let might_be_json = content_type.to_ascii_lowercase().contains("json") || sniffs_textual(body);
                if might_be_json
                    && let Ok(value) = serde_json::from_str::<Value>(&text)
                {
                    answer["json"] = value;
                }
                answer["bodyText"] = json!(text);
            } else if total > 0 {
                answer["note"] = json!(format!(
                    "binary body ({}): not returned, only its length. Fetch it from the page if you need the bytes",
                    if content_type.is_empty() { "no content-type" } else { content_type.as_str() }
                ));
            }

            if truncated {
                let cut = format!("body cut at maxBytes ({max_bytes} bytes); raise maxBytes (limit {MAX_MAX_BYTES}) to see more");
                match answer.get_mut("note") {
                    Some(Value::String(note)) => {
                        note.push_str("; ");
                        note.push_str(&cut);
                    }
                    _ => answer["note"] = json!(cut),
                }
            }
            if ceiling_hit {
                answer["note"] = json!(format!("stopped reading at {READ_CEILING} bytes; byteLength is what was read, not the whole body"));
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

    fn pairs(raw: &str) -> Vec<(String, String)> {
        cookie_pairs(
            &serde_json::from_str::<Value>(raw)
                .map(|value| value.as_array().cloned().unwrap_or_default())
                .unwrap_or_default(),
        )
    }

    #[test]
    fn only_http_and_https_are_accepted() {
        assert_eq!(request_url("https://api.example.com/x").unwrap().host_str(), Some("api.example.com"));
        assert_eq!(request_url("  http://localhost:8080/  ").unwrap().port(), Some(8080));
        for refused in ["file:///etc/passwd", "data:text/plain,hi", "chrome://settings", "blob:https://a.test/1234", "javascript:alert(1)", "about:blank"] {
            let error = request_url(refused).unwrap_err().to_string();
            assert!(error.contains("http(s)"), "{refused} → {error}");
        }
        assert!(request_url("").is_err());
        assert!(request_url("api.example.com/x").is_err());
    }

    #[test]
    fn text_is_returned_only_for_readable_types() {
        for textual in [
            "text/html; charset=utf-8",
            "TEXT/PLAIN",
            "application/json",
            "application/json; charset=utf-8",
            "application/ld+json",
            "application/problem+json",
            "application/xml",
            "image/svg+xml",
            "application/xhtml+xml",
            "application/javascript",
            "application/x-www-form-urlencoded",
            "multipart/form-data; boundary=x",
        ] {
            assert!(is_textual(textual), "{textual} should be text");
        }
        for binary in ["image/png", "application/octet-stream", "application/pdf", "font/woff2", "application/zip", "video/mp4", ""] {
            assert!(!is_textual(binary), "{binary} should not be text");
        }
    }

    #[test]
    fn missing_content_type_is_sniffed_from_the_first_byte() {
        assert!(sniffs_textual(b"  {\"a\":1}"));
        assert!(sniffs_textual(b"\n[\n1]"));
        assert!(sniffs_textual(b"<html>"));
        assert!(!sniffs_textual(b"\x89PNG\r\n"));
        assert!(!sniffs_textual(b""));
        assert!(!sniffs_textual(b"   "));
    }

    #[test]
    fn bodies_are_cut_at_max_bytes() {
        let (body, cut) = take_within(b"0123456789", 4);
        assert_eq!(body, b"0123");
        assert!(cut);
        let (body, cut) = take_within(b"0123", 4);
        assert_eq!(body, b"0123");
        assert!(!cut);
        assert!(!take_within(b"", 4).1);
    }

    #[test]
    fn json_body_sets_content_type_once() {
        let prepared = prepare(&[], None, Some(&json!({ "a": 1 }))).unwrap();
        assert_eq!(prepared.headers.get(CONTENT_TYPE).unwrap(), "application/json");
        assert_eq!(prepared.body.unwrap(), br#"{"a":1}"#);

        let prepared = prepare(&[("Content-Type".into(), "application/vnd.api+json".into())], None, Some(&json!({}))).unwrap();
        assert_eq!(prepared.headers.get(CONTENT_TYPE).unwrap(), "application/vnd.api+json");

        let prepared = prepare(&[], Some("a=1"), None).unwrap();
        assert_eq!(prepared.headers.get(CONTENT_TYPE).unwrap(), "text/plain; charset=utf-8");
        assert_eq!(prepared.body.unwrap(), b"a=1");

        // json wins over body, and the empty case has no body at all.
        let prepared = prepare(&[], Some("ignored"), Some(&json!([1]))).unwrap();
        assert_eq!(prepared.body.unwrap(), b"[1]");
        assert!(prepare(&[], None, None).unwrap().body.is_none());
    }

    #[test]
    fn headers_are_validated_with_a_usable_message() {
        let error = prepare(&[("bad name".into(), "v".into())], None, None).unwrap_err().to_string();
        assert!(error.contains("bad name"), "{error}");
        let error = prepare(&[("x-test".into(), "a\nb".into())], None, None).unwrap_err().to_string();
        assert!(error.contains("x-test"), "{error}");
    }

    #[test]
    fn cookies_merge_into_one_header_and_never_override_the_caller() {
        let cookies = pairs(r#"[{"name":"sid","value":"abc"},{"name":"theme","value":"dark"},{"name":"","value":"dropped"},{"name":"empty"}]"#);
        assert_eq!(cookies.len(), 3);
        let header = cookie_header(&cookies).unwrap();
        assert_eq!(header, "sid=abc; theme=dark; empty=");

        let mut headers = HeaderMap::new();
        assert_eq!(attach_cookie(&mut headers, Some(&header)), 3);
        assert_eq!(headers.get(COOKIE).unwrap(), "sid=abc; theme=dark; empty=");

        let mut explicit = HeaderMap::new();
        explicit.insert(COOKIE, HeaderValue::from_static("mine=1"));
        assert_eq!(attach_cookie(&mut explicit, Some("sid=abc")), 0);
        assert_eq!(explicit.get(COOKIE).unwrap(), "mine=1");

        let mut none = HeaderMap::new();
        assert_eq!(attach_cookie(&mut none, cookie_header(&[]).as_deref()), 0);
        assert!(none.get(COOKIE).is_none());
    }

    #[test]
    fn limits_are_clamped_to_what_the_description_promises() {
        assert_eq!(clamp(None, DEFAULT_TIMEOUT_MS, MIN_TIMEOUT_MS, MAX_TIMEOUT_MS), 20_000);
        assert_eq!(clamp(Some(1), DEFAULT_TIMEOUT_MS, MIN_TIMEOUT_MS, MAX_TIMEOUT_MS), 1_000);
        assert_eq!(clamp(Some(999_999), DEFAULT_TIMEOUT_MS, MIN_TIMEOUT_MS, MAX_TIMEOUT_MS), 120_000);
        assert_eq!(clamp(None, DEFAULT_MAX_BYTES, MIN_MAX_BYTES, MAX_MAX_BYTES), 2_097_152);
        assert_eq!(clamp(Some(1), DEFAULT_MAX_BYTES, MIN_MAX_BYTES, MAX_MAX_BYTES), 1_024);
        assert_eq!(clamp(Some(u64::MAX), DEFAULT_MAX_BYTES, MIN_MAX_BYTES, MAX_MAX_BYTES), 8_388_608);
    }

    #[test]
    fn schema_requires_only_the_url() {
        let spec = RequestTool.spec();
        assert_eq!(spec.name, "request");
        let required = spec.input_schema["required"].as_array().unwrap();
        assert_eq!(required.len(), 1);
        assert_eq!(required[0], "url");
        assert!(spec.input_schema["properties"]["tab"]["description"].as_str().unwrap().contains("Optional"));
    }

    #[test]
    fn redirects_are_detected_by_resource_not_by_string() {
        let original = request_url("https://a.test").unwrap();
        let normalised = request_url("https://a.test/").unwrap();
        assert!(!was_redirected(&original, &normalised));
        let moved = request_url("https://a.test/login").unwrap();
        assert!(was_redirected(&original, &moved));
    }
}
