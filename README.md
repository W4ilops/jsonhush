# jsonhush

`jsonhush` masks a JSON sample so you can share it in a bug report. The masked file
fails in the same place and with the same parser message as the original, and
every byte offset is preserved.

It is masking, not encryption and not anonymization. Read
[Privacy and limitations](#privacy-and-limitations) before you share any output.

## Build

You need a stable Rust toolchain. The tests use `std::io::pipe`, which needs
Rust 1.87 or newer. The oldest compiler that builds the binary has not been
determined.

```sh
cargo build --release --locked
```

The binary is `target/release/jsonhush`, or `target\release\jsonhush.exe` on Windows.
The only dependency is `serde_json`, which is the parser used for verification.

## Usage

```text
jsonhush [FILE|-]                mask FILE, or stdin if omitted or "-"
jsonhush --pseudonyms [FILE|-]   the same, keeping string equality
jsonhush --help
jsonhush --version
```

`--pseudonyms` may appear once, before or after the input. `--help` and
`--version` work only alone. Any other argument that starts with `-`, and a
second input, is a usage error. A file name that starts with `-` needs a path
prefix such as `./-name`.

The masked bytes go to stdout with no added newline. Diagnostics go to stderr
as one fixed line that never contains input text, paths or parser messages. The
input file is never modified.

**Do not redirect stdout to the input path.** In `jsonhush f.json > f.json` the
shell truncates `f.json` before `jsonhush` starts. Write to a new file instead.

Input is limited to 8 MiB (8,388,608 bytes). `jsonhush` reads at most one byte more
to detect an oversize input and leaves the rest of stdin unread.

## Examples

On Linux and macOS:

```sh
printf '%s' '{"user":"Alice Smith","id":1042,"balance":-15.09e+3,"active":true,"tags":["a","é"],}' \
  | ./target/release/jsonhush
```

```text
{"xxxx":"xxxxxxxxxxx","xx":2100,"xxxxxxx":-20.10e+0,"xxxxxx":true,"xxxx":["x","ä"],}
```

The trailing comma is still there, so a parser reports the same error at the
same line and column as it did for the original.

On Windows, run it from `cmd.exe` and pass a file path. Windows PowerShell can
re-encode piped text and, in version 5, writes UTF-16 for `>`, so the bytes that
`jsonhush` sees or writes may not be the bytes you meant. This has not been tried on
Windows here.

```bat
target\release\jsonhush.exe sample.json > masked.json
```

Strings (keys included) are masked one character at a time, numbers keep their
shape, and structure, whitespace and the literals `true`, `false` and `null` are
unchanged. A few exact results (`in` is the input, `out` the output, `exit 3`
means a refusal with empty stdout; the tests run every one of them):

```jsonhush-example
in ["a"]
out ["x"]
in ["x"]
out ["y"]
in ["é","😀"]
out ["ä","😁"]
in ["\n","\u0041"]
out ["\/","\u0078"]
in {"id":105,"v":0.5e-3}
out {"xx":210,"x":0.0e-0}
in ["a",]
out ["x",]
in {"a" 1}
out {"x" 2}
in [1e999]
exit 3
```

[docs/masking.md](docs/masking.md) has the full rules for strings, escapes,
numbers, Unicode and refusals.

## Pseudonyms

The default mode masks each character independently, so different strings can
become equal and equal strings can become different. A report that depends on
which strings are equal, such as object keys, needs `--pseudonyms`: every
distinct string gets its own pseudonym, the same one for every occurrence, keys
and values alike.

```sh
printf '%s' '["alice","bob","alice"]' | ./target/release/jsonhush --pseudonyms
```

```jsonhush-pseudonym-example
in ["alice","bob","alice"]
out ["qvmdz","Rt8","qvmdz"]
```

That output is one possible run. Each run selects its pseudonyms afresh from a
new random seed and stores nothing, so another run usually gives other
pseudonyms. That is not guaranteed: a fresh seed cannot make outputs differ, and
a small alphabet forces repeats. The input `["\n"]` has only seven possible
replacements (the other short escapes), so among eight runs two must agree.
Within one document the relations always hold. Each pseudonym has the same
number of characters and the same byte length as the original, and no character
stays where it was. Equality is decoded equality: `a` and `\u0061` are one
string, `a` and `A` are two.

Some inputs have no valid assignment and are refused with exit 3 and empty
stdout. A raw `/` and the escape `\/` are one string that no pseudonym can spell
both ways, and 94 distinct raw one-byte strings need 94 of only 93 candidates.
The default mode accepts all of these:

```jsonhush-pseudonym-refusal
in ["/","\/"]
exit 3
in {"\/":1,"/":2}
exit 3
in ["secret/","secret\/"]
exit 3
```

Pseudonym mode also stops at fixed limits, each with its own message: 262,144
distinct strings, 4,194,304 scalars in the distinct strings, a string body of
more than 4,194,304 bytes, and a search budget of 100,000,000 units of candidate
work or a displacement chain of more than 512 strings. Running out of search
budget is reported as a work limit, not as "impossible", because an assignment
may exist. The search uses an explicit bounded stack, so it cannot overflow the
call stack. See [docs/masking.md](docs/masking.md#pseudonym-mode).

## Privacy and limitations

- **Masking is not anonymization.** The default mode has no key: the mapping is
  fixed and public. A masked sample still shows its structure, field order,
  string lengths, number shapes, literals, the UTF-8 width and escape form of
  every character, and which spellings are equal. Inspect the output before you
  share it.
- **Alternate fillers.** Every character must change, so a character that is
  already the filler (`x`, `ä`, `一`, U+1F600) maps to an alternate (`y`, `ö`,
  `二`, U+1F601). Seeing an alternate reveals the original character.
- **Equality leaks.** With `--pseudonyms`, equal strings stay visibly equal, so
  value frequencies and which keys share a value are visible. Several published
  runs of one sample can reveal characters through the ones that never appear.
  Use the default mode when the equality relation is itself sensitive.
- **Duplicate keys.** The default mode can merge two object keys into one or
  split one into two, because it does not compare whole strings. `{"a":1,"\u0062":2}`
  has two members and masks to a document with one. `jsonhush` does not compare the
  members of valid documents, so such a sample is accepted. `--pseudonyms` keeps
  the member count.
- **Numbers.** Digits are rewritten (`105` becomes `210`, `0.5` becomes `0.0`).
  A number can leave or enter the range that `serde_json` accepts, for example
  `1e999` and `1e0000`. Then the masked file would fail differently from the
  original and `jsonhush` refuses it.
- **Unicode.** Byte length is preserved, but display width, normalisation,
  grapheme clusters and bidirectional order are not. A bug that depends on them
  will not reproduce from a masked sample.
- **Parser guarantee.** The original and the masked bytes are both parsed with
  the locked `serde_json`. Both must be valid, or both must fail with the same
  category, message, line and column. Other parsers can disagree. A matching
  first error does not prove the rest of the input is safe, which is why the
  scanner covers every byte.
- **Refusals leave stdout empty.** Unsupported input (malformed UTF-8, bad
  escapes, invalid numbers, bare words, input with nothing to mask), a
  verification mismatch, a usage error and a read error all exit before any
  output is written, so stdout is empty.
- **Partial writes.** The masked bytes are written only after the whole input
  is read, scanned and verified, but the write itself can fail partway, for
  instance on a full disk or when a reader closes a pipe. That leaves a prefix
  of the output and exit 1. Treat every non-zero exit as failure and discard
  what was written.
- **Platform notes.** On Unix and Windows `jsonhush` duplicates its standard streams
  into unbuffered files, so it consumes at most 8 MiB plus one byte of stdin and
  reports a read-only stdout or write-only stdin as an I/O failure. Other
  targets use the buffered standard handles, which can read up to 8 KiB past the
  limit. The Windows code path has never been run.
- **Memory.** Memory use is a multiple of the input size that depends on its
  shape. There is no ceiling other than the input limit. Measurements are in
  [docs/development.md](docs/development.md#benchmarks).

## Exit codes

| code | meaning |
|---|---|
| 0 | success, masked bytes written |
| 1 | I/O failure (cannot read input or write output) |
| 2 | usage error |
| 3 | unsupported input, a pseudonym refusal or a verification mismatch |

## Development

```sh
bash check.sh
```

runs formatting, clippy with warnings denied, all tests and a black-box script
against the debug binary. Details on the test suite, fuzzing and benchmarks are
in [docs/development.md](docs/development.md).

## License

Licensed under either [MIT](LICENSE-MIT) or
[Apache-2.0](LICENSE-APACHE), at your option.
