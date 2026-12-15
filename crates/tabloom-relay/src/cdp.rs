//! One tab's CDP connection: commands go through the extension's chrome.debugger (child sessions by their
//! sessionId), after the relay's guardrails and the tab's allowlist; events come from the tab's broadcast.

use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use tabloom_core::{Cdp, CdpError, CdpEvent, TabId};
use serde_json::{Value, json};
use tokio::sync::broadcast;

use crate::link::RpcError;
use crate::relay::Relay;

/// How long one direct screenshot may take before the tab counts as stalled: a background tab's capture waits for a
/// frame that never comes, so the wait has to be short enough to leave room for the kickstart.
const SCREENSHOT_DIRECT_TIMEOUT: Duration = Duration::from_millis(1_500);
/// The whole capture, kickstart included: past this Chromium has no surface to give and a different answer is due.
const SCREENSHOT_DEADLINE: Duration = Duration::from_secs(12);
/// Starting, acking and stopping a kickstart screencast are small commands; none may outlive the capture.
const SCREENCAST_TIMEOUT: Duration = Duration::from_secs(2);
/// What the client gets when Chromium painted nothing: it names the case so the caller can fall back on `snapshot`.
pub const BACKGROUND_FRAME_UNAVAILABLE: &str = "BACKGROUND_FRAME_UNAVAILABLE";

pub struct TabCdp {
    pub relay: Arc<Relay>,
    pub tab: TabId,
    pub events: broadcast::WeakSender<CdpEvent>,
}

fn cdp_error(error: RpcError) -> CdpError {
    match error {
        RpcError::NotConnected(_) => CdpError::Disconnected,
        RpcError::Timeout(message) => {
            let ms = message.split("after ").nth(1).and_then(|rest| rest.split("ms").next()).and_then(|n| n.trim().parse().ok());
            match ms {
                Some(ms) => CdpError::Timeout(ms),
                None => CdpError::Protocol(message),
            }
        }
        RpcError::Remote(message) if crate::relay::missing_tab(&message) || message.contains("Debugger is not attached") => CdpError::TargetClosed,
        RpcError::Remote(message) => CdpError::Protocol(message),
        RpcError::Closed(message) if message.contains("Target closed") || message.contains("crashed") => CdpError::TargetClosed,
        RpcError::Closed(_) => CdpError::Disconnected,
    }
}

impl TabCdp {
    /// Chrome doesn't announce targets the relay's own auto-attach already attached: replay them.
    fn replay_children(&self) {
        let st = self.relay.st();
        let Some(tab) = st.tabs.get(&self.tab) else { return };
        for (session, child) in &tab.children {
            let params = json!({
                "sessionId": session,
                "targetInfo": { "targetId": child.target_id, "type": child.kind, "url": child.url, "title": "", "attached": true, "canAccessOpener": false },
                "waitingForDebugger": false,
            });
            let _ = tab.events.send(CdpEvent { method: "Target.attachedToTarget".into(), params, session_id: None });
        }
    }

    /// The pages cookies and storage may be used for: this tab's, its opener's and popups', and its group's.
    fn page_urls(&self) -> Vec<String> {
        let st = self.relay.st();
        let Some(me) = st.tabs.get(&self.tab) else { return Vec::new() };
        let group = me.options.group.clone();
        st.tabs
            .values()
            .filter(|t| t.id == self.tab || t.opener == Some(self.tab) || me.opener == Some(t.id) || (group.is_some() && t.owner == crate::relay::Owner::Relay && t.options.group == group))
            .map(|t| t.url.clone())
            .collect()
    }

