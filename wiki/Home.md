# SigmaOS-dpkg-split Wiki

Welcome to the SigmaOS-dpkg-split documentation.

dpkg-split(1)-compatible .deb archive splitter/joiner (-s/-j/-I/-a/-l/-d).

## Pages

- [dpkg-split_Wiki](dpkg-split_Wiki.md)

## Quick links

- [README](../README.md) — quick-start and usage
- [COMPONENT.toml](../COMPONENT.toml) — SigmaOS component metadata
- [STATUS.md](../STATUS.md) — component status and agent notes

## Debian-track readiness

Ships as a `sigmaos-*` `.deb` in the `trixie-sigmaos` apt overlay
(`scripts/build-deb.sh`, `deb-lintian` CI gate). Open release gates —
signed publish via `SigmaOS-pkgs-deb`, HTTPS hosting via
`SIGMAOS_DEB_REPO_URL`, installed-system `apt install` +
piuparts/autopkgtest verification — are tracked in `STATUS.md`
"Debian-track readiness". Fleet release checklist: SigmaOS-meta
`STATUS.md` "Debian-edition readiness".

## Verification

Differential-verified vs real `dpkg-split` 1.22.6 (C rewrite) across ~180 scenarios: option conflicts/`--`/bundles, strtol `-S` validation, streaming progress output, `-j`/`-a`/`-d`/`-I` semantics, C…
