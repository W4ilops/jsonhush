#![forbid(unsafe_code)]

mod oracle;
mod pseudonym;
mod scan;

use std::env;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Read, Write};
#[cfg(unix)]
use std::os::fd::AsFd;
#[cfg(windows)]
use std::os::windows::io::AsHandle;
use std::process::ExitCode;

/// Largest accepted input in bytes.
const MAX_INPUT: usize = 8 * 1024 * 1024;

const HELP: &str = "\
jsonhush: mask a JSON sample and keep its parser error reproducible

usage: jsonhush [--pseudonyms] [FILE|-]
       jsonhush (-h | --help)
       jsonhush --version

Reads FILE, or stdin when omitted or \"-\", and writes the masked bytes to
stdout. Input larger than 8 MiB is refused. A file whose name starts with \"-\"
needs a path prefix such as ./-name.

--pseudonyms keeps string equality: equal decoded strings (keys and values)
get one pseudonym and different ones get different pseudonyms, chosen afresh
on every run. Impossible or oversized cases are refused. Nothing is stored.

Exit status: 0 success, 1 I/O failure, 2 usage, 3 unsupported input or
verification mismatch. Diagnostics on stderr never contain input data or paths.

Do not redirect stdout to the input path: the shell truncates it before jsonhush
starts. Write to a new file instead.
";

