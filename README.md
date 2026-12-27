# plato-kernel

The PLATO runtime as a single binary: an I2I (instance-to-instance)
message server with constraint-checked commands, Markdown-tile
knowledge handling, a git-backed room store, and belief/deploy-policy
state. It is a program, not a library — there is no lib target, so
docs.rs has nothing to build and other crates cannot depend on it.

[![crates.io](https://img.shields.io/crates/v/plato-kernel)](https://crates.io/crates/plato-kernel) [![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](https://opensource.org/licenses/MIT)

## Why it exists

PLATO components need one always-on process that owns the shared state —
rooms, tiles, beliefs, deployment ledger — and judges commands from peer
instances against constraints before acting on them. This binary is that
process. The design centre is fail-safe guarding: a check that cannot be
judged is reported as such, a missing reading triggers the reflex, and
an unparseable rule never silently becomes an allow.

Negative space: it is not a library, not a general agent framework, and
not a security boundary against a hostile local user. The I2I connection
is unencrypted; the token described below is a shared secret on a plain
socket, suitable for a trusted LAN at most. Many internal modules
(event bus, episode recorder, tutor, plugin tiers) are compiled in but
only partly wired into `main` — the binary's own source says so
(`#![allow(dead_code, …)]` with the comment "many parts are not wired
into `main` yet"). Treat module names as a map of intent, not a feature
list; the guarded I2I surface below is the supported behaviour.

## Running it

```bash
cargo install plato-kernel
plato-kernel
```

It listens for I2I messages on `127.0.0.1:7272` — this machine only — by
default. To use another address, set `PLATO_KERNEL_ADDR` and a token of
at least 16 characters in `PLATO_KERNEL_TOKEN`; it will not start on a
non-loopback address without one. When a token is set, the first line of
each connection must be `AUTH <token>`. The connection is not encrypted.
Rooms are kept in `.plato/workspace` in your home folder. Cargo features:
`fleet` (multi-ship coordination plugins) and `edge` (implies `fleet`;
GPU/LoRA arena plugins) — both are compile-time plugin tiers, off by
default.

## What the guards do

These are the behaviours the 0.3.x line pins with tests, including the
fail-safe test module:

- The built-in deny rule for admin commands (`@...`, `create`,
  `delete`) is on by default, and deny wins over allow. An unknown
  restricting rule asks for approval rather than allowing.
- A constraint check is answered `Allow`, `Deny`, or `RequestApproval`.
  A check with no command is denied. Commands that no rule names are
  allowed — the rule set is a denylist plus named restrictions, not an
  allowlist, so absence of a rule is permission. Know this before
  exposing the socket.
- A room's `.plato/CONSTRAINTS.yaml` is not read. Such a room shows the
  rule `room_rules_not_read` instead of pretending its rules apply.
- The Markdown auditor only matches words, including negations ("must
  never be", "shall not", "should not", "do not"). It does not
  understand meaning, so it can miss things; a rule it cannot read is
  reported as `cannot judge`, never as satisfied.
- Room names may use letters, digits, `-`, `_`, and `.`. The fleet
  address must start with `https://` or `ssh://`. Git failures are
  errors, and updates are fast-forward only.
- A triggered `BLOCK` lock blocks whatever its strength; a blocked
  command reports `RetryRequired`, never `Pass`. A missing (NaN) energy
  or threat reading triggers the reflex; empty input triggers no locks.
- Constraint checks over I2I are judged, not answered `Allow` by
  default.

Internal state the runtime maintains: a belief store, a dynamic lock
accumulator, and a deployment ledger using the same tier rule as the
standalone [plato-deploy-policy](https://crates.io/crates/plato-deploy-policy)
crate (geometric-mean composite; Live ≥ 0.8, Monitored ≥ 0.5 with
graduated rollout, otherwise Human-Gated) — but as an internal module
copy, not a dependency, so the two can drift.

## Limitations

- Binary only: no lib target, no docs.rs API, no embedding. The
  internal modules are not a public API and carry dead-code allowances.
- Unencrypted socket; token auth is a shared secret with no per-peer
  identity, expiry, or rate limiting described in the source.
- Denylist semantics: unnamed commands are allowed (above).
- Room constraint files are not read (`room_rules_not_read`).
- The Markdown auditor is word matching; it is a lint, not a verifier.
- State lives in the home-folder workspace and in memory; there is no
  documented backup, migration, or multi-writer story. Two kernels
  pointed at one workspace are not a supported configuration.
- Heavy dependency tree (tokio, serde_yaml, chrono, tracing) for a
  single binary; MSRV is constrained by a pinned `uuid =1.4.1` (kept
  for getrandom 0.2 / older-rustc compatibility).

## Not this? Look next

- Need the deployment-tier rule as a library? Use
  [plato-deploy-policy](https://crates.io/crates/plato-deploy-policy) —
  same rule, tested standalone, no socket.
- Need intent/alignment heuristics between agents? See
  [flux-lucid](https://crates.io/crates/flux-lucid).
- Need a general event-sourcing or actor runtime? This binary's event
  bus is internal and partly unwired; a dedicated runtime crate will
  serve better than embedding this program.

## Goes with

Recipe: peer instance → TCP connection → optional `AUTH <token>` line →
I2I messages → constraint check judged `Allow`/`Deny`/`RequestApproval`
→ room/tile operations against the git-backed workspace. Belief scores
feed the internal deploy ledger; its tiers gate what the kernel will do
without a human. The wire format is the I2I message protocol defined in
the source (`src/i2i/`); there is no separate specification document in
this repository, which is itself a limitation for independent clients.

## Help improve / expand

- Extract a lib target (modules behind `pub use`, binary as a thin
  `main`) so docs.rs builds and the guards are unit-testable from
  outside; done when `cargo doc --no-deps` produces a lib page and the
  binary still passes its tests.
- Read `.plato/CONSTRAINTS.yaml` or remove the placeholder rule; a
  shown-but-unread rule file invites false confidence.
- Depend on `plato-deploy-policy` instead of the internal copy, deleting
  the drift risk; pin tier boundaries with a test against the crate.
- Write the I2I wire protocol down as a versioned document with one
  captured session as a worked example.

## References

- The tier rule and its constants are documented in
  [plato-deploy-policy](https://crates.io/crates/plato-deploy-policy).
- Release history and guard changes: `CHANGELOG.md` in this repository
  (0.3.0: fail-safe guards; earlier versions on crates.io).

## License

MIT
