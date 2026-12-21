// SPDX-License-Identifier: GPL-3.0-or-later
//! dpkg-split — split/join `.deb` archives into transport-sized parts.
//!
//! Faithful port of Debian `dpkg-split` (dpkg 1.22.x) part format:
//! - `-s/--split` slices the original `.deb` file into `every`-byte
//!   chunks; each part is an `ar` archive carrying a `debian-split`
//!   descriptor and a `data.N` member holding the raw slice.
//! - `-j/--join` reassembles parts (order-independent) into a `.deb`.
//! - `-I/--info`, `-a/--auto` depot accumulation, `-l/--listq`,
//!   `-d/--discard`.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

use std::ffi::OsStr;
use std::fmt;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use md5::{Digest, Md5};
use sigmaos_dpkg::{Control, DebArchive, DebError};

/// Part descriptor format version understood by this implementation.
pub const PART_VERSION: &str = "2.1";

/// Errors produced by split/join/info/depot operations.
#[derive(Debug)]
pub enum SplitError {
    /// Underlying I/O failure.
    Io(io::Error),
    /// `.deb`/part archive could not be parsed.
    Deb(DebError),
    /// Archive is a valid `.deb` but not a split part (or vice versa).
    NotPart(PathBuf),
    /// Part file could not be read at all.
    ReadArchive(PathBuf, String),
    /// File is not a split part in `-j` context; the reference appends
    /// leftover errno text (`Success` for ar files, ENOTTY otherwise).
    NotArchivePart {
        /// Offending path.
        path: PathBuf,
        /// errno-style suffix.
        detail: &'static str,
    },
    /// Part descriptor is malformed.
    BadPart(String),
    /// Parts do not describe the same original file.
    NotSameFile {
        /// First representative path.
        a: PathBuf,
        /// Second representative path.
        b: PathBuf,
        /// Pre-rendered `-I` blocks for both files.
        info: String,
    },
    /// Two parts claim the same part number.
    DuplicatePart {
        /// Part number.
        number: u32,
        /// First path.
        a: PathBuf,
        /// Second path.
        b: PathBuf,
    },
    /// A part number in `1..=total` is absent.
    MissingPart(u32),
    /// Usage-level failure (missing operands, bad options).
    Usage(String),
    /// Input is not a readable `.deb`; report mirrors the reference
    /// tool's `dpkg-deb --info` pipe diagnostics.
    NotDebInfo(String),
    /// A part file could be opened but not read (e.g. a directory).
    ReadError {
        /// Path being read.
        path: PathBuf,
        /// strerror-style message.
        msg: String,
    },
    /// A part file could not be created during `-s`.
    CreateFailed {
        /// Target path.
        path: PathBuf,
        /// strerror-style message.
        msg: String,
    },
    /// The joined output file could not be opened for writing.
    OpenOutputFailed {
        /// Target path.
        path: PathBuf,
        /// strerror-style message.
        msg: String,
    },
    /// The depot directory could not be created.
    CannotCreateDir {
        /// Target path.
        path: PathBuf,
        /// strerror-style message.
        msg: String,
    },
    /// A new depot entry file could not be opened for writing.
    DepotFileFailed {
        /// Target path.
        path: PathBuf,
        /// strerror-style message.
        msg: String,
    },
}

impl fmt::Display for SplitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "{e}"),
            Self::Deb(e) => write!(f, "{e}"),
            Self::NotPart(p) => write!(f, "file '{}' is not an archive part", p.display()),
            Self::ReadArchive(p, e) => {
                write!(f, "failed to read archive '{}': {e}", p.display())
            }
            Self::NotArchivePart { path, detail } => write!(
                f,
                "file '{}' is not an archive part: {detail}",
                path.display()
            ),
            Self::BadPart(m) => write!(f, "{m}"),
            Self::NotSameFile { a, b, .. } => write!(
                f,
                "files '{}' and '{}' are not parts of the same file",
                a.display(),
                b.display()
            ),
            Self::DuplicatePart { number, a, b } => write!(
                f,
                "there are several versions of part {number} - at least '{}' and '{}'",
                a.display(),
                b.display()
            ),
            Self::MissingPart(n) => write!(f, "part {n} is missing"),
            Self::Usage(m) => write!(f, "{m}"),
            Self::NotDebInfo(m) => write!(f, "{m}"),
            Self::ReadError { path, msg } => {
                write!(f, "error reading {}: {}", path.display(), msg)
            }
            Self::CreateFailed { path, msg } => {
                write!(f, "unable to create '{}': {}", path.display(), msg)
            }
            Self::OpenOutputFailed { path, msg } => {
                write!(
                    f,
                    "unable to open output file '{}': {}",
                    path.display(),
                    msg
                )
            }
            Self::CannotCreateDir { path, msg } => {
                write!(f, "cannot create directory {}: {}", path.display(), msg)
            }
            Self::DepotFileFailed { path, msg } => {
                write!(
                    f,
                    "unable to open new depot file '{}': {}",
                    path.display(),
                    msg
                )
            }
        }
    }
}

