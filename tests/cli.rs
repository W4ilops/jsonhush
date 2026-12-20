//! Process-level tests: exit codes, stdout/stderr discipline and I/O failures.

// These tests start the built binary; see clippy.toml.
#![allow(clippy::disallowed_types)]

mod common;

use common::Scratch;
use std::fs::{self, File};
use std::io::{self, Read, Seek, Write};
use std::path::Path;
use std::process::{Command, Output, Stdio};

const JSONHUSH: &str = env!("CARGO_BIN_EXE_jsonhush");
const CAP: usize = 8 * 1024 * 1024;

fn run(args: &[&Path], input: &[u8]) -> Output {
    let child = Command::new(JSONHUSH)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    common::feed(child, input)
}

#[test]
fn scratch_directories_never_touch_an_existing_entry() {
    let base = Scratch::new("ownership");
    let taken = base.path().join(Scratch::candidate("taken", 0));
    fs::create_dir(&taken).unwrap();
    fs::write(taken.join("keep.txt"), b"occupant").unwrap();
    let file = base.path().join(Scratch::candidate("taken", 1));
    fs::write(&file, b"a file with the next name").unwrap();
    #[cfg(unix)]
    let link = {
        let link = base.path().join(Scratch::candidate("taken", 2));
        std::os::unix::fs::symlink(&taken, &link).unwrap();
        link
    };

    let mine = Scratch::in_dir(base.path(), "taken");
    assert_ne!(mine.path(), taken);
    assert!(mine.path().is_dir());
    assert_eq!(
        fs::read_dir(mine.path()).unwrap().count(),
        0,
        "starts empty"
    );
    let owned = mine.path().to_path_buf();
    drop(mine);

    assert!(!owned.exists(), "its own directory is removed");
    assert_eq!(fs::read(taken.join("keep.txt")).unwrap(), b"occupant");
    assert_eq!(fs::read(&file).unwrap(), b"a file with the next name");
    #[cfg(unix)]
    assert!(link.is_symlink());
}

#[test]
fn scratch_directories_of_one_name_do_not_collide() {
    let first = Scratch::new("twice");
    let second = Scratch::new("twice");
    assert_ne!(first.path(), second.path());
    fs::write(first.path().join("a"), b"1").unwrap();
    assert!(!second.path().join("a").exists());
}

#[test]
fn masks_stdin_without_trailing_newline() {
    let out = run(&[], b"{\"k\": \"v\",}");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(out.stdout, b"{\"x\": \"x\",}");
    assert!(out.stderr.is_empty());
}

#[test]
fn dash_means_stdin() {
    let out = run(&[Path::new("-")], b"[\"abc\"");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(out.stdout, b"[\"xxx\"");
}

#[test]
fn file_is_read_and_never_rewritten() {
    let scratch = Scratch::new("file");
    let dir = scratch.path();
    let path = dir.join("SECRETNAME.json");
    let sample = b"[\"PRIVATE\",]";
    fs::write(&path, sample).unwrap();
    let out = run(&[&path], b"");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(out.stdout, b"[\"xxxxxxx\",]");
    assert_eq!(fs::read(&path).unwrap(), sample);
}

#[test]
fn help_and_version_succeed() {
    for flag in ["--help", "--version"] {
        let out = run(&[Path::new(flag)], b"");
        assert_eq!(out.status.code(), Some(0), "{flag}");
        assert!(!out.stdout.is_empty(), "{flag}");
        assert!(out.stderr.is_empty(), "{flag}");
    }
}

#[test]
fn usage_errors_exit_2_with_empty_stdout() {
    let cases: [&[&str]; 4] = [&["--nope"], &["a", "b"], &["--help", "x"], &["-x"]];
    for args in cases {
        let args: Vec<&Path> = args.iter().map(Path::new).collect();
        let out = run(&args, b"[\"a\",]");
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stdout.is_empty());
        assert!(!out.stderr.is_empty());
    }
}

#[test]
fn unsupported_input_exits_3_and_leaks_nothing() {
    // Valid escapes and non-ASCII text are masked (see
    // `masks_unicode_and_escapes_keeping_every_offset`); these are the
    // malformed forms that are still refused.
    let cases: [&[u8]; 14] = [
        b"",
        b"{}",
        b"[PRIVATE]",
        b"[\"PRIVATE",
        b"[\"PRIVATE\\q\"]",
        b"[\"PRIVATE\\u12\"]",
        b"[\"PRIVATE\\ud800\"]",
        b"[\"PRIVATE\\udc00\\ud800\"]",
        b"[\"PRIVATE\xff\"]",
        b"[\"PRIVATE\xc3\"]",
        b"[\"PRIVATE\xed\xa0\x80\"]",
        b"[\"PRIVATE\tx\"]",
        // Malformed content after an earlier syntax error.
        b"[\"a\",,\"PRIVATE\xff\"]",
        b"[\"a\" \"PRIVATE\\ud800\"]",
    ];
    for input in cases {
        let out = run(&[], input);
        assert_eq!(out.status.code(), Some(3), "{input:?}");
        assert!(out.stdout.is_empty(), "{input:?}");
        assert!(!out.stderr.is_empty());
        assert!(!String::from_utf8_lossy(&out.stderr).contains("PRIVATE"));
    }
}

#[test]
fn masks_unicode_and_escapes_keeping_every_offset() {
    let input = "{\r\n\t\"名前\": \"Zoë 😀\\n\\u00e9\\ud83d\\ude00\",\r\n}";
    let out = run(&[], input.as_bytes());
    assert_eq!(out.status.code(), Some(0));
    assert!(out.stderr.is_empty());
    let expected = "{\r\n\t\"一一\": \"xxäx😁\\/\\u00e4\\ud83d\\ude01\",\r\n}";
    assert_eq!(out.stdout, expected.as_bytes());
    assert_eq!(out.stdout.len(), input.len());
}

#[test]
fn unicode_samples_keep_their_parser_diagnostic() {
    // The masked bytes must fail where and how the original fails, measured
    // here with serde_json directly rather than through jsonhush's own oracle.
    let samples = [
        "[\"é\",]",
        "{\"名前\" \"値\"}",
        "[\"\\u00e9\", \"\\ud83d\\ude00\",,]",
        "[\r\n\t\"😀\",\r\n\t\"中\\n\"\r\n\t,\r\n]",
        "[\"a\\\"b\" \"c\"",
    ];
    for sample in samples {
        let out = run(&[], sample.as_bytes());
        assert_eq!(out.status.code(), Some(0), "{sample}");
        let a = serde_json::from_slice::<serde_json::Value>(sample.as_bytes()).unwrap_err();
        let b = serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap_err();
        assert_eq!(a.to_string(), b.to_string(), "{sample}");
        assert_eq!((a.line(), a.column()), (b.line(), b.column()), "{sample}");
    }
}

#[test]
fn input_cap_is_exact() {
    let mut at_cap = b"[\"a\"".to_vec();
    at_cap.resize(CAP, b' ');
    let out = run(&[], &at_cap);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(out.stdout.len(), CAP);
    assert!(out.stdout.starts_with(b"[\"x\""));

    at_cap.push(b' ');
    let out = run(&[], &at_cap);
    assert_eq!(out.status.code(), Some(3));
    assert!(out.stdout.is_empty());
}

/// `["` + `unit` repeated + `"]`, padded with spaces to exactly `CAP` bytes.
fn at_cap(unit: &[u8]) -> Vec<u8> {
    let mut data = b"[\"".to_vec();
    for _ in 0..(CAP - 4) / unit.len() {
        data.extend_from_slice(unit);
    }
    data.extend_from_slice(b"\"]");
    data.resize(CAP, b' ');
    data
}

