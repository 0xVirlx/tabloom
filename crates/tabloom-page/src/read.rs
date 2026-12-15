//! Reading tools: `find` greps the last snapshot without re-capturing (so its refs stay valid), `read_page` reads
//! the page as ordered blocks with stable refs for its controls, `read_all` reads the whole document with pagination,
//! and `text`/`html` read one element. The page side lives in js/helpers.js (readPage, readAll, pageText, pageHtml).

use anyhow::{Result, anyhow, bail};
use serde_json::{Map, Value, json};

use crate::page::v;
use crate::snapshot::{format_line, find_lines, find_lines_regex};
use crate::state::RefTarget;
use crate::target;
use crate::tools::{Ctx, json_output, str_arg};

/// read_page's default and text/html's default, as Sitegeist's read_page and text.
pub const DEFAULT_PAGE_CHARS: usize = 20_000;
pub const DEFAULT_TEXT_CHARS: usize = 12_000;
pub const DEFAULT_HTML_CHARS: usize = 200_000;
pub const DEFAULT_ALL_CHARS: usize = 40_000;
/// One read never builds or transfers more than this; the rest is paginated.
const MAX_CHARS: usize = 1_000_000;

pub fn int_arg(args: &Value, key: &str, default: usize) -> usize {
    args.get(key).and_then(Value::as_u64).map(|n| n as usize).unwrap_or(default).clamp(1, MAX_CHARS)
}

pub fn offset_arg(args: &Value) -> usize {
    args.get("offset").and_then(Value::as_u64).map(|n| n as usize).unwrap_or(0)
}

/// A document slice at a character offset, cut at a line boundary when one is close inside the budget. Every read
/// reports the same bookkeeping: how long the document is, where the slice starts and ends, and how much was left
/// out, so a caller can resume with `offset`.
pub struct Sliced {
    pub text: String,
    pub total: usize,
    pub offset: usize,
    pub next: Option<usize>,
    pub omitted: usize,
}

pub fn slice_chars(full: &str, max_chars: usize, offset: usize) -> Sliced {
    let total = full.chars().count();
    let offset = offset.min(total);
    let mut text: String = full.chars().skip(offset).take(max_chars).collect();
    let mut end = offset + text.chars().count();
    if end < total
        && let Some(newline) = text.rfind('\n')
    {
        let kept = text[..newline].chars().count();
        // Only honour a newline late in the budget: cutting at 10% would waste most of the read.
        if kept > max_chars * 6 / 10 {
            text.truncate(newline);
            end = offset + kept;
        }
    }
    Sliced { text, total, offset, next: (end < total).then_some(end), omitted: total.saturating_sub(end) }
}

/// `page` (1-based, inclusive) or a comma/whitespace separated list such as `1-5,8,10-`.
pub fn parse_pages(spec: &str, page_count: usize) -> Result<Vec<usize>> {
    let spec = spec.trim();
    if spec.is_empty() || spec.eq_ignore_ascii_case("all") || spec == "*" {
        return Ok((1..=page_count).collect());
    }
    let mut pages: Vec<usize> = Vec::new();
    for part in spec.split([',', ' ', ';']).map(str::trim).filter(|part| !part.is_empty()) {
        let (start, end) = match part.split_once('-') {
            Some((start, end)) => {
                let start = if start.trim().is_empty() { 1 } else { start.trim().parse::<usize>().map_err(|_| anyhow!("Invalid page range {part:?}: pass pages like \"1-5\", \"2,4\" or \"all\""))? };
                let end = if end.trim().is_empty() { page_count } else { end.trim().parse::<usize>().map_err(|_| anyhow!("Invalid page range {part:?}: pass pages like \"1-5\", \"2,4\" or \"all\""))? };
                (start, end)
            }
            None => {
                let page = part.parse::<usize>().map_err(|_| anyhow!("Invalid page {part:?}: pass pages like \"1-5\", \"2,4\" or \"all\""))?;
                (page, page)
            }
        };
        if start == 0 || start > end {
            bail!("Invalid page range {part:?}: pages start at 1 and a range is ascending");
        }
        if end > page_count {
            bail!("Page range {part:?} is past the end of the document ({page_count} pages)");
        }
        for page in start..=end {
            if !pages.contains(&page) {
                pages.push(page);
            }
        }
    }
    if pages.is_empty() {
        bail!("pages names no page; pass \"1-5\", \"2,4\" or \"all\"");
    }
    Ok(pages)
}

