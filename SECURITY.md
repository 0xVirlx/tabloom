# Security

Tabloom drives your real browser, with your sessions inside it. The security model is what makes
that acceptable, so it is treated as part of the product, not as a footnote.

## Model

1. **Explicit tab ownership.** An agent only acts on tabs it opened (agent tabs) or that the user
   lends it. There is no implicit adoption by group, title or opener.
2. **Method allowlist.** The extension is the authority over the Chrome APIs; the relay can only
   request permitted methods. There is no arbitrary `chrome.*` dispatch.
3. **Per-host permissions.** `ask` mode by default: the client requests permission for a new host
   (elicitation) or the user grants it in settings.
4. **Secrets.** Cookies and storage are limited to the tab's hosts; network capture redacts
   credentials; `Cookies.clear` is out of scope by design.
5. **Isolated code.** `execute` runs in QuickJS with no Node and no network, under bounded CPU,
   memory and time, and touches the browser only through the relay tools.
6. **Pairing.** Single-use code with an expiry; browser tokens are not reused across relays.

## What it is not

- It is not a sandbox against you: if you give the agent a tab with your bank open and permission
  for that host, it can act there.
- It does not protect you from a malicious agent that already controls your terminal: that agent
  can speak the protocol directly.

## Reporting

Open an issue at https://github.com/0xVirlx/tabloom labelled `security`, or contact the
maintainer privately through the same repository. There is no bug bounty. Flaws in the permission
model, the bridge framing and the credential redaction are fixed before anything else.

## Disclosure

The flaw and the fix are published in `CHANGELOG.md` with the commit, without exploitable detail
until the fix is in a release.
