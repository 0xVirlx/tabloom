// tabloom — the service worker that lends this browser to the local relay.
//
// The wire contract is crates/tabloom-relay/src/handshake.rs (handshake) and extension.rs (messages
// after pairing). Two kinds of pairing live there:
//   token: we keep a token, the relay challenges us with an HMAC over fresh nonces, we answer.
//   code:  the user pastes an 8-character code; a PBKDF2+ECDH exchange turns it into the token.
// A token comes one of two ways. With nothing stored and nothing to paste, we ask the native host
// `tabloom install` registers (`io.github.0xvirlx.tabloom`, crates/tabloom/src/native_host.rs) to mint one for
// this profile: loading the extension is the whole setup. The code stays for recovery and for a
// browser on another machine.
// Nothing else is accepted before the handshake, and a wrong proof closes the socket: that is the
// relay's decision, not ours, so we never retry a refused pairing in a loop.

import {
  createEcdh,
  ecdhSecret,
  formatCode,
  isPairingCode,
  keyFromCode,
  newNonce,
  normalizeCode,
  pairingProof,
  sessionKey,
  sessionProof,
  unwrapToken,
} from "./lib/crypto.js";

const DEFAULT_PORT = 19988;
const FALLBACK_PORTS = [19990, 19991, 19992, 19993, 19994, 19995, 19996, 19997];
const PROTOCOL_VERSION = 3;
const CAPABILITIES = ["tab-release"];
const KEEPALIVE_ALARM = "tabloom-keepalive";
// The Chrome native messaging host tabloom writes into every Chromium-family browser (crates/tabloom/src/native_host.rs).
const NATIVE_HOST = "io.github.0xvirlx.tabloom";
// How long we wait for the relay's `auth.ok` before deciding an older relay isn't going to send one.
const AUTH_OK_GRACE_MS = 2_500;

// The connection's own state machine. Nothing but the handshake crosses a socket that has not reached READY: a socket
// that is merely open may still be mid-pairing, and lending tabs for it would run the browser for a session that never
// proved it holds this browser's token.
const ConnState = Object.freeze({
  DISCONNECTED: "DISCONNECTED",
  CONNECTING: "CONNECTING",
  AUTHENTICATING: "AUTHENTICATING",
  AUTHENTICATED: "AUTHENTICATED",
  READY: "READY",
});
// What we may send before READY: the handshake itself, and answers to commands (the relay's ping).
const HANDSHAKE_OUT = new Set(["protocol", "hello", "auth.challenge", "auth.token", "auth.response", "auth.code", "ready", "settings", "log"]);

// chrome.storage.session: what survives a service worker restart, and must not survive a browser restart. The tab
// registry is what tells a reconnecting relay which debugger targets are actually tabloom's.
const OWNED_TABS = "ownedTabs";
const AGENT_WINDOW = "agentWindowId";
const GROUP_IDS = "groupIds";

const storage = {
  async get() {
    return chrome.storage.local.get(["profileId", "token", "code", "port", "status", "revoked"]);
  },
  async set(values) {
    await chrome.storage.local.set(values);
  },
};

// The relay owns these names (tabloom settings); the extension only stores them and reports
// changes back, so the same values survive a relay restart without a UI of its own yet.
const SETTINGS_DEFAULTS = {
  window: "current",
  grouping: "shared",
  idleMinutes: "10",
  humanInput: "on",
  agentCursor: "on",
  handoffNotifications: "recording",
};

async function readSettings() {
  const stored = await chrome.storage.local.get(["settings"]);
  return { ...SETTINGS_DEFAULTS, ...(stored.settings ?? {}) };
}

async function writeSettings(values) {
  const stored = await chrome.storage.local.get(["settings"]);
  const next = { ...(stored.settings ?? {}), ...values };
  await chrome.storage.local.set({ settings: next });
  return next;
}

function pick(value, allowed, fallback) {
  return allowed.includes(value) ? value : fallback;
}

// --- The browser-side ownership registry --------------------------------------------------------------
//
// tabId -> { owner: "agent"|"lent", sessionId, groupId, openerTabId, attached, browseId, lastActivity }.
// Only tabs listed here are tabloom's: everything else in chrome.debugger.getTargets() belongs to someone else (another
// extension, a DevTools window) and adopting it would drag the user's own tab into the agent's session.

async function ownedTabs() {
  const stored = await chrome.storage.session.get(OWNED_TABS);
  return stored[OWNED_TABS] ?? {};
}

// Each write to the registry rewrites the whole object, so two tabs attached or released in the same tick must take
// turns: read-modify-write racing itself drops the first tab's entry, and a tab tabloom no longer lists is a tab it
// forgets it lent.
let registryWrite = Promise.resolve();

function withRegistry(work) {
  const next = registryWrite.then(work, work);
  registryWrite = next.catch(() => undefined);
  return next;
}

function ownTab(tabId, patch) {
  return withRegistry(async () => {
    const owned = await ownedTabs();
    const next = { ...(owned[tabId] ?? {}), ...patch, lastActivity: Date.now() };
    owned[tabId] = next;
    await chrome.storage.session.set({ [OWNED_TABS]: owned });
    return next;
  });
}

function disownTab(tabId) {
  return withRegistry(async () => {
    const owned = await ownedTabs();
    if (!(tabId in owned)) return;
    delete owned[tabId];
    await chrome.storage.session.set({ [OWNED_TABS]: owned });
  });
}

/**
 * Patches a tab the registry already lists, and does nothing for one it doesn't: a late event about a tab tabloom
 * disowned must not put it back, or a tab the user took back would be announced as tabloom's again.
 */
function patchTab(tabId, patch) {
  return withRegistry(async () => {
    const owned = await ownedTabs();
    if (!(tabId in owned)) return null;
    const next = { ...owned[tabId], ...patch, lastActivity: Date.now() };
    owned[tabId] = next;
    await chrome.storage.session.set({ [OWNED_TABS]: owned });
    return next;
  });
}

