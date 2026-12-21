# Changelog

## Unreleased

### Added

- ship changelog.Debian.gz in .deb payload (2026-12-20, `fa93d47`)
- add .deb packaging for the SigmaOS Debian overlay (2026-12-20, `3477fb3`)
- dpkg-split(1)-compatible .deb splitter/joiner (2026-12-15, `d322979`)

### Fixed

- byte-faithful argv handling for non-UTF-8 filenames (2026-12-21, `38a1db0`)
- reference-faithful action conflicts, ReadError variant, msdos part naming via part_output_path (2026-12-21, `ebd2fb1`)
- strip ELF payload and repair changelog test (2026-12-20, `b045d01`)
- reference common-licenses/GPL-3 in copyright (2026-12-20, `c800922`)