impl SplitError {
    /// Full stderr report for this error (prefixes + diagnostics included).
    pub fn report(&self) -> String {
        match self {
            Self::NotDebInfo(m) => format!(
                "dpkg-deb: error: {m}\ndpkg-split: error: no package information in '<dpkg-deb --info pipe>'"
            ),
            _ => format!("dpkg-split: error: {self}"),
        }
    }
}

impl std::error::Error for SplitError {}

impl From<io::Error> for SplitError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<DebError> for SplitError {
    fn from(e: DebError) -> Self {
        Self::Deb(e)
    }
}

/// Parsed `debian-split` descriptor plus part payload metadata.
#[derive(Debug, Clone)]
pub struct PartInfo {
    /// Descriptor format version (always `2.1` today).
    pub part_version: String,
    /// Source `Package` field.
    pub package: String,
    /// Source `Version` field.
    pub version: String,
    /// MD5 of the complete original `.deb`.
    pub md5: String,
    /// Original `.deb` length in bytes.
    pub length: u64,
    /// Chunk size the original was split with.
    pub every: u64,
    /// This part's number (1-based).
    pub number: u32,
    /// Total number of parts.
    pub total: u32,
    /// Source `Architecture` field.
    pub arch: String,
    /// This part's slice length in bytes.
    pub data_len: u64,
    /// Byte offset of this slice in the original file.
    pub offset: u64,
    /// On-disk size of the part file.
    pub file_size: u64,
    /// Path the part was read from.
    pub path: PathBuf,
}

/// A loaded part: descriptor plus raw slice bytes.
#[derive(Clone)]
pub struct PartFile {
    /// Parsed descriptor.
    pub info: PartInfo,
    /// Raw `data.N` member contents (slice of the original `.deb`).
    pub data: Vec<u8>,
}

fn ar_member(out: &mut Vec<u8>, name: &str, data: &[u8]) {
    out.extend_from_slice(format!("{name:<16}").as_bytes());
    let mtime = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    out.extend_from_slice(format!("{mtime:<12}").as_bytes());
    out.extend_from_slice(b"0     "); // uid
    out.extend_from_slice(b"0     "); // gid
    out.extend_from_slice(b"100644  "); // mode
    out.extend_from_slice(format!("{:<10}", data.len()).as_bytes());
    out.extend_from_slice(b"`\n");
    out.extend_from_slice(data);
    if data.len() % 2 == 1 {
        out.push(b'\n');
    }
}

fn md5_hex(data: &[u8]) -> String {
    let mut h = Md5::new();
    h.update(data);
    format!("{:x}", h.finalize())
}

fn parse_u64(s: &str, what: &str) -> Result<u64, SplitError> {
    s.trim()
        .parse()
        .map_err(|_| SplitError::BadPart(format!("bad {what} in part descriptor: '{s}'")))
}

/// Read and validate a part file (`debian-split` + `data.N` members).
pub fn read_part(path: &Path) -> Result<PartFile, SplitError> {
    // Open failures report "failed to read archive"; read failures
    // (e.g. EISDIR on a directory) report "error reading".
    let mut f = fs::File::open(path)
        .map_err(|e| SplitError::ReadArchive(path.to_path_buf(), io_err_str(&e)))?;
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut f, &mut bytes).map_err(|e| SplitError::ReadError {
        path: path.to_path_buf(),
        msg: io_err_str(&e),
    })?;
    let file_size = bytes.len() as u64;
    let archive = DebArchive::parse(&bytes).map_err(|_| SplitError::NotPart(path.to_path_buf()))?;
    let desc_member = archive
        .member("debian-split")
        .ok_or_else(|| SplitError::NotPart(path.to_path_buf()))?;
    let desc = String::from_utf8_lossy(&desc_member.data).to_string();
    let mut lines = desc.lines();
    let take = |lines: &mut std::str::Lines<'_>, what: &str| -> Result<String, SplitError> {
        lines.next().map(|s| s.to_string()).ok_or_else(|| {
            SplitError::BadPart(format!("truncated part descriptor: missing {what}"))
        })
    };
    let part_version = take(&mut lines, "part format version")?;
    if part_version != PART_VERSION {
        return Err(SplitError::BadPart(format!(
            "unknown part format version '{part_version}'"
        )));
    }
    let package = take(&mut lines, "package")?;
    let version = take(&mut lines, "version")?;
    let md5 = take(&mut lines, "md5")?;
    let length = parse_u64(&take(&mut lines, "length")?, "length")?;
    let every = parse_u64(&take(&mut lines, "split every")?, "split every")?;
    let ntotal = take(&mut lines, "part number")?;
    let (ns, ms) = ntotal
        .split_once('/')
        .ok_or_else(|| SplitError::BadPart(format!("bad part number '{ntotal}'")))?;
    let number: u32 = ns
        .trim()
        .parse()
        .map_err(|_| SplitError::BadPart(format!("bad part number '{ntotal}'")))?;
    let total: u32 = ms
        .trim()
        .parse()
        .map_err(|_| SplitError::BadPart(format!("bad part number '{ntotal}'")))?;
    let arch = take(&mut lines, "architecture")?;

    let data_name = format!("data.{number}");
    let data_member = archive
        .member(&data_name)
        .ok_or_else(|| SplitError::BadPart(format!("part '{path:?}' lacks member {data_name}")))?;
    let data_len = data_member.data.len() as u64;
    let offset = (number as u64 - 1) * every;

    Ok(PartFile {
        info: PartInfo {
            part_version,
            package,
            version,
            md5,
            length,
            every,
            number,
            total,
            arch,
            data_len,
            offset,
            file_size,
            path: path.to_path_buf(),
        },
        data: data_member.data.clone(),
    })
}

