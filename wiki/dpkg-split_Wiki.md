# SigmaOS-dpkg-split Component Wiki

dpkg-split(1)-compatible .deb archive splitter/joiner (-s/-j/-I/-a/-l/-d)

## Overview

SigmaOS-dpkg-split is a SigmaOS component. **Language:** rust · **Tier:** 2 · **Stability:** beta

**Provides:** `dpkg-split`, `sigmaos-dpkg-split`

**Depends on:** `SigmaOS-dpkg`

**License:** GPL-3.0-or-later · **Maturity:** Implemented

**Test evidence:** cargo test; differential vs dpkg-split 1.22.6; tests/build-deb.sh PASS

## Engineering principles

SigmaOS components follow fleet-wide rules: single responsibility,
fail-fast errors, secure defaults, SOLID/GRASP, DRY/KISS/YAGNI,
AAA + FIRST testing, SigmaOS identity only, GPL-3.0-or-later, and
`#![forbid(unsafe_code)]` outside kernel/driver modules.

## Development & verification

Run the build/test/lint gates before committing:

```sh
cargo build
cargo test
cargo clippy -- -D warnings
cargo fmt --check
```

See `AGENTS.md` and `COMPONENT.toml` for the full contract and agent rules.

## Roadmap

**Next milestone:** --root path edge cases, depot compaction corner cases

## See Also

- [Home](Home.md)
- [SigmaOS connector](https://github.com/AaryanSinghChauhan09/SigmaOS) — fleet registry and hub

---

*This page summarizes registry metadata; implementation details are established from the component repository's source, CI, and release evidence.*
