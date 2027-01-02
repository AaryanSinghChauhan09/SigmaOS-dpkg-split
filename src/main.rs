#![forbid(unsafe_code)]

// SPDX-License-Identifier: GPL-3.0-or-later
//! dpkg-split — split/join `.deb` archives into transport-sized parts.

use sigmaos_dpkg_split::{
    auto_accumulate_events, depot_dir, discard, info_text, join_parts_events, list_depot,
    read_part, split_file_events, AutoOutcome, JoinEvent, SplitError, SplitEvent,
};
use std::ffi::OsString;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "Usage: dpkg-split [<option>…] <command>

Commands:
  -s|--split <file> [<prefix>]     Split an archive.
  -j|--join <part> <part>…         Join parts together.
  -I|--info <part>…                Display info about a part.
  -a|--auto -o <complete> <part>   Auto-accumulate parts.
  -l|--listq                       List unmatched pieces.
  -d|--discard [<filename>…]       Discard unmatched pieces.

  -?, --help                       Show this help message.
      --version                    Show the version.

Options:
      --depotdir <directory>       Use <directory> instead of /var/lib/dpkg/parts.
      --admindir <directory>       Use <directory> instead of /var/lib/dpkg.
      --root <directory>           Use <directory> instead of /.
  -S, --partsize <size>            In KiB, for -s (default is 450).
  -o, --output <file>              Filename, for -j (default is
                                     <package>_<version>_<arch>.deb).
  -Q, --npquiet                    Be quiet when -a is not a part.
      --msdos                      Generate 8.3 filenames.

Exit status:
  0 = ok
  1 = with --auto, file is not a part
  2 = trouble
";

const VERSION: &str = "Debian 'dpkg-split' package split/join tool; version 1.22.6 (amd64).\nThis is free software; see the GNU General Public License version 2 or\nlater for copying conditions. There is NO warranty.\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Command {
    Split,
    Join,
    Info,
    Auto,
    Listq,
    Discard,
}

struct Cli {
    command: Option<Command>,
    operands: Vec<OsString>,
    depotdir: Option<PathBuf>,
    admindir: PathBuf,
    root: Option<PathBuf>,
    partsize: u64,
    output: Option<PathBuf>,
    npquiet: bool,
    msdos: bool,
}