/// Why a run ended without output. Messages are fixed text.
enum Failure {
    Usage,
    Io(&'static str),
    Unsupported(String),
}

impl Failure {
    fn code(&self) -> u8 {
        match self {
            Failure::Io(_) => 1,
            Failure::Usage => 2,
            Failure::Unsupported(_) => 3,
        }
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(failure) => {
            // Ignore stderr errors: a closed stderr must not cause a panic.
            let mut err = io::stderr();
            let _ = match &failure {
                Failure::Usage => writeln!(err, "jsonhush: invalid usage, see jsonhush --help"),
                Failure::Io(msg) => writeln!(err, "jsonhush: {msg}"),
                Failure::Unsupported(msg) => writeln!(err, "jsonhush: {msg}"),
            };
            ExitCode::from(failure.code())
        }
    }
}

/// What the command line asks for.
#[derive(Debug, PartialEq, Eq)]
enum Command {
    Help,
    Version,
    Mask {
        pseudonyms: bool,
        source: Option<OsString>,
    },
}

/// `-h`, `--help` and `--version` are valid only alone. `--pseudonyms` may appear
/// once, before or after the single optional input. Anything else that starts
/// with `-` (other than a lone `-`) is a usage error.
fn parse_args(args: Vec<OsString>) -> Result<Command, Failure> {
    if let [only] = args.as_slice() {
        match only.to_str() {
            Some("-h" | "--help") => return Ok(Command::Help),
            Some("--version") => return Ok(Command::Version),
            _ => {}
        }
    }
    let mut pseudonyms = false;
    let mut positional = false;
    let mut source: Option<OsString> = None;
    for arg in args {
        if arg.to_str() == Some("--pseudonyms") {
            if pseudonyms {
                return Err(Failure::Usage);
            }
            pseudonyms = true;
        } else if arg.to_str() == Some("-") || !is_flag_like(&arg) {
            if positional {
                return Err(Failure::Usage);
            }
            positional = true;
            if arg.to_str() != Some("-") {
                source = Some(arg);
            }
        } else {
            return Err(Failure::Usage);
        }
    }
    Ok(Command::Mask { pseudonyms, source })
}

fn run() -> Result<(), Failure> {
    let (pseudonyms, source) = match parse_args(env::args_os().skip(1).collect())? {
        Command::Help => return emit(HELP.as_bytes()),
        Command::Version => {
            return emit(concat!("jsonhush ", env!("CARGO_PKG_VERSION"), "\n").as_bytes())
        }
        Command::Mask { pseudonyms, source } => (pseudonyms, source),
    };

    let input = match source {
        None => read_limited(stdin_reader().map_err(|_| Failure::Io("cannot read input"))?)?,
        Some(path) => {
            let file = File::open(path).map_err(|_| Failure::Io("cannot read input"))?;
            read_limited(file)?
        }
    };

    let masked = if pseudonyms {
        pseudonym::mask(&input, pseudonym::fresh_seed())
            .map_err(|refusal| Failure::Unsupported(refusal.to_string()))?
    } else {
        scan::mask(&input).map_err(|reject| Failure::Unsupported(reject.to_string()))?
    };
    oracle::verify(&input, &masked)
        .map_err(|_| Failure::Unsupported("parser diagnostics differ after masking".into()))?;
    emit(&masked)
}

fn is_flag_like(arg: &OsStr) -> bool {
    arg.as_encoded_bytes().first() == Some(&b'-')
}

/// Read at most `MAX_INPUT` bytes; one extra byte is read to detect overflow,
/// so an endless pipe is rejected without being buffered.
fn read_limited(reader: impl Read) -> Result<Vec<u8>, Failure> {
    let mut buf = Vec::new();
    reader
        .take(MAX_INPUT as u64 + 1)
        .read_to_end(&mut buf)
        .map_err(|_| Failure::Io("cannot read input"))?;
    if buf.len() > MAX_INPUT {
        return Err(Failure::Unsupported("input exceeds 8 MiB".into()));
    }
    Ok(buf)
}

fn emit(bytes: &[u8]) -> Result<(), Failure> {
    let write = || -> io::Result<()> {
        let mut out = stdout_writer()?;
        out.write_all(bytes)?;
        out.flush()
    };
    write().map_err(|_| Failure::Io("cannot write output"))
}

// The standard library hides two failures on its own stdio handles: stdin
// reads are buffered in 8 KiB blocks, which over-consumes a shared pipe or
// file, and EBADF is reported as success on stdout and as end of file on
// stdin. Both streams are therefore duplicated into plain, unbuffered files
// before any I/O. Duplicates share the offset and the access mode.

#[cfg(unix)]
fn duplicate(stream: &impl AsFd) -> io::Result<File> {
    Ok(File::from(stream.as_fd().try_clone_to_owned()?))
}

#[cfg(windows)]
fn duplicate(stream: &impl AsHandle) -> io::Result<File> {
    Ok(File::from(stream.as_handle().try_clone_to_owned()?))
}

#[cfg(any(unix, windows))]
fn stdin_reader() -> io::Result<impl Read> {
    duplicate(&io::stdin())
}

#[cfg(any(unix, windows))]
fn stdout_writer() -> io::Result<impl Write> {
    duplicate(&io::stdout())
}

// Other targets keep the buffered handles and their known limits.
#[cfg(not(any(unix, windows)))]
fn stdin_reader() -> io::Result<impl Read> {
    Ok(io::stdin().lock())
}

#[cfg(not(any(unix, windows)))]
fn stdout_writer() -> io::Result<impl Write> {
    Ok(io::stdout().lock())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Option<Command> {
        parse_args(args.iter().map(OsString::from).collect()).ok()
    }

    fn mask_command(pseudonyms: bool, source: Option<&str>) -> Option<Command> {
        Some(Command::Mask {
            pseudonyms,
            source: source.map(OsString::from),
        })
    }

    #[test]
    fn parse_args_accepts_one_source_or_one_info_flag_alone() {
        assert_eq!(parse(&[]), mask_command(false, None));
        assert_eq!(parse(&["-"]), mask_command(false, None));
        assert_eq!(parse(&["f.json"]), mask_command(false, Some("f.json")));
        assert_eq!(parse(&["-h"]), Some(Command::Help));
        assert_eq!(parse(&["--help"]), Some(Command::Help));
        assert_eq!(parse(&["--version"]), Some(Command::Version));
        for bad in [
            &["--nope"][..],
            &["a", "b"],
            &["-h", "x"],
            &["--help", "x"],
            &["x", "--help"],
            &["--version", "--version"],
            &["-x"],
            &["-", "-"],
            &["-", "a"],
        ] {
            assert_eq!(parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn parse_args_accepts_the_pseudonym_flag_once_in_either_place() {
        assert_eq!(parse(&["--pseudonyms"]), mask_command(true, None));
        assert_eq!(parse(&["--pseudonyms", "-"]), mask_command(true, None));
        assert_eq!(parse(&["-", "--pseudonyms"]), mask_command(true, None));
        assert_eq!(parse(&["--pseudonyms", "f"]), mask_command(true, Some("f")));
        assert_eq!(parse(&["f", "--pseudonyms"]), mask_command(true, Some("f")));
        for bad in [
            &["--pseudonyms", "--pseudonyms"][..],
            &["--pseudonyms", "a", "b"],
            &["--pseudonyms", "--help"],
            &["--help", "--pseudonyms"],
            &["--version", "--pseudonyms"],
            &["--pseudonyms", "-x"],
            &["--pseudonym"],
            &["--pseudonyms=1"],
        ] {
            assert_eq!(parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn read_limited_accepts_exactly_the_cap() {
        let data = io::repeat(b' ').take(MAX_INPUT as u64);
        assert_eq!(read_limited(data).ok().map(|v| v.len()), Some(MAX_INPUT));
    }

    #[test]
    fn read_limited_rejects_cap_plus_one() {
        let data = io::repeat(b' ').take(MAX_INPUT as u64 + 1);
        assert!(matches!(read_limited(data), Err(Failure::Unsupported(_))));
    }

    #[test]
    fn read_limited_stops_on_an_endless_stream() {
        assert!(matches!(
            read_limited(io::repeat(b'[')),
            Err(Failure::Unsupported(_))
        ));
    }

    #[test]
    fn read_limited_reports_read_errors() {
        struct Broken;
        impl Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::other("PRIVATE"))
            }
        }
        match read_limited(Broken) {
            Err(Failure::Io(msg)) => assert!(!msg.contains("PRIVATE")),
            _ => panic!("expected an I/O failure"),
        }
    }
}