async function groupIds() {
  const stored = await chrome.storage.session.get(GROUP_IDS);
  return stored[GROUP_IDS] ?? {};
}

async function rememberGroup(key, groupId) {
  const groups = await groupIds();
  groups[key] = groupId;
  await chrome.storage.session.set({ [GROUP_IDS]: groups });
}

async function forgetWindowGroups(windowId) {
  const groups = await groupIds();
  const prefix = `${windowId}:`;
  const next = Object.fromEntries(Object.entries(groups).filter(([key]) => !key.startsWith(prefix)));
  if (Object.keys(next).length !== Object.keys(groups).length) await chrome.storage.session.set({ [GROUP_IDS]: next });
}

async function profileId() {
  const { profileId } = await storage.get();
  if (profileId) return profileId;
  const id = `tabloom-${[...crypto.getRandomValues(new Uint8Array(8))].map((b) => b.toString(16).padStart(2, "0")).join("")}`;
  await storage.set({ profileId: id });
  return id;
}

// One enrolment at a time, and none at all when a token is already stored: two mints would race, and the second
// would invalidate the proof the first socket is about to send (which the relay answers with 4006).
let enrolling = null;

/**
 * Asks the native host for this profile's token. Null when there is no host to ask (not installed here, or the
 * manifest isn't registered): the pairing code is the way in then.
 */
function enroll() {
  if (enrolling) return enrolling;
  enrolling = (async () => {
    const { token } = await storage.get();
    if (token) return token;
    const id = await profileId();
    const browser = navigator.userAgent.includes("Brave") ? "Brave" : "Chromium";
    try {
      const answer = await chrome.runtime.sendNativeMessage(NATIVE_HOST, {
        op: "enroll",
        profileId: id,
        profileName: browser,
        browser,
      });
      if (answer?.ok === true && typeof answer.token === "string" && answer.token) {
        // `port` is where the relay listens right now. A live socket keeps proving on its own port; the stored one
        // is what the next connect tries first, and `announce` records the port that actually answered.
        const relayPort = Number.isInteger(answer.port) ? answer.port : null;
        await storage.set({ token: answer.token, revoked: false, ...(relayPort ? { port: relayPort } : {}) });
        return answer.token;
      }
    } catch {
      // No host found, or it refused: nothing to save, and the code path below still works.
    }
    return null;
  })().finally(() => {
    enrolling = null;
  });
  return enrolling;
}

async function setStatus(status) {
  await storage.set({ status: { ...status, connection: connState, at: Date.now() } });
  chrome.action.setBadgeText({ text: status.connected ? "" : "!" });
  chrome.action.setBadgeBackgroundColor({ color: status.connected ? "#5FC98A" : "#E05F57" });
}

let socket = null;
// Bumped for every socket: an async continuation, or an event, from an older socket must neither touch this socket's
// state nor send on it. That is what a monotonic generation buys over `socket === ws` checks.
let socketGeneration = 0;
let connState = ConnState.DISCONNECTED;
let authFallback = null;
let port = DEFAULT_PORT;
// What the side panel shows. Kept in the service worker so opening the panel never has to ask CDP
// for history it missed: every status/handoff change lands here first.
const tabloomTabs = new Map();
// Handoffs waiting on a person, keyed by `handoffId` (or the tab id before a relay names one): two sessions asking for
// help in two tabs at once are two cards, and completing one must not take the other's with it.
const tabloomHandoffs = new Map();
let tabloomDemonstrate = null;
let attempt = 0;
let retryTimer = null;

const ports = () => [DEFAULT_PORT, ...FALLBACK_PORTS];

function ready() {
  return connState === ConnState.READY;
}

/** Still the newest socket, so its close is news (a socket we replaced says nothing about the current one). */
function stale(generation) {
  return generation !== socketGeneration;
}

/** Still the newest socket and usable to answer with. */
function current(generation) {
  return generation === socketGeneration && socket !== null && socket.readyState !== WebSocket.CLOSED;
}

function allowedBeforeReady(message) {
  return message.id !== undefined || HANDSHAKE_OUT.has(message.method);
}

function send(message) {
  if (!socket || socket.readyState !== WebSocket.OPEN) return;
  // `debugger.event`, `tabs.*`, `pageStatus.*`: none of them may reach a relay that hasn't authenticated us yet.
  if (!ready() && !allowedBeforeReady(message)) return;
  socket.send(JSON.stringify(message));
}

/**
 * Talks to the relay once the handshake is done: the tabs this browser actually owns, then `ready`, then the settings.
 * Only tabs in the registry are re-announced, with `agent` telling the relay whether it opened them (`owner: "agent"`)
 * or the user lent them.
 */
async function announce(generation) {
  if (!current(generation)) return;
  await storage.set({ port });
  await setStatus({ connected: true, port, version: chrome.runtime.getManifest().version });
  const owned = await ownedTabs();
  const targets = await chrome.debugger.getTargets();
  if (!current(generation)) return;
  for (const target of targets) {
    if (!target.attached || !target.tabId) continue;
    const entry = owned[target.tabId];
    if (!entry) continue;
    send({ method: "debugger.attached", params: { tabId: target.tabId, browseId: entry.browseId ?? null, agent: entry.owner === "agent" } });
  }
  send({ method: "ready", params: {} });
  send({ method: "settings", params: await readSettings() });
}

