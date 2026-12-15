// The tabloom side panel: what the agent sees, what the person is looking at, which tabs the agent
// owns, and every handoff waiting on the person — one card each, with open / continue / cancel.
//
// Every value comes from the service worker (`tabloom.panel`), the single owner of that state.
// No second copy of the connection or debugger logic lives here.

const $ = (id) => document.getElementById(id);

function el(tag, className, text) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
}

function originOf(url) {
  try {
    return new URL(url).origin;
  } catch {
    return "—";
  }
}

function tagFor(tab) {
  const status = String(tab.status ?? "");
  if (status === "waiting") return ["wait", "needs you"];
  if (status === "running" || status === "on") return ["run", status === "running" ? "working" : "active"];
  return ["user", "agent"];
}

function renderTabs(snapshot) {
  const host = $("tabs");
  host.replaceChildren();
  $("count").textContent = snapshot.tabs.length ? `(${snapshot.tabs.length})` : "";
  if (!snapshot.tabs.length) {
    host.appendChild(el("p", "hint", "The agent has no tabs open."));
    return;
  }
  for (const tab of snapshot.tabs) {
    const [kind, label] = tagFor(tab);
    const card = el("div", "card");
    const row = el("div", "row");
    row.append(el("span", `tag ${kind}`, label), el("span", "name", tab.title || `tab ${tab.id}`));
    card.append(row, el("div", "url", tab.url || "no URL"));
    const actions = el("div", "actions");
    const open = el("button", "", "open");
    open.addEventListener("click", async () => {
      await chrome.tabs.update(tab.id, { active: true });
      const info = await chrome.tabs.get(tab.id);
      await chrome.windows.update(info.windowId, { focused: true });
    });
    const back = el("button", "danger", "take back");
    back.title = "Detach the debugger from this tab and leave it to the user";
    back.addEventListener("click", async () => {
      if (!confirm("Give this tab back to the user? The agent will no longer be able to use it.")) return;
      await chrome.runtime.sendMessage({ type: "tabloom.detach", tabId: tab.id });
      load();
    });
    actions.append(open, back);
    card.appendChild(actions);
    host.appendChild(card);
  }
}

function renderFocus(snapshot) {
  const host = $("focus");
  host.replaceChildren();
  const current = snapshot.current;
  const target = snapshot.tabs.find((tab) => tab.id === current?.id);
  if (!current) {
    host.appendChild(el("p", "hint", "No tab is selected in this window."));
  } else if (target) {
    host.appendChild(el("span", "tag user", "agent target"));
    host.appendChild(el("div", "name", current.title || "untitled tab"));
    host.appendChild(el("div", "url", current.url || ""));
  } else {
    host.appendChild(el("span", "tag", "user tab"));
    host.appendChild(el("div", "name", current.title || "untitled tab"));
    host.appendChild(el("div", "url", current.url || ""));
    if (snapshot.tabs.length) {
      const agent = snapshot.tabs.find((tab) => tab.status === "waiting") ?? snapshot.tabs[0];
      const note = el("p", "hint warn", `The agent is on "${agent.title || `tab ${agent.id}`}", not here. Switching tabs does not change its target.`);
      host.appendChild(note);
    }
  }
}

function renderHandoffs(snapshot) {
  const host = $("handoffs");
  host.replaceChildren();
  // `handoffs` is the list; `handoff` is the same first card, for anything that predates it.
  const handoffs = snapshot.handoffs ?? (snapshot.handoff ? [snapshot.handoff] : []);
  $("handoffs-heading").hidden = handoffs.length === 0;
  $("handoffs-hint").hidden = handoffs.length === 0;
  $("handoffs-count").textContent = handoffs.length > 1 ? `(${handoffs.length})` : "";
  for (const handoff of handoffs) {
    const tab = snapshot.tabs.find((item) => item.id === handoff.tabId);
    const card = el("div", "card handoff");
    const row = el("div", "row");
    row.append(el("span", "tag wait", "te necesita"), el("span", "name", tab?.title || `tab ${handoff.tabId}`));
    card.append(row, el("p", "message", handoff.message || "Finish the step in the tab and come back here."));

    const actions = el("div", "actions");
    // The only thing in tabloom that brings a tab to the front, and only because a person asked for exactly that.
    const open = el("button", "", "Open tab");
    open.title = "Bring that tab and its window to the front";
    open.addEventListener("click", async () => {
      await chrome.tabs.update(handoff.tabId, { active: true }).catch(() => undefined);
      const info = await chrome.tabs.get(handoff.tabId).catch(() => null);
      if (Number.isInteger(info?.windowId)) await chrome.windows.update(info.windowId, { focused: true }).catch(() => undefined);
    });
    const proceed = el("button", "primary", "Continue");
    proceed.title = "The step is done: the agent goes on";
    proceed.addEventListener("click", async () => {
      await chrome.runtime.sendMessage({ type: "tabloom.handoffContinue", tabId: handoff.tabId, handoffId: handoff.handoffId });
      load();
    });
    const cancel = el("button", "danger", "Cancel");
    cancel.title = "Not doing it now: the tab comes back to you and the agent stops using it";
    cancel.addEventListener("click", async () => {
      if (!confirm("Cancel this handoff? The tab comes back to you and the agent will no longer be able to use it.")) return;
      await chrome.runtime.sendMessage({ type: "tabloom.handoffCancel", tabId: handoff.tabId, handoffId: handoff.handoffId });
      load();
    });
    actions.append(open, proceed, cancel);
    card.appendChild(actions);
    host.appendChild(card);
  }
}

function renderDemonstrate(snapshot) {
  const tag = $("demonstrate-tag");
  const tabName = $("demonstrate-tab");
  const hint = $("demonstrate-hint");
  const demo = snapshot.demonstrate;
  if (demo?.active) {
    tag.className = "tag run";
    tag.textContent = "recording";
    const tab = snapshot.tabs.find((item) => item.id === demo.tabId);
    tabName.textContent = tab?.title || `tab ${demo.tabId}`;
    hint.textContent = "The agent is recording what you do in this tab. Use Continue on the handoff to finish.";
  } else {
    tag.className = "tag";
    tag.textContent = "idle";
    tabName.textContent = "—";
    hint.textContent = "No demonstration is running.";
  }
}

function renderHosts(snapshot) {
  const host = $("hosts");
  host.replaceChildren();
  const origin = originOf(snapshot.current?.url);
  host.appendChild(el("div", "row", undefined));
  host.firstChild.append(el("span", "tag", "origin"), el("span", "name", origin));
  host.appendChild(el("p", "hint", "The relay limits cookies and storage to the tab's host. Internal pages and loopback addresses need an explicit entry in the permissions."));
}

function render(snapshot) {
  $("dot").className = `dot ${snapshot?.connected ? "ok" : "down"}`;
  if (!snapshot) return;
  renderFocus(snapshot);
  renderHandoffs(snapshot);
  renderTabs(snapshot);
  renderDemonstrate(snapshot);
  renderHosts(snapshot);
}

async function load() {
  try {
    render(await chrome.runtime.sendMessage({ type: "tabloom.panel" }));
  } catch (error) {
    $("dot").className = "dot down";
  }
}

chrome.runtime.onMessage.addListener((message) => {
  if (message?.type === "tabloom.panel.changed") load();
});

load();
setInterval(load, 2000);
