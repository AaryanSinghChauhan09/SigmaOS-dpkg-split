# AGENTS.md — SigmaOS-dpkg-split

## Build & Test

```sh
cargo build
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --check
```

## Rules

- No unsafe code (`#![forbid(unsafe_code)]`).
- No hardcoded secrets — env vars or secret manager only.
- GPL-3.0-or-later. SigmaOS identity only; no upstream project references.
- Single `main` branch; feature branches only for work needing tests.
- Tests follow AAA pattern.
- Component manifest: `COMPONENT.toml`. Interconnect: `tools-sigmaos.sh`.
- NO DEMO & NO STUB — real working code only.

## Component notes

- `dpkg-split(1)`-compatible: `-s/--split` (`--partsize`, `-a/--arch`,
  `--msdos`, `-o` prefix, `--nocheck`), `-j/--join` (`-o`), `-I/--info`,
  `-a/--auto` depot accumulation, `-l/--listq`, `-d/--discard`,
  `--depotdir`/`--admindir` (`<admindir>/parts/` + `<admindir>/parts/parts/`
  depot layout), `--search`-style admitdir resolution.
- `src/lib.rs` owns ar/tar handling (via `sigmaos_dpkg::DebArchive`),
  the `debian-split` descriptor format (`2.1`), split/join/info/discard,
  and the depot state machine (`auto_accumulate`, `list_depot`,
  `depot_dir`). `src/main.rs` is the CLI with reference-faithful
  diagnostics (`still want N and M`, `part N is missing`, `file 'x' is
  not an archive part`).
- Split parts are themselves ar archives (`debian-split` + `data.N`
  holding a raw byte slice of the original `.deb`); joining verifies
  package/version/arch/md5/length/every identity before reassembly.
- Differential contract: stdout/stderr/rc and generated part bytes must
  match the reference tool for the supported option surface; extend
  `tests/` fixtures when adding flags.
- Differential-verified vs real `dpkg-split` 1.22.6 (C rewrite) across
  ~180 scenarios: option conflicts/`--`/bundles, strtol `-S` validation,
  streaming progress output, `-j`/`-a`/`-d`/`-I` semantics, C
  `dirname`/`basename` path handling, byte-faithful argv (non-UTF-8
  names), and the in-place `clean_msdos_filename` stale-byte quirk
  reproduced exactly (rejected bytes skip two source bytes, leaving the
  original buffer byte at the dest slot).
- Depends on `sigmaos_dpkg` (`../SigmaOS-dpkg`) for `.deb` ar parsing.

## Repository Skill

- Read `.agents/skills/sigmaos-dpkg-split-maintenance/SKILL.md` before changing code, tests, manifests, or documentation.
- Also load `~/.agents/skills/sigmaos-universal-component-maintenance/SKILL.md` (universal rules for all SigmaOS repos).
- Also load `~/.agents/skills/sigmaos-engineering-principles-extended/SKILL.md` (domain-specific rules).
- Also load `.agents/skills/sigmaos-debian-mint-parity/SKILL.md`, `.agents/skills/sigmaos-testing-and-verification/SKILL.md`, and `.agents/skills/sigmaos-docs-wiki-and-security/SKILL.md`.