async function hello(generation) {
  const stored = await storage.get();
  if (!current(generation)) return;
  const id = await profileId();
  if (!current(generation)) return;
  const nonce = newNonce();
  const wanted = normalizeCode(stored.code);
  let token = stored.token ?? null;
  // Zero friction: nothing stored, nothing to paste, and the relay never refused us here, so the
  // native host mints this profile's token and the connection carries on as a normal token pairing.
  // `revoked` is the one exception: a token the relay rejected must not be re-minted in a loop.
  if (!token && !isPairingCode(wanted) && stored.revoked !== true) {
    token = await enroll();
    if (!current(generation)) return;
  }
  const params = {
    profileId: id,
    profileName: navigator.userAgent.includes("Brave") ? "Brave" : "Chromium",
    name: `${navigator.userAgent.includes("Brave") ? "Brave" : "Browser"} (tabloom)`,
    browser: navigator.userAgent.includes("Brave") ? "Brave" : "Chromium",
    version: chrome.runtime.getManifest().version,
    build: "unpacked",
    protocolVersion: PROTOCOL_VERSION,
    capabilities: CAPABILITIES,
    pairing: token ? { mode: "token", nonce } : { mode: "code", nonce },
  };
  let ecdh = null;
  if (!token) {
    if (!isPairingCode(wanted)) {
      // Nothing to prove yet: announce the socket as unpaired so the relay lists us and the user
      // can paste a code, without burning pairing attempts on a code we know is wrong.
      send({ method: "protocol", params: { protocolVersion: PROTOCOL_VERSION, unpaired: true } });
      return;
    }
    ecdh = await createEcdh();
    if (!current(generation)) return;
    params.pairing.ecdh = ecdh.publicKey;
  }
  connState = ConnState.AUTHENTICATING;
  state.pending = { generation, nonce, ecdh, token: token ?? null, code: wanted };
  send({ method: "hello", params });
}

const state = { pending: null };

/**
 * The proof is sent: the relay either answers `auth.ok` (a current relay) or, older than that message, sends `ready`
 * itself. Both must end in READY, so a relay that never acks can't leave this socket stuck in AUTHENTICATED while it
 * looks perfectly healthy from the outside.
 *
 * `proofVerified` is what makes AUTHENTICATED mean something: it is only set once this generation's proof went out,
 * and `auth.ok` is refused without it.
 */
function settleAuth(generation) {
  if (!current(generation)) return;
  const pending = state.pending;
  if (!pending || pending.generation !== generation) return;
  state.pending = { ...pending, proofVerified: true };
  connState = ConnState.AUTHENTICATED;
  clearTimeout(authFallback);
  authFallback = setTimeout(() => {
    if (current(generation) && connState === ConnState.AUTHENTICATED) becomeReady(generation);
  }, AUTH_OK_GRACE_MS);
}

async function becomeReady(generation) {
  if (!current(generation) || ready()) return;
  clearTimeout(authFallback);
  authFallback = null;
  connState = ConnState.READY;
  attempt = 0;
  await announce(generation);
}

/**
 * The relay confirms the proof. An ack is only worth the proof this socket actually sent: `auth.ok` on a socket that
 * never got that far (still CONNECTING, or AUTHENTICATING with no proof out) is a session claiming a pairing that never
 * happened, so it is refused and the socket closes the way any refused pairing does.
 */
async function onAuthOk(generation) {
  if (!current(generation) || ready()) return;
  const pending = state.pending;
  if (connState !== ConnState.AUTHENTICATED || pending?.generation !== generation || pending?.proofVerified !== true) {
    await setStatus({ connected: false, error: "The relay confirmed a pairing this extension never proved." });
    socket.close(4006, "auth.ok before proof");
    return;
  }
  connState = ConnState.AUTHENTICATED;
  await becomeReady(generation);
}

async function onChallenge(params, generation) {
  const pending = state.pending;
  if (!pending || pending.generation !== generation || !current(generation)) return;
  if (params.protocol && params.protocol.version < PROTOCOL_VERSION) {
    await setStatus({ connected: false, error: `The relay speaks protocol ${params.protocol.version}; this extension needs ${PROTOCOL_VERSION}.` });
    socket.close(4003, "protocol");
    return;
  }
  const relayNonce = params.nonce;

  if (pending.token) {
    const expectedRelay = await pairingProof(pending.token, "relay", port, pending.nonce, relayNonce);
    if (!current(generation)) return;
    if (expectedRelay !== params.proof) {
      await setStatus({ connected: false, error: "The relay did not prove it is your relay (invalid proof)." });
      socket.close(4006, "proof");
      return;
    }
    const proof = await pairingProof(pending.token, "extension", port, relayNonce, pending.nonce);
    if (!current(generation)) return;
    send({ method: "auth.response", params: { proof } });
    settleAuth(generation);
    return;
  }

  // Code mode: derive the session key from the code and the ephemeral exchange, then prove it.
  if (!params.ecdh) {
    await setStatus({ connected: false, error: "The relay offered no key exchange." });
    socket.close(4002, "no ecdh");
    return;
  }
  const codeKey = await keyFromCode(pending.code);
  const secret = await ecdhSecret(pending.ecdh.pair, params.ecdh);
  const session = await sessionKey(codeKey, secret, {
    port,
    extensionNonce: pending.nonce,
    relayNonce,
    extensionKey: pending.ecdh.publicKey,
    relayKey: params.ecdh,
  });
  if (!current(generation)) return;
  state.pending = { ...pending, session, relayNonce };
  send({ method: "auth.code", params: { proof: await sessionProof(session, "extension") } });
}

async function onToken(params, generation) {
  const pending = state.pending;
  if (!pending?.session || pending.generation !== generation || !current(generation)) return;
  if ((await sessionProof(pending.session, "relay")) !== params.proof) {
    await setStatus({ connected: false, error: "The relay did not prove the pairing session." });
    socket.close(4006, "session proof");
    return;
  }
  const token = await unwrapToken(pending.session, params.wrapped);
  if (!current(generation)) return;
  await storage.set({ token, code: null, revoked: false });
  const proof = await pairingProof(token, "extension", port, pending.relayNonce, pending.nonce);
  if (!current(generation)) return;
  send({ method: "auth.response", params: { proof } });
  state.pending = { ...pending, generation, token };
  settleAuth(generation);
}