    /// A background tab's screenshot can wait for a frame that never comes: a tiny screencast asks the compositor for
    /// one, and a single retry inside a fixed deadline is all the coaxing this ever does. Concurrent captures on the
    /// same tab queue here instead of racing for the same surface, and the tab is never brought to the front.
    async fn screenshot(&self, params: Value) -> Result<Value, RpcError> {
        // One screenshot at a time per tab: two captures on one surface make Chrome answer neither.
        let _queued = match self.screenshot_gate() {
            Some(gate) => Some(gate.lock_owned().await),
            None => None,
        };
        let started = Instant::now();
        match self.capture(&params, SCREENSHOT_DIRECT_TIMEOUT).await {
            Ok(result) => return Ok(result),
            Err(RpcError::Timeout(message)) => crate::rlog!("screenshot.stalled", tabId = self.tab, error = message),
            Err(error) => return Err(error),
        }
        // The screencast guard stops the kickstart on every path out of here, cancellation included.
        let mut screencast = match self.recording() {
            true => None,
            false => Some(self.kickstart().await),
        };
        let remaining = SCREENSHOT_DEADLINE.saturating_sub(started.elapsed());
        let attempt = self.capture(&params, remaining).await;
        if let Some(screencast) = screencast.as_mut() {
            screencast.stop().await;
        }
        match attempt {
            Ok(result) => Ok(result),
            Err(error @ (RpcError::NotConnected(_) | RpcError::Closed(_))) => Err(error),
            Err(error) => {
                crate::rlog!("screenshot.unavailable", tabId = self.tab, error = error.to_string());
                Err(RpcError::Remote(format!(
                    "{BACKGROUND_FRAME_UNAVAILABLE}: Chromium painted no frame for tab {} in {}s, so there is nothing \
                     to capture ({error}). Its window is probably minimized, hidden or covered, and tabloom never brings \
                     a tab to the front. Take `snapshot` instead: it reads the page itself and needs no painted frame.",
                    self.tab,
                    SCREENSHOT_DEADLINE.as_secs(),
                )))
            }
        }
    }

    fn screenshot_gate(&self) -> Option<Arc<tokio::sync::Mutex<()>>> {
        self.relay.st().tabs.get(&self.tab).map(|tab| tab.screenshot_gate.clone())
    }

    /// A recording owns the tab's screencast; starting another one would take its frames away from the recording.
    fn recording(&self) -> bool {
        self.relay.st().tabs.get(&self.tab).is_some_and(|tab| tab.busy_keys.contains("recording"))
    }

    async fn capture(&self, params: &Value, timeout: Duration) -> Result<Value, RpcError> {
        self.relay.debugger(self.tab, None, "Page.captureScreenshot", params.clone(), Some(timeout)).await
    }

    /// Makes a hidden tab paint: frames the compositor sends are acked so Chrome keeps them coming, and the whole
    /// screencast is stopped by the guard, whatever happens next.
    async fn kickstart(&self) -> Screencast {
        // Armed before the first await, holding the ack task: a capture cancelled while `startScreencast` is in flight
        // drops this guard, and a guard built only after that await existed would drop the JoinHandle without aborting
        // the task (dropping a handle does not cancel it) and never stop the screencast it left running.
        let mut screencast = Screencast { relay: self.relay.clone(), tab: self.tab, acks: None, armed: true };
        if let Some(sender) = self.events.upgrade() {
            let mut frames = sender.subscribe();
            let ack = self.relay.clone();
            let tab = self.tab;
            screencast.acks = Some(tokio::spawn(async move {
                while let Ok(event) = frames.recv().await {
                    if event.method != "Page.screencastFrame" {
                        continue;
                    }
                    let Some(id) = event.params.get("sessionId").cloned() else { continue };
                    let params = json!({ "sessionId": id });
                    let _ = ack.debugger(tab, event.session_id.as_deref(), "Page.screencastFrameAck", params, Some(SCREENCAST_TIMEOUT)).await;
                }
            }));
        }
        let params = json!({ "format": "jpeg", "quality": 10, "maxWidth": 32, "maxHeight": 32 });
        if let Err(error) = self.relay.debugger(self.tab, None, "Page.startScreencast", params, Some(SCREENCAST_TIMEOUT)).await {
            crate::rlog!("screenshot.kickstart_failed", tabId = self.tab, error = error.to_string());
        }
        screencast
    }
}

/// The tiny screencast a stalled screenshot starts: dropping it, or a cancelled future, always stops it again.
struct Screencast {
    relay: Arc<Relay>,
    tab: i64,
    acks: Option<tokio::task::JoinHandle<()>>,
    armed: bool,
}

impl Screencast {
    /// Stops it now, waiting, so the tab is clean for the next capture.
    async fn stop(&mut self) {
        self.armed = false;
        if let Some(acks) = self.acks.take() {
            acks.abort();
        }
        let stopped = self.relay.debugger(self.tab, None, "Page.stopScreencast", json!({}), Some(SCREENCAST_TIMEOUT)).await;
        if let Err(error) = stopped {
            crate::rlog!("screenshot.kickstart_stop_failed", tabId = self.tab, error = error.to_string());
        }
    }
}

