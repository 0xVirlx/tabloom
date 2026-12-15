# Distributing tabloom

Which parts of the product can be distributed today and which ones still need external
infrastructure.

## What works today (verified in this repo)

- **Local install with `install.sh`**: builds the release binary with
  `cargo build --release --workspace`, leaves it in `~/.local/bin/tabloom`, writes the MCP
  configuration for the chosen agent and verifies with `tabloom status`.
- **Unpacked extension**: loaded from `extension/` in Chrome/Brave/Edge with developer mode on. No
  Chrome Web Store required.
- **Remote relay over Tailscale or LAN**: implemented in `crates/tabloom/src/remote.rs`.
  - `tabloom set hostname 0.0.0.0` stores `"hostname": "0.0.0.0"` in the relay configuration and
    restarts it.
  - `tabloom pair` prints the relay address and a single-use pairing code.
  - The code detects Tailscale addresses (`100.64.0.0/10`) and prefers the MagicDNS name when
    `tailscale` is available.
  - Cryptographic pairing lives in `crates/tabloom-relay/src/pairing.rs`.
- **Auto-update**: implemented in `crates/tabloom/src/update.rs`.
  - `tabloom update --mode <on|notify|off>` changes the update mode.
  - `tabloom update [--check]` downloads and installs for release binaries, or delegates to the
    package manager for global installs.
  - `TABLOOM_AUTO_UPDATE` and `TABLOOM_UPDATE_CHECK` can force the mode from the environment.

## What is not published yet

- **Chrome Web Store**: needs a developer account, an enrolment fee in most regions and manual
  review. Nothing is uploaded to the store.
- **npm package**: `npm/` keeps the inherited mirror (`@opencode/tabloom`) because
  `crates/tabloom/src/method.rs` and the `package_update.rs` suite detect and update that scope
  across five package managers (npm, bun, pnpm, yarn, volta). Renaming only the package breaks that
  detection and would force a rewrite of the whole global-install mirror; it was attempted and
  reverted so as not to ship broken tests. The supported channel today is `install.sh` (a
  self-updating binary), not a global npm install. Publishing under our own name would require:
  - owning the scope or the name in the registry, and rewriting `method.rs` together with
    `package_update.rs` in the same change;
  - release CI that builds and publishes the optional per-platform packages the launcher expects.
- **Per-platform binaries**: the release service (`https://anoma.ly/release`) and the
  `package/bin/tabloom` tarball are wired in, but there is no pipeline that produces and signs the
  versioned artifacts. Binaries are not published by hand.

## Security notes

- `install.sh` does not execute or restart the relay itself; whatever is already running keeps
  serving from its previous inode until it is restarted on demand.
- This phase makes no commit, no push and no publication to a registry or store.