/// Whether two parts describe slices of the same original file.
fn same_file(a: &PartInfo, b: &PartInfo) -> bool {
    a.package == b.package
        && a.version == b.version
        && a.arch == b.arch
        && a.md5 == b.md5
        && a.length == b.length
        && a.every == b.every
        && a.total == b.total
}

/// `-I` report block for one part file (or the not-a-part notice).
pub fn info_text(path: &Path) -> String {
    match read_part(path) {
        Ok(p) => {
            let i = &p.info;
            format!(
                "{}:\n    Part format version:            {}\n    Part of package:                {}\n        … version:                  {}\n        … architecture:             {}\n        … MD5 checksum:             {}\n        … length:                   {} bytes\n        … split every:              {} bytes\n    Part number:                    {}/{}\n    Part length:                    {} bytes\n    Part offset:                    {} bytes\n    Part file size (used portion):  {} bytes\n",
                path.display(),
                i.part_version,
                i.package,
                i.version,
                i.arch,
                i.md5,
                i.length,
                i.every,
                i.number,
                i.total,
                i.data_len,
                i.offset,
                i.file_size
            ) + "\n"
        }
        Err(SplitError::NotPart(_)) => {
            format!("file '{}' is not an archive part\n", path.display())
        }
        Err(e) => format!("{}: {}\n", path.display(), e),
    }
}

fn part_descriptor(info_fields: &[&str]) -> String {
    let mut s = String::new();
    for f in info_fields {
        s.push_str(f);
        s.push('\n');
    }
    s
}

/// Control fields needed to name and describe parts.
#[derive(Debug, Clone)]
pub struct SrcInfo {
    /// Source `Package` field.
    pub package: String,
    /// Source `Version` field.
    pub version: String,
    /// Source `Architecture` field.
    pub arch: String,
}

fn source_info(archive: &DebArchive, path: &Path) -> Result<SrcInfo, SplitError> {
    let control: Control = archive.control().map_err(|_| {
        SplitError::Usage(format!("no package information in '{}'", path.display()))
    })?;
    let package = control
        .get("Package")
        .ok_or_else(|| {
            SplitError::Usage(format!("no package information in '{}'", path.display()))
        })?
        .to_string();
    let version = control
        .get("Version")
        .ok_or_else(|| {
            SplitError::Usage(format!("no package information in '{}'", path.display()))
        })?
        .to_string();
    let arch = control.get("Architecture").unwrap_or("all").to_string();
    Ok(SrcInfo {
        package,
        version,
        arch,
    })
}

/// Progress events emitted while splitting, mirroring the reference
/// tool's incremental stdout writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SplitEvent {
    /// "Splitting package X into N part(s): " — fired after the source
    /// archive has been parsed and the part count is known.
    Header {
        /// Source package name.
        package: String,
        /// Total part count.
        total: u32,
    },
    /// One part file was written — prints "N ".
    Part(u32),
}

/// `-s/--split`: split `input` into parts of roughly `partsize_kib` KiB.
///
/// `prefix` defaults to the input path with a trailing `.deb` removed;
/// parts are written to `<prefix>.<i>of<n>.deb`.
/// Returns the written part paths in order.
pub fn split_file(
    input: &Path,
    partsize_kib: u64,
    prefix: Option<&Path>,
    msdos: bool,
) -> Result<(SrcInfo, Vec<PathBuf>), SplitError> {
    split_file_events(input, partsize_kib, prefix, msdos, None)
}

