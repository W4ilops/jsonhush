# Development

## Layout

| path | what it holds |
|---|---|
| `src/main.rs` | command line, input limit, output handling, exit codes |
| `src/scan.rs` | linear byte scanner that masks strings and numbers |
| `src/pseudonym.rs` | `--pseudonyms`: grouping, candidate alphabets, matching, verification |
| `src/oracle.rs` | comparison of the original and masked bytes with `serde_json` |
| `src/scan/fuzz.rs`, `src/scan/unicode_tests.rs`, `src/pseudonym/tests.rs` | unit tests |
| `tests/cli.rs`, `tests/release.rs` | tests that run the built binary |
| `tests/acceptance.py` | black-box checks with an independent Python model |
| `scripts/bench.py` | benchmark harness |
| `docs/masking.md` | the masking rules, with executable examples |

The only dependency is `serde_json`, the parser used as the verification
oracle. It is needed at run time. The tests use only the standard library and
`serde_json`. Runtime code opens no network connection, starts no process, has
no telemetry and contains no `unsafe`; see [Safety policy](#safety-policy).

## Checks

```sh
bash check.sh
```

runs, in this order: `cargo fmt --all -- --check`, `cargo clippy --locked
--all-targets -- -D warnings`, `cargo test --locked --all-targets`, `cargo build
--locked` and `python3 tests/acceptance.py target/debug/jsonhush`. Add `--offline`
to every cargo command (or set `CARGO_NET_OFFLINE=true`) when the dependencies
are already in the local registry cache. In CI on Windows the script is run
against `target/debug/jsonhush.exe` directly.

## Tests

- **Unit tests** cover the scanner, the oracle, argument parsing and the input
  cap (`src/`). The pseudonym tests decode strings with `serde_json` and a few
  lines of byte arithmetic, so they share no code with the module they check.
- **`tests/cli.rs`** runs the binary: exit codes, empty stdout on refusal, I/O
  failures, the input cap and cap plus one, partial writes, pseudonym
  relations, limits and the executable examples below. Temporary directories
  come from `Scratch` in `tests/common`, which creates each directory
  exclusively, retries on a name collision and removes only what it created.
  `common::feed` there writes a child's input from a thread and collects its
  output; both test files use it.
- **`tests/release.rs`** covers package identity and publication restrictions
  (through `cargo metadata`), the dependency set, the compiler's `unsafe`
  prohibition, the CI file, the benchmark harness and its fixture bytes, and the
  nesting-limit diagnostics. The CI check requires `cargo clippy`, `cargo test`
  and `cargo build` to be present, each with `--locked` and clippy with
  warnings denied, on all three systems; copies of the workflow with one part
  removed show that each removal is reported. It reads the file as text and
  ignores comments, indentation and line wrapping. The benchmark tests and
  their fixture helpers are Linux-only and compiled out elsewhere.
- **`tests/acceptance.py`** repeats the main contracts black-box. `run()` is the
  only place that starts the binary, so its final count covers every check.

**Executable examples.** `README.md` and `docs/masking.md` hold fenced blocks
whose tag selects the check. Inside a block, `in` is the input and the next line
is the result.

| tag | result line | checked against |
|---|---|---|
| `jsonhush-example` | `out BYTES` or `exit N` | the binary: exact output, or status `N` with empty stdout |
| `jsonhush-diagnostic` | `Category message` | the locked `serde_json` (category and message), and exit 3 from the binary |
| `jsonhush-pseudonym-example` | `out BYTES` | the pseudonym relations, not exact bytes, because each run selects its own pseudonyms |
| `jsonhush-pseudonym-refusal` | `exit 3` | pseudonym mode refuses and the default mode accepts |

Blocks may be indented, lines may end in CRLF and fences may carry trailing
spaces. A required set of examples must stay in the documents (the alternate
fillers, the equality counterexamples and the number-range refusals), and each
tag must keep at least one block. The number of examples is not fixed.

**Constrained stack.** The displacement search of pseudonym mode runs on an
explicit stack of at most 512 frames. `tests/cli.rs` runs the binary under
`ulimit -s 128` (Unix) with the inputs that once overflowed it: 609 distinct
two-byte strings (a controlled refusal, exit 3), 608 (success), 93 raw printable
ASCII strings (success), 94 (refusal) and the eight short escapes. Unit tests
run the solver on a 128 KiB thread, compare the explicit stack with the old
recursive search (kept as a test-only reference) on the result, the final
assignment, the work count and the cut flag, including a 609-string case that
drives both to the full depth limit, and exercise the work and depth budgets. Candidate and visit order are not compared step by step; they show
only through those four values. Run the
same tests against an optimized binary with:

```sh
cargo test --locked --release --test cli
```

**Fixed seeds.** Pseudonym mode draws a fresh seed per process, so tests of
repeatability and variation call `pseudonym::mask` with fixed seeds. Process
tests check relations, not bytes.

## Long runs

The long tests are `#[ignore]`d and use the same code as the default tests:

```sh
JSONHUSH_FUZZ_SECS=150 JSONHUSH_FUZZ_SEED=1 \
    cargo test --release -- --ignored --nocapture fuzz_campaign
cargo test --release -- --ignored --nocapture utf8_sweep_full
cargo test --release -- --ignored --nocapture throughput_report
```

`JSONHUSH_FUZZ_SECS` and `JSONHUSH_FUZZ_SEED` come from the environment. An absent
variable takes its default (10 seconds, seed 1). A variable that is set is never
replaced by a default: the run fails unless the value is a non-empty string of
ASCII digits that fits in 64 bits. `JSONHUSH_FUZZ_SECS` accepts 1 to 86400 and
`JSONHUSH_FUZZ_SEED` the whole `u64` range. Leading zeros are accepted (`007` is 7);
whitespace, an empty value, a sign, a fraction, an exponent, hex and non-ASCII
digits fail. A campaign runs at least 20,000 cases whatever the time limit and
fails unless it accepted and refused inputs of every kind with consistent
counters, so a run that did no work cannot pass.

`fuzz_campaign` mutates synthetic seeds and random bytes. For every input it
checks that nothing panics; that accepted output has the input's length, is valid
UTF-8, keeps newline, carriage return and tab bytes and masks again; that valid
JSON is refused only when there is nothing to mask; that every string occurrence,
decoded by code that shares nothing with the scanner, changes every scalar and
keeps its UTF-8 length, width and escape form; and that the oracle disagrees only
when a number leaves the `f64` range.

`utf8_sweep_full` reports four counts: sequences enumerated, executed (they
reached the scanner), excluded (not run) and failed. It sweeps every one- and
two-byte sequence and every three- and four-byte sequence led by `C2` to `F5`.
Sequences with a quote or a backslash are excluded; a separate exhaustive sweep
of whole documents over a 17-byte alphabet covers that interaction.
`throughput_report` times the scanner and the oracle separately on 8 MiB
fixtures.

The default tests reuse results that are deterministic and expensive: the
short UTF-8 sweep is computed once per test binary, and the invalid-statistics
scenarios of the fuzz coverage check all start from one recorded campaign. Every
scenario still edits its own copy and must fail for its own reason.

## Benchmarks

`scripts/bench.py` times `jsonhush` on generated fixtures and reports peak memory.

```sh
cargo build --release --locked
python3 -I scripts/bench.py target/release/jsonhush [--runs N]
python3 -I scripts/bench.py target/release/jsonhush --pseudonyms [--runs N]
```

**Method.** Linux only, Python standard library only. Each fixture is written to
the binary's stdin through a pipe in 1 MiB chunks, so the launcher never holds a
whole fixture, and stdout goes to the null device. The time covers process
startup, reading, masking, verification and writing. `seconds` is the median of
`N` runs (default 1, no warm-up). `peak_kib` is the child's `ru_maxrss` from
`wait4`, the largest over the runs. `floor_kib` is the same figure for `jsonhush
--version`: the kernel reports the larger of the child's own peak and the
launcher's resident size at `exec`, so a `peak_kib` at or near `floor_kib` says
nothing about the child. The harness fails, printing no measurement line, if the
child closes stdin before the whole fixture is written, even with exit status 0,
and it stops at a non-zero exit, including a non-zero exit of the `--version`
run that gives `floor_kib`. If the writer fails, the child is killed whether it
is running or has already exited, it is waited for exactly once, and the
writer's exception is the one that propagates. The harness runs without
warnings under `python3 -W error::ResourceWarning`.

**Fixtures.** Default mode, four 8 MiB inputs: `ascii` (one string of `a`),
`unicode` (one string of U+4E2D), `short-strings` (`["ab","ab",...,1]`) and
`numbers` (`[12,12,...,1]`). Pseudonym mode: `repeated` (the `short-strings`
input), `long` (one string body of exactly 4 MiB, the longest accepted),
`distinct` (262,144 distinct seven-digit strings, the most accepted),
`saturated-ascii` (all 93 raw printable ASCII strings) and `saturated-two-byte`
(all 608 two-byte candidates). The saturated inputs are tiny, so their time is
process startup and their peak is the launcher floor. `tests/release.rs` checks
the default fixtures byte for byte against an independent builder, and the
pseudonym fixtures against their stated shapes.

**Measured results.** One session on 2026-12-19: Linux 6.8.0, Rust 1.100.1,
AMD Ryzen 9 9950X (32 threads), release build, `--runs 5`. Raw output of the
harness, default mode:

```text
ascii unit=b'a' repeats=8388606 bytes=8388608 exit=0 seconds=0.0142 peak_kib=26624 floor_kib=13056
unicode unit=b'\xe4\xb8\xad' repeats=2796202 bytes=8388608 exit=0 seconds=0.0293 peak_kib=26664 floor_kib=15360
short-strings unit=b'"ab",' repeats=1677721 bytes=8388608 exit=0 seconds=0.1336 peak_kib=136456 floor_kib=15360
numbers unit=b'12,' repeats=2796201 bytes=8388606 exit=0 seconds=0.0975 peak_kib=105984 floor_kib=15360
```

Pseudonym mode:

```text
repeated unit=b'"ab",' repeats=1677721 bytes=8388608 exit=0 seconds=0.2994 peak_kib=136352 floor_kib=13824
long unit=b'a' repeats=4194304 bytes=4194308 exit=0 seconds=0.1867 peak_kib=129012 floor_kib=14848
distinct unit=b'"%07d",' repeats=262144 bytes=2621441 exit=0 seconds=0.5442 peak_kib=109032 floor_kib=14848
saturated-ascii unit=b'"<printable ASCII>",' repeats=93 bytes=373 exit=0 seconds=0.0005 peak_kib=14848 floor_kib=14848
saturated-two-byte unit=b'"<two-byte letter>",' repeats=608 bytes=3041 exit=0 seconds=0.0011 peak_kib=14848 floor_kib=14848
```

Peak memory in the default mode is 3.25 times the input for one long string,
12.9 times for `numbers` and 16.7 times for `short-strings`. Pseudonym mode needs
about the same: 16.6 times for `repeated`, 31.5 times the 4 MiB body for `long`
and 42.6 times the input for `distinct`.

**Limits of these numbers.** They are one machine, one build and five runs per
row: the medians are not a distribution, the time includes process startup and a
pipe, and a different CPU, kernel or allocator will give different values. They
are not a requirement and no test pins them. Memory depends on the input shape,
and these shapes are not the worst case: deeply nested arrays use more and were
not measured in this session. macOS and Windows were not measured.

## Safety policy

- `#![forbid(unsafe_code)]` at the crate root makes the compiler reject `unsafe`
  anywhere in the crate. A test checks that the line is the first of
  `src/main.rs`.
- `clippy.toml` lists the standard-library network types and
  `std::process::Command` as disallowed, so `cargo clippy -- -D warnings` (part
  of `bash check.sh` and CI) rejects them in runtime code. The integration tests
  start the binary and allow the lint at their crate root.
- No new dependency without a stated reason. Dependency licenses and security
  advisories have not been checked.
- CI (`.github/workflows/ci.yml`) has read-only permissions and no publish,
  deploy or upload step. It has not run on any remote.
