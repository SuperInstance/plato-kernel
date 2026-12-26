# plato-kernel

[![crates.io](https://img.shields.io/crates/v/plato-kernel)](https://crates.io/crates/plato-kernel) [![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](https://opensource.org/licenses/MIT)


Core Rust crate for the PLATO knowledge system — event sourcing, constraint filtering, tile lifecycle management.

## Features

- **Event Sourcing** — Every knowledge change is an immutable event
- **Constraint Filtering** — Validate tiles against domain constraints
- **Tile Lifecycle** — Parse Markdown into tiles and pick the ones to inject
- **Rust Performance** — Zero-cost abstractions for knowledge operations

## Install

This crate is a program, not a library.

```bash
cargo install plato-kernel
```

It listens for I2I messages on `127.0.0.1:7272`, so this machine only by default. To use another address, set `PLATO_KERNEL_ADDR` and a token of at least 16 characters in `PLATO_KERNEL_TOKEN`. It will not start on such an address without one. When a token is set, the first line of each connection must be `AUTH <token>`. The connection is not encrypted.

## What the guards do

- The built-in deny rule for admin commands (`@...`, `create`, `delete`) is on.
- A constraint check is answered `Allow`, `Deny` or `RequestApproval`. A check with no command is denied. Commands that no rule names are allowed.
- A room's `.plato/CONSTRAINTS.yaml` is not read yet. Such a room shows the rule `room_rules_not_read`.
- The Markdown auditor only matches words. It does not understand meaning, so it can miss things. A rule it cannot read is reported as `cannot judge`.
- Room names may use letters, digits, `-`, `_` and `.`. Git failures are errors.

## Version history

- 0.3.0: fail-safe guards; see CHANGELOG.md. Release date: see crates.io.
- Earlier versions: see crates.io.

## Part of the Cocapn Fleet

The foundation that all PLATO components build on. Written in Rust for performance-critical knowledge operations.

## License

MIT