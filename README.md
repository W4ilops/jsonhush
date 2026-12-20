# jsonhush

Mask JSON for a bug report while keeping the parser error at the same byte offset.

![Running jsonhush on a file with a trailing comma. Keys, a name and a number change. The comma stays in place.](docs/demo.svg)

The trailing comma still breaks the parser. The name and ID are gone.

`jsonhush` checks both versions with `serde_json`. Valid JSON must stay valid.
If parsing fails, the first error must have the same category, message, line
and column. If the check fails, you get no output.

**Review the result before sharing it.** [What can still be inferred?](#privacy-and-limitations)

## Install

Install from GitHub with Git and a current stable Rust toolchain.

```sh
cargo install --git https://github.com/W4ilops/jsonhush --locked
```

From a local checkout, use `cargo install --path . --locked`.

## Usage

```sh
jsonhush bug.json > masked.json
jsonhush --pseudonyms bug.json > linked.json
jsonhush -h                    # same as --help
jsonhush --version
```

Omit the file or pass `-` to read stdin. For a filename starting with a dash,
use a path such as `./-sample.json`.

```console
$ echo '{"user":"Alice","id":1042,"active":true,}' | jsonhush
{"xxxx":"xxxxx","xx":2100,"xxxxxx":true,}
```

**Always write to a different file.** With `jsonhush bug.json > bug.json`,
the shell empties the input before the program starts.

On Windows, use a file and `cmd.exe` to preserve the bytes. Windows PowerShell
can change the encoding of piped or redirected text.

```bat
jsonhush.exe bug.json > masked.json
```

## When to use pseudonyms

Suppose a bug only happens when the same user appears twice. Default masking
makes `alice` and `carol` look identical. Use `--pseudonyms` to tell them apart.

```console
$ echo '["alice","carol","alice"]' | jsonhush
["xxxxx","xxxxx","xxxxx"]
$ echo '["alice","carol","alice"]' | jsonhush --pseudonyms
["qvmdz","Rt8hw","qvmdz"]
```

The second output is one possible run. Within a document, equal decoded
strings get the same pseudonym and different strings get different ones.
This applies to keys and values together. For example, `"a"` and `"\u0061"`
count as the same string. Each run starts fresh, and outputs can repeat.

Use `--pseudonyms` once, before or after the file. If no mapping fits the
original spellings or the search reaches a limit, the command exits with
code 3 and leaves stdout empty.

<details>
<summary>Examples of valid and impossible mappings</summary>

These are two possible mappings.

```jsonhush-pseudonym-example
in ["alice","bob","alice"]
out ["qvmdz","Rt8","qvmdz"]
in ["alice","carol","alice"]
out ["qvmdz","Rt8hw","qvmdz"]
```

The two spellings of `/` below must decode to the same replacement. No
replacement can satisfy both forms. Default masking accepts these inputs.

```jsonhush-pseudonym-refusal
in ["/","\/"]
exit 3
in {"\/":1,"/":2}
exit 3
in ["secret/","secret\/"]
exit 3
```

See [pseudonym rules and search limits](docs/masking.md#pseudonym-mode).

</details>

## What stays the same

- Byte offsets, whitespace, punctuation and the literals `true`, `false` and `null`.
- The UTF-8 width and escape form of each character in a string.
- The shape of numbers, including signs, decimal points and exponents.

The check covers the first `serde_json` error. Other parsers can disagree.
For valid JSON, the check compares parsing success only. A masked file may
behave differently in your application. Try it with your reproducer.

<details>
<summary>Exact outputs and refusal cases</summary>

Each pair shows the input and the default output or exit code.

```jsonhush-example
in {"user":"Alice","id":1042,"active":true,}
out {"xxxx":"xxxxx","xx":2100,"xxxxxx":true,}
in ["alice","carol","alice"]
out ["xxxxx","xxxxx","xxxxx"]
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

Masking can move a number into or out of the range accepted by `serde_json`.
For instance, `1e999` would become `2e000`. The change in parsing outcome
causes a refusal.

See [masking rules](docs/masking.md) for details on Unicode, escapes and
parser diagnostics.

</details>

## Privacy and limitations

Masking does not anonymize or encrypt your sample. Structure, field order,
lengths and number shapes remain visible. Even a field name may be obvious
from its length and position.

- **Default mode** uses a public, fixed mapping. An alternate filler can
  reveal the original character. For example, a raw `y` in a masked string
  reveals an original `x`. Object keys can merge or split after decoding.
- **Pseudonyms** preserve duplicate keys and expose repeated values and
  their frequencies. Sharing multiple versions of the same sample can
  narrow down the possible originals.

Byte length does not determine display width. A bug involving normalization,
grapheme boundaries or bidirectional text may disappear after masking.

[More about what the default mode reveals](docs/masking.md#what-the-default-mode-still-reveals)

## Limits and exit codes

The input limit is **8 MiB**. Invalid UTF-8, broken
string escapes, incomplete numbers and inputs with nothing to mask are
[refused](docs/masking.md#refused-input).

| Exit | Meaning |
| --- | --- |
| 0 | Masked bytes written to stdout |
| 1 | Read or write failure |
| 2 | Invalid arguments |
| 3 | Unsupported input, failed verification or pseudonym refusal |

No newline is added. Diagnostics go to stderr and omit input text, paths and
parser messages. Discard output on any failure. A write error can leave a
partial file even though verification finished successfully.

<details>
<summary>Reading from a pipe and memory use</summary>

On Unix and Windows, the program reads at most 8 MiB plus one byte from
stdin. On other targets, buffering can consume up to 8 KiB beyond the limit.
The program holds the input and masked bytes in memory while checking them.
Peak memory depends on the shape of the document. See
[benchmarks](docs/development.md#benchmarks).

</details>

## Development

Run `bash check.sh` for formatting, Clippy, Rust tests and CLI checks.
The tests require Rust 1.87 or newer and Python 3. To build without
installing, run `cargo build --release --locked`.

[Development guide](docs/development.md) · [CI runs](https://github.com/W4ilops/jsonhush/actions/workflows/ci.yml)

## License

[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