async function onMessage(event, generation) {
  // A message from a socket we already replaced: answering it on the current socket would speak for a session that
  // never proved anything.
  if (!current(generation)) return;
  let message;
  try {
    message = JSON.parse(event.data);
  } catch {
    return;
  }
  const params = message.params ?? {};
  if (message.method === "auth.challenge") return onChallenge(params, generation);
  if (message.method === "auth.token") return onToken(params, generation);
  if (message.method === "auth.ok") return onAuthOk(generation);
  if (message.method === "ping") return send({ id: message.id, result: { pong: true } });
  if (!ready()) {
    // Before READY only the handshake is spoken. A command that arrives here is stale or a bug, and running the
    // browser for it would be answering a session that has not been authenticated.
    return;
  }
  if (message.method === "runtime.reload") {
    chrome.runtime.reload();
    return;
  }
  if (typeof message.id === "number" && message.method) {
    const answer = await handleCommand(message.method, params);
    if (!current(generation)) return;
    if (answer.error) send({ id: message.id, error: String(answer.error) });
    else send({ id: message.id, result: answer.result ?? {} });
  }
}

// --- WorkspaceManager: the tabs tabloom opens, where they go and how they are grouped -------------------
//
// Rules the rest of this file depends on:
//   * a tab tabloom opens is never `active`, so the user's keyboard goes nowhere;
//   * no `chrome.tabs.update({ active: true })` and no `chrome.windows.update({ focused: true })`, ever, not even for
//     a handoff: the panel and the toolbar badge are what tell the user where to look;
//   * "separate" is a policy, never a window id, so `Number("separate")` can't turn into NaN;
//   * a new tab group is collapsed as soon as it is created, and an existing one keeps the state the user left it in.

function windowPolicy(settings, params) {
  if (params.windowPolicy === "separate" || params.windowPolicy === "current") return params.windowPolicy;
  return settings.window === "separate" ? "separate" : "current";
}

/** The agent's own window: created unfocused, reused while it lives, never focused afterwards. */
async function agentWindow() {
  const stored = await chrome.storage.session.get(AGENT_WINDOW);
  const known = stored[AGENT_WINDOW];
  if (Number.isInteger(known)) {
    const alive = await chrome.windows.get(known).then(() => true).catch(() => false);
    if (alive) return known;
  }
  try {
    const created = await chrome.windows.create({ url: "about:blank", focused: false, type: "normal" });
    if (Number.isInteger(created?.id)) {
      await chrome.storage.session.set({ [AGENT_WINDOW]: created.id });
      return created.id;
    }
  } catch {
    // No unfocused window to be had: an inactive tab in the user's own window is still better than a foreground one.
  }
  return null;
}

/** The window an agent tab belongs in, or null for the user's current one. */
async function workspaceWindow(settings, params) {
  if (windowPolicy(settings, params) !== "separate") return null;
  return agentWindow();
}

/** Puts a tab in the agent's group: one shared group, one per session label, or none. Returns the group id. */
async function groupTab(tabId, settings, params) {
  const grouping = pick(params.grouping, ["shared", "session", "none"], pick(settings.grouping, ["shared", "session", "none"], "shared"));
  if (grouping === "none") return null;
  const session = typeof params.sessionId === "string" ? params.sessionId.trim() : "";
  const key = grouping === "session" && session ? `session:${session}` : "shared";
  const title = grouping === "session" && session ? `tabloom · ${session}` : "tabloom";
  const tab = await chrome.tabs.get(tabId).catch(() => null);
  if (!tab || !Number.isInteger(tab.windowId) || tab.windowId < 0) return null;
  // Groups are tracked per window and label instead of being searched for by title: the user may have a group of their
  // own called tabloom, and two windows may hold one agent group each.
  const mapKey = `${tab.windowId}:${key}`;
  const groups = await groupIds();
  let groupId = groups[mapKey];
  if (Number.isInteger(groupId) && !(await chrome.tabGroups.get(groupId).then(() => true).catch(() => false))) groupId = null;
  if (Number.isInteger(groupId)) {
    await chrome.tabs.group({ tabIds: [tabId], groupId });
    // An existing group keeps the collapsed state the user chose: moving a tab in must not reopen it (or fold it).
    await chrome.tabGroups.update(groupId, { title, color: "orange" }).catch(() => undefined);
    return groupId;
  }
  const created = await chrome.tabs.group({ tabIds: [tabId], createProperties: { windowId: tab.windowId } });
  // A brand new group starts folded, so the agent never reflows the user's tab strip around it.
  await chrome.tabGroups.update(created, { title, color: "orange", collapsed: params.collapsed !== false });
  await rememberGroup(mapKey, created);
  return created;
}

