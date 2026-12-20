# Masking rules

This page defines exactly what `jsonhush` changes, what it keeps and what it
refuses. The README has the short version.

The `jsonhush-example`, `jsonhush-diagnostic` and `jsonhush-pseudonym-*` blocks below are
run by the test suite against the real binary and the locked `serde_json`. In
them, `in` is the input, `out` the exact output and `exit N` means status `N`
with an empty stdout.

## Layout and numbers

The output has the same length as the input. Whitespace (space, tab, LF, CR)
and the structural characters `{ } [ ] , :` outside strings are copied
unchanged, and so are the quotes around strings. CRLF and line offsets
therefore survive.

`true`, `false` and `null` are unchanged. Numbers keep their sign, decimal
point, exponent marker (`e` or `E`) and exponent sign. Digits change:

- A lone `0` as the integer part stays `0`.
- Otherwise the first digit of the integer part becomes `1` (`2` for `1`) and
  the other integer digits become `0` (`1` for `0`).
- Every digit of a fraction or exponent is "remaining": nonzero becomes `0`,
  zero becomes `1`.

| input | output | | input | output |
|---|---|---|---|---|
| `0` | `0` | | `0.0` | `0.1` |
| `-0` | `-0` | | `0.5` | `0.0` |
| `10` | `21` | | `1e0` | `2e1` |
| `105` | `210` | | `0e0` | `0e1` |
| `7.0e+10` | `1.1e+01` | | `-15.09e+3` | `-20.10e+0` |

`["PRIVATE", -15.09e+3, ]` becomes `["xxxxxxx", -20.10e+0, ]`.

## Strings

Strings, keys included, must be valid UTF-8 and may use every standard JSON
escape. `jsonhush` decodes a string one Unicode scalar at a time and replaces each
scalar with a fixed filler scalar of the same UTF-8 length, written in the same
lexical form and with the same number of source bytes:

| source form | example | masked as |
|---|---|---|
| raw, 1 byte (ASCII and DEL) | `a` `~` | `x` (`y` for an original `x`) |
| raw, 2 bytes | `é` `ب` `Ж` | `ä` (`ö` for an original `ä`) |
| raw, 3 bytes | `中` `あ` `€` | `一` (`二` for an original `一`) |
| raw, 4 bytes | `😀` `𠀀` | U+1F600 (U+1F601 for an original U+1F600) |
| short escape `\" \\ \b \f \n \r \t` | `\n` | `\/` |
| short escape `\/` | `\/` | `\\` |
| `\uXXXX` | `\u00e9` | `\u` and the lower-case hex of the filler for the decoded scalar's UTF-8 length |
| surrogate pair | `\ud83d\ude00` | a pair for U+1F600 (U+1F601 for an original U+1F600) |