/// The tab's page, its URL/title and the main document generation.
async fn page_info(c: &Ctx) -> Result<Value> {
    let main = c.page.main_frame();
    c.page.call_value(&main, "frameInfo", vec![], false).await
}

fn tab_fields(c: &Ctx, info: &Value) -> Map<String, Value> {
    let mut out = Map::new();
    out.insert("tab".into(), json!(c.page.tab()));
    for key in ["url", "title", "contentType"] {
        if let Some(value) = info.get(key) {
            out.insert(key.into(), value.clone());
        }
    }
    out
}

/// find: grep the lines of the tab's last snapshot, keeping its refs untouched.
pub async fn find_lines_for(c: &Ctx, args: &Value) -> Result<Option<String>> {
    let query = str_arg(args, "query").map(str::trim).filter(|q| !q.is_empty()).ok_or_else(|| anyhow!("find needs a query: text to look for, or /pattern/flags"))?;
    let context = args.get("context").and_then(Value::as_i64);
    let regex = args.get("regex").and_then(Value::as_bool).unwrap_or(false);
    let lines = {
        let refs = c.tab_state.refs.lock().unwrap();
        let generation = c.page.frame(&c.page.main_frame()).map(|f| f.generation);
        if refs.tab != Some(c.page.tab()) || refs.document != generation || refs.latest.is_none() {
            bail!("find searches the last snapshot and none is valid for this page yet (or the page navigated since it): call snapshot first, then find");
        }
        let latest = refs.latest.as_ref().expect("checked above");
        latest.entries.iter().map(|entry| format_line(entry, entry.ref_id.as_deref())).collect::<Vec<_>>()
    };
    Ok(Some(if regex { find_lines_regex(&lines, query, context)? } else { find_lines(&lines, query, context)? }))
}

/// One control of a read_page block, with the ref allocated for it.
struct Control {
    id: String,
    role: String,
    name: Option<String>,
    selector: String,
}

/// The ref for an element, reused from the tab's registry when a snapshot or an earlier read already gave it one.
fn ref_for(c: &Ctx, role: &str, name: Option<&str>, selector: &str) -> String {
    let mut refs = c.tab_state.refs.lock().unwrap();
    if let Some((id, _)) = refs.selectors.iter().find(|(_, target)| target.frame.is_none() && target.selector == selector && target.role == role && target.name.as_deref() == name) {
        return id.clone();
    }
    let next = refs.next_ref.max(1);
    refs.next_ref = next + 1;
    let id = format!("e{next}");
    refs.selectors.insert(id.clone(), RefTarget { selector: selector.to_string(), role: role.to_string(), name: name.map(str::to_string), frame: None });
    id
}