async function handleCommand(method, params) {
  const tabId = params.tabId;
  try {
    switch (method) {
      case "ping":
        return { result: { pong: true } };
      case "debugger.attach": {
        try {
          await chrome.debugger.attach({ tabId }, "1.3");
        } catch (error) {
          const text = String(error?.message ?? error);
          if (!/already attached/i.test(text)) throw error;
        }
        await chrome.debugger.sendCommand({ tabId }, "Page.enable", {}).catch(() => undefined);
        // A tab tabloom attaches is tabloom's; one the user lent keeps its "lent" owner, which the rules below honour.
        const known = (await ownedTabs())[tabId];
        await ownTab(tabId, { owner: known?.owner ?? "agent", attached: true });
        return { result: { tabId, browseId: known?.browseId ?? null } };
      }
      case "debugger.detach":
        await chrome.debugger.detach({ tabId }).catch(() => undefined);
        await disownTab(tabId);
        return { result: {} };
      case "debugger.sendCommand": {
        const target = params.sessionId ? { tabId, sessionId: params.sessionId } : { tabId };
        const result = await chrome.debugger.sendCommand(target, params.method, params.params ?? {});
        return { result: result ?? {} };
      }
      case "tabs.create": {
        // The relay opens about:blank here and drives the real URL over CDP: no host permission is involved, and the
        // tab starts life already owned by the agent. `active` is opt-in, so the user's own tab keeps the focus.
        const settings = await readSettings();
        const windowId = await workspaceWindow(settings, params);
        const open = (target) =>
          chrome.tabs.create({
            url: String(params.url ?? "about:blank"),
            active: params.active === true,
            ...(Number.isInteger(target) ? { windowId: target } : {}),
          });
        // The agent window may have gone since it was last seen: an inactive tab in the user's own window is the
        // fallback, never a window created in the foreground.
        const created = windowId === null ? await open(null) : await open(windowId).catch(() => open(null));
        await ownTab(created.id, {
          owner: "agent",
          sessionId: typeof params.sessionId === "string" ? params.sessionId : "",
          openerTabId: Number.isInteger(params.openerTabId) ? params.openerTabId : null,
          attached: false,
        });
        await chrome.debugger.attach({ tabId: created.id }, "1.3").catch(() => undefined);
        await ownTab(created.id, { attached: true });
        return { result: { tabId: created.id, browseId: null } };
      }
      case "tabs.remove":
        await chrome.tabs.remove(tabId).catch(() => undefined);
        await disownTab(tabId);
        return { result: {} };
      case "settings.get":
        return { result: { settings: await readSettings() } };
      case "settings.set": {
        const next = await writeSettings(params.values ?? {});
        send({ method: "settings", params: next });
        return { result: { settings: next } };
      }
      case "tabs.group": {
        // The relay says an agent tab belongs in a group. A tab the user lent is theirs to arrange, so it is never
        // regrouped automatically (the relay asks for `tabs.ungroup` when it hands one back).
        const owner = (await ownedTabs())[tabId]?.owner;
        if (owner === "lent") return { result: { groupId: null } };
        const groupId = await groupTab(tabId, await readSettings(), params);
        if (Number.isInteger(groupId)) await ownTab(tabId, { groupId });
        return { result: { groupId: groupId ?? null } };
      }
      case "tabs.ungroup":
        // Only ever the agent's own tab: the relay asks per tab it owns. A tab no longer in the registry stays out of
        // it, so ungrouping can't recreate the entry taking it back removed.
        await chrome.tabs.ungroup(tabId).catch(() => undefined);
        await patchTab(tabId, { groupId: null });
        return { result: {} };
      case "pageStatus.set": {
        // The relay sends { status, owner, message, handoffId } — not a plain string.
        const info = params.status && typeof params.status === "object"
          ? params.status
          : { status: String(params.status ?? "") };
        // The relay calls this field `state` inside the `status` object (and older senders used
        // `status` directly), so accept both and normalise to one `status` for the panel.
        const state = String(info.state ?? info.status ?? "");
        tabloomTabs.set(tabId, { ...(tabloomTabs.get(tabId) ?? {}), ...info, status: state });
        if (state === "waiting" && (info.message || info.handoffId)) {
          rememberHandoff(tabId, info.handoffId, info.message);
        } else if (state !== "waiting") {
          forgetHandoffsFor(tabId);
        }
        notifyPanel();
        await chrome.action.setBadgeText({ tabId, text: state.slice(0, 4) });
        await chrome.action.setBadgeBackgroundColor({ tabId, color: state === "waiting" ? "#E9A84B" : "#6D95FF" });
        return { result: {} };
      }
      case "pageStatus.clear": {
        const entry = tabloomTabs.get(tabId) ?? {};
        delete entry.status;
        tabloomTabs.set(tabId, entry);
        forgetHandoffsFor(tabId);
        if (tabloomDemonstrate?.tabId === tabId) tabloomDemonstrate = null;
        notifyPanel();
        await chrome.action.setBadgeText({ tabId, text: "" });
        return { result: {} };
      }
      case "action.setBadge": {
        // A badge can belong to one tab or to the whole browser: writing the global text when the relay meant one tab
        // wiped every other tab's badge.
        const target = Number.isInteger(params.tabId) ? { tabId: params.tabId } : {};
        await chrome.action.setBadgeText({ ...target, text: String(params.text ?? "").slice(0, 4) });
        if (typeof params.color === "string" && params.color) {
          await chrome.action.setBadgeBackgroundColor({ ...target, color: params.color });
        }
        if (typeof params.title === "string" && params.title) {
          await chrome.action.setTitle({ ...target, title: params.title });
        }
        return { result: {} };
      }
      case "action.setAttached":
        return { result: {} };
      case "status":
        return { result: { connected: ready(), connection: connState, port, tabs: (await chrome.debugger.getTargets()).filter((t) => t.attached).length } };
      case "settings":
        return { result: {} };
      case "relay.settings": {
        // What the relay's environment fixes (agent window, human input) and its update state, kept for the options
        // page. Nothing here changes how the browser behaves: the relay is the one that enforces it.
        await chrome.storage.local.set({ relaySettings: params ?? {} });
        notifyPanel();
        return { result: {} };
      }
      case "update.notice": {
        await chrome.storage.local.set({ updateNotice: params ?? null });
        notifyPanel();
        return { result: {} };
      }
      case "handoff":
        // The card and the toolbar badge tell the user where to go. The tab is never pulled to the front and its window
        // is never focused: a handoff asks for a turn at the keyboard, it doesn't take it.
        rememberHandoff(tabId, params.handoffId, params.message);
        notifyPanel();
        return { result: { handoffId: params.handoffId ?? null } };
      case "demonstrate": {
        // The relay reports that a demonstrate recording started or stopped on this tab.
        const active = params.active === true;
        if (active) {
          tabloomDemonstrate = { tabId, id: String(params.id ?? ""), active: true };
        } else if (tabloomDemonstrate?.id === params.id || tabloomDemonstrate?.tabId === tabId) {
          tabloomDemonstrate = null;
        }
        notifyPanel();
        return { result: {} };
      }
      default:
        return { error: `This tabloom extension doesn't implement ${method}` };
    }
  } catch (error) {
    return { error: String(error?.message ?? error) };
  }
}

