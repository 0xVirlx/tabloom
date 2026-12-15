//! PDF reading: Chrome's viewer keeps a PDF out of the tab DOM, so tabloom fetches the document's bytes and extracts
//! its text in Rust (pdf-extract, a lopdf-based parser) instead of the page's pdf.js. Bytes come from CDP first
//! (`Network.loadNetworkResource`, the same mechanism DevTools uses, which sends the user's cookies), then from a
//! same-origin `fetch` in tabloom's isolated world when the relay refuses the CDP route (read-only tabs).

use anyhow::{Result, anyhow, bail};
use serde_json::{Map, Value, json};

use crate::read::{int_arg, offset_arg, parse_pages, slice_chars};
use crate::tools::{Ctx, json_output};

/// Reading a whole document in one call is a mistake the tool should refuse instead of exhausting memory.
const MAX_PDF_BYTES: usize = 40 * 1024 * 1024;
const DEFAULT_PDF_CHARS: usize = 20_000;
/// One `IO.read` chunk.
const READ_CHUNK: usize = 1 << 20;

/// A `.pdf` path (query/fragment included, as Sitegeist does) or a document Chrome reports as a PDF.
pub fn looks_like_pdf(url: &str, content_type: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or(url).to_ascii_lowercase();
    // A `.pdf` file, an arxiv-style `/pdf/<id>` route, or the server saying so: any of the three.
    let by_path = path.ends_with(".pdf") || path.ends_with("/pdf") || path.contains("/pdf/");
    by_path || content_type.to_ascii_lowercase().starts_with("application/pdf")
}

pub async fn pdf(ctx: tabloom_core::ToolContext, args: Value) -> Result<tabloom_core::ToolOutput> {
    let c = crate::tools::open(&ctx, &args).await?;
    let args = &args;
    pdf_json(&c, args).await
}

async fn pdf_json(c: &Ctx, args: &Value) -> Result<tabloom_core::ToolOutput> {
    let main = c.page.main_frame();
    let info = c.page.call_value(&main, "frameInfo", vec![], false).await?;
    let url = info["url"].as_str().unwrap_or("").to_string();
    let content_type = info["contentType"].as_str().unwrap_or("").to_string();
    if url.is_empty() || url == "about:blank" {
        bail!("this tab has no document to read (its URL is {url:?}); open the PDF with navigate first");
    }
    if !looks_like_pdf(&url, &content_type) {
        bail!("this tab is not a PDF ({url}, content type {content_type}); use read_page, read_all or text for HTML pages");
    }
    let bytes = fetch(&c.page, &url).await?;
    if bytes.is_empty() {
        bail!("tabloom fetched {url} but got no bytes; the page may still be loading, try again");
    }
    if bytes.len() > MAX_PDF_BYTES {
        bail!("the PDF is too large to read ({} MB; limit {} MB)", bytes.len() / (1024 * 1024), MAX_PDF_BYTES / (1024 * 1024));
    }
    // pdf_extract reads a whole document in one pass, which is why the per-page split is applied afterwards.
    let pages = pdf_extract::extract_text_from_mem_by_pages(&bytes).map_err(|error| {
        anyhow!("tabloom could not parse the PDF at {url} ({error}); the document may be encrypted, corrupt or use a format pdf-extract does not support")
    })?;
    if pages.is_empty() {
        bail!("the PDF at {url} has no pages tabloom could parse");
    }
    let spec = args.get("pages").and_then(Value::as_str).map(str::trim).filter(|spec| !spec.is_empty());
    let selected = parse_pages(spec.unwrap_or("all"), pages.len())?;
    let max_chars = int_arg(args, "maxChars", DEFAULT_PDF_CHARS);
    let offset = offset_arg(args);

    let mut lines: Vec<String> = Vec::new();
    let mut readable = 0usize;
    for page in &selected {
        let text = pages[page - 1].replace("\r\n", "\n");
        let text = text.trim();
        lines.push(format!("--- page {page} ---"));
        if text.is_empty() {
            lines.push("(no extractable text on this page)".into());
        } else {
            readable += 1;
            lines.push(text.to_string());
        }
    }
    if readable == 0 {
        bail!(
            "the PDF at {url} has no extractable text on pages {}: it is probably a scan without a text layer. Screenshot the pages to read them, or ask the user for a text version",
            selected.iter().map(usize::to_string).collect::<Vec<_>>().join(", ")
        );
    }
    let full = lines.join("\n\n");
    let sliced = slice_chars(&full, max_chars, offset);
    let mut out = Map::new();
    out.insert("tab".into(), json!(c.page.tab()));
    out.insert("url".into(), json!(url));
    if let Some(title) = info.get("title") {
        out.insert("title".into(), title.clone());
    }
    out.insert("pdf".into(), json!(true));
    out.insert("pages".into(), json!(selected));
    out.insert("pageCount".into(), json!(pages.len()));
    out.insert("text".into(), json!(sliced.text));
    out.insert("chars".into(), json!(sliced.text.chars().count()));
    out.insert("totalChars".into(), json!(sliced.total));
    out.insert("offset".into(), json!(sliced.offset));
    out.insert("nextOffset".into(), json!(sliced.next));
    out.insert("truncated".into(), json!(sliced.next.is_some()));
    out.insert("omitted".into(), json!(sliced.omitted));
    if sliced.next.is_some() {
        out.insert("hint".into(), json!("call pdf again with offset = nextOffset to continue"));
    }
    Ok(json_output(Value::Object(out)))
}