/// read_page: the visible page as text blocks, controls carrying the refs a later click/fill can use.
pub async fn read_page_json(c: &Ctx, args: &Value) -> Result<Value> {
    let max_chars = int_arg(args, "maxChars", DEFAULT_PAGE_CHARS);
    let max_items = args.get("maxItems").and_then(Value::as_u64).unwrap_or(800).clamp(20, 2000);
    let main = c.page.main_frame();
    let read = c.page.call_value(&main, "readPage", vec![v(json!({ "maxChars": max_chars, "maxItems": max_items }))], false).await?;
    let blocks = read["blocks"].as_array().cloned().unwrap_or_default();
    let generation = c.page.frame(&main).map(|f| f.generation).unwrap_or(0);
    // refs are stale after a cross-document navigation: start a fresh registry instead of aliasing old ids.
    {
        let mut refs = c.tab_state.refs.lock().unwrap();
        if refs.tab != Some(c.page.tab()) || refs.document != Some(generation) {
            refs.invalidate();
            refs.tab = Some(c.page.tab());
            refs.document = Some(generation);
        }
    }

    let mut lines: Vec<String> = Vec::new();
    let mut controls: Vec<Control> = Vec::new();
    for block in &blocks {
        let kind = block["kind"].as_str().unwrap_or("paragraph");
        let text = block["text"].as_str().unwrap_or("").to_string();
        match kind {
            "heading" => {
                let level = block["level"].as_u64().unwrap_or(2).clamp(1, 6) as usize;
                lines.push(format!("{} {}", "#".repeat(level), text));
            }
            "paragraph" | "caption" | "definition" | "text" => lines.push(text),
            "pre" => lines.extend(text.lines().map(|line| format!("    {line}"))),
            "quote" => lines.extend(text.lines().map(|line| format!("> {line}"))),
            "list_item" => {
                let marker = block["marker"].as_str().unwrap_or("-");
                let depth = block["depth"].as_u64().unwrap_or(0) as usize;
                lines.push(format!("{}{marker} {text}", "  ".repeat(depth.min(6))));
            }
            "term" => lines.push(format!("{text}:")),
            "image" => lines.push(format!("[image: {text}]")),
            "separator" => lines.push("---".into()),
            "landmark" => {
                let role = block["role"].as_str().unwrap_or("region");
                if text.is_empty() { lines.push(format!("[{role}]")) } else { lines.push(format!("[{role}: {text}]")) }
            }
            "table" => {
                if !text.is_empty() {
                    lines.push(text.clone());
                }
                for row in block["rows"].as_array().cloned().unwrap_or_default() {
                    let cells: Vec<String> = row.as_array().cloned().unwrap_or_default().iter().map(|cell| cell.as_str().unwrap_or("").to_string()).collect();
                    lines.push(format!("| {} |", cells.join(" | ")));
                }
                if let Some(dropped) = block["droppedRows"].as_u64() {
                    lines.push(format!("| ... {dropped} more rows |"));
                }
            }
            "control" => {
                let role = block["role"].as_str().unwrap_or("control");
                let selector = block["selector"].as_str().unwrap_or("").to_string();
                let name = block["text"].as_str().map(str::to_string).filter(|name| !name.is_empty());
                if selector.is_empty() {
                    lines.push(format!("- {role} {}", name.unwrap_or_default()).trim_end().to_string());
                    continue;
                }
                let id = ref_for(c, role, name.as_deref(), &selector);
                let mut line = format!("- {role}");
                if let Some(name) = name.as_deref() {
                    line.push_str(&format!(" \"{name}\""));
                }
                line.push_str(&format!(" [ref={id}]"));
                if let Some(value) = block["value"].as_str() {
                    line.push_str(&format!(" = \"{value}\""));
                }
                if let Some(checked) = block["checked"].as_bool() {
                    line.push_str(if checked { " (checked)" } else { " (unchecked)" });
                }
                if let Some(href) = block["href"].as_str() {
                    line.push_str(&format!(" -> {href}"));
                }
                lines.push(line);
                controls.push(Control { id, role: role.to_string(), name, selector });
            }
            _ => {
                if !text.is_empty() {
                    lines.push(text);
                }
            }
        }
    }
    remember(c, &controls).await;

    let full = lines.join("\n");
    let sliced = slice_chars(&full, max_chars, 0);
    let info = page_info(c).await.unwrap_or(Value::Null);
    let mut out = tab_fields(c, &info);
    out.insert("text".into(), json!(sliced.text));
    out.insert("blocks".into(), json!(blocks.len()));
    out.insert("controls".into(), json!(controls.len()));
    out.insert("refs".into(), json!(controls.iter().map(|control| json!({ "ref": control.id, "role": control.role, "name": control.name })).collect::<Vec<_>>()));
    out.insert("chars".into(), json!(sliced.text.chars().count()));
    out.insert("totalChars".into(), json!(sliced.total));
    out.insert("truncated".into(), json!(sliced.omitted > 0 || read["omitted"].as_u64().unwrap_or(0) > 0));
    out.insert("omitted".into(), json!(sliced.omitted));
    if let Some(omitted) = read["omitted"].as_u64().filter(|n| *n > 0) {
        out.insert("blocksOmitted".into(), json!(omitted));
    }
    if sliced.omitted > 0 || read["omitted"].as_u64().unwrap_or(0) > 0 {
        out.insert("hint".into(), json!("the read was cut: raise maxChars, or use read_all (offset/nextOffset) or text (selector/maxChars/offset) for the rest"));
    }
    Ok(Value::Object(out))
}