/** Nothing of the old session survives: a pending nonce or session key must not answer for the next socket. */
function disconnect() {
  connState = ConnState.DISCONNECTED;
  state.pending = null;
  clearTimeout(authFallback);
  authFallback = null;
}

function scheduleReconnect(reason) {
  // A link is still live: this close came from a socket we already replaced, so don't overwrite
  // the healthy status with its death rattle — that left the popup showing a stale error forever.
  if (socket && socket.readyState === WebSocket.OPEN) return;
  disconnect();
  const delay = Math.min(30_000, 500 * 2 ** attempt++);
  setStatus({ connected: false, error: reason, port });
  clearTimeout(retryTimer);
  retryTimer = setTimeout(connect, delay);
}

function connectOn(candidate) {
  port = candidate;
  const generation = ++socketGeneration;
  connState = ConnState.CONNECTING;
  return new Promise((resolve, reject) => {
    let settled = false;
    const ws = new WebSocket(`ws://127.0.0.1:${candidate}/extension`);
    ws.addEventListener("open", () => {
      settled = true;
      socket = ws;
      resolve({ ws, generation });
    });
    ws.addEventListener("error", () => {
      if (!settled) reject(new Error(`no relay on ${candidate}`));
    });
    ws.addEventListener("close", (event) => {
      if (!settled) {
        reject(new Error(`closed ${event.code}`));
        return;
      }
      if (stale(generation)) return;
      disconnect();
      // 4006 is a refused pairing: retrying the same proof cannot help, so say so and stop. When the refusal was of
      // a token (revoked on the relay), the token goes and `revoked` stays: minting another one on every reconnect
      // would be the loop this flag exists to prevent. A wrong pasted code leaves the code page in charge.
      if (event.code === 4006) {
        storage
          .get()
          .then(({ token }) => storage.set({ token: null, ...(token ? { revoked: true } : {}) }))
          .then(() => setStatus({ connected: false, error: event.reason || "emparejamiento rechazado", port }));
        return;
      }
      if (event.code === 1000 && /Waiting for pairing/i.test(event.reason || "")) {
        // No host to enrol us, or the relay refused this profile before: Reconnect in Options starts over.
        setStatus({ connected: false, error: "not paired: press Reconnect in Options, or paste the code from `tabloom pair`", port });
        return;
      }
      scheduleReconnect(event.reason || `socket cerrado (${event.code})`);
    });
    ws.addEventListener("message", (event) => onMessage(event, generation));
  });
}

let connectInFlight = null;

function connect() {
  clearTimeout(retryTimer);
  if (socket && (socket.readyState === WebSocket.OPEN || socket.readyState === WebSocket.CONNECTING)) return;
  // A reload runs connect() from the module top level and again from onInstalled; both pass the
  // socket check before either opens, and the relay answers with two links and a replaced socket
  // whose close poisons the status. One connect at a time.
  if (connectInFlight) return connectInFlight;
  connectInFlight = (async () => {
    const saved = (await storage.get()).port;
    const order = saved ? [saved, ...ports().filter((p) => p !== saved)] : ports();
    for (const candidate of order) {
      try {
        const { ws, generation } = await connectOn(candidate);
        socket = ws;
        await hello(generation);
        return;
      } catch {
        // try the next port
      }
    }
    connectInFlight = null;
    scheduleReconnect("relay not found on any port");
  })().finally(() => {
    connectInFlight = null;
  });
  return connectInFlight;
}

// The relay sends `ready` only after a successful handshake; from then on the browser is lent.
function notifyPanel() {
  // No panel open is normal; swallowing the rejection keeps the relay's status updates quiet.
  chrome.runtime.sendMessage({ type: "tabloom.panel.changed" }).catch(() => undefined);
}

/** Records a handoff the panel must show: one entry per handoff, never one per browser. */
function rememberHandoff(tabId, handoffId, message) {
  const key = handoffId ? String(handoffId) : String(tabId);
  const entry = { key, tabId, handoffId: handoffId ?? null, message: message ?? "" };
  tabloomHandoffs.set(key, entry);
  return entry;
}

/** Drops every handoff waiting in one tab (the page changed state, closed, or the tab went away). */
function forgetHandoffsFor(tabId) {
  let dropped = false;
  for (const [key, entry] of tabloomHandoffs) {
    if (entry.tabId === tabId) {
      tabloomHandoffs.delete(key);
      dropped = true;
    }
  }
  return dropped;
}

/**
 * Drops one handoff: the one named by `handoffId`, else the one waiting in `tabId`. Returns what went, so the caller
 * knows which relay waiter to answer.
 */
function forgetHandoff(tabId, handoffId) {
  if (handoffId && tabloomHandoffs.delete(String(handoffId))) {
    return { tabId, handoffId: String(handoffId) };
  }
  for (const [key, entry] of tabloomHandoffs) {
    if (Number.isInteger(tabId) && entry.tabId === tabId) {
      tabloomHandoffs.delete(key);
      return { tabId: entry.tabId, handoffId: entry.handoffId };
    }
  }
  return null;
}