A short escape has two source bytes, so it cannot hold `x`: it stays a short
escape and decodes to `/` (or to `\` for an original `/`). Another one-byte
scalar written as `\u0041` decodes to `x`.

This holds for every accepted string:

- Every decoded scalar becomes a different scalar of the same UTF-8 length, so
  a masked string has the same scalar count and byte length as the original.
- Every scalar keeps its source byte length (raw 1 to 4, escape 2, 6 or 12), so
  every later byte offset is unchanged. `serde_json` counts columns in bytes,
  which is why parser diagnostics line up.
- The lexical form is kept: raw stays raw, `\uXXXX` stays `\uXXXX`, a pair stays
  a pair. Output hex is always lower case, so the case of input hex is lost.
- Masked output has no new quote or control byte, and every backslash starts a
  complete escape, so a masked string ends where the original ended.
- No normalisation or segmentation is applied. A combining mark is an ordinary
  scalar. DEL, C1 controls, U+2028, U+2029, U+FEFF and noncharacters are valid
  content and are masked like any other scalar.

**Byte length is preserved; display width is not.** Terminal columns, grapheme
clusters, bidirectional order and line wrapping can change. A zero-width joiner
becomes a visible letter, a half-width katakana becomes the full-width `一`, a
ZWJ emoji sequence becomes several characters, and right-to-left letters become
left-to-right ones. A bug that depends on normalisation, width, bidi or
segmentation will not reproduce from a masked sample.

## What the default mode still reveals

Masking is not encryption and not anonymization. There is no key, the mapping
is fixed and public, and the same input always gives the same output.

**Alternate fillers name their originals.** Every scalar must change, so a
scalar that already is the filler maps to an alternate that no other original
produces in that lexical form. Seeing the alternate tells the reader the decoded
original and its form (but not the hex case of a `\u` escape).

| the output holds | the original decoded to, in that form |
|---|---|
| `y` | `x` |
| `ö` | `ä` |
| `二` | `一` |
| U+1F601 (😁) | U+1F600 (😀) |
| the short escape `\\` | the short escape `\/` |
| `\u0079`, `\u00f6`, `\u4e8c`, `\ud83d\ude01` | `\u0078`, `\u00e4`, `\u4e00`, `\ud83d\ude00` in either hex case |

```jsonhush-example
in ["x"]
out ["y"]
in ["a"]
out ["x"]
in ["ä"]
out ["ö"]
in ["é"]
out ["ä"]
in ["一"]
out ["二"]
in ["中"]
out ["一"]
in ["😀"]
out ["😁"]
in ["🎉"]
out ["😀"]
in ["\/"]
out ["\\"]
in ["\\"]
out ["\/"]
in ["\n"]
out ["\/"]
in ["\u0078"]
out ["\u0079"]
in ["\u0041"]
out ["\u0078"]
in ["\u00e4"]
out ["\u00f6"]
in ["\u4e00"]
out ["\u4e8c"]
in ["\ud83d\ude00"]
out ["\ud83d\ude01"]
in ["\ud83c\udf89"]
out ["\ud83d\ude00"]
```

**Equal spellings stay equal; equal output does not prove equal text.** A
*spelling* is the bytes between the quotes (`a` and `\u0061` are two spellings).
Two spellings mask to the same bytes exactly when they have the same number of
scalars and, at every position, the same lexical form, UTF-8 length and
alternate status. In practice a repeated spelling stays visibly repeated,
`secret` and `Secret` both give `xxxxxx`, and `a` gives `x` while `x` gives `y`.

```jsonhush-example
in ["secret","secret"]
out ["xxxxxx","xxxxxx"]
in ["secret","Secret"]
out ["xxxxxx","xxxxxx"]
in ["ab","cd"]
out ["xx","xx"]
in ["a","x"]
out ["x","y"]
in ["xecret","secret"]
out ["yxxxxx","xxxxxx"]
in ["xxxx"]
out ["yyyy"]
in ["ab","xb"]
out ["xx","yx"]
in ["ab","\u0061b"]
out ["xx","\u0078x"]
in ["é","ب"]
out ["ä","ä"]
in ["é","ä"]
out ["ä","ö"]
```

**Decoded equality changes in both directions.** Applications compare decoded
strings. Different decoded strings can become equal (`a` and `b` both give
`x`), and equal decoded strings can become different: a raw `/` becomes `x`, but
the short escape `\/` becomes `\\`, which decodes to a backslash. Two spellings
of one string stay equal unless some scalar is a short escape in one spelling
and not in the other.

```jsonhush-example
in ["a","\u0062"]
out ["x","\u0078"]
in ["/","\/"]
out ["x","\\"]
in ["\n","\u000a"]
out ["\/","\u0078"]
in ["/","\u002f"]
out ["x","\u0078"]
```

**Object keys can merge or separate.** A parser keeps one member per decoded key
and a later member replaces an earlier one.

- `{"a":1,"\u0062":2}` has two members. Both keys decode to `x` in the mask, so a
  parser keeps one, with the later value.
- `{"/":1,"\/":2}` has one member. In the mask the keys decode to `x` and `\`, so
  a parser keeps two.
- Keys that decode alike stay merged, unless one spelling uses a short escape
  for a scalar the other does not: `é` and `\u00e9` become `ä` and `\u00e4`,
  still one member.

Digits are masked too, which is why the values swap between `1` and `2`.

```jsonhush-example
in {"a":1,"\u0062":2}
out {"x":2,"\u0078":1}
in {"/":1,"\/":2}
out {"x":2,"\\":1}
in {"ab":1,"cd":2}
out {"xx":2,"xx":1}
in {"é":1,"ب":2}
out {"ä":2,"ä":1}
in {"é":1,"\u00e9":2}
out {"ä":2,"\u00e4":1}
in {"ab":1,"xb":2}
out {"xx":2,"yx":1}
in {"é":1,"ä":2}
out {"ä":2,"ö":1}
in {"\/":1,"\n":2}
out {"\\":2,"\/":1}
```

`jsonhush` does not compare the members of two valid documents. A sample that
depends on duplicate keys, or on which duplicate wins, can mask to a document
with a different member count and still be accepted. `--pseudonyms` keeps the
member count.

**What stays visible.** The lexical form of every scalar; its UTF-8 length,
which hints at the code point range but not the script (two bytes mix Latin,
Greek, Cyrillic, Hebrew and Arabic; three bytes mix CJK, kana, Hangul, Indic
scripts, symbols and some Latin; four bytes include emoji and rare ideographs);
string lengths; structure and field order; number lengths and shapes; equal
spellings; and every position holding an alternate filler.

## Refused input

Input is refused (exit 3) and nothing is written to stdout if it contains any
of the following anywhere, including after an earlier syntax error:

- malformed or truncated UTF-8 in a string: stray continuation bytes, overlong
  forms, encoded surrogates, values above U+10FFFF, bytes `C0`, `C1`, `F5` to
  `FF`, or a sequence cut off by a quote or the end of input;
- a raw control byte (below `0x20`) in a string;
- an escape other than `\" \\ \/ \b \f \n \r \t \uXXXX`;
- an unpaired or misordered surrogate escape;
- a non-ASCII byte outside a string, an unterminated string, an invalid number,
  a bare word other than `true`, `false` and `null`, or nothing that masking
  would change.

Supported malformed JSON stays structural: trailing or missing commas, missing
colons and unclosed arrays or objects.

These refusals do not depend on how `serde_json` classifies the defect. It
reports `Eof` when the input ends before it can judge a string and `Syntax` when
it reaches a wrong byte first. Every line below exits 3, whichever category it
has:

```jsonhush-diagnostic
in ["abc
Eof EOF while parsing a string
in ["a\
Eof EOF while parsing a string
in ["\u
Eof EOF while parsing a string
in ["\u12
Eof EOF while parsing a string
in ["\u12g
Eof EOF while parsing a string
in ["\ud800
Eof EOF while parsing a string
in ["\ud800\
Eof EOF while parsing a string
in ["\ud83d\ude0
Eof EOF while parsing a string
in ["\x
Syntax invalid escape
in ["\u12"]
Syntax invalid escape
in ["\u12g4"]
Syntax invalid escape
in ["\ud800"]
Syntax unexpected end of hex escape
in ["\ud800\u0041"]
Syntax lone leading surrogate in hex escape
in ["\udc00"]
Syntax lone leading surrogate in hex escape
```

A raw control byte or invalid UTF-8 inside a closed string is `Syntax`, and input
that ends inside a UTF-8 sequence is `Eof`. Those need bytes that cannot sit in
a text file, so the tests check them in code.

## Verification

`jsonhush` parses the original and the masked bytes with `serde_json` (as a `Value`,
default recursion limit) and compares the outcomes in memory. Both must be
valid, or both must fail in the same way. Anything else exits 3. Two valid
documents are not compared with each other. The scanner covers every input byte,
so agreement on a first error does not leave later content unmasked.

Two failures count as the same only if both are `Syntax` (`["a",]` fails with
`trailing comma`) or both are `Eof` (`["a"` fails with `EOF while parsing a
list`), and the message, line and column are equal as well. The `Io` and `Data`
categories are never accepted.

```jsonhush-example
in ["a",]
out ["x",]
in ["a"
out ["x"
in {"a" 1}
out {"x" 2}
in ["a" "b"]
out ["x" "x"]
```

**Number range.** `serde_json` refuses a number outside the range of an `f64`
(`number out of range`). Masking rewrites digits, so the range can change in
either direction (`1e999` becomes `2e000`, a valid 2; `1e0000`, a valid 1,
becomes `2e1111`, out of range), and then the pair no longer behaves alike and
`jsonhush` exits 3. The failure category can change too: in `["a",1e999` the
original fails with `Syntax` at the number, while the mask fails with `Eof`.

```jsonhush-example
in [1e999]
exit 3
in [1e0000]
exit 3
in ["a",1e999
exit 3
in ["a",1e0000
exit 3
in [0e0]
out [0e1]
```

**Nesting.** `serde_json` fails at 128 levels of nesting with `recursion limit
exceeded`, and the diagnostic points at the opener that reaches the limit, so
line and column move with any prefix. Masking keeps every offset, but that does
not make two diagnostics equal: in `[1e0000,` followed by 127 more `[` the
original reaches the recursion limit while the mask `[2e1111,` fails earlier
with `number out of range`, so `jsonhush` exits 3. `serde_json` stops at the opener
and never reads what follows, but `jsonhush` does: an invalid suffix is refused, as
is a sample with nothing to mask.

Only `serde_json` is checked. Other parsers may disagree.

## Pseudonym mode

`--pseudonyms` keeps string equality instead of masking one scalar at a time.
Every distinct string gets one pseudonym, the same for every occurrence, keys
and values alike.

**Equality** is equality of decoded scalar sequences, with no normalisation or
case folding. `é` and `e` followed by U+0301 are different strings, as are `a`
and `A`. A raw character, a short escape, `\uXXXX` in either case and a
surrogate pair are only spellings: `a` and `\u0061` are one string. Every string
occurrence counts, including duplicate keys, strings after a syntax error and
strings in unclosed containers. A malformed string anywhere refuses the whole
input, as in the default mode.

**Guarantees** for an accepted input:

- Equal decoded strings get the same pseudonym and different strings get
  different ones, in both directions, over every pair of occurrences. A valid
  document keeps its object member count.
- A pseudonym has the same number of scalars as the original. At every position
  its scalar differs from the original and has the same UTF-8 length. The empty
  string stays empty and is the only empty string.
- Every scalar keeps its source form and byte width, so offsets, newlines, tabs,
  CRLF and parser diagnostics are as in the default mode, and numbers are masked
  by the same rules.
- Each run selects its pseudonyms afresh. It draws a 64-bit seed from the
  standard library (seeded by the operating system), uses it for that run and
  stores nothing. The equality and distinctness above hold within one run. They
  say nothing across runs: a fresh seed cannot guarantee that a string gets a
  different pseudonym than in an earlier run, so outputs can repeat, and for
  small alphabets they must. The input `["\n"]` has seven possible replacements
  (the other short escapes), so eight successful runs include a repeated one.
  The seed is not key material and the generator is not cryptographic. Input
  without a nonempty string has no pseudonyms and is masked as in the default
  mode.
- Before any output, `jsonhush` decodes every string of the input and the result
  again and checks the points above. A failed check exits 3 and writes nothing.

**Alphabets.** A position takes only a scalar that every spelling seen for it can
hold, so one pseudonym fits all spellings of a string. Candidates never include
the original scalar:

| original scalar | candidates |
|---|---|
| 1 byte, written raw | printable ASCII except `"` and `\` (93) |
| 1 byte, only as `\uXXXX` | printable ASCII (95) |
| written as a short escape in any spelling | the eight short escapes `\b \t \n \f \r \" \\ /` |
| 2 bytes | 608 Latin, Greek, Cyrillic, Hebrew and Arabic letters |
| 3 bytes | 32,164 CJK ideographs and Hangul syllables |
| 4 bytes | 42,720 CJK extension B ideographs |

A decoded `/` that appears raw and as `\/` can only be replaced by `/`, which is
the original, so that input is impossible. A scalar that only appears as a short
escape has seven candidates, and a pseudonym there can decode to a control
character, a quote or a backslash.

**Refusals.** Pseudonym mode exits 3 with an empty stdout and one fixed message
that never contains input text when:

- no assignment exists: a position has no candidate, or more distinct strings
  need pseudonyms than the alphabet holds (94 distinct raw one-byte strings, for
  instance, but 93 candidates). The assignment is a matching found with
  augmenting paths, not a greedy pass, so a tight but possible case such as 93
  one-byte keys that each need another key's pseudonym succeeds;
- the search budget runs out. The budget is 100,000,000 units of candidate work
  (one per candidate plus one per scalar in it) and a displacement chain of at
  most 512 strings. The refusal says the work limit was exceeded, not that the
  input is impossible, because a solution may exist. The chain is kept on an
  explicit stack of at most 512 frames, so deep searches do not use call stack;
- a memory limit is reached: more than 262,144 distinct strings, a single string
  body longer than 4,194,304 bytes, or more than 4,194,304 scalars in the
  distinct strings. Each limit has its own message. The default mode has none of
  these limits.

The input limit of 8 MiB applies as before. The refusal examples for strings
that decode alike but must differ are in the README.

**What pseudonyms still reveal.** They are masking, not anonymization.

- *Repetition and counts.* Equal strings stay visibly equal, so the frequency of
  every value and which keys share a value are visible. Outside knowledge about
  the data can link pseudonyms back to text.
- *Shape.* The scalar count, byte length, UTF-8 width and lexical form of every
  scalar, and the position of every number, literal and punctuation mark are
  unchanged. A position written as a short escape holds one of eight escapes.
- *Negative information.* No scalar survives at its position. Do not publish
  several runs of one sample: with enough runs, the scalar that never occurs at a
  position can identify the original when it lies inside the candidate alphabet.
  When the distinct originals are exactly the candidate alphabet (for example
  the eight short escapes), one run reproduces the whole set of originals, though
  not which maps to which.
- *Alphabet.* Pseudonyms come from fixed public sets. Two pseudonyms can be equal
  under case folding or normalisation (`a` and `A` are both candidates).
- *Refusals.* Acceptance tells the reader that the input fits the limits.
- *Cross-run linkage.* Fresh seeds make runs vary, not unlinkable. A string may
  get the same pseudonym again, and even when it does not, structure, string
  lengths and equal-string patterns are visible in every run, so runs of one
  sample can be matched by shape.

Everything in "What the default mode still reveals" other than the fixed mapping
and the alternate fillers applies here too.