#[test]
fn input_cap_is_exact_for_multibyte_strings_and_escapes() {
    let units: [(&[u8], &str); 4] = [
        ("é".as_bytes(), "ä"),
        ("😀".as_bytes(), "😁"),
        (br"\ud83d\ude00", r"\ud83d\ude01"),
        (br"\u4e2d", r"\u4e00"),
    ];
    for (unit, masked) in units {
        let input = at_cap(unit);
        assert_eq!(input.len(), CAP);
        let out = run(&[], &input);
        assert_eq!(out.status.code(), Some(0), "{unit:?}");
        assert_eq!(out.stdout.len(), CAP, "{unit:?}");
        // Masking preserves byte length, so the expected output is the same
        // layout built from the masked unit.
        assert!(out.stdout == at_cap(masked.as_bytes()), "{unit:?}");
    }
}

#[test]
fn one_byte_over_the_cap_is_refused_before_any_scanning() {
    for unit in ["é".as_bytes(), "😀".as_bytes()] {
        let mut input = at_cap(unit);
        input.push(b' ');
        let out = run(&[], &input);
        assert_eq!(out.status.code(), Some(3));
        assert!(out.stdout.is_empty());
        assert!(String::from_utf8_lossy(&out.stderr).contains("8 MiB"));
    }
    // The last scalar straddles the cap: its final byte is byte CAP + 1.
    let mut input = b"[\"".to_vec();
    input.resize(CAP - 3, b'a');
    input.extend_from_slice("😀".as_bytes());
    assert_eq!(input.len(), CAP + 1);
    let out = run(&[], &input);
    assert_eq!(out.status.code(), Some(3));
    assert!(out.stdout.is_empty());
    assert!(String::from_utf8_lossy(&out.stderr).contains("8 MiB"));
}

#[test]
fn a_scalar_cut_by_the_cap_is_a_utf8_refusal_not_an_oversize_one() {
    // Exactly CAP bytes whose last scalar is missing its final byte.
    let mut input = b"[\"".to_vec();
    input.resize(CAP - 3, b'a');
    input.extend_from_slice(&"😀".as_bytes()[..3]);
    assert_eq!(input.len(), CAP);
    let out = run(&[], &input);
    assert_eq!(out.status.code(), Some(3));
    assert!(out.stdout.is_empty());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("UTF-8") && !err.contains("8 MiB"), "{err}");
}

#[test]
fn missing_file_exits_1_without_echoing_path() {
    let scratch = Scratch::new("missing");
    let dir = scratch.path();
    let path = dir.join("SECRETNAME.json");
    let out = run(&[&path], b"");
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!err.is_empty());
    assert!(!err.contains("SECRETNAME") && !err.contains(dir.to_str().unwrap()));
}

#[test]
fn unreadable_input_exits_1() {
    // Opening a directory succeeds on Unix; reading it fails.
    let scratch = Scratch::new("dir");
    let dir = scratch.path();
    let out = run(&[dir], b"");
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
}

#[cfg(target_os = "linux")]
#[test]
fn write_failure_exits_1_without_panic() {
    let full = fs::OpenOptions::new()
        .write(true)
        .open("/dev/full")
        .unwrap();
    let mut child = Command::new(JSONHUSH)
        .stdin(Stdio::piped())
        .stdout(full)
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"[\"a\"").unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(!String::from_utf8_lossy(&out.stderr).contains("panicked"));
}

#[test]
fn broken_pipe_exits_1_without_panic() {
    let mut child = Command::new(JSONHUSH)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Close the read end before jsonhush has any output to write.
    drop(child.stdout.take());
    child.stdin.take().unwrap().write_all(b"[\"a\"").unwrap();
    let mut err = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut err)
        .unwrap();
    let status = child.wait().unwrap();
    assert_eq!(status.code(), Some(1));
    assert!(!err.contains("panicked"));
}

/// Bytes beyond the cap that the producer offers and jsonhush must leave unread.
const SURPLUS: usize = 20_000;

#[test]
fn redirected_file_stdin_is_consumed_to_cap_plus_one_only() {
    let scratch = Scratch::new("consume-file");
    let dir = scratch.path();
    let path = dir.join("big");
    fs::write(&path, vec![b' '; CAP + 1 + SURPLUS]).unwrap();
    let mut file = File::open(&path).unwrap();
    // A cloned descriptor shares the file offset with the child's stdin.
    let status = Command::new(JSONHUSH)
        .stdin(file.try_clone().unwrap())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(3));
    assert_eq!(file.stream_position().unwrap(), CAP as u64 + 1);
}

#[test]
fn live_pipe_stdin_is_consumed_to_cap_plus_one_only() {
    let (mut reader, mut writer) = io::pipe().unwrap();
    let mut child = Command::new(JSONHUSH)
        .stdin(reader.try_clone().unwrap())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    // The surplus may exceed the pipe capacity, so the feeder can still be
    // writing after the child exits. Drain the retained reader before joining;
    // the feeder owns the only writer, so the drain ends when it finishes.
    let feeder = std::thread::spawn(move || writer.write_all(&vec![b' '; CAP + 1 + SURPLUS]));
    assert_eq!(child.wait().unwrap().code(), Some(3));
    let mut left = Vec::new();
    reader.read_to_end(&mut left).unwrap();
    feeder.join().unwrap().unwrap();
    assert_eq!(left.len(), SURPLUS);
}

#[cfg(unix)]
#[test]
fn read_only_stdout_exits_1() {
    let scratch = Scratch::new("ro-stdout");
    let dir = scratch.path();
    let path = dir.join("ro");
    fs::write(&path, b"").unwrap();
    let mut child = Command::new(JSONHUSH)
        .stdin(Stdio::piped())
        .stdout(File::open(&path).unwrap())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"[\"a\"").unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("cannot write output"));
    assert_eq!(fs::read(&path).unwrap(), b"");
}

#[cfg(unix)]
#[test]
fn write_only_stdin_exits_1() {
    let scratch = Scratch::new("wo-stdin");
    let dir = scratch.path();
    let path = dir.join("wo");
    let wo = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&path)
        .unwrap();
    let out = Command::new(JSONHUSH)
        .stdin(wo)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    assert!(String::from_utf8_lossy(&out.stderr).contains("cannot read input"));
}

#[test]
fn interrupted_write_leaves_partial_output_and_exits_1() {
    // The masked output (1 MiB) far exceeds the pipe buffer, so jsonhush blocks
    // mid-write until the reader goes away after a short read.
    let mut input = b"[\"a\"".to_vec();
    input.resize(1024 * 1024, b' ');
    let mut child = Command::new(JSONHUSH)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let feeder = std::thread::spawn(move || {
        let _ = stdin.write_all(&input);
    });
    let mut head = [0u8; 4096];
    let mut stdout = child.stdout.take().unwrap();
    stdout.read_exact(&mut head).unwrap();
    drop(stdout);
    let out = child.wait_with_output().unwrap();
    feeder.join().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(head.starts_with(b"[\"x\" "), "partial output was emitted");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("cannot write output") && !err.contains("panicked"));
}