async function panelSnapshot() {
  // Only the debugger targets tabloom holds: another extension's, or a DevTools window's, would otherwise show up in
  // tabloom's own panel as if they were tabs it lends.
  const owned = await ownedTabs();
  const attached = (await chrome.debugger.getTargets()).filter((target) => target.attached && target.tabId && owned[target.tabId]);
  const tabs = [];
  for (const target of attached) {
    const id = target.tabId;
    try {
      const tab = await chrome.tabs.get(id);
      tabs.push({ id, title: tab.title, url: tab.url, groupId: tab.groupId, ...(tabloomTabs.get(id) ?? {}) });
    } catch {
      tabs.push({ id, title: `tab ${id}`, url: "", ...(tabloomTabs.get(id) ?? {}) });
    }
  }
  const [current] = await chrome.tabs.query({ active: true, currentWindow: true });
  const handoffs = [...tabloomHandoffs.values()];
  return {
    // An open socket is not a loan: only an authenticated, announced session counts as connected.
    connected: ready(),
    connection: connState,
    port,
    current: current ? { id: current.id, title: current.title, url: current.url } : null,
    tabs,
    handoffs,
    // One handoff, for anything that only ever looked at the first: the panel renders `handoffs`.
    handoff: handoffs[0] ?? null,
    demonstrate: tabloomDemonstrate,
  };
}

function completeHandoff(tabId, handoffId) {
  const waiting = forgetHandoff(tabId, handoffId);
  if (!waiting) {
    notifyPanel();
    return false;
  }
  send({ method: "handoff.completed", params: { tabId: waiting.tabId, handoffId: waiting.handoffId } });
  notifyPanel();
  return true;
}

// --- What the user does to a tab from the panel or the popup ------------------------------------------
//
// `canceled_by_user` is the relay's word for "the person took this tab back": it stops the call working in it and
// releases it. Chrome's own onDetach for that tab is swallowed below, because it reports `target_closed`, which the
// relay reads as "renew this tab" and would attach the very tab the user just took back.

const releaseReason = "canceled_by_user";
const swallowDetach = new Set();

/** Takes one tab back from tabloom: detach, disown, forget what we showed about it, and say why. */
async function releaseTab(tabId, reason = releaseReason) {
  if (!Number.isInteger(tabId)) return false;
  swallowDetach.add(tabId);
  setTimeout(() => swallowDetach.delete(tabId), 5_000);
  await chrome.debugger.detach({ tabId }).catch(() => undefined);
  await disownTab(tabId);
  tabloomTabs.delete(tabId);
  forgetHandoffsFor(tabId);
  if (tabloomDemonstrate?.tabId === tabId) tabloomDemonstrate = null;
  send({ method: "debugger.detached", params: { tabId, reason } });
  await chrome.action.setBadgeText({ tabId, text: "" }).catch(() => undefined);
  notifyPanel();
  return true;
}

/**
 * Lends the user's own tab to the relay: tabloom may drive it, but it never moves, groups or closes it, and `owner`
 * stays `lent` so those rules survive a service worker restart.
 */
async function lendTab(tabId) {
  if (!Number.isInteger(tabId)) return { error: "There is no active tab to lend." };
  const owned = (await ownedTabs())[tabId];
  if (owned?.owner === "lent" && owned.attached) return { result: { tabId, lent: true, already: true } };
  try {
    await chrome.debugger.attach({ tabId }, "1.3");
  } catch (error) {
    const text = String(error?.message ?? error);
    if (!/already attached/i.test(text)) return { error: text };
  }
  await chrome.debugger.sendCommand({ tabId }, "Page.enable", {}).catch(() => undefined);
  const entry = await ownTab(tabId, { owner: "lent", attached: true });
  // `agent: false` is what keeps it theirs: the relay registers it as lent, not as a tab an agent opened.
  send({ method: "debugger.attached", params: { tabId, browseId: entry.browseId ?? null, agent: false } });
  notifyPanel();
  return { result: { tabId, lent: true, connected: ready() } };
}

/** Detener todo: every tab tabloom holds goes back to the user, and no card is left waiting for one. */
async function releaseEverything() {
  const owned = await ownedTabs();
  const tabs = Object.keys(owned).map(Number).filter(Number.isInteger);
  for (const tabId of tabs) await releaseTab(tabId);
  tabloomHandoffs.clear();
  notifyPanel();
  return tabs.length;
}