fn prog() -> String {
    std::env::args_os()
        .next()
        .and_then(|a| {
            std::path::Path::new(&a)
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| "dpkg-split".into())
}

fn tryhelp() -> String {
    format!("Type {} --help for help.", prog())
}

fn usage_error(msg: &str) -> ! {
    eprintln!("{}: error: {}", prog(), msg);
    eprintln!();
    eprintln!("{}", tryhelp());
    std::process::exit(2);
}

/// Byte-faithful variant for messages embedding raw argv bytes.
fn usage_error_bytes(msg: &[u8]) -> ! {
    let mut se = std::io::stderr().lock();
    let _ = se.write_all(prog().as_bytes());
    let _ = se.write_all(b": error: ");
    let _ = se.write_all(msg);
    let _ = se.write_all(b"\n\n");
    let _ = se.write_all(tryhelp().as_bytes());
    let _ = se.write_all(b"\n");
    std::process::exit(2);
}

fn runtime_error(e: &SplitError) -> ! {
    let _ = std::io::stdout().flush();
    eprintln!("{}", e.report());
    std::process::exit(2);
}

/// Byte-faithful `unknown option` diagnostic for non-UTF-8 argv.
fn bad_option_bytes(arg: &[u8]) -> ! {
    let mut se = std::io::stderr().lock();
    let _ = se.write_all(prog().as_bytes());
    let _ = se.write_all(b": error: unknown option ");
    let _ = se.write_all(arg);
    let _ = se.write_all(b"\n\n");
    let _ = se.write_all(tryhelp().as_bytes());
    let _ = se.write_all(b"\n");
    std::process::exit(2);
}

/// `(short, long)` canonical names for the conflict diagnostic.
fn action_names(cmd: Command) -> (&'static str, &'static str) {
    match cmd {
        Command::Split => ("s", "split"),
        Command::Join => ("j", "join"),
        Command::Info => ("I", "info"),
        Command::Auto => ("a", "auto"),
        Command::Listq => ("l", "listq"),
        Command::Discard => ("d", "discard"),
    }
}

fn set_command(cli: &mut Cli, cmd: Command) {
    if let Some(prev) = cli.command {
        let (ns, nl) = action_names(cmd);
        let (os, ol) = action_names(prev);
        usage_error(&format!(
            "conflicting actions -{ns} (--{nl}) and -{os} (--{ol})"
        ));
    }
    cli.command = Some(cmd);
}

fn does_not_take_value(name: &str) -> ! {
    usage_error(&format!("--{name} option does not take a value"));
}

fn parse_args() -> Cli {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let mut cli = Cli {
        command: None,
        operands: Vec::new(),
        depotdir: None,
        admindir: PathBuf::from("/var/lib/dpkg"),
        root: None,
        partsize: 450,
        output: None,
        npquiet: false,
        msdos: false,
    };
    let mut i = 0;
    let mut options_done = false;
    // Take the option value: attached text, else the next argv element
    // (consumed even when it looks like an option).
    let take_value = |i: &mut usize, opt: &str, attached: Option<OsString>| -> OsString {
        if let Some(v) = attached {
            return v;
        }
        *i += 1;
        args.get(*i)
            .cloned()
            .unwrap_or_else(|| usage_error(&format!("{opt} option takes a value")))
    };
    while i < args.len() {
        let ab = args[i].as_os_str().as_bytes();
        if options_done {
            cli.operands.push(args[i].clone());
            i += 1;
            continue;
        }
        if ab == b"--" {
            options_done = true;
            i += 1;
            continue;
        }
        if ab.first() != Some(&b'-') || ab == b"-" {
            options_done = true;
            cli.operands.push(args[i].clone());
            i += 1;
            continue;
        }
        if ab.starts_with(b"--") {
            let long = &ab[2..];
            let (name, attached): (&[u8], Option<OsString>) =
                match long.iter().position(|&c| c == b'=') {
                    Some(p) => (
                        &long[..p],
                        Some(OsString::from(std::ffi::OsStr::from_bytes(&long[p + 1..]))),
                    ),
                    None => (long, None),
                };
            let Ok(name) = std::str::from_utf8(name) else {
                bad_option_bytes(ab);
            };
            macro_rules! flag {
                ($name:literal, $f:expr) => {{
                    if attached.is_some() {
                        does_not_take_value($name);
                    }
                    $f(&mut cli);
                }};
            }
            match name {
                "help" => {
                    if attached.is_some() {
                        does_not_take_value("help");
                    }
                    print!("{USAGE}");
                    std::process::exit(0);
                }
                "version" => {
                    if attached.is_some() {
                        does_not_take_value("version");
                    }
                    print!("{VERSION}");
                    std::process::exit(0);
                }
                "split" => flag!("split", |c: &mut Cli| set_command(c, Command::Split)),
                "join" => flag!("join", |c: &mut Cli| set_command(c, Command::Join)),
                "info" => flag!("info", |c: &mut Cli| set_command(c, Command::Info)),
                "auto" => flag!("auto", |c: &mut Cli| set_command(c, Command::Auto)),
                "listq" => flag!("listq", |c: &mut Cli| set_command(c, Command::Listq)),
                "discard" => flag!("discard", |c: &mut Cli| set_command(c, Command::Discard)),
                "npquiet" => flag!("npquiet", |c: &mut Cli| c.npquiet = true),
                "msdos" => flag!("msdos", |c: &mut Cli| c.msdos = true),
                "depotdir" => {
                    let v = take_value(&mut i, "--depotdir", attached);
                    cli.depotdir = Some(PathBuf::from(v));
                }
                "admindir" => {
                    let v = take_value(&mut i, "--admindir", attached);
                    cli.admindir = PathBuf::from(v);
                }
                "root" => {
                    let v = take_value(&mut i, "--root", attached);
                    cli.root = Some(PathBuf::from(v));
                }
                "partsize" => {
                    let v = take_value(&mut i, "--partsize", attached);
                    cli.partsize = parse_size(v.as_os_str().as_bytes())
                        .unwrap_or_else(|m| usage_error_bytes(&m));
                }
                "output" => {
                    let v = take_value(&mut i, "--output", attached);
                    cli.output = Some(PathBuf::from(v));
                }
                _ => bad_option_bytes(ab),
            }
            i += 1;
            continue;
        }
        // short-option bundle: each byte is an option; -S/-o take
        // the rest of this argv element (a leading '=' is stripped) or
        // the next element.
        let chars = &ab[1..];
        let mut j = 0;
        while j < chars.len() {
            let c = chars[j];
            match c {
                b's' => set_command(&mut cli, Command::Split),
                b'j' => set_command(&mut cli, Command::Join),
                b'I' => set_command(&mut cli, Command::Info),
                b'a' => set_command(&mut cli, Command::Auto),
                b'l' => set_command(&mut cli, Command::Listq),
                b'd' => set_command(&mut cli, Command::Discard),
                b'Q' => cli.npquiet = true,
                b'?' => {
                    print!("{USAGE}");
                    std::process::exit(0);
                }
                b'S' | b'o' => {
                    let rest = &chars[j + 1..];
                    let v = if !rest.is_empty() {
                        let r = if rest[0] == b'=' { &rest[1..] } else { rest };
                        OsString::from(std::ffi::OsStr::from_bytes(r))
                    } else {
                        take_value(&mut i, &format!("-{}", c as char), None)
                    };
                    if c == b'S' {
                        cli.partsize = parse_size(v.as_os_str().as_bytes())
                            .unwrap_or_else(|m| usage_error_bytes(&m));
                    } else {
                        cli.output = Some(PathBuf::from(v));
                    }
                    j = chars.len();
                    continue;
                }
                _ => bad_option_bytes(&[b'-', c]),
            }
            j += 1;
        }
        i += 1;
    }
    cli
}

fn parse_size(s: &[u8]) -> Result<u64, Vec<u8>> {
    // strtol base-10 semantics: leading isspace skipped, optional sign,
    // digits, then end-of-string (no trailing whitespace allowed).
    let mut i = 0;
    while i < s.len() && matches!(s[i], b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r') {
        i += 1;
    }
    let mut neg = false;
    if i < s.len() && (s[i] == b'+' || s[i] == b'-') {
        neg = s[i] == b'-';
        i += 1;
    }
    let start = i;
    let mut v: i128 = 0;
    while i < s.len() && s[i].is_ascii_digit() {
        v = (v * 10 + (s[i] - b'0') as i128).min(i64::MAX as i128 + 1);
        i += 1;
    }
    if i == start || i != s.len() {
        let mut m = b"invalid integer for --partsize: '".to_vec();
        m.extend_from_slice(s);
        m.push(b'\'');
        return Err(m);
    }
    let overflow = v > i64::MAX as i128;
    if neg {
        v = -v;
    }
    // partsize*1024 must fit in a signed 32-bit count upstream; the
    // reference rejects <=0, >2097151 and overflows with one message.
    if overflow || v <= 0 || v > 2097151 {
        return Err(b"part size is far too large or is not positive".to_vec());
    }
    if v < 2 {
        return Err(b"part size must be at least 2 KiB (to allow for header)".to_vec());
    }
    Ok(v as u64)
}

/// "2 and 3" / "2, 3, 4 and 5" / "3"
fn want_list(missing: &[u32]) -> String {
    let items: Vec<String> = missing.iter().map(|n| n.to_string()).collect();
    match items.len() {
        0 => String::new(),
        1 => items[0].clone(),
        _ => {
            let (last, rest) = items.split_last().unwrap();
            format!("{} and {}", rest.join(", "), last)
        }
    }
}

fn run(cli: &Cli) -> u8 {
    let Some(cmd) = cli.command else {
        usage_error("need an action option");
    };
    let depot = depot_dir(&cli.admindir, cli.depotdir.as_deref(), cli.root.as_deref());
    match cmd {
        Command::Split => {
            if cli.operands.is_empty() {
                usage_error("--split needs a source filename argument");
            }
            if cli.operands.len() > 2 {
                usage_error("--split takes at most a source filename and destination prefix");
            }
            let input = PathBuf::from(cli.operands[0].as_os_str());
            let prefix = cli.operands.get(1).map(|p| PathBuf::from(p.as_os_str()));
            let mut ev = |e: SplitEvent| match e {
                SplitEvent::Header { package, total } => {
                    let n = if total == 1 {
                        "1 part".to_string()
                    } else {
                        format!("{total} parts")
                    };
                    print!("Splitting package {package} into {n}: ");
                    let _ = std::io::stdout().flush();
                }
                SplitEvent::Part(n) => {
                    print!("{n} ");
                    let _ = std::io::stdout().flush();
                }
            };
            match split_file_events(
                &input,
                cli.partsize,
                prefix.as_deref(),
                cli.msdos,
                Some(&mut ev),
            ) {
                Ok((_src, _parts)) => {
                    println!("done");
                    0
                }
                Err(e) => runtime_error(&e),
            }
        }
        Command::Join => {
            if cli.operands.is_empty() {
                usage_error("--join requires one or more part file arguments");
            }
            let paths: Vec<PathBuf> = cli
                .operands
                .iter()
                .map(|p| PathBuf::from(p.as_os_str()))
                .collect();
            let mut ev = |e: JoinEvent| {
                let JoinEvent::Header { package, total } = e;
                let n = if total == 1 {
                    "1 part".to_string()
                } else {
                    format!("{total} parts")
                };
                print!("Putting package {package} together from {n}: ");
                let _ = std::io::stdout().flush();
            };
            match join_parts_events(&paths, cli.output.as_deref(), Some(&mut ev)) {
                Ok((pkg, _out, total)) => {
                    let nums: Vec<u32> = (1..=total).collect();
                    println!(
                        "{} done",
                        nums.iter()
                            .map(|x| x.to_string())
                            .collect::<Vec<_>>()
                            .join(" ")
                    );
                    let _ = pkg;
                    0
                }
                Err(e) => {
                    // The reference prints both parts' `-I` blocks to
                    // stdout before the error line on stderr.
                    if let SplitError::NotSameFile { info, .. } = &e {
                        print!("{info}");
                        let _ = std::io::stdout().flush();
                    }
                    runtime_error(&e);
                }
            }
        }
        Command::Info => {
            if cli.operands.is_empty() {
                usage_error("--info requires one or more part file arguments");
            }
            for op in &cli.operands {
                let p = Path::new(op);
                match read_part(p) {
                    Ok(_) | Err(SplitError::NotPart(_)) => {
                        print!("{}", info_text(p));
                    }
                    Err(e) => {
                        eprintln!("{}", e.report());
                        return 2;
                    }
                }
            }
            0
        }
        Command::Auto => {
            if cli.output.is_none() {
                usage_error("--auto requires the use of the --output option");
            }
            if cli.operands.len() != 1 {
                usage_error("--auto requires exactly one part file argument");
            }
            let part = PathBuf::from(cli.operands[0].as_os_str());
            let out = cli.output.clone().unwrap();
            let mut ev = |e: JoinEvent| {
                let JoinEvent::Header { package, total } = e;
                let n = if total == 1 {
                    "1 part".to_string()
                } else {
                    format!("{total} parts")
                };
                print!("Putting package {package} together from {n}: ");
                let _ = std::io::stdout().flush();
            };
            match auto_accumulate_events(&part, &depot, &out, cli.npquiet, Some(&mut ev)) {
                Ok(AutoOutcome::NotPart) => {
                    if !cli.npquiet {
                        println!(
                            "File '{}' is not part of a multipart archive.",
                            part.display()
                        );
                    }
                    1
                }
                Ok(AutoOutcome::Filed {
                    package,
                    number,
                    missing,
                }) => {
                    println!(
                        "Part {} of package {} filed (still want {}).",
                        number,
                        package,
                        want_list(&missing)
                    );
                    0
                }
                Ok(AutoOutcome::Joined { total, .. }) => {
                    let nums: Vec<u32> = (1..=total).collect();
                    println!(
                        "{} done",
                        nums.iter()
                            .map(|x| x.to_string())
                            .collect::<Vec<_>>()
                            .join(" ")
                    );
                    0
                }
                Err(e) => runtime_error(&e),
            }
        }
        Command::Listq => {
            if !cli.operands.is_empty() {
                usage_error("--listq takes no arguments");
            }
            let groups = list_depot(&depot);
            if groups.is_empty() {
                return 0;
            }
            println!("Packages not yet reassembled:");
            for g in groups {
                let nums: Vec<String> = g.parts.iter().map(|n| n.to_string()).collect();
                println!(
                    " Package {}: part(s) {} (total {} bytes)",
                    g.package,
                    nums.join(" "),
                    g.bytes
                );
            }
            0
        }
        Command::Discard => {
            let names: Vec<String> = cli
                .operands
                .iter()
                .map(|o| o.to_string_lossy().into_owned())
                .collect();
            for p in discard(&depot, &names) {
                println!("Deleted {}.", p.display());
            }
            0
        }
    }
}

fn main() -> ExitCode {
    let cli = parse_args();
    ExitCode::from(run(&cli))
}