impl Drop for Screencast {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        self.armed = false;
        if let Some(acks) = self.acks.take() {
            acks.abort();
        }
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        let (relay, tab) = (self.relay.clone(), self.tab);
        tokio::spawn(async move {
            let _ = relay.debugger(tab, None, "Page.stopScreencast", json!({}), Some(SCREENCAST_TIMEOUT)).await;
        });
    }
}

#[async_trait]
impl Cdp for TabCdp {
    async fn send(&self, method: &str, params: Value, session_id: Option<&str>) -> Result<Value, CdpError> {
        let params = if params.is_null() { json!({}) } else { params };
        let options = {
            let st = self.relay.st();
            let Some(tab) = st.tabs.get(&self.tab) else { return Err(CdpError::TargetClosed) };
            if tab.crashed {
                return Err(CdpError::Protocol(format!("Target crashed: tab {}", self.tab)));
            }
            tab.options.clone()
        };
        if let Some(refusal) = crate::guardrails::guard(method, &params, options.read_only, &|| self.page_urls()) {
            return Err(CdpError::Protocol(refusal));
        }
        let url = params.get("url").and_then(Value::as_str).unwrap_or("about:blank").to_string();
        match method {
            "Target.createTarget" => {
                let tab = self.relay.create_tab(Some(&url), &options, Some(self.tab), None).await.map_err(|e| CdpError::Protocol(e.to_string()))?;
                let target = self.relay.st().tabs.get(&tab).map(|t| t.target_id.clone()).unwrap_or_default();
                return Ok(json!({ "targetId": target, "tabId": tab }));
            }
            "Target.closeTarget" => {
                let target = params.get("targetId").and_then(Value::as_str).unwrap_or("");
                let found = {
                    let st = self.relay.st();
                    st.tabs.values().find(|t| t.target_id == target).map(|t| t.id)
                };
                let Some(tab) = found else { return Ok(json!({ "success": false })) };
                let outcome = self.relay.close_or_release(tab).await.map_err(|e| CdpError::Protocol(e.to_string()))?;
                return Ok(json!({ "success": true, "released": outcome == "released" }));
            }
            "Page.close" => {
                // Playwright sends this for page.close({ runBeforeUnload: true }). Forwarded to the debugger it would
                // close the tab directly, so close-or-release the tab the way Target.closeTarget does. None is the
                // tab's own page session; a child frame or worker session can't close the page.
                if let Some(session) = session_id {
                    return Err(CdpError::Protocol(format!("Page.close needs the tab's own page session, not child session {session}")));
                }
                self.relay.close_or_release(self.tab).await.map_err(|e| CdpError::Protocol(e.to_string()))?;
                return Ok(json!({}));
            }
            "Page.navigate" if session_id.is_none() => {
                if let Some(refusal) = self.relay.navigation_refusal(&options, Some(self.tab), method, &url).await {
                    return Err(CdpError::Protocol(refusal));
                }
            }
            _ => {}
        }
        if let Some(tab) = self.relay.st().tabs.get_mut(&self.tab) {
            tab.touch();
        }
        if session_id.is_none() {
            self.relay.focus_for_call(self.tab).await;
        }
        let params = if method == "Emulation.setFocusEmulationEnabled" && session_id.is_none() {
            json!({ "enabled": self.relay.st().tabs.get(&self.tab).is_some_and(|t| t.focused) })
        } else {
            params
        };
        let auto_attach = method == "Target.setAutoAttach" && session_id.is_none() && params["autoAttach"] == true;
        let result = if method == "Page.captureScreenshot" && session_id.is_none() {
            self.screenshot(params).await
        } else {
            self.relay.debugger(self.tab, session_id, method, params, None).await
        };
        let result = result.map_err(cdp_error)?;
        if auto_attach {
            self.replay_children();
        }
        Ok(crate::guardrails::scope_result(method, result, &|| self.page_urls()))
    }

    fn events(&self) -> broadcast::Receiver<CdpEvent> {
        match self.events.upgrade() {
            Some(sender) => sender.subscribe(),
            None => broadcast::channel(1).1,
        }
    }
}
