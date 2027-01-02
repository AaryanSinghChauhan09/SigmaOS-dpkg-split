# SigmaOS-dpkg-split

dpkg-split(1)-compatible .deb archive splitter/joiner (-s/-j/-I/-a/-l/-d)

**Status:** Implemented · stability `beta` · rust · GPL-3.0-or-later

## Component Contract

- **Provides:** `dpkg-split`, `sigmaos-dpkg-split`
- **Depends on:** `SigmaOS-dpkg`
- **Test evidence:** `cargo test; differential vs dpkg-split 1.22.6; tests/build-deb.sh PASS`
- **Next milestone:** --root path edge cases, depot compaction corner cases

## Overview

SigmaOS component. License: GPL-3.0-or-later. Rolling release.

`dpkg-split(1)`-compatible `.deb` archive splitter/joiner.

## Build

```sh
cargo build && cargo test
```

## Usage

```sh
dpkg-split -s [-S kibs] [-a arch] [--msdos] [-o prefix] file.deb
dpkg-split -j [-o output.deb] part.1ofN.deb part.2ofN.deb ...
dpkg-split -I part.1ofN.deb ...        # part descriptor info
dpkg-split -a [-d depotdir] [-o out] part.NofM.deb   # auto accumulate
dpkg-split -l [-d depotdir]            # list unmatched depot parts
dpkg-split -d [-d depotdir] [pkg...]   # discard depot parts
```

Parts are named `<base>.<n>of<m>.deb` and carry a `debian-split`
ar member describing package, version, architecture, original MD5,
length, chunk size, and part number/total. Joining reassembles the
original archive byte-identically regardless of part order.

## Packaging

`scripts/build-deb.sh` builds the binary with cargo and packs it as
`sigmaos-dpkg-split_<ver>_<arch>.deb` via `dpkg-deb` for the SigmaOS Debian overlay
(`SigmaOS-pkgs-deb`, suite `trixie-sigmaos`). The binary
installs as `/usr/bin/sigmaos-dpkg-split` — never the upstream archive name — so
it cannot collide with the corresponding Debian package.
`tests/build-deb.sh` verifies the package. Flags: `--debug`,
`--output=DIR`, `--version=VER` (default `0.1.0-1` from `Cargo.toml`).

## What's next

- Declared next milestone: --root path edge cases, depot compaction corner cases
- Harden edge cases, extend differential tests against the reference behavior, and wire the component into the ISO image / dependent suites.
- Agent entry points: `AGENTS.md` (rules), `STATUS.md` (current state + fleet connections), `COMPONENT.toml` (contract), `wiki/` (full docs).

## See Also
- [SigmaOS](https://github.com/AaryanSinghChauhan09/SigmaOS)

## Depends on

- [SigmaOS-dpkg](https://github.com/AaryanSinghChauhan09/SigmaOS-dpkg) — `dpkg`-compatible Debian package manager core for SigmaOS — `.deb` ar

## Links

- [Repository](https://github.com/AaryanSinghChauhan09/SigmaOS-dpkg-split)
- [README](../README.md) · [AGENTS](../AGENTS.md) · [COMPONENT.toml](../COMPONENT.toml)
- [SigmaOS Fleet Registry](https://github.com/AaryanSinghChauhan09/SigmaOS)
- [SigmaOS Documentation](https://github.com/AaryanSinghChauhan09/SigmaOS/wiki)