chrome.runtime.onMessage.addListener((message, _sender, respond) => {
  if (message?.type === "tabloom.status") {
    // The connection state is the truth: a service worker restarted after a relay restart can leave the socket stale
    // while the module flag said otherwise, and an open socket mid-handshake is not connected either.
    (async () => {
      const stored = await storage.get();
      const owned = await ownedTabs();
      const entries = Object.values(owned).filter((entry) => entry.attached);
      const [current] = await chrome.tabs.query({ active: true, currentWindow: true });
      const here = current ? owned[current.id] : undefined;
      respond({
        ...stored,
        connected: ready(),
        connection: connState,
        port,
        agentTabs: entries.filter((entry) => entry.owner !== "lent").length,
        lentTabs: entries.filter((entry) => entry.owner === "lent").length,
        handoffs: [...tabloomHandoffs.values()],
        currentTab: current
          ? { id: current.id, title: current.title, owner: here?.owner ?? null, lent: here?.owner === "lent" && here?.attached === true }
          : null,
      });
    })().catch((error) => respond({ connected: ready(), connection: connState, port, error: String(error?.message ?? error) }));
    return true;
  }
  if (message?.type === "tabloom.connect") {
    const clear = message.resetToken ? { token: null } : {};
    // Connecting by hand (Reconnect, auto-pair, or a pasted code) clears a refusal: the next connect may enrol again.
    storage.set({ code: message.code ?? null, revoked: false, ...clear }).then(() => {
      if (socket) socket.close(1000, "reconnect");
      socket = null;
      disconnect();
      attempt = 0;
      connect();
      respond({ ok: true });
    });
    return true;
  }
  if (message?.type === "tabloom.settings.get") {
    readSettings().then(respond);
    return true;
  }
  if (message?.type === "tabloom.settings.set") {
    writeSettings(message.values ?? {}).then((next) => {
      send({ method: "settings", params: next });
      respond(next);
    });
    return true;
  }
  if (message?.type === "tabloom.panel") {
    panelSnapshot().then(respond);
    return true;
  }
  if (message?.type === "tabloom.handoff" || message?.type === "tabloom.handoffContinue") {
    // Continuar: the agent's turn at the keyboard resumes, exactly as the page's own Continue button would.
    respond({ ok: completeHandoff(message.tabId, message.handoffId) });
    return true;
  }
  if (message?.type === "tabloom.handoffCancel") {
    // Cancelar is taking the tab back: its card goes, and the relay stops the call waiting on it instead of leaving
    // the agent sure the person is on their way.
    const waiting = forgetHandoff(message.tabId, message.handoffId);
    if (!waiting) {
      notifyPanel();
      respond({ ok: false });
      return true;
    }
    releaseTab(waiting.tabId).then((ok) => respond({ ok, tabId: waiting.tabId }));
    return true;
  }
  if (message?.type === "tabloom.detach") {
    releaseTab(Number(message.tabId)).then((ok) => respond({ ok }));
    return true;
  }
  if (message?.type === "tabloom.detachAll") {
    releaseEverything().then((tabs) => respond({ ok: true, tabs }));
    return true;
  }
  if (message?.type === "tabloom.lend") {
    (async () => {
      let tabId = Number(message.tabId);
      if (!Number.isInteger(tabId)) {
        const [current] = await chrome.tabs.query({ active: true, currentWindow: true });
        tabId = current?.id;
      }
      respond(await lendTab(tabId));
    })();
    return true;
  }
  return false;
});

chrome.debugger.onEvent.addListener((source, method, params) => {
  send({ method: "debugger.event", params: { tabId: source.tabId, sessionId: source.sessionId, method, params: params ?? {} } });
});

chrome.debugger.onDetach.addListener((source, reason) => {
  // A tab we let go of ourselves (Cancel, Release tab, Stop everything) is answered by whoever released it, with the
  // reason the relay understands: Chrome's `target_closed` here would read as "renew this tab" and bring it back.
  if (swallowDetach.delete(source.tabId)) return;
  // Detached: tabloom no longer holds the tab, so it is not re-announced. It stays in the registry (owner and all) so a
  // renewal gives a lent tab back as lent instead of quietly promoting it to an agent's.
  ownTab(source.tabId, { attached: false }).catch(() => undefined);
  send({ method: "debugger.detached", params: { tabId: source.tabId, reason } });
  tabloomTabs.delete(source.tabId);
  forgetHandoffsFor(source.tabId);
  if (tabloomDemonstrate?.tabId === source.tabId) tabloomDemonstrate = null;
  notifyPanel();
});

// A tab an agent's page opens (target=_blank, window.open) is the agent's too, so the relay can adopt it. Anything
// else the user opens from a tabloom tab that tabloom doesn't own stays theirs: no unrelated target is ever adopted.
//
// Only an agent's own tab qualifies: a popup of a tab the user lent is theirs unless an agent is working in it this
// instant, and the relay refuses to adopt one anyway. Nothing is registered here either — a popup is tabloom's when it
// is actually attached, and attaching is what registers it.
chrome.tabs.onCreated.addListener((tab) => {
  if (!Number.isInteger(tab.openerTabId)) return;
  ownedTabs()
    .then((owned) => {
      const opener = owned[tab.openerTabId];
      if (opener?.owner !== "agent") return;
      send({
        method: "tabs.opened",
        params: { tabId: tab.id, openerTabId: tab.openerTabId, url: tab.pendingUrl || tab.url || "", agent: true },
      });
    })
    .catch(() => undefined);
});

chrome.tabs.onRemoved.addListener((tabId) => {
  swallowDetach.delete(tabId);
  disownTab(tabId).catch(() => undefined);
  send({ method: "tabs.removed", params: { tabId } });
  tabloomTabs.delete(tabId);
  forgetHandoffsFor(tabId);
  if (tabloomDemonstrate?.tabId === tabId) tabloomDemonstrate = null;
  notifyPanel();
});

chrome.windows.onRemoved.addListener((windowId) => {
  forgetWindowGroups(windowId).catch(() => undefined);
  chrome.storage.session
    .get(AGENT_WINDOW)
    .then((stored) => (stored[AGENT_WINDOW] === windowId ? chrome.storage.session.remove(AGENT_WINDOW) : undefined))
    .catch(() => undefined);
});

chrome.tabs.onActivated.addListener(() => notifyPanel());
chrome.tabs.onUpdated.addListener((tabId, change) => {
  if (change.title || change.url) notifyPanel();
});

chrome.runtime.onStartup.addListener(connect);
chrome.runtime.onInstalled.addListener(async (details) => {
  connect();
  if (details.reason !== "install") return;
  // A fresh install enrols itself through the native host, so Options only opens when that isn't possible (no host
  // registered, or the relay refused this profile): then the code has somewhere to go.
  const { token, revoked } = await storage.get();
  if (token || revoked === true) return;
  if ((await enroll()) === null) chrome.runtime.openOptionsPage();
});
chrome.alarms.onAlarm.addListener((alarm) => {
  if (alarm.name === KEEPALIVE_ALARM) {
    // A sleeping worker is a dead socket: wake up, and reconnect if it dropped.
    if (!socket || socket.readyState !== WebSocket.OPEN) connect();
  }
});
chrome.alarms.create(KEEPALIVE_ALARM, { periodInMinutes: 0.5 });

connect();