/// `split_file` with a progress callback for live stdout output.
pub fn split_file_events(
    input: &Path,
    partsize_kib: u64,
    prefix: Option<&Path>,
    msdos: bool,
    mut events: Option<&mut dyn FnMut(SplitEvent)>,
) -> Result<(SrcInfo, Vec<PathBuf>), SplitError> {
    // The reference stats the source first: anything that is not a
    // plain file (directories, symlinks to directories, devices) is
    // rejected before the archive is opened.
    if let Ok(md) = fs::metadata(input) {
        if !md.is_file() {
            return Err(SplitError::Usage(format!(
                "source file '{}' not a plain file",
                input.display()
            )));
        }
    }
    let mut f = fs::File::open(input).map_err(|e| {
        SplitError::Usage(format!(
            "unable to open source file '{}': {}",
            input.display(),
            io_err_str(&e)
        ))
    })?;
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut f, &mut bytes).map_err(|e| {
        SplitError::Usage(format!(
            "error reading '{}': {}",
            input.display(),
            io_err_str(&e)
        ))
    })?;
    let archive = DebArchive::parse(&bytes).map_err(|e| match e {
        DebError::NotArArchive => SplitError::NotDebInfo(format!(
            "'{}' is not a Debian format archive",
            input.display()
        )),
        _ => SplitError::NotDebInfo(format!(
            "'{}' is not a Debian format archive",
            input.display()
        )),
    })?;
    // A split part is itself an ar archive but has no control.tar member.
    if archive.control_tar_name().is_none() {
        return Err(SplitError::NotDebInfo(format!(
            "file '{}' is not a Debian binary archive (try dpkg-split?)",
            input.display()
        )));
    }
    let src = source_info(&archive, input)?;

    let every = partsize_kib
        .checked_mul(1024)
        .and_then(|v| v.checked_sub(1024))
        .filter(|v| *v > 0)
        .ok_or_else(|| SplitError::Usage("part size is invalid".to_string()))?;
    let len = bytes.len() as u64;
    let total = if len == 0 {
        1
    } else {
        len.div_ceil(every) as u32
    };
    let md5 = md5_hex(&bytes);

    // The reference concatenates the prefix verbatim with the part
    // suffix (normal mode) or splits it C-`dirname`/`basename`-style
    // for the 8.3-safe `--msdos` names.
    let prefix_os = match prefix {
        Some(p) => p.as_os_str().to_os_string(),
        None => strip_deb_suffix(input).into_os_string(),
    };
    let prefix_bytes = prefix_os.as_bytes();

    if let Some(cb) = events.as_mut() {
        cb(SplitEvent::Header {
            package: src.package.clone(),
            total,
        });
    }

    let mut written = Vec::new();
    for n in 1..=total {
        let start = (n as u64 - 1) * every;
        let end = (start + every).min(len) as usize;
        let slice = &bytes[start as usize..end];
        let desc = part_descriptor(&[
            PART_VERSION,
            &src.package,
            &src.version,
            &md5,
            &len.to_string(),
            &every.to_string(),
            &format!("{n}/{total}"),
            &src.arch,
        ]);
        let mut ar = b"!<arch>\n".to_vec();
        ar_member(&mut ar, "debian-split", desc.as_bytes());
        ar_member(&mut ar, &format!("data.{n}"), slice);
        let out = part_output_path(prefix_bytes, n, total, msdos);
        fs::write(&out, &ar).map_err(|e| SplitError::CreateFailed {
            path: out.clone(),
            msg: io_err_str(&e),
        })?;
        written.push(out);
        if let Some(cb) = events.as_mut() {
            cb(SplitEvent::Part(n));
        }
    }
    Ok((src, written))
}

fn strip_deb_suffix(p: &Path) -> PathBuf {
    let b = p.as_os_str().as_bytes();
    if b.len() >= 4 && b.ends_with(b".deb") {
        PathBuf::from(std::ffi::OsStr::from_bytes(&b[..b.len() - 4]))
    } else {
        p.to_path_buf()
    }
}

/// POSIX `dirname(3)` on raw bytes: trailing slashes stripped (all but
/// one for an all-slash path), then everything up to the last '/',
/// "." when none remains, "/" when the result would be empty.
fn c_dirname(p: &[u8]) -> Vec<u8> {
    let mut e = p.len();
    while e > 1 && p[e - 1] == b'/' {
        e -= 1;
    }
    let s = &p[..e];
    let Some(pos) = s.iter().rposition(|&c| c == b'/') else {
        return b".".to_vec();
    };
    let mut d = &s[..pos];
    while d.len() > 1 && d[d.len() - 1] == b'/' {
        d = &d[..d.len() - 1];
    }
    if d.is_empty() {
        b"/".to_vec()
    } else {
        d.to_vec()
    }
}

/// Bytes after the last '/' — the basename the reference uses for
/// `--msdos` names (verbatim: a trailing '/' yields an empty base).
fn after_last_slash(p: &[u8]) -> &[u8] {
    match p.iter().rposition(|&c| c == b'/') {
        Some(i) => &p[i + 1..],
        None => p,
    }
}

/// Faithful port of the reference `clean_msdos_filename`: an in-place
/// filter over the basename where `+` becomes `x`, ASCII uppercases are
/// lowercased, ASCII lowercase/digits are kept, and every other byte
/// takes a skip path that advances the source by *two* bytes and the
/// destination by one — leaving the destination slot holding the
/// original byte at that index (a stale-byte quirk of the reference).
/// The result is the full input-length buffer; callers truncate.
fn clean_msdos_filename(input: &[u8]) -> Vec<u8> {
    let mut buf = input.to_vec();
    let mut i = 0usize;
    let mut d = 0usize;
    while i < input.len() {
        let c = input[i];
        let kept = if c == b'+' {
            Some(b'x')
        } else if c.is_ascii_uppercase() {
            Some(c.to_ascii_lowercase())
        } else if c.is_ascii_lowercase() || c.is_ascii_digit() {
            Some(c)
        } else {
            None
        };
        match kept {
            Some(ch) => {
                buf[d] = ch;
                i += 1;
                d += 1;
            }
            None => {
                i += 2;
                d += 1;
            }
        }
    }
    buf
}

