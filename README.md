# SigmaOS-dpkg-split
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

## See Also
- [SigmaOS](https://github.com/AaryanSinghChauhan09/SigmaOS)
