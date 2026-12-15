// Pairing cryptography. The authority is crates/tabloom-relay/src/pairing.rs: the one-time code
// becomes a PBKDF2 key, an ephemeral ECDH exchange binds the session to both ends, a session
// key wraps the browser token, and HMACs over fresh nonces prove the token on every connect.
// Every string below is spelled exactly as the Rust side builds it — one extra character and
// the relay refuses the pairing.

export const PAIRING_SCHEME = "opencode-browser-pairing-v3";

const CONTEXT = "opencode-browser-pairing-v3";
const CODE_SALT = `${CONTEXT}|code`;
const CODE_ITERATIONS = 100_000;
const CODE_KEY_LENGTH = 32;

const encoder = new TextEncoder();

// Crockford base32 (pairing.rs CROCKFORD). A user reading a code off a terminal types O for 0
// and I or L for 1; pairing.rs normalizes the same way.
const CODE_ALPHABET = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const CODE_LENGTH = 8;

const endpoint = (port) => `127.0.0.1:${port}/extension`;

export function normalizeCode(input) {
  let code = "";
  for (const c of String(input ?? "").toUpperCase()) {
    if (c === "-" || /\s/.test(c)) continue;
    code += c === "I" || c === "L" ? "1" : c === "O" ? "0" : c;
  }
  return code;
}

export function isPairingCode(input) {
  const code = normalizeCode(input);
  return code.length === CODE_LENGTH && [...code].every((c) => CODE_ALPHABET.includes(c));
}

export function formatCode(input) {
  const code = normalizeCode(input);
  return code.length === CODE_LENGTH ? `${code.slice(0, 4)}-${code.slice(4)}` : code;
}

// Bytes <-> text: Chrome's btoa/atob are one byte per character.

function binary(bytes) {
  let text = "";
  for (const byte of bytes) text += String.fromCharCode(byte);
  return text;
}

export function bytesFrom(text) {
  return encoder.encode(text);
}

export function hex(bytes) {
  return [...bytes].map((b) => b.toString(16).padStart(2, "0")).join("");
}

export function base64url(bytes) {
  return btoa(binary(bytes)).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

export function fromBase64url(text) {
  const padded = text.replace(/-/g, "+").replace(/_/g, "/") + "=".repeat((4 - (text.length % 4)) % 4);
  return Uint8Array.from(atob(padded), (c) => c.charCodeAt(0));
}

export function newNonce() {
  return base64url(crypto.getRandomValues(new Uint8Array(32)));
}

async function hmac(keyBytes, ...parts) {
  const key = await crypto.subtle.importKey("raw", keyBytes, { name: "HMAC", hash: "SHA-256" }, false, ["sign"]);
  const length = parts.reduce((total, part) => total + part.length, 0);
  const message = new Uint8Array(length);
  let at = 0;
  for (const part of parts) {
    message.set(part, at);
    at += part.length;
  }
  return new Uint8Array(await crypto.subtle.sign("HMAC", key, message));
}

/**
 * The key material a code stands for: PBKDF2-SHA256(code, "…|code", 100k) printed as hex.
 * pairing_session_key uses that hex text as the HMAC key, not its bytes.
 */
export async function keyFromCode(code) {
  const base = await crypto.subtle.importKey("raw", bytesFrom(normalizeCode(code)), "PBKDF2", false, ["deriveBits"]);
  const bits = await crypto.subtle.deriveBits(
    { name: "PBKDF2", hash: "SHA-256", salt: bytesFrom(CODE_SALT), iterations: CODE_ITERATIONS },
    base,
    CODE_KEY_LENGTH * 8,
  );
  return bytesFrom(hex(new Uint8Array(bits)));
}

/** HMAC(token, "…|role|endpoint|peer nonce|own nonce"): the token path's proof, both ways. */
export async function pairingProof(token, role, port, peerNonce, ownNonce) {
  const text = `${CONTEXT}|${role}|${endpoint(port)}|${peerNonce}|${ownNonce}`;
  return base64url(await hmac(bytesFrom(token), bytesFrom(text)));
}

/** HMAC(session key, "…|proof|role"): the code path's proof, both ways. */
export async function sessionProof(sessionKey, role) {
  return base64url(await hmac(sessionKey, bytesFrom(`${CONTEXT}|proof|${role}`)));
}

export async function createEcdh() {
  const pair = await crypto.subtle.generateKey({ name: "ECDH", namedCurve: "P-256" }, false, ["deriveBits"]);
  const raw = new Uint8Array(await crypto.subtle.exportKey("raw", pair.publicKey));
  return { pair, publicKey: base64url(raw) };
}

export async function ecdhSecret(pair, peerPublicKey) {
  const peer = await crypto.subtle.importKey("raw", fromBase64url(peerPublicKey), { name: "ECDH", namedCurve: "P-256" }, false, []);
  return new Uint8Array(await crypto.subtle.deriveBits({ name: "ECDH", public: peer }, pair.privateKey, 256));
}

/** HMAC(codeKey, "…|session|endpoint|ext nonce|relay nonce|ext key|relay key|" || ECDH secret). */
export async function sessionKey(codeKey, secret, transcript) {
  const text =
    `${CONTEXT}|session|${endpoint(transcript.port)}|${transcript.extensionNonce}|` +
    `${transcript.relayNonce}|${transcript.extensionKey}|${transcript.relayKey}|`;
  return hmac(codeKey, bytesFrom(text), secret);
}

/** The token masked with HMAC(session key, "…|wrap"): pairing.rs wrap_token, base64url. */
export async function wrapToken(session, token) {
  return maskToken(session, token);
}

export async function unwrapToken(session, wrapped) {
  return maskToken(session, wrapped);
}

async function maskToken(session, token) {
  const bytes = fromBase64url(token);
  const mask = await hmac(session, bytesFrom(`${CONTEXT}|wrap`));
  return base64url(bytes.map((byte, index) => byte ^ mask[index]));
}
