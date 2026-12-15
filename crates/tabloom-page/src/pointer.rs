//! The agent pointer: a cursor, a reticle and a status chip drawn inside the page the agent is
//! working on, so a person watching the tab sees where it aims, what it clicks, what it types
//! and what it is doing.
//!
//! The overlay lives in tabloom's isolated world of the main frame: the shadow root it appends is
//! real DOM and therefore visible, while its global stays invisible to the page. It is installed
//! lazily on the first call after each navigation, and every call is best effort — an overlay
//! must never fail an action, cost a page its reply, or leak into what the page can observe.
//!
//! Ported from Sitegeist's `browser/pointer.ts`; the page side is `js/pointer.js`.

use std::sync::OnceLock;
use std::time::Duration;

use serde_json::json;

use crate::human::Point;
use crate::page::TabPage;

const POINTER_JS: &str = include_str!("../js/pointer.js");

/// Bump with `js/pointer.js` so a document holding an older overlay replaces it.
const VERSION: i64 = 5;

/// An overlay this busy must not stall input: a page that is slow to evaluate gets dropped.
const BUDGET: Duration = Duration::from_millis(250);

/// On by default; `TABLOOM_POINTER=0` (or `off`) turns the overlay off for this relay process.
pub fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| match std::env::var("TABLOOM_POINTER") {
        Ok(value) => !(value.trim().is_empty() || value.eq_ignore_ascii_case("0") || value.eq_ignore_ascii_case("off")),
        Err(_) => true,
    })
}

/// Runs `body` against the page-side pointer API in the main frame's world, installing the
/// overlay first when the document does not carry this version. Never fails.
async fn drive(page: &TabPage, body: &str) {
    if !enabled() {
        return;
    }
    let frame = page.main_frame();
    let expression = format!(
        "(() => {{ if (!globalThis.__tabloomPointer || globalThis.__tabloomPointer.version !== {VERSION}) {{ {POINTER_JS} }} \
         const p = globalThis.__tabloomPointer; if (!p) return false; {body} return true; }})()"
    );
    let sent = async {
        let world = page.world(&frame).await?;
        let evaluated = page
            .send_raw(
                "Runtime.evaluate",
                json!({ "expression": expression, "contextId": world.context_id, "returnByValue": true }),
                world.session.as_deref(),
            )
            .await?;
        if evaluated.get("exceptionDetails").is_some() {
            // The page removed or replaced the overlay mid-run: drop it and rebuild on the next call.
            let _ = page
                .send_raw(
                    "Runtime.evaluate",
                    json!({ "expression": "globalThis.__tabloomPointer && globalThis.__tabloomPointer.remove()", "contextId": world.context_id }),
                    world.session.as_deref(),
                )
                .await;
        }
        Ok::<(), anyhow::Error>(())
    };
    let _ = tokio::time::timeout(BUDGET, sent).await;
}

/// Moves the pointer to a page point. Awaited before the input lands so a watcher sees the
/// cursor arrive where the click is about to happen.
pub async fn travel(page: &TabPage, at: Point) {
    drive(page, &format!("p.move({:.0}, {:.0});", at.x, at.y)).await;
}

/// A click ripple at the point the input was dispatched.
pub async fn click(page: &TabPage, at: Point, button: &str) {
    drive(page, &format!("p.click({:.0}, {:.0}, {});", at.x, at.y, json!(button))).await;
}

/// A keycap near the cursor showing what is being typed.
pub async fn key(page: &TabPage, text: &str) {
    drive(page, &format!("p.key({});", json!(text))).await;
}

/// Says what the agent is doing on this tab. Non-positional work docks the chip in the corner;
/// `sticky` keeps it until another status replaces it (work with no known duration).
pub async fn status(page: &TabPage, text: &str, sticky: bool) {
    drive(page, &format!("p.status({}, {sticky}, true);", json!(text))).await;
}

/// Prints the snapshot ref the agent locked onto, on the reticle around the element.
pub async fn badge(page: &TabPage, reference: &str, role: &str, name: &str) {
    drive(page, &format!("p.badge({}, {}, {});", json!(reference), json!(role), json!(name))).await;
}

pub async fn hide(page: &TabPage) {
    drive(page, "p.hide();").await;
}

pub async fn show(page: &TabPage) {
    drive(page, "p.show();").await;
}

/// Hides the overlay, runs `work` (a screenshot, which must not contain the cursor), then
/// brings it back.
pub async fn without<T, F: std::future::Future<Output = anyhow::Result<T>>>(page: &TabPage, work: F) -> anyhow::Result<T> {
    if !enabled() {
        return work.await;
    }
    hide(page).await;
    let result = work.await;
    show(page).await;
    result
}

/// Takes the overlay off the page entirely (a tab going back to the user).
pub async fn remove(page: &TabPage) {
    drive(page, "p.remove();").await;
}

/// Pulses the corner mark while a page tool is running. Independent of the `waiting` (blue)
/// state the relay sets on `handoff`, so a tool call during a handoff cannot clear it.
pub async fn busy(page: &TabPage, on: bool) {
    drive(page, &format!("p.busy({on});")).await;
}

/// Hides or shows the overlay through raw CDP, with no `TabPage` in hand: the element is real
/// DOM even though its API lives in the isolated world. Used by captures, which must not
/// contain the cursor the agent is standing on.
///
/// A hide carries its own expiry: if the caller never returns (an error between hide and show),
/// the cursor comes back on its own instead of vanishing for the rest of the session.
pub async fn set_visible_raw(cdp: &dyn tabloom_core::Cdp, visible: bool) {
    if !enabled() {
        return;
    }
    let expression = if visible {
        "(() => { const el = document.getElementById('tabloom-agent-cursor'); if (!el) return; \
         clearTimeout(el.__tabloomHide); el.style.display = ''; })()"
    } else {
        "(() => { const el = document.getElementById('tabloom-agent-cursor'); if (!el) return; \
         el.style.display = 'none'; clearTimeout(el.__tabloomHide); \
         el.__tabloomHide = setTimeout(() => { el.style.display = ''; }, 4000); })()"
    };
    let _ = tokio::time::timeout(BUDGET, cdp.send("Runtime.evaluate", json!({ "expression": expression }), None)).await;
}

/// The value of `__tabloomPointer.version` in the page, or None when nothing is installed.
/// Test hook: reads what a real document ended up with.
pub async fn installed_version(page: &TabPage) -> Option<i64> {
    let frame = page.main_frame();
    let world = page.world(&frame).await.ok()?;
    let evaluated = page
        .send_raw(
            "Runtime.evaluate",
            json!({ "expression": "globalThis.__tabloomPointer ? globalThis.__tabloomPointer.version : null", "contextId": world.context_id, "returnByValue": true }),
            world.session.as_deref(),
        )
        .await
        .ok()?;
    evaluated["result"].as_i64()
}

#[cfg(test)]
mod tests {
    use super::{POINTER_JS, VERSION};

    #[test]
    fn the_overlay_is_idempotent_and_leaves_no_page_global() {
        assert!(POINTER_JS.contains("tabloom-agent-cursor"));
        assert!(POINTER_JS.contains("__tabloomPointer"));
        // The installer guards on the version the driver checks, or a stale overlay survives.
        assert!(POINTER_JS.contains(&format!("const VERSION = {VERSION};")));
        assert!(!POINTER_JS.contains("sourceURL"));
        // It must never steal a click from the page.
        assert!(POINTER_JS.contains("pointer-events:none"));
    }
}