#[test]
fn arbitrary_byte_inputs_exit_0_or_3_and_never_leak() {
    // Process-level companion of the in-process fuzzing: whatever the bytes,
    // the outcome is a full masked copy or an empty stdout and a fixed message.
    let seeds: [&[u8]; 6] = [
        "[\"PRIVATE é 中 😀\", {\"k\\n\": \"\\u00e9\\ud83d\\ude00\"}]".as_bytes(),
        b"{\"PRIVATE\" 1, \"a\": ,}",
        b"[\"a\",,\"PRIVATE\\/\"",
        b"\"PRIVATE\" \"PRIVATE\\\\\" 12.5e-3 true",
        "[\"é\" \"😀\"\r\n,\t]".as_bytes(),
        b"[1e999, \"PRIVATE\"]",
    ];
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let (mut ok, mut refused) = (0, 0);
    for _ in 0..400 {
        let mut data = seeds[next() as usize % seeds.len()].to_vec();
        for _ in 0..=next() % 3 {
            let at = next() as usize % (data.len() + 1);
            match next() % 4 {
                0 => data.insert(at, next() as u8),
                1 if at < data.len() => data[at] = next() as u8,
                2 if at < data.len() => {
                    data.remove(at);
                }
                _ => data.truncate(at),
            }
        }
        let out = run(&[], &data);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            !err.contains("PRIVATE") && !err.contains("panicked"),
            "{data:?}"
        );
        match out.status.code() {
            Some(0) => {
                ok += 1;
                assert_eq!(out.stdout.len(), data.len(), "{data:?}");
                assert_ne!(out.stdout, data, "{data:?}");
                assert!(err.is_empty(), "{data:?}");
            }
            Some(3) => {
                refused += 1;
                assert!(out.stdout.is_empty(), "{data:?}");
                assert_eq!(err.lines().count(), 1, "{data:?}");
            }
            other => panic!("exit {other:?} for {data:?}"),
        }
    }
    assert!(
        ok > 50 && refused > 50,
        "weak mix: {ok} masked, {refused} refused"
    );
}

/// The documents that hold executable examples.
const DOCS: [&str; 2] = [
    include_str!("../README.md"),
    include_str!("../docs/masking.md"),
];

/// The `in` line and the result line that follows it, for every pair inside a
/// block fenced with `tag`, in the order of `text`. Blocks may be indented
/// (the indent of the opening fence is removed from their lines), lines may
/// end in CRLF, and the fence may carry trailing spaces.
fn example_pairs(text: &str, tag: &str) -> Vec<(String, String)> {
    let (mut inside, mut indent, mut input, mut pairs) = (false, 0, None::<String>, Vec::new());
    for line in text.lines() {
        let body = line.trim_start();
        if !inside && body.trim_end() == format!("```{tag}") {
            inside = true;
            indent = line.len() - body.len();
        } else if inside && body.trim_end() == "```" {
            assert!(input.is_none(), "{tag} block ends without a result");
            inside = false;
        } else if inside {
            let content = line
                .get(indent.min(line.len() - body.len())..)
                .unwrap_or("");
            if let Some(data) = content.strip_prefix("in ") {
                assert!(input.is_none(), "two inputs in a row: {content}");
                input = Some(data.to_string());
            } else {
                let data = input.take().expect("result line without an input");
                pairs.push((data, content.to_string()));
            }
        }
    }
    assert!(!inside && input.is_none(), "unterminated {tag} block");
    pairs
}

/// Every pair of every executable block with `tag` in the shipped documents.
fn doc_pairs(tag: &str) -> Vec<(String, String)> {
    DOCS.iter()
        .flat_map(|doc| example_pairs(doc, tag))
        .collect()
}

#[test]
fn example_blocks_parse_independently_of_formatting() {
    let plain = "```jsonhush-example\nin [\"a\"]\nout [\"x\"]\nin [1e999]\nexit 3\n```\n";
    let want = vec![
        ("[\"a\"]".to_string(), "out [\"x\"]".to_string()),
        ("[1e999]".to_string(), "exit 3".to_string()),
    ];
    assert_eq!(example_pairs(plain, "jsonhush-example"), want);
    // CRLF line endings, an indented block and a fence with trailing spaces.
    let crlf = plain.replace('\n', "\r\n");
    assert_eq!(example_pairs(&crlf, "jsonhush-example"), want);
    let indented = "- item\n\n    ```jsonhush-example  \n    in [\"a\"]\n    out [\"x\"]\n    in [1e999]\n    exit 3\n    ```\n";
    assert_eq!(example_pairs(indented, "jsonhush-example"), want);
    // Prose around blocks, other fences and other tags are ignored.
    let mixed = format!("# title\n\ntext\n\n```text\nin nope\n```\n\n{plain}\nmore\n```jsonhush-diagnostic\nin [\nEof x\n```\n");
    assert_eq!(example_pairs(&mixed, "jsonhush-example"), want);
    assert_eq!(example_pairs(&mixed, "jsonhush-diagnostic").len(), 1);
    // Leading spaces inside the data are data.
    let spaced = "```jsonhush-example\nin  [1]\nout  [2]\n```\n";
    assert_eq!(
        example_pairs(spaced, "jsonhush-example"),
        [(" [1]".to_string(), "out  [2]".to_string())]
    );
}