/// Full output path for part `n` of `total`.
///
/// Normal mode concatenates `prefix + ".<n>of<total>.deb"` verbatim.
/// `--msdos` mode splits `prefix` into C-`dirname` + post-last-'/'
/// basename, runs it through `clean_msdos_filename`, and emits
/// `dir + "/" + stem + "<n>of<total>" + ".deb"` where the stem is the
/// cleaned bytes truncated to `max(8 - len("<n>of<total>"), 0)` (a
/// negative budget prints the whole cleaned string, matching the
/// reference's `%.*s` with omitted precision) and the counter itself
/// is truncated to 8 bytes (`%.8s`).
fn part_output_path(prefix: &[u8], n: u32, total: u32, msdos: bool) -> PathBuf {
    if !msdos {
        let mut s = prefix.to_vec();
        s.extend_from_slice(format!(".{n}of{total}.deb").as_bytes());
        return PathBuf::from(OsStr::from_bytes(&s));
    }
    let refname = format!("{n}of{total}");
    let refname = &refname.as_bytes()[..refname.len().min(8)];
    let budget = 8i64 - (format!("{n}of{total}").len() as i64);
    let cleaned = clean_msdos_filename(after_last_slash(prefix));
    let stem_len = if budget < 0 {
        cleaned.len()
    } else {
        cleaned.len().min(budget as usize)
    };
    let mut s = c_dirname(prefix);
    s.push(b'/');
    s.extend_from_slice(&cleaned[..stem_len]);
    s.extend_from_slice(refname);
    s.extend_from_slice(b".deb");
    PathBuf::from(OsStr::from_bytes(&s))
}

/// Validate that every part shares one identity; returns parts sorted
/// by part number (argv order breaks ties, like the reference).
fn validate_same_file(parts: &[PartFile]) -> Result<Vec<PartFile>, SplitError> {
    let mut idx: Vec<usize> = (0..parts.len()).collect();
    idx.sort_by_key(|&i| parts[i].info.number);
    let first_idx = idx[0];
    let first = &parts[first_idx].info;
    for &i in &idx[1..] {
        if !same_file(first, &parts[i].info) {
            // Report the reference part and the first differing one;
            // the pair is ordered by descending part number, ties by
            // argv order.
            let (a_i, b_i) = if parts[i].info.number > first.number
                || (parts[i].info.number == first.number && i < first_idx)
            {
                (i, first_idx)
            } else {
                (first_idx, i)
            };
            let a = &parts[a_i].info.path;
            let b = &parts[b_i].info.path;
            let mut info = String::new();
            info.push_str(&info_text(a));
            info.push_str(&info_text(b));
            return Err(SplitError::NotSameFile {
                a: a.clone(),
                b: b.clone(),
                info,
            });
        }
    }
    Ok(idx.into_iter().map(|i| parts[i].clone()).collect())
}

/// errno-style suffix the reference prints after "is not an archive
/// part" in `-j`: leftover errno is ENOTTY when no part has been read
/// successfully yet, `Success` (0) after one has.
fn not_part_errno_detail(had_prior_success: bool) -> &'static str {
    if had_prior_success {
        "Success"
    } else {
        "Inappropriate ioctl for device"
    }
}

/// Progress events emitted while joining, mirroring the reference
/// tool's incremental stdout writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JoinEvent {
    /// "Putting package X together from N part(s): " — fired after all
    /// parts validated, before the output file is written.
    Header {
        /// Package name.
        package: String,
        /// Total part count.
        total: u32,
    },
}

/// `-j/--join`: reassemble parts into `output` (or the default name).
/// Returns `(package, written path, part count)`.
pub fn join_parts(
    paths: &[PathBuf],
    output: Option<&Path>,
) -> Result<(String, PathBuf, u32), SplitError> {
    join_parts_events(paths, output, None)
}

/// `join_parts` with a progress callback for live stdout output.
pub fn join_parts_events(
    paths: &[PathBuf],
    output: Option<&Path>,
    mut events: Option<&mut dyn FnMut(JoinEvent)>,
) -> Result<(String, PathBuf, u32), SplitError> {
    if paths.is_empty() {
        return Err(SplitError::Usage("no part files given".to_string()));
    }
    let mut parts = Vec::new();
    for p in paths {
        match read_part(p) {
            Ok(pf) => parts.push(pf),
            Err(SplitError::NotPart(_)) => {
                return Err(SplitError::NotArchivePart {
                    path: p.clone(),
                    detail: not_part_errno_detail(!parts.is_empty()),
                });
            }
            Err(e) => return Err(e),
        }
    }
    let sorted = validate_same_file(&parts)?;
    let total = sorted[0].info.total;

    // duplicate part numbers
    for w in sorted.windows(2) {
        if w[0].info.number == w[1].info.number {
            return Err(SplitError::DuplicatePart {
                number: w[0].info.number,
                a: w[0].info.path.clone(),
                b: w[1].info.path.clone(),
            });
        }
    }
    // contiguity 1..=total
    for n in 1..=total {
        if !sorted.iter().any(|p| p.info.number == n) {
            return Err(SplitError::MissingPart(n));
        }
    }

    let mut out_bytes = Vec::new();
    for p in &sorted {
        out_bytes.extend_from_slice(&p.data);
    }
    let out = match output {
        Some(o) => o.to_path_buf(),
        None => {
            let i = &sorted[0].info;
            PathBuf::from(format!("{}_{}_{}.deb", i.package, i.version, i.arch))
        }
    };
    if let Some(cb) = events.as_mut() {
        cb(JoinEvent::Header {
            package: sorted[0].info.package.clone(),
            total,
        });
    }
    fs::write(&out, &out_bytes).map_err(|e| SplitError::OpenOutputFailed {
        path: out.clone(),
        msg: io_err_str(&e),
    })?;
    Ok((sorted[0].info.package.clone(), out, total))
}

