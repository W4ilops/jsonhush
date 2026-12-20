//! Checks of what the project promises beyond the behaviour tested in cli.rs:
//! package identity and publication limits, the benchmark harness and its
//! fixtures, and the nesting-limit diagnostics. Nothing here touches the
//! network or publishes anything.

// These tests start the built binary, cargo and python3; see clippy.toml.
#![allow(clippy::disallowed_types)]

mod common;

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const JSONHUSH: &str = env!("CARGO_BIN_EXE_jsonhush");
/// The input cap, used only by the benchmark-harness tests below.
#[cfg(target_os = "linux")]
const CAP: usize = 8 * 1024 * 1024;

fn run(args: &[&str], input: &[u8]) -> Output {
    let child = Command::new(JSONHUSH)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    common::feed(child, input)
}

fn manifest_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// `cargo metadata` for this package: what Cargo itself understands of the
/// manifest, instead of text matching on Cargo.toml.
fn metadata() -> Value {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let out = Command::new(cargo)
        .args([
            "metadata",
            "--format-version=1",
            "--no-deps",
            "--locked",
            "--offline",
        ])
        .current_dir(manifest_dir())
        .output()
        .expect("cargo is needed to read the package metadata");
    assert!(
        out.status.success(),
        "cargo metadata failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn package_identity_and_publication_restrictions() {
    let meta = metadata();
    let packages = meta["packages"].as_array().unwrap();
    assert_eq!(packages.len(), 1);
    let package = &packages[0];
    assert_eq!(package["name"], "jsonhush");
    assert_eq!(package["version"], env!("CARGO_PKG_VERSION"));
    // `publish = false` is an empty registry list: Cargo refuses `cargo publish`.
    assert_eq!(package["publish"], serde_json::json!([]));
    // One binary, named `jsonhush`.
    let bins: Vec<&Value> = package["targets"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t["kind"] == serde_json::json!(["bin"]))
        .collect();
    assert_eq!(bins.len(), 1);
    assert_eq!(bins[0]["name"], "jsonhush");
    // The built file is `jsonhush`, or `jsonhush.exe` on Windows.
    assert_eq!(Path::new(JSONHUSH).file_stem().unwrap(), "jsonhush");
    let file = Path::new(JSONHUSH).file_name().unwrap().to_string_lossy();
    assert_eq!(file.ends_with(".exe"), cfg!(windows), "{file}");
    // The version the binary prints is the package version.
    let out = run(&["--version"], b"");
    assert_eq!(
        out.stdout,
        format!("jsonhush {}\n", env!("CARGO_PKG_VERSION")).as_bytes()
    );
}

#[test]
fn the_only_dependency_is_serde_json_and_the_lock_file_exists() {
    let meta = metadata();
    let dependencies = meta["packages"][0]["dependencies"].as_array().unwrap();
    let described: Vec<(&str, &Value)> = dependencies
        .iter()
        .map(|d| (d["name"].as_str().unwrap(), &d["kind"]))
        .collect();
    // No dev- or build-dependencies either: a null kind is a normal dependency.
    assert_eq!(described, [("serde_json", &Value::Null)]);
    assert!(manifest_dir().join("Cargo.lock").is_file());
}

#[test]
fn unsafe_code_is_forbidden_by_the_compiler() {
    // `forbid` at the crate root cannot be lifted by an inner `allow`, so one
    // line covers every module.
    let root = std::fs::read_to_string(manifest_dir().join("src/main.rs")).unwrap();
    assert_eq!(root.lines().next(), Some("#![forbid(unsafe_code)]"));
}

/// The workflow as one line per command: comments dropped, backslash
/// continuations joined and runs of white space collapsed, so the checks below
/// do not depend on indentation, line endings or how a command is wrapped.
fn ci_lines(ci: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut continued = false;
    for raw in ci.lines() {
        let text = raw.trim();
        if text.starts_with('#') {
            continue;
        }
        let (text, more) = match text.strip_suffix('\\') {
            Some(head) => (head, true),
            None => (text, false),
        };
        let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
        match lines.last_mut() {
            Some(last) if continued => {
                last.push(' ');
                last.push_str(&words);
            }
            _ => lines.push(words),
        }
        continued = more;
    }
    lines
}

fn denies_warnings(words: &[&str]) -> bool {
    words
        .windows(2)
        .any(|pair| matches!(pair, ["-D" | "--deny", "warnings"]))
        || words
            .iter()
            .any(|word| matches!(*word, "-Dwarnings" | "--deny=warnings"))
}

/// What is wrong with a workflow, one entry per problem. The workflow must run
/// clippy, test and build, each with `--locked`, clippy with warnings denied,
/// on all three systems, with read-only permissions and without anything that
/// publishes, deploys or downloads.
fn ci_violations(ci: &str) -> Vec<String> {
    let lines = ci_lines(ci);
    let body = lines.join("\n").to_lowercase();
    let mut found = Vec::new();
    for os in ["ubuntu-latest", "macos-latest", "windows-latest"] {
        if !body.contains(os) {
            found.push(format!("no {os} job"));
        }
    }
    if !body.contains("contents: read") {
        found.push("permissions are not read-only".to_string());
    }
    for banned in [
        "cargo publish",
        "cargo install",
        "deploy",
        "secrets.",
        "upload-artifact",
        "curl",
        "wget",
    ] {
        if body.contains(banned) {
            found.push(format!("CI mentions {banned}"));
        }
    }
    for command in ["cargo clippy", "cargo test", "cargo build"] {
        let runs: Vec<_> = lines
            .iter()
            .filter_map(|line| {
                let step = line.strip_prefix("- ").unwrap_or(line);
                let run = step.strip_prefix("run: ")?;
                let run = run.split(" #").next()?;
                let args = run.strip_prefix(command)?;
                (args.is_empty() || args.starts_with(' ')).then_some(run)
            })
            .collect();
        if runs.is_empty() {
            found.push(format!("no {command} command"));
        }
        for run in runs {
            let words: Vec<&str> = run.split(' ').collect();
            if !words.contains(&"--locked") {
                found.push(format!("{command} lacks --locked"));
            }
            if command == "cargo clippy" && !denies_warnings(&words) {
                found.push(format!("{command} does not deny warnings"));
            }
        }
    }
    found
}

fn workflow() -> String {
    std::fs::read_to_string(manifest_dir().join(".github/workflows/ci.yml")).unwrap()
}

#[test]
fn ci_never_publishes_and_runs_locked_on_three_systems() {
    assert_eq!(ci_violations(&workflow()), Vec::<String>::new());
}

/// `ci` with every line that contains `needle` rewritten by `edit`.
fn edit_lines(ci: &str, needle: &str, edit: impl Fn(&str) -> String) -> String {
    let edited: Vec<String> = ci
        .lines()
        .map(|line| {
            if line.to_lowercase().contains(needle) {
                edit(line)
            } else {
                line.to_string()
            }
        })
        .collect();
    let text = edited.join("\n");
    assert_ne!(text, ci.lines().collect::<Vec<_>>().join("\n"), "{needle}");
    text
}

#[test]
fn ci_check_names_each_removed_command_flag_and_system() {
    let ci = workflow();
    // Each control breaks one thing in a copy of the real workflow and must
    // produce exactly the matching violation and no other.
    let controls: Vec<(String, &str, String)> = vec![
        // A command removed altogether, or only commented out.
        (
            edit_lines(&ci, "cargo clippy", |_| String::new()),
            "cargo clippy",
            "no cargo clippy command".into(),
        ),
        (
            edit_lines(&ci, "cargo test", |_| String::new()),
            "cargo test",
            "no cargo test command".into(),
        ),
        (
            edit_lines(&ci, "cargo build", |_| String::new()),
            "cargo build",
            "no cargo build command".into(),
        ),
        (
            edit_lines(&ci, "cargo build", |l| format!("# {l}")),
            "cargo build",
            "no cargo build command".into(),
        ),
        (
            edit_lines(&ci, "cargo build", |l| l.replace("cargo", "echo cargo")),
            "echoed command",
            "no cargo build command".into(),
        ),
        (
            edit_lines(&ci, "cargo test", |l| l.replace("--locked", "# --locked")),
            "commented flag",
            "cargo test lacks --locked".into(),
        ),
        (
            edit_lines(&ci, "cargo clippy", |l| l.replace("-D", "-d")),
            "lowercase flag",
            "cargo clippy does not deny warnings".into(),
        ),
        // `--locked` removed from one command at a time.
        (
            edit_lines(&ci, "cargo clippy", |l| l.replace(" --locked", "")),
            "cargo clippy",
            "cargo clippy lacks --locked".into(),
        ),
        (
            edit_lines(&ci, "cargo test", |l| l.replace(" --locked", "")),
            "cargo test",
            "cargo test lacks --locked".into(),
        ),
        (
            edit_lines(&ci, "cargo build", |l| l.replace(" --locked", "")),
            "cargo build",
            "cargo build lacks --locked".into(),
        ),
        // Warnings no longer denied.
        (
            edit_lines(&ci, "cargo clippy", |l| l.replace(" -- -D warnings", "")),
            "cargo clippy",
            "cargo clippy does not deny warnings".into(),
        ),
        // One system dropped from the matrix, permissions widened, a
        // publication step added.
        (
            edit_lines(&ci, "windows-latest", |l| l.replace("windows-latest", "")),
            "windows-latest",
            "no windows-latest job".into(),
        ),
        (
            edit_lines(&ci, "macos-latest", |l| l.replace("macos-latest", "")),
            "macos-latest",
            "no macos-latest job".into(),
        ),
        (
            edit_lines(&ci, "ubuntu-latest", |l| l.replace("ubuntu-latest", "")),
            "ubuntu-latest",
            "no ubuntu-latest job".into(),
        ),
        (
            edit_lines(&ci, "contents: read", |l| l.replace("read", "write")),
            "contents",
            "permissions are not read-only".into(),
        ),
        (
            format!("{ci}\n      - run: cargo publish\n"),
            "publish",
            "CI mentions cargo publish".into(),
        ),
    ];
    for (mutated, what, expected) in controls {
        assert_eq!(ci_violations(&mutated), [expected], "{what}");
    }
}

#[test]
fn ci_check_does_not_depend_on_layout() {
    let ci = workflow();
    // Windows line endings, deeper indentation and extra spaces between words.
    let reflowed = ci
        .lines()
        .map(|l| format!("    {}\r", l.replace(' ', "  ")))
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(ci_violations(&reflowed), Vec::<String>::new());
    // A command wrapped over lines with backslashes, flags on the next line.
    let wrapped = edit_lines(&ci, "cargo test", |l| {
        l.replace(" --locked", " \\\n        --locked")
    });
    assert_eq!(ci_violations(&wrapped), Vec::<String>::new());
}

#[cfg(target_os = "linux")]
type Fixture = (&'static str, Vec<u8>, &'static [u8], &'static [u8]);

/// An independent description of the default fixtures: name, repeated unit,
/// text before and text after. The harness must produce exactly these bytes.
#[cfg(target_os = "linux")]
fn default_fixtures() -> [Fixture; 4] {
    [
        ("ascii", b"a".to_vec(), b"\"", b"\""),
        ("unicode", "\u{4e2d}".as_bytes().to_vec(), b"\"", b"\""),
        ("short-strings", b"\"ab\",".to_vec(), b"[", b"1]"),
        ("numbers", b"12,".to_vec(), b"[", b"1]"),
    ]
}

/// Head, as many whole units as fit below the cap together with head and tail,
/// then tail.
#[cfg(target_os = "linux")]
fn build_fixture(unit: &[u8], head: &[u8], tail: &[u8]) -> Vec<u8> {
    let repeats = (CAP - head.len() - tail.len()) / unit.len();
    let mut data = head.to_vec();
    for _ in 0..repeats {
        data.extend_from_slice(unit);
    }
    data.extend_from_slice(tail);
    data
}

/// The harness run by python3 with warnings about unreleased resources turned
/// into errors.
#[cfg(target_os = "linux")]
fn python(args: &[&str]) -> Output {
    Command::new("python3")
        .args(["-I", "-W", "error::ResourceWarning", "-X", "dev"])
        .args(args)
        .current_dir(manifest_dir())
        .stdin(Stdio::null())
        .output()
        .expect("python3 is needed to test scripts/bench.py")
}

/// Python run by the tests: load scripts/bench.py without running `main`.
#[cfg(target_os = "linux")]
const PY_LOAD: &str = r#"
import importlib.util, sys
sys.dont_write_bytecode = True
spec = importlib.util.spec_from_file_location("bench_under_test", "scripts/bench.py")
bench = importlib.util.module_from_spec(spec)
spec.loader.exec_module(bench)
table = bench.PSEUDONYM_FIXTURES if sys.argv[1] == "pseudonyms" else bench.FIXTURES
"#;

#[cfg(target_os = "linux")]
fn harness_fixture(table: &str, index: usize) -> Output {
    let code = format!(
        "{PY_LOAD}\nname, make = table[int(sys.argv[2])]\nf = make()\n\
         data = b''.join(f.chunks())\nassert len(data) == f.size\n\
         sys.stdout.buffer.write(data)\n"
    );
    python(&["-c", &code, table, &index.to_string()])
}

#[cfg(target_os = "linux")]
fn harness_names(table: &str) -> Vec<String> {
    let code = format!("{PY_LOAD}\nsys.stdout.write(' '.join(n for n, _ in table))\n");
    let out = python(&["-c", &code, table]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    String::from_utf8(out.stdout)
        .unwrap()
        .split(' ')
        .map(String::from)
        .collect()
}

#[cfg(target_os = "linux")]
#[test]
fn harness_builds_exactly_the_default_fixture_bytes() {
    let wanted = default_fixtures();
    let names = harness_names("default");
    let expected: Vec<&str> = wanted.iter().map(|f| f.0).collect();
    assert_eq!(names, expected, "names or order changed");
    for (index, (name, unit, head, tail)) in wanted.iter().enumerate() {
        let out = harness_fixture("default", index);
        assert_eq!(out.status.code(), Some(0), "{name}: {:?}", out.stderr);
        let want = build_fixture(unit, head, tail);
        assert_eq!(out.stdout.len(), want.len(), "{name}: length");
        // `assert_eq!` on 8 MiB would print them; report the first difference.
        let first = out.stdout.iter().zip(&want).position(|(a, b)| a != b);
        assert_eq!(first, None, "{name}: first differing offset");
        assert!(out.stdout.starts_with(head), "{name}: opening bytes");
        assert!(out.stdout.ends_with(tail), "{name}: closing bytes");
        // The documented sizes: under the cap, and less than one unit short.
        assert!(
            want.len() <= CAP && CAP - want.len() < unit.len() + 1,
            "{name}"
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn jsonhush_accepts_every_default_fixture() {
    for (index, (name, ..)) in default_fixtures().iter().enumerate() {
        let data = harness_fixture("default", index).stdout;
        let out = run(&[], &data);
        assert_eq!(out.status.code(), Some(0), "{name}");
        assert!(out.stderr.is_empty(), "{name}");
        assert_eq!(out.stdout.len(), data.len(), "{name}");
        assert_ne!(out.stdout, data, "{name}");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn pseudonym_fixtures_sit_at_the_documented_shapes() {
    let names = harness_names("pseudonyms");
    assert_eq!(
        names,
        [
            "repeated",
            "long",
            "distinct",
            "saturated-ascii",
            "saturated-two-byte"
        ]
    );
    let strings = |index: usize| -> Vec<String> {
        let out = harness_fixture("pseudonyms", index);
        assert_eq!(out.status.code(), Some(0), "{:?}", out.stderr);
        match serde_json::from_slice::<Value>(&out.stdout).unwrap() {
            Value::Array(items) => items
                .iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect(),
            other => panic!("not an array: {other:?}"),
        }
    };
    let distinct = |items: &[String]| items.iter().collect::<std::collections::HashSet<_>>().len();
    // One string repeated, as many times as fit under the input cap.
    let repeated = strings(0);
    assert!(repeated.len() > 1_000_000 && distinct(&repeated) == 1);
    // One string of exactly the longest body pseudonym mode accepts.
    let long = strings(1);
    assert_eq!((long.len(), long[0].len()), (1, 4 * 1024 * 1024));
    // As many distinct strings as pseudonym mode accepts.
    let many = strings(2);
    assert_eq!((many.len(), distinct(&many)), (262_144, 262_144));
    // Every raw ASCII and every two-byte candidate once: the alphabets are full.
    let ascii = strings(3);
    assert_eq!((ascii.len(), distinct(&ascii)), (93, 93));
    assert!(ascii.iter().all(|s| s.len() == 1));
    let two_byte = strings(4);
    assert_eq!((two_byte.len(), distinct(&two_byte)), (608, 608));
    assert!(two_byte
        .iter()
        .all(|s| s.chars().count() == 1 && s.len() == 2));
    // The saturated fixtures are accepted, and a saturated alphabet maps onto
    // itself.
    for (index, items) in [(3usize, &ascii), (4, &two_byte)] {
        let data = harness_fixture("pseudonyms", index).stdout;
        let out = run(&["--pseudonyms"], &data);
        assert_eq!(out.status.code(), Some(0), "fixture {index}");
        let masked: Value = serde_json::from_slice(&out.stdout).unwrap();
        let mut got: Vec<&str> = masked
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        let mut want: Vec<&str> = items.iter().map(String::as_str).collect();
        got.sort_unstable();
        want.sort_unstable();
        assert_eq!(got, want, "fixture {index}");
    }
}

/// Run the harness against a synthetic child, with extra harness arguments.
#[cfg(target_os = "linux")]
fn bench_with(child: &Path, extra: &[&str]) -> Output {
    python(
        &["scripts/bench.py", child.to_str().unwrap()]
            .iter()
            .chain(extra)
            .copied()
            .collect::<Vec<_>>(),
    )
}

#[cfg(target_os = "linux")]
fn tool(candidates: &[&'static str]) -> &'static Path {
    candidates
        .iter()
        .map(|p| Path::new(*p))
        .find(|p| p.is_file())
        .unwrap_or_else(|| panic!("none of {candidates:?} exists"))
}

/// An executable shell script in a private directory.
#[cfg(target_os = "linux")]
fn script(dir: &common::Scratch, name: &str, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.path().join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

#[cfg(target_os = "linux")]
#[test]
fn harness_rejects_a_child_that_exits_zero_without_reading() {
    let out = bench_with(tool(&["/bin/true", "/usr/bin/true"]), &[]);
    assert_ne!(out.status.code(), Some(0), "harness accepted /bin/true");
    let (stdout, stderr) = (
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    assert!(
        !stdout.contains("peak_kib="),
        "no line for an unread fixture: {stdout}"
    );
    assert!(stderr.contains("did not consume"), "{stderr}");
}

#[cfg(target_os = "linux")]
#[test]
fn harness_reports_a_child_that_reads_everything_and_fails() {
    let dir = common::Scratch::new("failing-child");
    // `--version` succeeds, so the floor is valid; only fixture runs fail.
    let failing = script(
        &dir,
        "failing",
        "if [ \"$1\" = --version ]; then exit 0; fi\ncat > /dev/null\nexit 7",
    );
    let out = bench_with(&failing, &[]);
    assert_ne!(out.status.code(), Some(0));
    let (stdout, stderr) = (
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    // The measurement is printed with the child's status, then the run stops.
    assert!(stdout.contains("exit=7"), "{stdout}");
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    assert!(stderr.contains("exited with 7"), "{stderr}");
}

#[cfg(target_os = "linux")]
#[test]
fn harness_accepts_a_child_that_reads_everything() {
    let out = bench_with(tool(&["/bin/cat", "/usr/bin/cat"]), &[]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let text = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = text.lines().collect();
    let wanted = default_fixtures();
    assert_eq!(lines.len(), wanted.len(), "{text}");
    for (line, (name, unit, head, tail)) in lines.iter().zip(&wanted) {
        let repeats = (CAP - head.len() - tail.len()) / unit.len();
        let bytes = head.len() + repeats * unit.len() + tail.len();
        let prefix = format!(
            "{name} unit={} repeats={repeats} bytes={bytes} exit=0 seconds=",
            py_bytes(unit)
        );
        let rest = line
            .strip_prefix(&prefix)
            .unwrap_or_else(|| panic!("{line:?} vs {prefix:?}"));
        let (seconds, rest) = rest.split_once(" peak_kib=").expect(line);
        let (peak, floor) = rest.split_once(" floor_kib=").expect(line);
        assert!(seconds.parse::<f64>().unwrap() > 0.0, "{line}");
        assert!(
            peak.parse::<u64>().unwrap() > 0 && floor.parse::<u64>().unwrap() > 0,
            "{line}"
        );
    }
}

/// The text Python prints for a bytes literal made of printable ASCII or
/// escapes, enough for the units above.
#[cfg(target_os = "linux")]
fn py_bytes(unit: &[u8]) -> String {
    let mut text = String::from("b");
    let quote = if unit.contains(&b'\'') { '"' } else { '\'' };
    text.push(quote);
    for &b in unit {
        match b {
            b'\\' => text.push_str("\\\\"),
            0x20..=0x7e if b as char != quote => text.push(b as char),
            _ => text.push_str(&format!("\\x{b:02x}")),
        }
    }
    text.push(quote);
    text
}

#[cfg(target_os = "linux")]
#[test]
fn harness_passes_the_pseudonym_flag_and_repeats_runs() {
    // A child that logs its arguments and reads everything. Each fixture costs
    // one `--version` probe for the memory floor and N measured runs.
    let dir = common::Scratch::new("arg-log");
    let child = script(
        &dir,
        "child",
        "echo \"$*\" >> \"$(dirname \"$0\")/args.log\"\ncat > /dev/null",
    );
    let out = bench_with(&child, &["--pseudonyms", "--runs", "2"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let text = String::from_utf8_lossy(&out.stdout);
    let names: Vec<&str> = text.lines().map(|l| l.split(' ').next().unwrap()).collect();
    assert_eq!(names, harness_names("pseudonyms"));
    assert!(text.lines().all(|l| l.contains(" exit=0 ")), "{text}");
    let log = std::fs::read_to_string(dir.path().join("args.log")).unwrap();
    let count = |args: &str| log.lines().filter(|l| *l == args).count();
    assert_eq!(count("--version"), names.len());
    assert_eq!(count("--pseudonyms"), 2 * names.len());
    assert_eq!(log.lines().count(), 3 * names.len(), "{log}");
}

/// Python that makes the benchmark's fixture writer fail while a child is
/// running (`running`) or has exited and is waiting to be reaped (`exited`).
/// Argument 1 selects the fixture table for `PY_LOAD`; argument 2 the scenario.
#[cfg(target_os = "linux")]
const PY_WRITER_FAILS: &str = r#"
import gc, os, signal, subprocess, time

scenario = sys.argv[2]
children, waited = [], []

class Recording(subprocess.Popen):
    def __init__(self, *a, **k):
        super().__init__(*a, **k)
        children.append(self)

bench.subprocess.Popen = Recording
real_wait4 = os.wait4

def counting_wait4(pid, options):
    waited.append(pid)
    return real_wait4(pid, options)

os.wait4 = counting_wait4

def failing():
    yield b"x"
    if scenario == "exited":
        # Returns once the child has exited. WNOWAIT leaves it unreaped, so the
        # harness meets a zombie that a Popen.poll would reap behind its back.
        info = os.waitid(os.P_PID, children[0].pid, os.WEXITED | os.WNOWAIT)
        assert info.si_pid == children[0].pid
    raise ValueError("writer failed")

command = ["/bin/true"] if scenario == "exited" else ["/bin/sleep", "30"]
start = time.monotonic()
try:
    bench.run_child(command, failing())
except ValueError as error:
    assert str(error) == "writer failed", repr(error)
else:
    raise SystemExit("the writer error was swallowed")
assert time.monotonic() - start < 10, "waited for the child"

(child,) = children
assert waited == [child.pid], f"reaped {len(waited)} times"
try:
    os.waitpid(child.pid, os.WNOHANG)
except ChildProcessError:
    pass
else:
    raise SystemExit("the child was not reaped")
assert child.stdin.closed, "stdin pipe left open"
expected = 0 if scenario == "exited" else -signal.SIGKILL
assert child.returncode == expected, child.returncode
del children[:], child
gc.collect()
print("ok")
"#;

#[cfg(target_os = "linux")]
#[test]
fn writer_failure_keeps_its_exception_and_reaps_the_child_once() {
    // The same ValueError must reach the caller whether the child is still
    // running or already exited and unreaped, and a child must be waited for
    // once, with its pipe closed and nothing left for Python to warn about.
    for scenario in ["running", "exited"] {
        let code = format!("{PY_LOAD}\n{PY_WRITER_FAILS}");
        let out = python(&["-c", &code, "default", scenario]);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(0), "{scenario}: {stderr}");
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "ok");
        assert!(stderr.is_empty(), "{scenario}: {stderr}");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn harness_rejects_a_failed_version_baseline() {
    // The child consumes stdin but exits 7 when asked for `--version`. Its
    // measurement is no floor, so no fixture line may be printed.
    let dir = common::Scratch::new("failing-floor");
    let child = script(
        &dir,
        "child",
        "if [ \"$1\" = --version ]; then exit 7; fi\ncat > /dev/null",
    );
    for extra in [&[][..], &["--pseudonyms"]] {
        let out = bench_with(&child, extra);
        assert_eq!(out.status.code(), Some(1), "{extra:?}: {out:?}");
        assert!(out.stdout.is_empty(), "{extra:?}: a line was printed");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("--version baseline exited with 7"),
            "{stderr}"
        );
    }
}

fn error_of(bytes: &[u8]) -> serde_json::Error {
    serde_json::from_slice::<Value>(bytes).unwrap_err()
}

#[test]
fn nesting_limit_diagnostics_are_masked_with_equal_positions() {
    let open = |n: usize| "[".repeat(n);
    // 128 levels reach serde_json's limit at the 128th opener; 127 do not.
    let at_limit = format!("{}\"a\"", open(128));
    let below = format!("{}\"a\"", open(127));
    let after_a_newline = format!("\n{}\"a\"", open(128));
    let after_a_prefix = format!("[\"a\",{}\"a\"", open(128));
    for (doc, recursion, position) in [
        (&at_limit, true, (1, 128)),
        (&after_a_newline, true, (2, 128)),
        (&below, false, (1, 128)),
    ] {
        let err = error_of(doc.as_bytes());
        assert_eq!(
            err.to_string().starts_with("recursion limit exceeded"),
            recursion,
            "{err}"
        );
        if recursion {
            assert_eq!((err.line(), err.column()), position, "{err}");
        }
    }
    let shifted = error_of(after_a_prefix.as_bytes());
    assert!(shifted.to_string().starts_with("recursion limit exceeded"));
    assert_ne!(shifted.column(), 128, "a prefix must move the column");
    // Every `"a"` masks to `"x"`, including the one after the 128th opener
    // where the parser has already stopped.
    let masked = |doc: &str| doc.replace("\"a\"", "\"x\"");
    for doc in [&at_limit, &below, &after_a_newline, &after_a_prefix] {
        let out = run(&[], doc.as_bytes());
        assert_eq!(out.status.code(), Some(0), "{}", doc.len());
        assert!(out.stderr.is_empty());
        assert_eq!(out.stdout, masked(doc).into_bytes(), "{}", doc.len());
        let (a, b) = (error_of(doc.as_bytes()), error_of(&out.stdout));
        assert_eq!(a.to_string(), b.to_string());
        assert_eq!((a.line(), a.column()), (b.line(), b.column()));
    }
    // A longer string beyond the stopping point is masked too.
    let long = format!("{}\"abc\"", open(128));
    let out = run(&[], long.as_bytes());
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(out.stdout, format!("{}\"xxx\"", open(128)).into_bytes());
}

#[test]
fn nesting_refusals_leave_stdout_empty() {
    let open = |n: usize| "[".repeat(n);
    // Masking introduces an earlier number-range error, so the oracle
    // disagrees: the original reaches the recursion limit, the mask does not.
    let early = format!("[1e0000,{}", open(127));
    let early_masked = format!("[2e1111,{}", open(127));
    assert!(error_of(early.as_bytes())
        .to_string()
        .starts_with("recursion limit exceeded"));
    assert!(error_of(early_masked.as_bytes())
        .to_string()
        .starts_with("number out of range"));
    let out = run(&[], early.as_bytes());
    assert_eq!(out.status.code(), Some(3));
    assert!(out.stdout.is_empty());
    // The parser stops at the opener but jsonhush does not: an unsupported suffix
    // after the limit is still refused.
    for suffix in ["\"\\x\"", "\"abc", "bare"] {
        let doc = format!("{}{suffix}", open(128));
        let out = run(&[], doc.as_bytes());
        assert_eq!(out.status.code(), Some(3), "{suffix:?}");
        assert!(out.stdout.is_empty(), "{suffix:?}");
    }
    // Nothing to mask is refused at any depth.
    let out = run(&[], open(128).as_bytes());
    assert_eq!(out.status.code(), Some(3));
    assert!(out.stdout.is_empty());
}