/// The PDF's bytes: CDP with credentials first, a same-origin page fetch as the fallback.
async fn fetch(page: &std::sync::Arc<crate::page::TabPage>, url: &str) -> Result<Vec<u8>> {
    let mut failures: Vec<String> = Vec::new();
    match load_network_resource(page, url).await {
        Ok(bytes) if !bytes.is_empty() => return Ok(bytes),
        Ok(_) => failures.push("CDP returned no data".into()),
        Err(error) => failures.push(format!("CDP: {error}")),
    }
    match fetch_in_page(page, url).await {
        Ok(bytes) if !bytes.is_empty() => return Ok(bytes),
        Ok(_) => failures.push("the page returned no data".into()),
        Err(error) => failures.push(format!("page fetch: {error}")),
    }
    bail!(
        "tabloom could not read the PDF at {url} ({}). Open the tab without readOnly, or download the file first",
        failures.join("; ")
    )
}

async fn load_network_resource(page: &std::sync::Arc<crate::page::TabPage>, url: &str) -> Result<Vec<u8>> {
    let main = page.main_frame();
    let frame = page.frame(&main).map(|frame| frame.id).unwrap_or(main);
    let result = page
        .send("Network.loadNetworkResource", json!({ "frameId": frame, "url": url, "options": { "disableCache": false, "includeCredentials": true } }), None)
        .await?;
    let resource = &result["resource"];
    if resource["success"].as_bool() != Some(true) {
        bail!(
            "{}",
            resource["netErrorName"]
                .as_str()
                .map(str::to_string)
                .or_else(|| resource["httpStatusCode"].as_i64().map(|status| format!("HTTP {status}")))
                .unwrap_or_else(|| "the load failed".into())
        );
    }
    let handle = resource["stream"].as_str().ok_or_else(|| anyhow!("the resource came back without a stream"))?;
    let mut bytes = Vec::new();
    // Some CDP builds hand the chunks back as base64 text without setting `base64Encoded`; keeping the raw text
    // lets us notice afterwards instead of feeding `JVBERi0...` to the PDF parser and calling it corrupt.
    let mut raw_text: Option<String> = None;
    loop {
        let chunk = page.send("IO.read", json!({ "handle": handle, "size": READ_CHUNK }), None).await?;
        if chunk["base64Encoded"].as_bool().unwrap_or(false) {
            use base64::Engine;
            let data = base64::engine::general_purpose::STANDARD
                .decode(chunk["data"].as_str().unwrap_or(""))
                .map_err(|error| anyhow!("the PDF stream was not valid base64: {error}"))?;
            bytes.extend_from_slice(&data);
        } else if let Some(text) = chunk["data"].as_str() {
            bytes.extend_from_slice(text.as_bytes());
            raw_text.get_or_insert_with(String::new).push_str(text);
        }
        if bytes.len() > MAX_PDF_BYTES {
            bail!("the PDF stream is larger than {} MB", MAX_PDF_BYTES / (1024 * 1024));
        }
        if chunk["eof"].as_bool().unwrap_or(true) {
            break;
        }
    }
    if !bytes.starts_with(b"%PDF") && let Some(text) = raw_text {
        use base64::Engine;
        if let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(text.trim())
            && decoded.starts_with(b"%PDF")
        {
            bytes = decoded;
        }
    }
    Ok(bytes)
}

/// A same-origin fetch from tabloom's isolated world: no CORS for the document's own origin, and it works in
/// read-only tabs, where the relay refuses Network.loadNetworkResource.
async fn fetch_in_page(page: &std::sync::Arc<crate::page::TabPage>, url: &str) -> Result<Vec<u8>> {
    let main = page.main_frame();
    let document = page.document(&main).await?;
    let expression = format!(
        r#"(async () => {{
  const response = await fetch({url}, {{ credentials: "include", cache: "force-cache" }})
  if (!response.ok) return {{ error: `HTTP ${{response.status}}` }}
  const buffer = await response.arrayBuffer()
  if (buffer.byteLength > {max}) return {{ error: "the PDF is larger than {mb} MB" }}
  const bytes = new Uint8Array(buffer)
  let binary = ""
  for (let i = 0; i < bytes.length; i += 0x8000) binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000))
  return {{ b64: btoa(binary) }}
}})()"#,
        url = serde_json::to_string(url)?,
        max = MAX_PDF_BYTES,
        mb = MAX_PDF_BYTES / (1024 * 1024),
    );
    let result = page
        .send(
            "Runtime.evaluate",
            json!({ "expression": expression, "contextId": document.context_id, "awaitPromise": true, "returnByValue": true }),
            document.session.as_deref(),
        )
        .await?;
    if let Some(details) = result.get("exceptionDetails") {
        bail!("{}", crate::page::exception_message(details));
    }
    let value = &result["result"]["value"];
    if let Some(error) = value["error"].as_str() {
        bail!("{error}");
    }
    let encoded = value["b64"].as_str().ok_or_else(|| anyhow!("the page returned no PDF bytes"))?;
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.decode(encoded).map_err(|error| anyhow!("the page returned invalid base64: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pdf_detection_follows_sitetabloom() {
        assert!(looks_like_pdf("https://arxiv.org/pdf/2401.00001", "text/html"));
        assert!(looks_like_pdf("https://example.com/file.PDF?x=1", "text/html"));
        assert!(looks_like_pdf("https://example.com/download/123", "application/pdf"));
        assert!(!looks_like_pdf("https://example.com/pdfviewer", "text/html"));
        assert!(!looks_like_pdf("https://example.com/", ""));
    }
}