/// Outcome of `-a/--auto`.
#[derive(Debug, PartialEq, Eq)]
pub enum AutoOutcome {
    /// Part filed; join still incomplete. Missing part numbers.
    Filed {
        /// Package name.
        package: String,
        /// This part's number.
        number: u32,
        /// Missing part numbers.
        missing: Vec<u32>,
    },
    /// Final part arrived; package reassembled to `output`.
    Joined {
        /// Package name.
        package: String,
        /// Output path.
        output: PathBuf,
        /// Part count.
        total: u32,
    },
    /// Input was not a part file.
    NotPart,
}

fn depot_name(info: &PartInfo) -> String {
    format!(
        "{}.{:x}.{}.{}",
        info.md5, info.every, info.number, info.total
    )
}

/// Pseudo-random tag for the `t.<hex>` depot temp file (the reference
/// uses a random suffix; any hex value is observationally equivalent).
fn depot_tmp_tag(path: &Path) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut h);
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0)
        .hash(&mut h);
    h.finish() & 0xffffff
}

fn is_depot_name(name: &str) -> bool {
    // <32-hex>.<hex>.<n>.<m>
    let parts: Vec<&str> = name.split('.').collect();
    parts.len() == 4
        && parts[0].len() == 32
        && parts[0].chars().all(|c| c.is_ascii_hexdigit())
        && !parts[1].is_empty()
        && parts[1].chars().all(|c| c.is_ascii_hexdigit())
        && parts[2].parse::<u32>().is_ok()
        && parts[3].parse::<u32>().is_ok()
}

