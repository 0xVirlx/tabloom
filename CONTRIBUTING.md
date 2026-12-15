# Contributing

A single-maintainer project, but with fixed rules so that work from other agents and mine does
not collide.

## Flow

1. `cargo build --workspace` before you start: if the baseline does not compile, it is not your
   branch.
2. One branch per change (`phase2/route`, `fix/handoff-click`), never direct commits to `main`
   for work in progress.
3. `cargo fmt --all` and `cargo clippy --workspace --all-targets -- -D warnings` before
   committing.
4. A real test of the change against a browser (`tabloom serve` plus the extension), not only
   unit tests.
5. Imperative commits that carry the why: `route: mock by pattern as well as by URL`.

## Code rules

- No new crate without a place in `docs/architecture.md`; if the `tabloom-core` contract changes,
  the document changes in the same commit.
- New tools expose their full schema and description in the registry: the description is the
  documentation the agent reads.
- No `unwrap()` on paths that serve a client; return typed errors upwards.
- `execute` code gains no capability an MCP client does not have: same validations, same
  allowlists.

## Licensing of contributions

By submitting code you agree that it is distributed under AGPL-3.0-or-later. Code derived from
anomalyco/browse remains MIT and keeps its notice (see `THIRD-PARTY.md`).

Bugs and fixes: open an issue or a pull request at
https://github.com/0xVirlx/tabloom.
