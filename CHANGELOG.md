# Changelog

## 0.3.0

Release date: see crates.io.

### Changed
- The I2I server listens on this machine only by default. Other addresses need `PLATO_KERNEL_TOKEN`. New setting `PLATO_KERNEL_ADDR`.
- The admin deny rule is on by default. Deny wins over allow. An unknown restricting rule asks for approval.
- Rooms are kept in `.plato/workspace` in your home folder.
- Stricter room names. The fleet address must start with `https://` or `ssh://`. Failed git commands are errors. Updates are fast-forward only.
- A triggered `BLOCK` lock blocks, whatever its strength.
- A blocked command reports `RetryRequired`, never `Pass`.

### Fixed
- Constraint checks over I2I are judged instead of answered `Allow`.
- The auditor handles "must never be", "shall not", "should not" and "do not" rules, and says when it cannot judge one.
- A missing (NaN) energy or threat reading triggers the reflex.
- A message for one absent recipient waits for them instead of going to others.
- Empty input triggers no locks.
- Panics on short commands, non-ASCII text and out-of-range positions.
- The build no longer depends on a crate whose required versions are all yanked.