/// read_all: the whole visible text, with the outline, landmarks and links, paginated by character offset.
pub async fn read_all_json(c: &Ctx, args: &Value) -> Result<Value> {
    let max_chars = int_arg(args, "maxChars", DEFAULT_ALL_CHARS);
    let offset = offset_arg(args);
    let main = c.page.main_frame();
    let read = c.page.call_value(&main, "readAll", vec![v(json!({ "maxChars": max_chars, "offset": offset }))], false).await?;
    let mut out = tab_fields(c, &read);
    let text = read["text"].as_str().unwrap_or("").to_string();
    let total = read["totalChars"].as_u64().unwrap_or(text.chars().count() as u64);
    // The page cut by UTF-16 units; report the same counter it used so offset/nextOffset always resume exactly.
    let start = read["offset"].as_u64().unwrap_or(offset as u64) as usize;
    let end = start + text.encode_utf16().count();
    let next = read["nextOffset"].as_u64().map(|n| n as usize);
    out.insert("text".into(), json!(text));
    out.insert("chars".into(), json!(text.encode_utf16().count()));
    out.insert("offset".into(), json!(start));
    out.insert("totalChars".into(), json!(total));
    out.insert("nextOffset".into(), json!(next));
    out.insert("truncated".into(), json!(next.is_some()));
    out.insert("omitted".into(), json!((total as usize).saturating_sub(end)));
    if next.is_some() {
        out.insert("hint".into(), json!("call read_all again with offset = nextOffset to continue"));
    }
    Ok(Value::Object(out))
}

/// text: the visible text of the page or of a selector, paginated like read_all.
pub async fn text_json(c: &Ctx, args: &Value) -> Result<Value> {
    let selector = str_arg(args, "selector").unwrap_or("").to_string();
    let max_chars = int_arg(args, "maxChars", DEFAULT_TEXT_CHARS);
    let offset = offset_arg(args);
    let main = c.page.main_frame();
    let read = c.page.call_value(&main, "pageText", vec![v(&selector), v(max_chars), v(offset)], false).await?;
    let mut out = tab_fields(c, &read);
    let text = read["text"].as_str().unwrap_or("").to_string();
    let total = read["totalChars"].as_u64().unwrap_or(0) as usize;
    let start = read["offset"].as_u64().unwrap_or(offset as u64) as usize;
    let end = start + text.encode_utf16().count();
    let next = read["nextOffset"].as_u64().map(|n| n as usize);
    out.insert("selector".into(), json!(if selector.is_empty() { Value::Null } else { json!(selector) }));
    out.insert("text".into(), json!(text));
    out.insert("chars".into(), json!(read["text"].as_str().map(|t| t.len()).unwrap_or(0)));
    out.insert("totalChars".into(), json!(total));
    out.insert("offset".into(), json!(start));
    out.insert("nextOffset".into(), json!(next));
    out.insert("truncated".into(), json!(next.is_some()));
    out.insert("omitted".into(), json!(total.saturating_sub(end)));
    if next.is_some() {
        out.insert("hint".into(), json!("call text again with offset = nextOffset to continue"));
    }
    Ok(Value::Object(out))
}

/// html: the outer HTML of the page or of a selector, cut at maxChars.
pub async fn html_json(c: &Ctx, args: &Value) -> Result<Value> {
    let selector = str_arg(args, "selector").unwrap_or("").to_string();
    let max_chars = int_arg(args, "maxChars", DEFAULT_HTML_CHARS);
    let main = c.page.main_frame();
    let read = c.page.call_value(&main, "pageHtml", vec![v(&selector), v(max_chars)], false).await?;
    let mut out = tab_fields(c, &read);
    out.insert("selector".into(), json!(if selector.is_empty() { Value::Null } else { json!(selector) }));
    out.insert("html".into(), read["html"].clone());
    out.insert("chars".into(), json!(read["html"].as_str().map(|text| text.encode_utf16().count()).unwrap_or(0)));
    out.insert("totalChars".into(), read["totalChars"].clone());
    out.insert("truncated".into(), read["truncated"].clone());
    out.insert("omitted".into(), read["omitted"].clone());
    if read["truncated"].as_bool().unwrap_or(false) {
        out.insert("hint".into(), json!("the HTML was cut at maxChars; use selector to read one element"));
    }
    Ok(Value::Object(out))
}

