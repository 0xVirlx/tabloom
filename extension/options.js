// The options page: automatic pairing first, the code as recovery, and the settings the relay lets the user change.
//
// Everything it knows comes from the service worker (chrome.runtime.sendMessage "tabloom.status") and from what the
// relay itself last sent ("relay.settings", stored as relaySettings), never from a second copy of the connection
// logic: two clients racing to pair would burn the one-time code.

const $ = (id) => document.getElementById(id);

// What the relay's own environment fixes arrives as `relay.settings.overrides`, keyed by the relay's names; the
// controls here are keyed by the settings names. A fixed setting is shown, marked, and not editable.
const OVERRIDE_TARGETS = { agentWindow: "window", humanInput: "humanInput" };
const OVERRIDE_VARS = { window: "TABLOOM_AGENT_WINDOW", humanInput: "TABLOOM_HUMAN_INPUT" };
const SETTINGS_NOTE = "Changes apply as soon as you pick them. The relay can fix some of them through its environment: that value wins and cannot be changed here.";

// The last setting the user changed, kept on screen across the periodic repaint.
let saved = "";

function paint(status) {
  const connected = Boolean(status?.connected);
  $("dot").className = `dot ${connected ? "ok" : status?.error || status?.revoked ? "down" : ""}`;
  $("state-text").textContent = connected
    ? "connected: the agent can use this browser"
    : status?.revoked
      ? "the relay rejected this profile's token"
      : status?.error
        ? "offline"
        : "not connected";
  $("auto-tag").textContent = status?.revoked ? "needs re-pairing" : "primary mode";
  $("port").textContent = status?.port ?? "—";
  $("version").textContent = status?.version ?? chrome.runtime.getManifest().version;
  $("id").textContent = chrome.runtime.id;
  $("error").textContent = status?.error ?? "—";
  if (status?.code && !$("code").value) $("code").value = status.code;
  // A spent one-time code must not stay on screen: it invites pasting it again.
  if (connected) $("code").value = "";
}

/** Marks the controls the relay's environment fixes, with the variable that does it. */
function paintOverrides(relay) {
  const overrides = relay?.overrides ?? {};
  const fixed = [];
  for (const [key, value] of Object.entries(overrides)) {
    const setting = OVERRIDE_TARGETS[key];
    const select = setting ? document.querySelector(`select[data-setting="${setting}"]`) : null;
    if (!select) continue;
    select.value = String(value);
    select.disabled = true;
    const variable = OVERRIDE_VARS[setting] ?? key;
    select.title = `Fixed by the relay: ${variable}=${value}`;
    fixed.push(`${setting} = ${value} (${variable})`);
  }
  const note = $("settings-note");
  note.replaceChildren(SETTINGS_NOTE);
  for (const [className, text] of [["fixed", fixed.length ? `Fixed by the relay: ${fixed.join(" · ")}` : ""], ["", saved]]) {
    if (!text) continue;
    const line = document.createElement("div");
    line.className = className;
    line.textContent = text;
    note.appendChild(line);
  }
}

async function refresh() {
  const [status, stored] = await Promise.all([
    chrome.runtime.sendMessage({ type: "tabloom.status" }),
    chrome.storage.local.get(["relaySettings"]),
  ]);
  paint(status);
  paintOverrides(stored?.relaySettings);
}

$("auto").addEventListener("click", async () => {
  // Auto-pair from the top: forget the token, clear the refusal, and let the native host mint one for this profile.
  $("auto").disabled = true;
  await chrome.runtime.sendMessage({ type: "tabloom.connect", code: null, resetToken: true });
  $("code").value = "";
  setTimeout(() => {
    $("auto").disabled = false;
    refresh();
  }, 900);
});

$("connect").addEventListener("click", async () => {
  const code = $("code").value.trim();
  if (!code) {
    $("error").textContent = "paste the code that `tabloom pair` prints";
    return;
  }
  await chrome.runtime.sendMessage({ type: "tabloom.connect", code });
  setTimeout(refresh, 800);
});

$("reset").addEventListener("click", async () => {
  await chrome.runtime.sendMessage({ type: "tabloom.connect", code: null, resetToken: true });
  $("code").value = "";
  setTimeout(refresh, 500);
});

$("code").addEventListener("keydown", (event) => {
  if (event.key === "Enter") $("connect").click();
});

// `tabloom install` opens options.html#code=XXXX-XXXX: take the code from the fragment, pair, and drop it from
// the URL so a screenshot or a shared link never carries a live code.
async function pairFromLink() {
  const source = location.hash.slice(1) || location.search.slice(1);
  if (!source) return;
  const params = new URLSearchParams(source);
  const code = params.get("code");
  const port = Number(params.get("port"));
  if (port) await chrome.storage.local.set({ port });
  history.replaceState(null, "", location.pathname);
  if (!code) return;
  document.querySelector("details")?.setAttribute("open", "");
  $("code").value = code;
  await chrome.runtime.sendMessage({ type: "tabloom.connect", code });
  setTimeout(refresh, 800);
}

async function loadSettings() {
  const values = await chrome.runtime.sendMessage({ type: "tabloom.settings.get" });
  for (const el of document.querySelectorAll("select[data-setting]")) {
    const key = el.dataset.setting;
    if (values?.[key] !== undefined) el.value = String(values[key]);
    el.addEventListener("change", async () => {
      const next = await chrome.runtime.sendMessage({ type: "tabloom.settings.set", values: { [key]: el.value } });
      for (const other of document.querySelectorAll("select[data-setting]")) {
        const otherKey = other.dataset.setting;
        if (next?.[otherKey] !== undefined) other.value = String(next[otherKey]);
      }
      saved = `saved: ${key} = ${el.value}`;
      refresh();
    });
  }
}

pairFromLink().finally(() => {
  refresh();
  loadSettings();
  setInterval(refresh, 1500);
});
