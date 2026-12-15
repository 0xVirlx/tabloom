// The popup: is this browser lent right now, to whom, and what can I do about it.
//
// It renders the service worker's `tabloom.status` and nothing else: one source of truth for the socket, the tab
// registry and the handoffs. Every button here is a user gesture, so a lend, a release or a reconnect only ever
// happens because someone clicked.

const $ = (id) => document.getElementById(id);

const STATE_WORDS = {
  READY: "ready",
  AUTHENTICATING: "pairing",
  AUTHENTICATED: "authenticated",
  CONNECTING: "connecting",
  DISCONNECTED: "not connected",
};

let status = null;

function showNote(text) {
  $("note").textContent = text ?? "";
  $("note").hidden = !text;
}

function paint(next) {
  status = next ?? {};
  const connected = Boolean(status.connected);
  const revoked = status.revoked === true;
  const error = String(status.error ?? "");
  $("word").textContent = connected ? "ready" : (STATE_WORDS[status.connection] ?? "not connected");
  $("word").className = `word ${connected ? "ok" : revoked || error ? "down" : "warn"}`;
  $("dot").className = `dot ${connected ? "ok" : revoked || error ? "down" : ""}`;
  $("sub").textContent = connected
    ? `relay authenticated · ${status.connection}`
    : revoked
      ? "the relay rejected this profile's token"
      : error || "no relay on the other side";
  $("port").textContent = status.port ?? "—";
  $("version").textContent = status.version ?? chrome.runtime.getManifest().version;

  const agentTabs = Number(status.agentTabs ?? 0);
  const lentTabs = Number(status.lentTabs ?? 0);
  $("agent").textContent = agentTabs === 0 && lentTabs === 0
    ? "none"
    : `${agentTabs}${lentTabs ? ` (+${lentTabs} lent)` : ""}`;

  const pending = (status.handoffs ?? []).length;
  $("handoffs").textContent = pending ? `${pending} waiting` : "nothing";
  $("handoffs").className = pending ? "hot" : "";

  const lent = status.currentTab?.lent === true;
  $("lend").textContent = lent ? "release tab" : "lend current tab";
  $("lend").title = lent
    ? "Hand this tab back to the user and detach the debugger"
    : "Lend the active tab to the agent: it will not be moved or closed";
  $("lend").disabled = !status.currentTab;

  if (revoked) showNote("This profile's token was rejected. Reconnect pairs again through the native host, or paste a code in Options.");
}

async function refresh() {
  paint(await chrome.runtime.sendMessage({ type: "tabloom.status" }).catch(() => null));
}

$("lend").addEventListener("click", async () => {
  const current = status?.currentTab;
  if (!current) return;
  $("lend").disabled = true;
  const answer = current.lent
    ? await chrome.runtime.sendMessage({ type: "tabloom.detach", tabId: current.id })
    : await chrome.runtime.sendMessage({ type: "tabloom.lend", tabId: current.id });
  await refresh();
  if (answer?.error) {
    showNote(String(answer.error));
    return;
  }
  if (!current.lent && answer?.result?.connected === false) {
    showNote("Lent, but the relay is not connected: it will announce itself when it comes back.");
    return;
  }
  showNote("");
});

$("panel").addEventListener("click", async () => {
  const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
  await chrome.sidePanel.open({ windowId: tab?.windowId ?? (await chrome.windows.getCurrent()).id });
  window.close();
});

$("stop").addEventListener("click", async () => {
  $("stop").disabled = true;
  await chrome.runtime.sendMessage({ type: "tabloom.detachAll" });
  $("stop").disabled = false;
  showNote("Every tab is back in your hands.");
  await refresh();
});

$("reconnect").addEventListener("click", async () => {
  $("reconnect").disabled = true;
  // Auto-pair from the top: forget the token, clear the refusal, and let the native host mint one for this profile.
  await chrome.runtime.sendMessage({ type: "tabloom.connect", code: null, resetToken: true });
  showNote("Reconnecting: if the native host is registered, this profile pairs itself.");
  setTimeout(async () => {
    $("reconnect").disabled = false;
    await refresh();
  }, 1200);
});

$("options").addEventListener("click", () => chrome.runtime.openOptionsPage());

refresh();
setInterval(refresh, 1500);