#[test]
fn every_documented_example_is_true() {
    // `jsonhush-example` blocks hold `in` lines followed by either `out` (exit 0
    // and exactly these bytes) or `exit N` (that status and an empty stdout).
    let mut seen = Vec::new();
    for (data, line) in doc_pairs("jsonhush-example") {
        let out = run(&[], data.as_bytes());
        if let Some(want) = line.strip_prefix("out ") {
            assert_eq!(out.status.code(), Some(0), "{data}");
            assert!(out.stderr.is_empty(), "{data}");
            assert_eq!(String::from_utf8_lossy(&out.stdout), want, "{data}");
            seen.push((data, line));
        } else if let Some(code) = line.strip_prefix("exit ") {
            assert_eq!(out.status.code(), Some(code.parse().unwrap()), "{data}");
            assert!(out.stdout.is_empty(), "{data}");
            seen.push((data, line));
        } else {
            panic!("unknown example line {line:?}");
        }
    }
    // The behaviours the privacy and limit sections rely on must stay
    // demonstrated: the alternate fillers, the equality counterexamples and
    // the number-range refusals.
    for (data, result) in [
        (r#"["x"]"#, r#"out ["y"]"#),
        (r#"["ä"]"#, r#"out ["ö"]"#),
        (r#"["一"]"#, r#"out ["二"]"#),
        (r#"["😀"]"#, r#"out ["😁"]"#),
        (r#"["\/"]"#, r#"out ["\\"]"#),
        (r#"["secret","Secret"]"#, r#"out ["xxxxxx","xxxxxx"]"#),
        (r#"["a","x"]"#, r#"out ["x","y"]"#),
        (r#"["/","\/"]"#, r#"out ["x","\\"]"#),
        (r#"["a","\u0062"]"#, r#"out ["x","\u0078"]"#),
        (r#"{"ab":1,"cd":2}"#, r#"out {"xx":2,"xx":1}"#),
        (r#"{"ab":1,"xb":2}"#, r#"out {"xx":2,"yx":1}"#),
        (r#"{"a":1,"\u0062":2}"#, r#"out {"x":2,"\u0078":1}"#),
        (r#"{"/":1,"\/":2}"#, r#"out {"x":2,"\\":1}"#),
        (r#"["a",]"#, r#"out ["x",]"#),
        (r#"[1e999]"#, "exit 3"),
        (r#"[1e0000]"#, "exit 3"),
        (r#"["a",1e999"#, "exit 3"),
        (r#"["a",1e0000"#, "exit 3"),
        (r#"[0e0]"#, "out [0e1]"),
    ] {
        let pair = (data.to_string(), result.to_string());
        assert!(
            seen.contains(&pair),
            "the documents no longer show {pair:?}"
        );
    }
}

#[test]
fn documented_diagnostics_match_the_locked_parser() {
    // Each `jsonhush-diagnostic` pair names the category and message prefix that
    // serde_json gives the input. jsonhush refuses every one of them.
    let mut categories = std::collections::HashSet::new();
    for (data, line) in doc_pairs("jsonhush-diagnostic") {
        let (category, message) = line.split_once(' ').expect("category and message");
        let err = serde_json::from_slice::<serde_json::Value>(data.as_bytes())
            .expect_err(&format!("{data} must not parse"));
        assert_eq!(format!("{:?}", err.classify()), category, "{data}: {err}");
        let text = err.to_string();
        assert_eq!(text.split(" at line ").next(), Some(message), "{data}");
        categories.insert(category.to_string());
        let out = run(&[], data.as_bytes());
        assert_eq!(out.status.code(), Some(3), "{data}");
        assert!(out.stdout.is_empty(), "{data}");
    }
    assert!(
        categories.contains("Syntax") && categories.contains("Eof"),
        "both failure categories must stay documented: {categories:?}"
    );
    // Bytes that cannot sit in a Markdown fence, with the category the
    // documentation gives for them.
    let raw: [(&[u8], &str); 8] = [
        (b"[\"a\x01\"]", "Syntax"),
        (b"[\"a\nb\"]", "Syntax"),
        (b"[\"\xff\"]", "Syntax"),
        (b"[\"\x80\"]", "Syntax"),
        (b"[\"\xc0\xaf\"]", "Syntax"),
        (b"[\"\xed\xa0\x80\"]", "Syntax"),
        (b"[\"\xc3\"]", "Syntax"),
        (b"[\"\xe4\xb8", "Eof"),
    ];
    for (data, category) in raw {
        let err = serde_json::from_slice::<serde_json::Value>(data).unwrap_err();
        assert_eq!(format!("{:?}", err.classify()), category, "{data:?}: {err}");
        let out = run(&[], data);
        assert_eq!(out.status.code(), Some(3), "{data:?}");
        assert!(out.stdout.is_empty(), "{data:?}");
    }
}

/// Parse masked output as the parser an application would use.
fn parse(bytes: &[u8]) -> serde_json::Value {
    serde_json::from_slice(bytes).unwrap_or_else(|e| panic!("{bytes:?}: {e}"))
}

fn mask(input: &str) -> Vec<u8> {
    let out = run(&[], input.as_bytes());
    assert_eq!(out.status.code(), Some(0), "{input}");
    out.stdout
}

#[test]
fn decoded_object_keys_merge_and_separate_as_documented() {
    use serde_json::Value;
    let members = |v: &Value| v.as_object().unwrap().clone();

    // Merge: two members become one, though the output spellings differ.
    let input = r#"{"a":1,"\u0062":2}"#;
    let out = mask(input);
    assert_eq!(out, br#"{"x":2,"\u0078":1}"#);
    let (before, after) = (members(&parse(input.as_bytes())), members(&parse(&out)));
    assert_eq!(before.keys().collect::<Vec<_>>(), ["a", "b"]);
    assert_eq!(after.len(), 1);
    assert_eq!(after["x"], 1); // the later value wins

    // Separate: one member becomes two.
    let input = r#"{"/":1,"\/":2}"#;
    let out = mask(input);
    assert_eq!(out, br#"{"x":2,"\\":1}"#);
    let (before, after) = (members(&parse(input.as_bytes())), members(&parse(&out)));
    assert_eq!(before.len(), 1);
    assert_eq!(before["/"], 2);
    assert_eq!(after.len(), 2);
    assert_eq!(after["x"], 2);
    assert_eq!(after["\\"], 1); // the key is one backslash

    // Separate through a short escape that has a \u spelling.
    let input = r#"{"\n":1,"\u000a":2}"#;
    let out = mask(input);
    assert_eq!(out, br#"{"\/":2,"\u0078":1}"#);
    assert_eq!(members(&parse(input.as_bytes())).len(), 1);
    assert_eq!(members(&parse(&out)).len(), 2);

    // Stay merged though written differently.
    let input = r#"{"é":1,"\u00e9":2}"#;
    let out = mask(input);
    assert_eq!(members(&parse(input.as_bytes())).len(), 1);
    let after = members(&parse(&out));
    assert_eq!(after.len(), 1);
    assert_eq!(after["ä"], 1);

    // The same effects on array elements: compare decoded strings.
    let strings = |bytes: &[u8]| -> Vec<String> {
        let v = parse(bytes);
        v.as_array()
            .unwrap()
            .iter()
            .map(|s| s.as_str().unwrap().to_string())
            .collect()
    };
    let cases: [(&str, bool, bool); 4] = [
        // input, equal before masking, equal after masking
        (r#"["a","x"]"#, false, false),
        (r#"["a","\u0062"]"#, false, true),
        (r#"["/","\/"]"#, true, false),
        (r#"["/","\u002f"]"#, true, true),
    ];
    for (input, equal_before, equal_after) in cases {
        let before = strings(input.as_bytes());
        let after = strings(&mask(input));
        assert_eq!(before[0] == before[1], equal_before, "{input}");
        assert_eq!(after[0] == after[1], equal_after, "{input}");
    }
    assert_eq!(strings(&mask(r#"["a","x"]"#)), ["x", "y"]);
    assert_eq!(strings(&mask(r#"["/","\/"]"#)), ["x", "\\"]);
}

#[test]
fn only_short_escapes_separate_spellings_of_one_decoded_string() {
    // docs/masking.md says two spellings of one decoded string stay equal after
    // masking unless some scalar is a short escape in one and not the other.
    // Check every ASCII scalar, and boundary scalars of each width, with the
    // masked output decoded by serde_json.
    let short = |c: char| match c {
        '"' => Some(r#"\""#),
        '\\' => Some(r"\\"),
        '/' => Some(r"\/"),
        '\u{8}' => Some(r"\b"),
        '\u{c}' => Some(r"\f"),
        '\n' => Some(r"\n"),
        '\r' => Some(r"\r"),
        '\t' => Some(r"\t"),
        _ => None,
    };
    let mut spellings: Vec<(char, String, bool)> = Vec::new(); // scalar, spelling, short?
    for c in (0u32..0x80).map(|u| char::from_u32(u).unwrap()) {
        if c >= ' ' && c != '"' && c != '\\' {
            spellings.push((c, c.to_string(), false));
        }
        spellings.push((c, format!("\\u{:04x}", c as u32), false));
        if let Some(e) = short(c) {
            spellings.push((c, e.to_string(), true));
        }
    }
    for c in [
        '\u{80}', 'é', 'ä', '\u{7ff}', '\u{800}', '中', '一', '\u{d7ff}', '\u{e000}', '\u{ffff}',
    ] {
        spellings.push((c, c.to_string(), false));
        spellings.push((c, format!("\\u{:04x}", c as u32), false));
        spellings.push((c, format!("\\u{:04X}", c as u32), false));
    }
    for c in ['\u{10000}', '😀', '🎉', '\u{10ffff}'] {
        let mut units = [0u16; 2];
        let pair: String = c
            .encode_utf16(&mut units)
            .iter()
            .map(|u| format!("\\u{u:04x}"))
            .collect();
        spellings.push((c, c.to_string(), false));
        spellings.push((c, pair, false));
    }
    let doc = format!(
        "[{}]",
        spellings
            .iter()
            .map(|(_, s, _)| format!("\"{s}\""))
            .collect::<Vec<_>>()
            .join(",")
    );
    let before = parse(doc.as_bytes());
    let after = parse(&mask(&doc));
    let (before, after) = (before.as_array().unwrap(), after.as_array().unwrap());
    assert_eq!(after.len(), spellings.len());
    let mut separated = 0;
    for (i, (c, spelling, is_short)) in spellings.iter().enumerate() {
        let (b, a) = (before[i].as_str().unwrap(), after[i].as_str().unwrap());
        assert_eq!(b, c.to_string(), "{spelling}");
        // Every spelling of the same scalar must give this decoded result,
        // except that a short escape gives its own.
        let expected = if *is_short {
            if *c == '/' {
                "\\"
            } else {
                "/"
            }
        } else if c.len_utf8() == 1 {
            if *c == 'x' {
                "y"
            } else {
                "x"
            }
        } else {
            match c.len_utf8() {
                2 => {
                    if *c == 'ä' {
                        "ö"
                    } else {
                        "ä"
                    }
                }
                3 => {
                    if *c == '一' {
                        "二"
                    } else {
                        "一"
                    }
                }
                _ => {
                    if *c == '😀' {
                        "\u{1f601}"
                    } else {
                        "\u{1f600}"
                    }
                }
            }
        };
        assert_eq!(a, expected, "{c:?} written {spelling}");
        separated += *is_short as usize;
    }
    assert_eq!(separated, 8);
}

/// Scalars no masked output may contain, raw or as an escape. None is a filler
/// scalar, a letter of a literal or a hex digit the policy writes.
const SENTINEL: &str = "QZSENTÜÖßΩж世界🔒𝕊";

/// Every spelling of every sentinel scalar: the character itself, and its
/// `\u` escape (a pair above the BMP) in lower and upper case.
fn sentinel_spellings() -> Vec<String> {
    let mut all = Vec::new();
    for c in SENTINEL.chars() {
        all.push(c.to_string());
        let units: Vec<u16> = c.encode_utf16(&mut [0; 2]).to_vec();
        all.push(units.iter().map(|u| format!("\\u{u:04x}")).collect());
        all.push(units.iter().map(|u| format!("\\u{u:04X}")).collect());
    }
    all
}

/// Which sentinel spellings appear in `bytes`.
fn leaked(bytes: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(bytes);
    sentinel_spellings()
        .into_iter()
        .filter(|s| text.contains(s.as_str()))
        .collect()
}

#[test]
fn successful_runs_leave_no_sentinel_in_stdout() {
    // Sentinels sit in values, keys, repeated keys, overwritten values, after
    // syntax errors, inside unclosed and unbalanced containers, in escaped and
    // raw form, and as the very last string of a long document.
    let long_tail = format!("[{}\"QZEND\\u00dc\"]", "\"x\",\"ä\",\"y\",".repeat(2_000));
    let docs: Vec<(&str, String)> = vec![
        ("value and key", r#"{"QZKEY": "SENT", "Ü": "世界"}"#.into()),
        ("raw unicode", r#"["ÜÖßΩж","世界🔒𝕊"]"#.into()),
        (
            "escaped",
            r#"["\u0051\u005a","\u00dc\u00D6","\u4e16\u754c","\ud83d\udd12","\ud835\udd4a","\"QZ\\SENT\n"]"#
                .into(),
        ),
        (
            "repeated keys",
            r#"{"QZ":"SENT1","QZ":"SENT2","QZ":"SENT3","\u0051\u005a":"ÜÖ"}"#.into(),
        ),
        ("after a double comma", r#"["a",,"QZSENT"]"#.into()),
        ("after a missing comma", r#"["a" "QZ" "SENT" "Ü"]"#.into()),
        ("after a missing colon", r#"{"a" "QZ" , "b" "世界"}"#.into()),
        ("unclosed array", r#"[["Ü", ["QZ", "SENT""#.into()),
        ("extra closers", r#"["QZ"]]] "SENT" }"#.into()),
        ("two documents", r#"{"QZ":1} {"Ü":"世"}"#.into()),
        ("mixed", r#"["QZ\u00dc\n😀é世"]"#.into()),
        ("numbers and literals", r#"{"Ü": [true, null, 12345, "QZ"]}"#.into()),
        ("CRLF", "{\r\n\t\"Ü\": \"世界\",\r\n\t\"QZ\": [\"SENT\"]\r\n}\r\n".into()),
        ("long tail", long_tail),
    ];
    for (name, doc) in &docs {
        assert!(
            !leaked(doc.as_bytes()).is_empty(),
            "{name}: no sentinel to hide"
        );
        let out = run(&[], doc.as_bytes());
        assert_eq!(out.status.code(), Some(0), "{name}");
        assert!(out.stderr.is_empty(), "{name}");
        assert_eq!(out.stdout.len(), doc.len(), "{name}");
        assert_ne!(out.stdout, doc.as_bytes(), "{name}");
        assert_eq!(leaked(&out.stdout), Vec::<String>::new(), "{name}");
        // Only filler text, structure and digits remain between the quotes.
        std::str::from_utf8(&out.stdout).expect("masked output is UTF-8");
    }
    // Exact outputs for two of them.
    let exact = [
        (r#"["ÜÖßΩж","世界🔒𝕊"]"#, r#"["äääää","一一😀😀"]"#),
        (
            r#"["\u0051\u005a","\u00dc\u00D6","\u4e16\u754c","\ud83d\udd12","\ud835\udd4a","\"QZ\\SENT\n"]"#,
            r#"["\u0078\u0078","\u00e4\u00e4","\u4e00\u4e00","\ud83d\ude00","\ud83d\ude00","\/xx\/xxxx\/"]"#,
        ),
    ];
    for (doc, want) in exact {
        assert_eq!(run(&[], doc.as_bytes()).stdout, want.as_bytes());
    }
}

#[test]
fn the_sentinel_check_catches_a_suffix_left_unmasked() {
    // A negative control: the same check must fail on the input itself and on
    // an output whose last string was copied unchanged, or it proves nothing.
    let doc = r#"["a","Ü",,"QZEND"]"#;
    let out = run(&[], doc.as_bytes()).stdout;
    assert!(leaked(&out).is_empty());
    assert!(!leaked(doc.as_bytes()).is_empty());
    for keep in [8, 15] {
        let mut broken = out.clone();
        let cut = doc.len() - keep;
        broken[cut..].copy_from_slice(&doc.as_bytes()[cut..]);
        assert!(!leaked(&broken).is_empty(), "suffix of {keep} bytes");
    }
}

// `--pseudonyms`. The pseudonyms are drawn afresh on every run, so these
// tests check properties of the output, never exact bytes. Strings are decoded
// here with serde_json and a quote scanner that shares nothing with jsonhush.

const FLAG: &str = "--pseudonyms";

fn pseudo(input: &[u8]) -> Output {
    run(&[Path::new(FLAG)], input)
}

/// Body ranges of the strings of a buffer whose strings all end.
fn string_ranges(buf: &[u8]) -> Vec<std::ops::Range<usize>> {
    let mut ranges = Vec::new();
    let mut i = 0;
    while i < buf.len() {
        if buf[i] != b'"' {
            i += 1;
            continue;
        }
        let mut j = i + 1;
        while buf[j] != b'"' {
            j += if buf[j] == b'\\' { 2 } else { 1 };
        }
        ranges.push(i + 1..j);
        i = j + 1;
    }
    ranges
}

fn string_values(buf: &[u8]) -> Vec<String> {
    string_ranges(buf)
        .into_iter()
        .map(|range| {
            let mut quoted = vec![b'"'];
            quoted.extend_from_slice(&buf[range]);
            quoted.push(b'"');
            serde_json::from_slice(&quoted).unwrap()
        })
        .collect()
}

/// Decoded equality in both directions over every pair of occurrences, every
/// scalar changed with its UTF-8 length kept, the length kept, and everything
/// outside strings equal to the default mask.
fn assert_relations(input: &[u8], out: &[u8]) {
    assert_eq!(out.len(), input.len());
    let (before, after) = (string_values(input), string_values(out));
    assert_eq!(before.len(), after.len());
    for (a, x) in before.iter().zip(&after) {
        assert_eq!(a.chars().count(), x.chars().count(), "{a:?}");
        for (c, d) in a.chars().zip(x.chars()) {
            assert_ne!(c, d, "{a:?} kept a scalar");
            assert_eq!(c.len_utf8(), d.len_utf8(), "{a:?}");
        }
        for (b, y) in before.iter().zip(&after) {
            assert_eq!(a == b, x == y, "{a:?} and {b:?} became {x:?} and {y:?}");
        }
    }
    let plain = run(&[], input);
    assert_eq!(plain.status.code(), Some(0));
    let mut inside = vec![false; input.len()];
    for range in string_ranges(input) {
        for flag in &mut inside[range] {
            *flag = true;
        }
    }
    for (i, (&got, &want)) in out.iter().zip(&plain.stdout).enumerate() {
        if !inside[i] {
            assert_eq!(got, want, "offset {i} outside strings");
        }
    }
}

fn raw_single_strings(chars: impl Iterator<Item = u8>) -> Vec<u8> {
    let mut doc = b"[".to_vec();
    for (n, c) in chars.enumerate() {
        if n > 0 {
            doc.push(b',');
        }
        doc.extend([b'"', c, b'"']);
    }
    doc.push(b']');
    doc
}

#[test]
fn pseudonyms_are_opt_in_and_the_default_is_unchanged() {
    let input = br#"["ab","cd","ab"]"#;
    let plain = run(&[], input);
    assert_eq!(plain.status.code(), Some(0));
    assert_eq!(plain.stdout, br#"["xx","xx","xx"]"#);
    let out = pseudo(input);
    assert_eq!(out.status.code(), Some(0));
    assert!(out.stderr.is_empty());
    assert_ne!(out.stdout, plain.stdout);
    assert_relations(input, &out.stdout);
    let s = string_values(&out.stdout);
    assert_eq!(s[0], s[2]);
    assert_ne!(s[0], s[1]);
}

#[test]
fn equal_strings_match_across_keys_and_values_and_spellings() {
    let docs = [
        r#"{"alice":"bob","bob":"alice","carol":"bob"}"#,
        r#"["a","\u0061","\u0061","a","\u0041"]"#,
        "[\"\u{e9}\",\"\\u00e9\",\"e\u{301}\",\"e\\u0301\",\"\u{e9}\"]",
        r#"["😀","\ud83d\ude00","\uD83D\uDE00","\ud83d\ude01","😁"]"#,
        r#"["\n","\u000a","\u000A","\t"]"#,
        r#"{"k":1,"\u006b":2,"k":3,"other":"k"}"#,
        "[\"\u{65e5}\u{672c}\",\"\\u65e5\u{672c}\",\"\u{65e5}\\u672c\"]",
    ];
    for doc in docs {
        let out = pseudo(doc.as_bytes());
        assert_eq!(out.status.code(), Some(0), "{doc}");
        assert!(out.stderr.is_empty(), "{doc}");
        assert_relations(doc.as_bytes(), &out.stdout);
    }
}

#[test]
fn keys_that_the_default_merges_stay_separate_members() {
    let doc = br#"{"ab":1,"cd":2}"#;
    let plain: serde_json::Value = serde_json::from_slice(&run(&[], doc).stdout).unwrap();
    assert_eq!(
        plain.as_object().unwrap().len(),
        1,
        "the default mode merges both keys"
    );
    let out = pseudo(doc);
    assert_eq!(out.status.code(), Some(0));
    let masked: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(masked.as_object().unwrap().len(), 2);
}

#[test]
fn impossible_constraints_exit_3_with_empty_stdout() {
    // A raw `/` and a short-escape `/` are one string that no single pseudonym
    // can spell both ways without keeping the `/`.
    let cases: [&[u8]; 4] = [
        br#"["PRIVATE/","PRIVATE\/"]"#,
        br#"{"\/":1,"/":2}"#,
        br#"["x","/","y","\/"]"#,
        b"[\"a\",,\"PRIVATE/\" \"PRIVATE\\/\"",
    ];
    for input in cases {
        // The default mode accepts them: only the opt-in mode has the constraint.
        assert_eq!(run(&[], input).status.code(), Some(0), "{input:?}");
        let out = pseudo(input);
        assert_eq!(out.status.code(), Some(3), "{input:?}");
        assert!(out.stdout.is_empty(), "{input:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(err.lines().count(), 1, "{err}");
        assert!(err.contains("cannot be satisfied"), "{err}");
        assert!(!err.contains("PRIVATE"), "{err}");
    }
    // More distinct one-byte strings than there are one-byte pseudonyms.
    let all = raw_single_strings((0x20u8..=0x7f).filter(|&b| b != b'"' && b != b'\\'));
    let out = pseudo(&all);
    assert_eq!(out.status.code(), Some(3));
    assert!(out.stdout.is_empty());
    assert!(String::from_utf8_lossy(&out.stderr).contains("cannot be satisfied"));
}

#[test]
fn tight_assignments_that_a_greedy_pass_would_miss_succeed() {
    // 93 keys, 93 pseudonyms, none equal to its own key: a derangement.
    let doc = raw_single_strings((0x20u8..=0x7e).filter(|&b| b != b'"' && b != b'\\'));
    for _ in 0..5 {
        let out = pseudo(&doc);
        assert_eq!(out.status.code(), Some(0));
        assert_relations(&doc, &out.stdout);
        let distinct: std::collections::HashSet<String> =
            string_values(&out.stdout).into_iter().collect();
        assert_eq!(distinct.len(), 93);
    }
    // The eight short escapes can only become each other.
    let escapes = br#"["\b","\t","\n","\f","\r","\"","\\","\/"]"#;
    for _ in 0..10 {
        let out = pseudo(escapes);
        assert_eq!(out.status.code(), Some(0));
        assert_relations(escapes, &out.stdout);
        assert!(out.stdout.iter().filter(|&&b| b == b'\\').count() >= 8);
    }
}

#[test]
fn short_keys_of_every_width_get_distinct_pseudonyms() {
    let mut doc = String::from("{");
    let mut count = 0;
    for start in [0x100u32, 0x4e00, 0x20000] {
        for c in (start..start + 300).filter_map(char::from_u32) {
            if count > 0 {
                doc.push(',');
            }
            doc.push_str(&format!("\"{c}\":{count}"));
            count += 1;
        }
    }
    doc.push('}');
    let out = pseudo(doc.as_bytes());
    assert_eq!(out.status.code(), Some(0));
    assert_relations(doc.as_bytes(), &out.stdout);
    let masked: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(masked.as_object().unwrap().len(), 900);
}

#[test]
fn malformed_documents_are_masked_consistently_and_bad_suffixes_refuse_all() {
    let accepted: [&[u8]; 6] = [
        br#"["a",,"a" "b" "a"]"#,
        br#"{"k" "v" "k": "v","#,
        br#"["a" "b""#,
        b"[\"a\",\r\n\t\"b\" \"a\"\r\n",
        br#"["a"]] "a" "b" [["#,
        br#"{"a": "b", "b" "a", }"#,
    ];
    for input in accepted {
        let out = pseudo(input);
        assert_eq!(out.status.code(), Some(0), "{input:?}");
        assert_relations(input, &out.stdout);
    }
    let refused: [&[u8]; 6] = [
        br#"["PRIVATE","PRIVATE","b\q"]"#,
        br#"["PRIVATE","PRIVATE","\ud800"]"#,
        b"[\"PRIVATE\",\"PRIVATE\",\"\xff\"]",
        br#"["PRIVATE","PRIVATE","b"#,
        b"[\"PRIVATE\",,\"PRIVATE\",\"x\ty\"]",
        br#"["PRIVATE" "PRIVATE" @"#,
    ];
    for input in refused {
        let out = pseudo(input);
        assert_eq!(out.status.code(), Some(3), "{input:?}");
        assert!(out.stdout.is_empty(), "{input:?}");
        assert!(!String::from_utf8_lossy(&out.stderr).contains("PRIVATE"));
    }
    let nothing = pseudo(b"[]");
    assert_eq!(nothing.status.code(), Some(3));
    assert!(nothing.stdout.is_empty());
}

#[test]
fn layout_numbers_and_parser_diagnostics_survive() {
    let input =
        "{\r\n\t\"name\" :\t\"PRIVATE\",\r\n \"n\": -15.09e+3 ,\r\n \"alias\":\"PRIVATE\",}";
    let out = pseudo(input.as_bytes());
    assert_eq!(out.status.code(), Some(0));
    assert_relations(input.as_bytes(), &out.stdout);
    for (i, (&a, &b)) in input.as_bytes().iter().zip(&out.stdout).enumerate() {
        if matches!(a, b'\r' | b'\n' | b'\t') || matches!(b, b'\r' | b'\n' | b'\t') {
            assert_eq!(a, b, "offset {i}");
        }
    }
    let samples = [
        "[\"\u{e9}\",\"\u{e9}\",]",
        "{\"\u{540d}\u{524d}\" \"\u{5024}\"}",
        "[\"a\\\"b\",\"a\\\"b\" 1]",
        "[\"\\u00e9\",\"\\ud83d\\ude00\",,\"\\u00e9\"]",
        "[\r\n\t\"\u{1f600}\",\r\n\t\"\u{1f600}\"\r\n\t,\r\n]",
    ];
    for sample in samples {
        let out = pseudo(sample.as_bytes());
        assert_eq!(out.status.code(), Some(0), "{sample}");
        let a = serde_json::from_slice::<serde_json::Value>(sample.as_bytes()).unwrap_err();
        let b = serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap_err();
        assert_eq!(a.to_string(), b.to_string(), "{sample}");
        assert_eq!((a.line(), a.column()), (b.line(), b.column()), "{sample}");
    }
}

#[test]
fn every_run_keeps_the_relations_and_leaves_nothing_behind() {
    // The seed is fresh for every run, so exact bytes are not asserted here;
    // that one seed repeats and that twenty particular seeds differ is tested in
    // `pseudonym::tests`, where the seed can be fixed.
    let mut doc = String::from("[");
    for n in 0..20 {
        doc.push_str(&format!("\"customer-{n:02}\",\"customer-{n:02}\","));
    }
    doc.push_str("\"end\"]");
    let scratch = Scratch::new("no-state");
    for _ in 0..3 {
        let mut child = Command::new(JSONHUSH)
            .arg(FLAG)
            .current_dir(scratch.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(doc.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(0));
        assert!(out.stderr.is_empty());
        assert_relations(doc.as_bytes(), &out.stdout);
    }
    let left: Vec<_> = fs::read_dir(scratch.path()).unwrap().collect();
    assert!(left.is_empty(), "a run left files in its working directory");
}

#[test]
fn a_seven_replacement_input_must_repeat_within_eight_runs() {
    // `"\n"` can only become one of the other seven short escapes. Whatever
    // the seeds are, eight successful runs therefore contain a repeat, which is
    // why the documents promise fresh selection and not different output.
    let doc = br#"["\n"]"#;
    let possible: Vec<Vec<u8>> = [r"\b", r"\t", r"\f", r"\r", "\\\"", r"\\", r"\/"]
        .iter()
        .map(|escape| format!("[\"{escape}\"]").into_bytes())
        .collect();
    assert_eq!(possible.len(), 7);
    let mut seen: Vec<Vec<u8>> = Vec::new();
    for _ in 0..8 {
        let out = pseudo(doc);
        assert_eq!(out.status.code(), Some(0));
        assert!(possible.contains(&out.stdout), "{:?}", out.stdout);
        seen.push(out.stdout);
    }
    seen.sort();
    seen.dedup();
    assert!(
        seen.len() <= 7,
        "eight runs, {} distinct outputs",
        seen.len()
    );
}

#[test]
fn what_pseudonyms_still_reveal_is_what_the_docs_list() {
    // Repetition, counts, string lengths, scalar widths and spelling forms.
    let doc = r#"["aaaa","aaaa","bb","aaaa","\u0063\u0063",12345]"#;
    let out = pseudo(doc.as_bytes());
    assert_eq!(out.status.code(), Some(0));
    let s = string_values(&out.stdout);
    assert_eq!(s[0], s[1]);
    assert_eq!(s[0], s[3]);
    assert_eq!(s[0].len(), 4);
    assert_eq!(s[2].len(), 2);
    // The two-escape string stays two `\u` escapes of six bytes each.
    assert_eq!(out.stdout.windows(2).filter(|w| *w == b"\\u").count(), 2);
    assert!(out.stdout.ends_with(b",20000]"));
}

#[test]
fn flag_and_input_path_work_in_either_order_and_never_rewrite_the_file() {
    let scratch = Scratch::new("pseudo-file");
    let dir = scratch.path();
    let path = dir.join("SECRETNAME.json");
    let sample = br#"["PRIVATE","PRIVATE","OTHER"]"#;
    fs::write(&path, sample).unwrap();
    for args in [
        [Path::new(FLAG), path.as_path()],
        [path.as_path(), Path::new(FLAG)],
    ] {
        let out = run(&args, b"");
        assert_eq!(out.status.code(), Some(0));
        assert!(out.stderr.is_empty());
        assert_relations(sample, &out.stdout);
        assert_eq!(fs::read(&path).unwrap(), sample);
    }
    let out = run(&[Path::new(FLAG), Path::new("-")], sample);
    assert_eq!(out.status.code(), Some(0));
    assert_relations(sample, &out.stdout);
    let missing = dir.join("missing.json");
    let out = run(&[Path::new(FLAG), missing.as_path()], b"");
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    assert!(!String::from_utf8_lossy(&out.stderr).contains("missing"));
}

#[test]
fn pseudonym_usage_errors_exit_2_with_empty_stdout() {
    let cases: [&[&str]; 7] = [
        &["--pseudonyms", "--pseudonyms"],
        &["--pseudonyms", "a", "b"],
        &["--pseudonyms", "--help"],
        &["--help", "--pseudonyms"],
        &["--version", "--pseudonyms"],
        &["--pseudonyms", "-x"],
        &["--pseudonym"],
    ];
    for args in cases {
        let args: Vec<&Path> = args.iter().map(Path::new).collect();
        let out = run(&args, b"[\"a\",]");
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(out.stdout.is_empty());
        assert!(!out.stderr.is_empty());
    }
}

#[test]
fn help_aliases_match_and_name_the_flag() {
    let out = run(&[Path::new("--help")], b"");
    let short = run(&[Path::new("-h")], b"");
    assert!(short.status.success());
    assert!(short.stderr.is_empty());
    assert_eq!(short.stdout, out.stdout);
    let help = String::from_utf8_lossy(&out.stdout);
    assert!(help.contains("--pseudonyms"));
}

#[test]
fn pseudonym_mode_keeps_the_input_cap_and_its_own_limits() {
    let mut over = at_cap("é".as_bytes());
    over.push(b' ');
    let out = pseudo(&over);
    assert_eq!(out.status.code(), Some(3));
    assert!(out.stdout.is_empty());
    assert!(String::from_utf8_lossy(&out.stderr).contains("8 MiB"));

    // A string body of exactly 4 MiB is accepted; one byte more is refused
    // with its own message, not the one for too many strings.
    let mut body = b"[\"".to_vec();
    body.resize(body.len() + 4 * 1024 * 1024, b'a');
    body.extend_from_slice(b"\"]");
    assert_eq!(pseudo(&body).status.code(), Some(0));
    body.insert(2, b'a');
    let out = pseudo(&body);
    assert_eq!(out.status.code(), Some(3));
    assert!(out.stdout.is_empty());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("string body is too long"), "{err}");
    assert!(!err.contains("too many"), "{err}");
    assert_eq!(
        run(&[], &body).status.code(),
        Some(0),
        "default mode is unbounded"
    );

    // Two distinct bodies that are each within the body limit but hold more
    // than 4,194,304 scalars together.
    let half = 2 * 1024 * 1024 + 1;
    let mut two = b"[\"".to_vec();
    two.resize(two.len() + half, b'a');
    two.extend_from_slice(b"\",\"");
    two.resize(two.len() + half, b'b');
    two.extend_from_slice(b"\"]");
    let out = pseudo(&two);
    assert_eq!(out.status.code(), Some(3));
    assert!(out.stdout.is_empty());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("too many characters"), "{err}");

    // One more distinct string than the limit of 262,144.
    let mut many = String::from("[");
    for n in 0..=262_144u32 {
        if n > 0 {
            many.push(',');
        }
        many.push_str(&format!("\"{n:07}\""));
    }
    many.push(']');
    let out = pseudo(many.as_bytes());
    assert_eq!(out.status.code(), Some(3));
    assert!(out.stdout.is_empty());
    assert!(String::from_utf8_lossy(&out.stderr).contains("too many distinct strings"));
    // The same kind of strings, fewer of them, are fine.
    let few = &many[..many.find(",\"0020000\"").unwrap()];
    let out = pseudo(format!("{few}]").as_bytes());
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(string_values(&out.stdout).len(), 20_000);
}

#[test]
fn documented_pseudonym_example_keeps_its_invariants() {
    // The example output is one possible run, so check the invariants the
    // documentation states (same relations, per-position change, same UTF-8
    // width) instead of an exact output.
    let pairs = doc_pairs("jsonhush-pseudonym-example");
    assert!(
        !pairs.is_empty(),
        "the documents lost their pseudonym example"
    );
    for (data, line) in pairs {
        let shown = line
            .strip_prefix("out ")
            .expect("example result is an out line");
        assert_relations(data.as_bytes(), shown.as_bytes());
        // The shown output is also a result the tool could produce.
        let out = pseudo(data.as_bytes());
        assert_eq!(out.status.code(), Some(0), "{data}");
        assert_relations(data.as_bytes(), &out.stdout);
    }
}

#[test]
fn every_documented_pseudonym_refusal_is_true() {
    let pairs = doc_pairs("jsonhush-pseudonym-refusal");
    assert!(
        !pairs.is_empty(),
        "the documents lost their refusal examples"
    );
    for (data, line) in pairs {
        let code: i32 = line.strip_prefix("exit ").unwrap().parse().unwrap();
        let out = pseudo(data.as_bytes());
        assert_eq!(out.status.code(), Some(code), "{data}");
        assert!(out.stdout.is_empty(), "{data}");
        // The default mode takes every one of these.
        assert_eq!(run(&[], data.as_bytes()).status.code(), Some(0), "{data}");
    }
}

// Constrained stack. A recursive displacement search used one call frame per
// displaced string and overflowed a 128 KiB stack on 609 distinct two-byte
// strings. These tests run the real binary with that stack limit, so they
// also cover a release build when invoked with `cargo test --release`.

#[cfg(unix)]
const SMALL_STACK_KIB: u32 = 128;

/// Run jsonhush with `--pseudonyms` under `ulimit -s`. A crash by signal shows as
/// `status.code() == None`.
#[cfg(unix)]
fn pseudo_with_small_stack(input: &[u8]) -> Output {
    let child = Command::new("sh")
        .args([
            "-c",
            "ulimit -c 0; ulimit -s \"$1\"; shift; exec \"$@\"",
            "sh",
            &SMALL_STACK_KIB.to_string(),
            JSONHUSH,
            FLAG,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    common::feed(child, input)
}

#[cfg(unix)]
fn two_byte_strings(count: u32) -> Vec<u8> {
    let mut doc = String::from("[");
    for (n, c) in (0x80..0x80 + count).filter_map(char::from_u32).enumerate() {
        if n > 0 {
            doc.push(',');
        }
        doc.push_str(&format!("\"{c}\""));
    }
    doc.push(']');
    doc.into_bytes()
}

/// The refusal a controlled stop must show: one fixed line, no crash text.
#[cfg(unix)]
fn assert_controlled_refusal(out: &Output) {
    assert_eq!(out.status.code(), Some(3), "{:?}", out.status);
    assert!(out.stdout.is_empty());
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(err.lines().count(), 1, "{err}");
    assert!(err.starts_with("jsonhush: "), "{err}");
    assert!(
        !err.contains("overflow") && !err.contains("panicked"),
        "{err}"
    );
}

#[cfg(unix)]
#[test]
fn the_original_stack_overflow_reproduction_is_refused_cleanly() {
    // 609 distinct two-byte strings, U+0080 to U+02E0: one more than the 608
    // two-byte candidates, so no assignment exists.
    let doc = two_byte_strings(609);
    assert_eq!(string_values(&doc).len(), 609);
    assert_controlled_refusal(&pseudo_with_small_stack(&doc));
}

#[cfg(unix)]
#[test]
fn saturated_assignments_succeed_on_a_small_stack() {
    // 608 distinct two-byte strings: the whole two-byte alphabet in play.
    let doc = two_byte_strings(608);
    let out = pseudo_with_small_stack(&doc);
    assert_eq!(out.status.code(), Some(0), "{:?}", out.status);
    assert!(out.stderr.is_empty());
    assert_relations(&doc, &out.stdout);
    assert_eq!(
        string_values(&out.stdout)
            .into_iter()
            .collect::<std::collections::HashSet<_>>()
            .len(),
        608
    );
    // 93 raw printable ASCII strings: every pseudonym is used once.
    let doc = raw_single_strings((0x20u8..=0x7e).filter(|&b| b != b'"' && b != b'\\'));
    let out = pseudo_with_small_stack(&doc);
    assert_eq!(out.status.code(), Some(0));
    assert_relations(&doc, &out.stdout);
    // The eight short escapes can only become each other.
    let escapes = br#"["\b","\t","\n","\f","\r","\"","\\","\/"]"#;
    let out = pseudo_with_small_stack(escapes);
    assert_eq!(out.status.code(), Some(0));
    assert_relations(escapes, &out.stdout);
}

#[cfg(unix)]
#[test]
fn impossible_assignments_refuse_on_a_small_stack() {
    // 94 distinct raw ASCII strings, 93 pseudonyms.
    let doc = raw_single_strings((0x20u8..=0x7f).filter(|&b| b != b'"' && b != b'\\'));
    let out = pseudo_with_small_stack(&doc);
    assert_controlled_refusal(&out);
    assert!(String::from_utf8_lossy(&out.stderr).contains("cannot be satisfied"));
}
