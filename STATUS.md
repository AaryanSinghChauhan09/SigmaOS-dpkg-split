# SigmaOS-dpkg-split — Current Working & Connection Status

## Component

- **Name:** SigmaOS-dpkg-split
- **Description:** dpkg-split(1)-compatible .deb archive splitter/joiner (-s/-j/-I/-a/-l/-d)
- **Manifest:** `COMPONENT.toml`
- **Agent rules:** `AGENTS.md`

## Working status

- Implementation: Rust crate (`src/lib.rs` + `src/main.rs`), real working code — no stubs.
- Verification gates: `cargo build`, `cargo test`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --check`.
- Tests: 9 unit + 8 AAA integration tests under `tests/`; output verified byte-identical against the reference `dpkg-split` (split/join/info/admitdir/discard diagnostics).

## Contract

- Provides:  dpkg-split  sigmaos-dpkg-split
- Depends on:  SigmaOS-dpkg
- Interconnect hook: `tools-sigmaos.sh`

## Connection status

- Part of the SigmaOS multi-repository component ecosystem; single `main` branch per repository.
- Cross-component wiring is declared in `COMPONENT.toml` ([contract] provides/depends_on) and exercised through `tools-sigmaos.sh`.
- Gaps and next milestones are tracked in `COMPONENT.toml` ([maturity]) and the project wiki.

## AI agent rules for future development

See `AGENTS.md` — it is the authoritative rule set (build/test gates, no-unsafe, AAA tests,
GPL-3.0-or-later, SigmaOS identity only).
