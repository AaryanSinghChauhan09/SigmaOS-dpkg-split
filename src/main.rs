// SPDX-License-Identifier: GPL-3.0-or-later
//! dpkg-split — split/join `.deb` archives into transport-sized parts.

use sigmaos_dpkg_split::{
    auto_accumulate_events, depot_dir, discard, info_text, join_parts_events, list_depot,
    read_part, split_file_events, AutoOutcome, JoinEvent, SplitError, SplitEvent,
};
use std::io::Write;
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
    operands: Vec<String>,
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

fn runtime_error(e: &SplitError) -> ! {
    let _ = std::io::stdout().flush();
    eprintln!("{}", e.report());
    std::process::exit(2);
}

fn bad_option(arg: &str) -> ! {
    eprintln!("{}: error: unknown option {}", prog(), arg);
    eprintln!();
    eprintln!("{}", tryhelp());
    std::process::exit(2);
}

fn parse_args() -> Cli {
    let args: Vec<String> = std::env::args().skip(1).collect();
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
    while i < args.len() {
        let a = &args[i];
        if options_done {
            cli.operands.push(a.clone());
            i += 1;
            continue;
        }
        if a == "--" {
            options_done = true;
            i += 1;
            continue;
        }
        if !a.starts_with('-') || a == "-" {
            options_done = true;
            cli.operands.push(a.clone());
            i += 1;
            continue;
        }
        let (opt, attached) = match a.split_once('=') {
            Some((o, v)) if o.starts_with("--") => (o.to_string(), Some(v.to_string())),
            _ => (a.clone(), None),
        };
        let take_value = |i: &mut usize, inline: Option<String>| -> String {
            if let Some(v) = inline {
                return v;
            }
            *i += 1;
            args.get(*i)
                .cloned()
                .unwrap_or_else(|| usage_error(&format!("{} option takes a value", opt)))
        };
        match opt.as_str() {
            "-h" | "--help" | "-?" => {
                print!("{USAGE}");
                std::process::exit(0);
            }
            "--version" => {
                print!("{VERSION}");
                std::process::exit(0);
            }
            "-s" | "--split" => cli.command = Some(Command::Split),
            "-j" | "--join" => cli.command = Some(Command::Join),
            "-I" | "--info" => cli.command = Some(Command::Info),
            "-a" | "--auto" => cli.command = Some(Command::Auto),
            "-l" | "--listq" => cli.command = Some(Command::Listq),
            "-d" | "--discard" => cli.command = Some(Command::Discard),
            "-Q" | "--npquiet" => cli.npquiet = true,
            "--msdos" => cli.msdos = true,
            "--depotdir" => {
                let v = take_value(&mut i, attached);
                cli.depotdir = Some(PathBuf::from(v));
            }
            "--admindir" => {
                let v = take_value(&mut i, attached);
                cli.admindir = PathBuf::from(v);
            }
            "--root" => {
                let v = take_value(&mut i, attached);
                cli.root = Some(PathBuf::from(v));
            }
            "-S" | "--partsize" => {
                let v = take_value(&mut i, attached);
                cli.partsize = parse_size(&v).unwrap_or_else(|m| usage_error(&m));
            }
            s if s.starts_with("-S") && s.len() > 2 => {
                cli.partsize = parse_size(&s[2..]).unwrap_or_else(|m| usage_error(&m));
            }
            "-o" | "--output" => {
                let v = take_value(&mut i, attached);
                cli.output = Some(PathBuf::from(v));
            }
            s if s.starts_with("-o") && s.len() > 2 => {
                cli.output = Some(PathBuf::from(&s[2..]));
            }
            _ => bad_option(a),
        }
        i += 1;
    }
    cli
}

fn parse_size(s: &str) -> Result<u64, String> {
    // strtol base-10 semantics: leading isspace skipped, optional sign,
    // digits, then end-of-string (no trailing whitespace allowed).
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() && matches!(b[i], b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r') {
        i += 1;
    }
    let mut neg = false;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        neg = b[i] == b'-';
        i += 1;
    }
    let start = i;
    let mut v: i128 = 0;
    while i < b.len() && b[i].is_ascii_digit() {
        v = (v * 10 + (b[i] - b'0') as i128).min(i64::MAX as i128 + 1);
        i += 1;
    }
    if i == start || i != b.len() {
        return Err(format!("invalid integer for --partsize: '{s}'"));
    }
    let overflow = v > i64::MAX as i128;
    if neg {
        v = -v;
    }
    // partsize*1024 must fit in a signed 32-bit count upstream; the
    // reference rejects <=0, >2097151 and overflows with one message.
    if overflow || v <= 0 || v > 2097151 {
        return Err("part size is far too large or is not positive".to_string());
    }
    if v < 2 {
        return Err("part size must be at least 2 KiB (to allow for header)".to_string());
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
            let input = PathBuf::from(&cli.operands[0]);
            let prefix = cli.operands.get(1).map(PathBuf::from);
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
            let paths: Vec<PathBuf> = cli.operands.iter().map(PathBuf::from).collect();
            let mut ev = |e: JoinEvent| {
                if let JoinEvent::Header { package, total } = e {
                    let n = if total == 1 {
                        "1 part".to_string()
                    } else {
                        format!("{total} parts")
                    };
                    print!("Putting package {package} together from {n}: ");
                    let _ = std::io::stdout().flush();
                }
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
                Err(e) => runtime_error(&e),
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
            let part = PathBuf::from(&cli.operands[0]);
            let out = cli.output.clone().unwrap();
            match auto_accumulate(&part, &depot, &out, cli.npquiet) {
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
                Ok(AutoOutcome::Joined { package, total, .. }) => {
                    let nums: Vec<u32> = (1..=total).collect();
                    println!(
                        "Putting package {} together from {}: {} done",
                        package,
                        if total == 1 {
                            "1 part".to_string()
                        } else {
                            format!("{total} parts")
                        },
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
            let names: Vec<String> = cli.operands.clone();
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