/// Read all valid depot entries in `depotdir`.
fn scan_depot(depotdir: &Path) -> Vec<PartFile> {
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir(depotdir) else {
        return out;
    };
    for e in rd.flatten() {
        let p = e.path();
        let is_file = e.file_type().map(|t| t.is_file()).unwrap_or(false);
        if !is_file {
            continue;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        if !is_depot_name(&name) {
            continue;
        }
        if let Ok(pf) = read_part(&p) {
            out.push(pf);
        }
    }
    out.sort_by(|a, b| a.info.path.cmp(&b.info.path));
    out
}

/// `-a/--auto`: file one part into the depot, join when complete.
pub fn auto_accumulate(
    part_path: &Path,
    depotdir: &Path,
    output: &Path,
    _npquiet: bool,
) -> Result<AutoOutcome, SplitError> {
    auto_accumulate_events(part_path, depotdir, output, _npquiet, None)
}

/// `auto_accumulate` with a progress callback for the join phase.
pub fn auto_accumulate_events(
    part_path: &Path,
    depotdir: &Path,
    output: &Path,
    _npquiet: bool,
    mut events: Option<&mut dyn FnMut(JoinEvent)>,
) -> Result<AutoOutcome, SplitError> {
    let part = match read_part(part_path) {
        Ok(p) => p,
        Err(SplitError::NotPart(_)) | Err(SplitError::BadPart(_)) => {
            return Ok(AutoOutcome::NotPart);
        }
        Err(e) => return Err(e),
    };
    fs::create_dir_all(depotdir).map_err(|e| SplitError::CannotCreateDir {
        path: depotdir.to_path_buf(),
        msg: io_err_str(&e),
    })?;
    let dest = depotdir.join(depot_name(&part.info));
    // The reference writes a temporary `t.<hex>` file then renames it;
    // surface the same diagnostic shape when the depot file can't open.
    let tmp = depotdir.join(format!("t.{:06x}", depot_tmp_tag(part_path)));
    fs::copy(part_path, &tmp).map_err(|e| SplitError::DepotFileFailed {
        path: tmp.clone(),
        msg: io_err_str(&e),
    })?;
    fs::rename(&tmp, &dest).map_err(|e| SplitError::DepotFileFailed {
        path: dest.clone(),
        msg: io_err_str(&e),
    })?;

    // gather every depot entry sharing this file identity
    let mut group: Vec<PartFile> = scan_depot(depotdir)
        .into_iter()
        .filter(|p| same_file(&part.info, &p.info))
        .collect();
    group.sort_by_key(|p| p.info.number);
    let total = part.info.total;
    let have: Vec<u32> = group.iter().map(|p| p.info.number).collect();
    let missing: Vec<u32> = (1..=total).filter(|n| !have.contains(n)).collect();

    if missing.is_empty() {
        // reassemble directly from depot entries
        let mut bytes = Vec::new();
        for p in &group {
            bytes.extend_from_slice(&p.data);
        }
        if let Some(cb) = events.as_mut() {
            cb(JoinEvent::Header {
                package: part.info.package.clone(),
                total,
            });
        }
        fs::write(output, &bytes).map_err(|e| SplitError::OpenOutputFailed {
            path: output.to_path_buf(),
            msg: io_err_str(&e),
        })?;
        for p in &group {
            let _ = fs::remove_file(&p.info.path);
        }
        Ok(AutoOutcome::Joined {
            package: part.info.package.clone(),
            output: output.to_path_buf(),
            total,
        })
    } else {
        Ok(AutoOutcome::Filed {
            package: part.info.package.clone(),
            number: part.info.number,
            missing,
        })
    }
}

/// One package's unmatched parts in the depot.
#[derive(Debug)]
pub struct DepotGroup {
    /// Package name.
    pub package: String,
    /// Present part numbers (sorted).
    pub parts: Vec<u32>,
    /// Total declared parts.
    pub total: u32,
    /// Sum of part file sizes.
    pub bytes: u64,
}

/// `-l/--listq`: group unmatched depot pieces by package.
pub fn list_depot(depotdir: &Path) -> Vec<DepotGroup> {
    let mut groups: std::collections::BTreeMap<String, DepotGroup> =
        std::collections::BTreeMap::new();
    for p in scan_depot(depotdir) {
        let i = &p.info;
        let g = groups
            .entry(i.package.clone())
            .or_insert_with(|| DepotGroup {
                package: i.package.clone(),
                parts: Vec::new(),
                total: i.total,
                bytes: 0,
            });
        if !g.parts.contains(&i.number) {
            g.parts.push(i.number);
        }
        g.bytes += i.file_size;
    }
    let mut out: Vec<DepotGroup> = groups.into_values().collect();
    for g in &mut out {
        g.parts.sort_unstable();
        // only genuinely unmatched pieces are listed
        if g.parts.len() as u32 >= g.total {
            g.parts.clear();
        }
    }
    out.retain(|g| !g.parts.is_empty());
    out
}

/// `-d/--discard`: remove depot pieces; `names` selects by package name.
/// Returns deleted file paths in deletion order.
pub fn discard(depotdir: &Path, names: &[String]) -> Vec<PathBuf> {
    let mut files: Vec<PartFile> = scan_depot(depotdir);
    // delete in ascending part-number order (observed .N ascending)
    files.sort_by(|a, b| {
        a.info
            .number
            .cmp(&b.info.number)
            .then_with(|| a.info.path.cmp(&b.info.path))
    });
    let mut deleted = Vec::new();
    for p in files {
        if !names.is_empty() && !names.contains(&p.info.package) {
            continue;
        }
        if fs::remove_file(&p.info.path).is_ok() {
            deleted.push(p.info.path);
        }
    }
    deleted
}

/// strerror-style message without the "(os error N)" suffix.
fn io_err_str(e: &io::Error) -> String {
    let s = e.to_string();
    if e.raw_os_error().is_some() {
        if let Some(i) = s.rfind(" (os error ") {
            if s.ends_with(')') {
                return s[..i].to_string();
            }
        }
    }
    s
}

/// Effective depot directory for `--admindir`/`--depotdir`/`--root`.
pub fn depot_dir(admindir: &Path, depotdir: Option<&Path>, root: Option<&Path>) -> PathBuf {
    if let Some(d) = depotdir {
        return d.to_path_buf();
    }
    let adm = match admindir {
        a if a.as_os_str() == "/var/lib/dpkg" => {
            if let Some(r) = root {
                r.join("var/lib/dpkg")
            } else {
                a.to_path_buf()
            }
        }
        a => a.to_path_buf(),
    };
    adm.join("parts")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a fake `.deb`: ar{debian-binary, control.tar (uncompressed
    /// tar with ./control), data.tar (uncompressed)}.
    fn fake_deb(pkg: &str, ver: &str, arch: &str, payload: &[u8]) -> Vec<u8> {
        let ctl = tar_file_bytes("./control", control_text(pkg, ver, arch).as_bytes());
        let dat = tar_file_bytes("./usr/share/doc/x/data", payload);
        let mut ar = b"!<arch>\n".to_vec();
        ar_member(&mut ar, "debian-binary", b"2.0\n");
        ar_member(&mut ar, "control.tar", &ctl);
        ar_member(&mut ar, "data.tar", &dat);
        ar
    }

    fn control_text(pkg: &str, ver: &str, arch: &str) -> String {
        format!(
            "Package: {pkg}\nVersion: {ver}\nArchitecture: {arch}\nMaintainer: t\nDescription: x\n"
        )
    }

    fn tar_bytes(text: &str) -> Vec<u8> {
        tar_file_bytes("./control", text.as_bytes())
    }

    fn tar_file_bytes(path: &str, data: &[u8]) -> Vec<u8> {
        let mut b = tar::Builder::new(Vec::new());
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(0o644);
        h.set_cksum();
        b.append_data(&mut h, path, data).unwrap();
        b.into_inner().unwrap()
    }

    fn tmpdir() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn split_and_join_roundtrip_is_identical() {
        // Arrange
        let dir = tmpdir();
        let deb = fake_deb("hello", "1.0-1", "amd64", &[7u8; 5000]);
        let input = dir.path().join("hello.deb");
        fs::write(&input, &deb).unwrap();
        // Act
        let (src, parts) = split_file(&input, 4, None, false).unwrap();
        assert_eq!(src.package, "hello");
        assert!(parts.len() >= 2);
        let out_path = dir.path().join("joined.deb");
        let (pkg, out, total) = join_parts(&parts, Some(&out_path)).unwrap();
        // Assert
        assert_eq!(pkg, "hello");
        assert_eq!(total as usize, parts.len());
        assert_eq!(fs::read(&out).unwrap(), deb);
        assert_eq!(out, out_path);
    }

    #[test]
    fn single_part_still_wrapped() {
        // Arrange
        let dir = tmpdir();
        let deb = fake_deb("tiny", "0.1-1", "all", b"x");
        let input = dir.path().join("tiny.deb");
        fs::write(&input, &deb).unwrap();
        // Act
        let (_, parts) = split_file(&input, 450, None, false).unwrap();
        // Assert
        assert_eq!(parts.len(), 1);
        assert!(parts[0].ends_with("tiny.1of1.deb"));
        let pf = read_part(&parts[0]).unwrap();
        assert_eq!(pf.info.total, 1);
        assert_eq!(pf.info.data_len, deb.len() as u64);
    }

    #[test]
    fn info_text_matches_reference_layout() {
        // Arrange
        let dir = tmpdir();
        let deb = fake_deb("hello", "1.0-1", "amd64", &[0u8; 3000]);
        let input = dir.path().join("hello.deb");
        fs::write(&input, &deb).unwrap();
        let (_, parts) = split_file(&input, 4, None, false).unwrap();
        // Act
        let text = info_text(&parts[0]);
        // Assert
        assert!(text.contains("Part format version:            2.1"));
        assert!(text.contains("Part of package:                hello"));
        assert!(text.contains("    Part number:                    1/"));
        assert!(text.contains("    Part offset:                    0 bytes"));
    }

    #[test]
    fn join_reports_missing_part() {
        // Arrange
        let dir = tmpdir();
        let deb = fake_deb("hello", "1.0-1", "amd64", &[9u8; 9000]);
        let input = dir.path().join("hello.deb");
        fs::write(&input, &deb).unwrap();
        let (_, parts) = split_file(&input, 4, None, false).unwrap();
        let keep: Vec<PathBuf> = parts.iter().take(2).cloned().collect();
        // Act & Assert
        let e = join_parts(&keep, None).unwrap_err();
        assert!(e.to_string().contains("is missing"), "{e}");
    }

    #[test]
    fn join_rejects_foreign_file() {
        // Arrange
        let dir = tmpdir();
        let f = dir.path().join("plain.deb");
        fs::write(&f, fake_deb("x", "1", "amd64", b"y")).unwrap();
        // Act & Assert
        let e = join_parts(std::slice::from_ref(&f), None).unwrap_err();
        assert!(e.to_string().contains("is not an archive part"), "{e}");
    }

    #[test]
    fn auto_accumulate_files_then_joins() {
        // Arrange
        let dir = tmpdir();
        let deb = fake_deb("acme", "2.0-1", "all", &[3u8; 8000]);
        let input = dir.path().join("acme.deb");
        fs::write(&input, &deb).unwrap();
        let (_, parts) = split_file(&input, 4, None, false).unwrap();
        let depot = dir.path().join("parts");
        let out = dir.path().join("joined.deb");
        // Act: file all but last
        for p in &parts[..parts.len() - 1] {
            let r = auto_accumulate(p, &depot, &out, false).unwrap();
            assert!(matches!(r, AutoOutcome::Filed { .. }));
        }
        let groups = list_depot(&depot);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].package, "acme");
        // Act: last part completes the set
        let r = auto_accumulate(&parts[parts.len() - 1], &depot, &out, false).unwrap();
        // Assert
        assert!(matches!(r, AutoOutcome::Joined { .. }));
        assert_eq!(fs::read(&out).unwrap(), deb);
        assert!(fs::read_dir(&depot).unwrap().next().is_none());
    }

    #[test]
    fn msdos_names_fit_8_3() {
        // Arrange & Act
        let n = part_output_path(b"verylongpackagename", 1, 12, true)
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        // Assert
        let stem = n.strip_suffix(".deb").unwrap();
        assert!(stem.len() <= 8, "{n}");
        assert!(n.ends_with("of12.deb"));
    }

    #[test]
    fn discard_by_package_name() {
        // Arrange
        let dir = tmpdir();
        let deb = fake_deb("acme", "2.0-1", "all", &[3u8; 8000]);
        let input = dir.path().join("acme.deb");
        fs::write(&input, &deb).unwrap();
        let (_, parts) = split_file(&input, 4, None, false).unwrap();
        let depot = dir.path().join("parts");
        for p in parts.iter().take(2) {
            auto_accumulate(p, &depot, &dir.path().join("j.deb"), false).unwrap();
        }
        // Act
        let deleted = discard(&depot, &["acme".to_string()]);
        // Assert
        assert_eq!(deleted.len(), 2);
        assert!(list_depot(&depot).is_empty());
    }

    #[test]
    fn write_tar_helper_sanity() {
        // Arrange & Act & Assert — tar builder emits a parseable stream
        let t = tar_bytes("Package: p\n");
        assert!(t.len() > 512);
        let mut ar = Vec::new();
        ar_member(&mut ar, "debian-binary", b"2.0\n");
        ar_member(&mut ar, "control.tar", &t);
        assert!(DebArchive::parse(&{
            let mut v = b"!<arch>\n".to_vec();
            v.extend_from_slice(&ar);
            v
        })
        .is_ok());
    }
}
