// A headless stand-in for the extension, to prove the handshake against a live relay without
// loading anything in a browser.
//
// It speaks exactly what extension/background.js speaks — same lib/crypto.js — so a green run here
// means the pairing code path is right and a failure is the extension's problem, not the relay's.
//
//   node extension/test/handshake.mjs --port 19988
//   node extension/test/handshake.mjs --code ABCD-EFGH --port 19988
//
// The relay ends the handshake with `auth.ok`; `ready` goes out only after it, exactly as extension/background.js
// does (AUTHENTICATING -> AUTHENTICATED -> READY), so a relay that forgot the ack fails here instead of looking fine.
//
// Node 22 has WebSocket and crypto.subtle globally; nothing to install.

import { createEcdh, ecdhSecret, keyFromCode, newNonce, pairingProof, sessionKey, sessionProof, unwrapToken } from "../lib/crypto.js";

const args = Object.fromEntries(
  process.argv.slice(2).reduce((pairs, value, index, all) => {
    if (value.startsWith("--")) pairs.push([value.slice(2), all[index + 1]?.startsWith("--") ? true : all[index + 1] ?? true]);
    return pairs;
  }, []),
);

const port = Number(args.port ?? 19988);
const code = args.code ?? "";
const profileId = args.id ?? `tabloom-test-${Math.random().toString(16).slice(2, 10)}`;
const PROTOCOL_VERSION = 3;
const timeout = Number(args.timeout ?? 15000);

function log(...parts) {
  console.log("[handshake]", ...parts);
}

function fail(message) {
  console.error("[handshake] FAILED:", message);
  process.exit(1);
}

// `ready` is the last step, and only after the relay proved the session is authenticated.
function sendReady() {
  socket.send(JSON.stringify({ method: "ready", params: {} }));
  ready = true;
  clearTimeout(done);
  log("READY: authenticated (auth.ok) and ready");
  if (args.hold) return;
  socket.close(1000, "test done");
  setTimeout(() => process.exit(0), 300);
}

// The relay only accepts extension origins (crates/tabloom-relay/src/origins.rs). undici lets a Node client
// set the header a browser would send by itself.
const origin = args.origin ?? "chrome-extension://iepdcpfaobncjfglaahoanjdbgkibpbb";
const socket = new WebSocket(`ws://127.0.0.1:${port}/extension`, { headers: { Origin: origin } });
let stage = "hello";
let token, nonce, ecdh, session, relayNonce;
let ready = false;

const done = setTimeout(() => fail(`no complete response within ${timeout} ms (stage: ${stage})`), timeout);

async function sendHello() {
  nonce = newNonce();
  const params = {
    profileId,
    profileName: "handshake test",
    name: "handshake test",
    browser: "Node",
    version: "0.0.0-test",
    build: "test",
    protocolVersion: PROTOCOL_VERSION,
    capabilities: ["tab-release"],
    pairing: { mode: code ? "code" : "token", nonce },
  };
  if (code) {
    ecdh = await createEcdh();
    params.pairing.ecdh = ecdh.publicKey;
  }
  socket.send(JSON.stringify({ method: "hello", params }));
}

socket.addEventListener("open", () => {
  log(`socket open on ${port}`);
  sendHello().catch((error) => fail(String(error)));
});

socket.addEventListener("close", (event) => {
  if (ready && (event.code === 1000 || event.code === 1005)) return;
  fail(`the relay closed: ${event.code} ${event.reason}`);
});

socket.addEventListener("error", () => fail(`no relay on 127.0.0.1:${port}`));

socket.addEventListener("message", async (event) => {
  const message = JSON.parse(event.data);
  const params = message.params ?? {};
  try {
    if (message.method === "auth.challenge") {
      stage = "challenge";
      relayNonce = params.nonce;
      if (params.protocol?.version < PROTOCOL_VERSION) return fail(`the relay speaks protocol ${params.protocol.version}`);
      if (code) {
        const codeKey = await keyFromCode(code);
        const secret = await ecdhSecret(ecdh.pair, params.ecdh);
        session = await sessionKey(codeKey, secret, {
          port,
          extensionNonce: nonce,
          relayNonce,
          extensionKey: ecdh.publicKey,
          relayKey: params.ecdh,
        });
        socket.send(JSON.stringify({ method: "auth.code", params: { proof: await sessionProof(session, "extension") } }));
        log("auth.code sent");
      } else {
        if (!token) return fail("token mode with no token: pass --code the first time");
        const expected = await pairingProof(token, "relay", port, nonce, relayNonce);
        if (expected !== params.proof) return fail("the relay proof does not match");
        socket.send(JSON.stringify({ method: "auth.response", params: { proof: await pairingProof(token, "extension", port, relayNonce, nonce) } }));
        stage = "auth.ok";
        log("auth.response sent (token)");
      }
      return;
    }
    if (message.method === "auth.token") {
      stage = "auth.token";
      if ((await sessionProof(session, "relay")) !== params.proof) return fail("the relay session proof does not match");
      token = await unwrapToken(session, params.wrapped);
      socket.send(JSON.stringify({ method: "auth.response", params: { proof: await pairingProof(token, "extension", port, relayNonce, nonce) } }));
      stage = "auth.ok";
      log("token received and auth.response sent");
      return;
    }
    if (message.method === "auth.ok") {
      if (params.protocolVersion !== PROTOCOL_VERSION) return fail(`auth.ok declares protocol ${params.protocolVersion}`);
      log("auth.ok received");
      sendReady();
      return;
    }
    if (message.method === "ping") {
      socket.send(JSON.stringify({ id: message.id, result: { pong: true } }));
      return;
    }
    if (typeof message.id === "number" && message.method) {
      log(`relay command received: ${message.method}`);
      socket.send(JSON.stringify({ id: message.id, result: {} }));
    }
  } catch (error) {
    fail(String(error?.stack ?? error));
  }
});