/// Tells each frame's world which element each ref means, so a ref keeps pointing at that element even when a
/// lookalike is inserted before it (the same step snapshots take).
async fn remember(c: &Ctx, controls: &[Control]) {
    if controls.is_empty() {
        return;
    }
    let list: Vec<Value> = controls
        .iter()
        .map(|control| {
            let checked_role = target::aria_role(&control.role).then(|| control.role.clone());
            let checked_name = if checked_role.is_some() { control.name.clone() } else { None };
            json!({ "id": control.id, "role": checked_role, "name": checked_name, "selector": control.selector })
        })
        .collect();
    let injected = controls.iter().any(|control| control.selector.contains(" >> "));
    let main = c.page.main_frame();
    let _ = tokio::time::timeout(std::time::Duration::from_secs(2), c.page.call_value(&main, "rememberRefs", vec![v(list)], injected)).await;
}

// Tool entry points: the tab's page model comes from the tab state, as every page tool does.

pub async fn find(ctx: tabloom_core::ToolContext, args: Value) -> Result<tabloom_core::ToolOutput> {
    let c = crate::tools::open(&ctx, &args).await?;
    Ok(tabloom_core::ToolOutput::text(find_lines_for(&c, &args).await?.unwrap_or_default()))
}

pub async fn read_page(ctx: tabloom_core::ToolContext, args: Value) -> Result<tabloom_core::ToolOutput> {
    let c = crate::tools::open(&ctx, &args).await?;
    Ok(json_output(read_page_json(&c, &args).await?))
}

pub async fn read_all(ctx: tabloom_core::ToolContext, args: Value) -> Result<tabloom_core::ToolOutput> {
    let c = crate::tools::open(&ctx, &args).await?;
    Ok(json_output(read_all_json(&c, &args).await?))
}

pub async fn text(ctx: tabloom_core::ToolContext, args: Value) -> Result<tabloom_core::ToolOutput> {
    let c = crate::tools::open(&ctx, &args).await?;
    Ok(json_output(text_json(&c, &args).await?))
}

pub async fn html(ctx: tabloom_core::ToolContext, args: Value) -> Result<tabloom_core::ToolOutput> {
    let c = crate::tools::open(&ctx, &args).await?;
    Ok(json_output(html_json(&c, &args).await?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slices_and_paginates_on_character_boundaries() {
        let full = "uno\ndos\ntres\ncuatro\n";
        let first = slice_chars(full, 8, 0);
        assert_eq!(first.offset, 0);
        assert_eq!(first.total, full.chars().count());
        assert!(first.text.chars().count() <= 8);
        assert!(first.next.is_some(), "a cut read says where to continue");
        // Cutting at a newline: the text never ends mid-line when a late newline exists.
        assert!(!first.text.ends_with(' '));
        let rest = slice_chars(full, 100, first.next.unwrap());
        assert_eq!(rest.next, None);
        assert_eq!(rest.omitted, 0);
        assert!(first.omitted > 0);
    }

    #[test]
    fn an_offset_past_the_end_is_an_empty_read() {
        let sliced = slice_chars("corto", 10, 99);
        assert_eq!(sliced.text, "");
        assert_eq!(sliced.next, None);
        assert_eq!(sliced.omitted, 0);
    }

    #[test]
    fn slices_multibyte_text_without_splitting_it() {
        let full = "ñandú 🐦 tabloom";
        let sliced = slice_chars(full, 3, 0);
        assert_eq!(sliced.text, "ñan");
        assert_eq!(sliced.next, Some(3));
    }

    #[test]
    fn page_specs_are_parsed_like_a_human_writes_them() {
        assert_eq!(parse_pages("all", 4).unwrap(), vec![1, 2, 3, 4]);
        assert_eq!(parse_pages("", 3).unwrap(), vec![1, 2, 3]);
        assert_eq!(parse_pages("2", 5).unwrap(), vec![2]);
        assert_eq!(parse_pages("1-3", 5).unwrap(), vec![1, 2, 3]);
        assert_eq!(parse_pages("3-", 4).unwrap(), vec![3, 4]);
        assert_eq!(parse_pages("-2", 4).unwrap(), vec![1, 2]);
        assert_eq!(parse_pages("2,2,4", 4).unwrap(), vec![2, 4], "repeats collapse, order is kept");
        assert!(parse_pages("0", 4).is_err());
        assert!(parse_pages("5", 4).is_err(), "past the end");
        assert!(parse_pages("3-1", 4).is_err(), "descending");
        assert!(parse_pages("dos", 4).is_err());
    }
}
