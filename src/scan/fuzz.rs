//! Generated invariants, differential checks against serde_json, UTF-8 sweeps
//! and arbitrary-byte fuzzing. Everything is deterministic from a seed and uses
//! only synthetic data.
//!
//! The default tests are small enough for `bash check.sh`. The long runs are
//! `#[ignore]`d. `JSONHUSH_FUZZ_SECS` (1 to 86400, default 10) and `JSONHUSH_FUZZ_SEED`
//! (default 1) size the campaign; a set but malformed or zero value fails the
//! run instead of falling back to a default:
//!
//!     JSONHUSH_FUZZ_SECS=60 JSONHUSH_FUZZ_SEED=1 \
//!         cargo test --release -- --ignored --nocapture fuzz_campaign
//!     cargo test --release -- --ignored --nocapture utf8_sweep_full
//!     cargo test --release -- --ignored --nocapture throughput_report

use super::*;
use crate::oracle;
use serde_json::Value;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// splitmix64: tiny, fast, and good enough for test generation.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}

/// One decoded scalar and the source bytes that spell it.
#[derive(Clone)]
struct Seg {
    c: char,
    src: Vec<u8>,
}

/// Scalar pools: ASCII, controls, quote and backslash, Latin, Arabic, Hebrew,
/// CJK, kana, Hangul, combining marks, emoji, supplementary ideographs and the
/// awkward scalars (DEL, C1, U+2028, BOM, noncharacters, extremes, fillers).
fn gen_char(rng: &mut Rng) -> char {
    const RANGES: [(u32, u32); 14] = [
        (0x20, 0x7e),
        (0x00, 0x1f),
        (0xa0, 0xff),
        (0x100, 0x24f),
        (0x600, 0x6ff),
        (0x5d0, 0x5ea),
        (0x4e00, 0x9fff),
        (0x3040, 0x30ff),
        (0xac00, 0xd7a3),
        (0x300, 0x36f),
        (0x1f300, 0x1faff),
        (0x20000, 0x2a6df),
        (0x800, 0x8ff),
        (0x1d400, 0x1d7ff),
    ];
    const SPECIAL: [u32; 26] = [
        0x22, 0x5c, 0x2f, 0x7f, 0x80, 0x85, 0x9f, 0x7ff, 0x800, 0x200d, 0x2028, 0x2029, 0xfeff,
        0xfffe, 0xffff, 0xfdd0, 0x10000, 0x10ffff, 0x78, 0x79, 0xe4, 0xf6, 0x4e00, 0x4e8c, 0x1f600,
        0x1f601,
    ];
    let code = if rng.below(6) == 0 {
        *rng.pick(&SPECIAL)
    } else {
        let (lo, hi) = *rng.pick(&RANGES);
        lo + rng.next() as u32 % (hi - lo + 1)
    };
    char::from_u32(code).unwrap_or('a')
}

/// Spell `c` in a random valid JSON form: raw, short escape, `\uXXXX` (either
/// hex case) or a surrogate pair.
fn spell(rng: &mut Rng, c: char) -> Vec<u8> {
    let short = match c {
        '"' => Some(b'"'),
        '\\' => Some(b'\\'),
        '/' => Some(b'/'),
        '\u{8}' => Some(b'b'),
        '\u{c}' => Some(b'f'),
        '\n' => Some(b'n'),
        '\r' => Some(b'r'),
        '\t' => Some(b't'),
        _ => None,
    };
    let raw_allowed = c >= ' ' && c != '"' && c != '\\';
    loop {
        match rng.below(4) {
            0 if raw_allowed => return c.to_string().into_bytes(),
            1 => {
                if let Some(b) = short {
                    return vec![b'\\', b];
                }
            }
            _ => {
                let upper = rng.below(2) == 0;
                return c
                    .encode_utf16(&mut [0; 2])
                    .iter()
                    .flat_map(|u| {
                        if upper {
                            format!("\\u{u:04X}").into_bytes()
                        } else {
                            format!("\\u{u:04x}").into_bytes()
                        }
                    })
                    .collect();
            }
        }
    }
}

/// The scalars a masked string is built from. A string made only of these is
/// the hardest case: every original already looks like a filler.
const FILLERS: [char; 10] = [
    'x',
    'y',
    '/',
    '\\',
    '\u{e4}',
    '\u{f6}',
    '\u{4e00}',
    '\u{4e8c}',
    '\u{1f600}',
    '\u{1f601}',
];

fn gen_string(rng: &mut Rng) -> Vec<Seg> {
    let only_fillers = rng.below(5) == 0;
    (0..=rng.below(11))
        .map(|_| {
            let c = if only_fillers {
                *rng.pick(&FILLERS)
            } else {
                gen_char(rng)
            };
            Seg {
                c,
                src: spell(rng, c),
            }
        })
        .collect()
}

/// Decoded value the policy gives a generated scalar, from its spelling.
fn expected_filler(seg: &Seg) -> char {
    expected_decoded(seg.c, seg.src.len() == 2 && seg.src[0] == b'\\')
}

#[test]
fn generated_strings_keep_length_form_and_scalars() {
    let mut rng = Rng(7);
    for case in 0..6_000 {
        // Build `[ "s1" , "s2" ... ]` with random whitespace, remembering where
        // every scalar's source bytes sit. Masking keeps every offset.
        let strings: Vec<Vec<Seg>> = (0..=rng.below(3)).map(|_| gen_string(&mut rng)).collect();
        let mut input = b"[".to_vec();
        let mut layout: Vec<(usize, &Seg)> = Vec::new();
        for (n, string) in strings.iter().enumerate() {
            if n > 0 {
                input.extend_from_slice(b",");
            }
            input.extend_from_slice(rng.pick::<&[u8]>(&[&b""[..], b" ", b"\r\n", b"\t", b"\n  "]));
            input.push(b'"');
            for seg in string {
                layout.push((input.len(), seg));
                input.extend_from_slice(&seg.src);
            }
            input.push(b'"');
        }
        input.extend_from_slice(b"]");

        let out = mask(&input).unwrap_or_else(|r| panic!("case {case}: {r}: {input:?}"));
        assert_eq!(out.len(), input.len(), "case {case}");

        // The generator's own encoding is right: the original decodes to the
        // intended strings.
        let decoded: Vec<String> = strings
            .iter()
            .map(|s| s.iter().map(|seg| seg.c).collect())
            .collect();
        assert_eq!(
            serde_json::from_slice::<Vec<String>>(&input).unwrap(),
            decoded,
            "case {case}"
        );
        // The masked buffer decodes to the policy applied scalar by scalar.
        let expected: Vec<String> = strings
            .iter()
            .map(|s| s.iter().map(expected_filler).collect())
            .collect();
        assert_eq!(
            serde_json::from_slice::<Vec<String>>(&out).unwrap(),
            expected,
            "case {case}"
        );
        // Segment by segment: same source width, same lexical form, one
        // scalar of the same UTF-8 length that differs from the original.
        for &(at, seg) in &layout {
            let piece = &out[at..at + seg.src.len()];
            assert_eq!(piece[0] == b'\\', seg.src[0] == b'\\', "case {case}");
            let one: String = serde_json::from_slice(&[b"\"", piece, b"\""].concat()).unwrap();
            let mut chars = one.chars();
            let (got, rest) = (chars.next().unwrap(), chars.next());
            assert_eq!(rest, None, "case {case}");
            assert_eq!(got.len_utf8(), seg.c.len_utf8(), "case {case}");
            assert_ne!(got, seg.c, "case {case}");
            assert_eq!(got, expected_filler(seg), "case {case}");
        }
        assert_eq!(oracle::verify(&input, &out), Ok(()), "case {case}");
    }
}

const WHITESPACE: [&[u8]; 6] = [b"", b"", b" ", b"\t", b"\r\n", b"\n"];

/// A document token. A string keeps the scalars and spellings it was built
/// from, so the checks below know the truth without asking the scanner.
#[derive(Clone)]
enum Tok {
    Plain(Vec<u8>),
    Num(Vec<u8>),
    Str(Vec<Seg>),
}

fn plain(bytes: &[u8]) -> Tok {
    Tok::Plain(bytes.to_vec())
}

/// A string spelled raw, one scalar per character.
fn raw_str(text: &str) -> Tok {
    Tok::Str(
        text.chars()
            .map(|c| Seg {
                c,
                src: c.to_string().into_bytes(),
            })
            .collect(),
    )
}

/// The same decoded scalars, spelled afresh.
fn respell(rng: &mut Rng, key: &[Seg]) -> Vec<Seg> {
    key.iter()
        .map(|s| Seg {
            c: s.c,
            src: spell(rng, s.c),
        })
        .collect()
}

fn gen_value(rng: &mut Rng, depth: usize, numbers: bool, toks: &mut Vec<Tok>) {
    let kinds = if depth >= 4 { 4 } else { 6 };
    match rng.below(kinds) {
        0 | 1 => toks.push(Tok::Str(gen_string(rng))),
        2 => toks.push(plain(rng.pick::<&[u8]>(&[&b"true"[..], b"false", b"null"]))),
        3 if numbers => toks.push(Tok::Num(
            rng.pick(&[
                &b"0"[..],
                b"-0",
                b"-12",
                b"3.50",
                b"1e+9",
                b"-0.0E-1",
                b"10",
                b"0e0",
                b"105",
            ])
            .to_vec(),
        )),
        3 => toks.push(Tok::Str(gen_string(rng))),
        4 => {
            toks.push(plain(b"["));
            for n in 0..rng.below(4) {
                if n > 0 {
                    toks.push(plain(b","));
                }
                gen_value(rng, depth + 1, numbers, toks);
            }
            toks.push(plain(b"]"));
        }
        _ => {
            toks.push(plain(b"{"));
            let mut keys: Vec<Vec<Seg>> = Vec::new();
            for n in 0..rng.below(5) {
                if n > 0 {
                    toks.push(plain(b","));
                }
                // One key in three repeats an earlier key, spelled afresh: the
                // same decoded key then carries several values, and every
                // value but the last is overwritten when the object is parsed.
                let key = if !keys.is_empty() && rng.below(3) == 0 {
                    let earlier = rng.pick(&keys).clone();
                    respell(rng, &earlier)
                } else {
                    let fresh = gen_string(rng);
                    keys.push(fresh.clone());
                    fresh
                };
                toks.push(Tok::Str(key));
                toks.push(plain(b":"));
                gen_value(rng, depth + 1, numbers, toks);
            }
            toks.push(plain(b"}"));
        }
    }
}

/// Remove, duplicate, swap, insert or truncate whole tokens, so strings stay
/// well formed while the structure around them breaks: missing or doubled
/// separators, unbalanced and misordered brackets, cut-off documents.
fn damage(rng: &mut Rng, toks: &mut Vec<Tok>) {
    for _ in 0..rng.below(4) {
        if toks.is_empty() {
            return;
        }
        let i = rng.below(toks.len());
        match rng.below(5) {
            0 => {
                toks.remove(i);
            }
            1 => toks.insert(i, toks[i].clone()),
            2 if i + 1 < toks.len() => toks.swap(i, i + 1),
            3 => toks.insert(
                i,
                plain(rng.pick::<&[u8]>(&[&b","[..], b":", b"]", b"}", b"[", b"{"])),
            ),
            _ => toks.truncate(i),
        }
    }
}

/// A document and where its pieces sit. Masking keeps every offset, so these
/// positions are valid in the masked output too.
struct Built {
    bytes: Vec<u8>,
    /// Offset of the opening quote, and the scalars of each string, in order.
    strings: Vec<(usize, Vec<Seg>)>,
    /// Ranges that must come out byte for byte: punctuation, literals, spaces.
    plain: Vec<std::ops::Range<usize>>,
    numbers: Vec<std::ops::Range<usize>>,
}

/// Join tokens with random JSON whitespace. Two adjacent words or numbers get
/// at least one space: glued together they would be one unsupported bare word,
/// which is a refusal the scanner is right to make but not what these
/// documents are for.
fn build(rng: &mut Rng, toks: &[Tok]) -> Built {
    let mut doc = Built {
        bytes: Vec::new(),
        strings: Vec::new(),
        plain: Vec::new(),
        numbers: Vec::new(),
    };
    fn put_plain(doc: &mut Built, bytes: &[u8]) {
        let start = doc.bytes.len();
        doc.bytes.extend_from_slice(bytes);
        doc.plain.push(start..doc.bytes.len());
    }
    for tok in toks {
        let glued = doc.bytes.last().is_some_and(u8::is_ascii_alphanumeric);
        let gap = if glued {
            b" ".as_slice()
        } else {
            rng.pick(&WHITESPACE)
        };
        put_plain(&mut doc, gap);
        match tok {
            Tok::Plain(bytes) => put_plain(&mut doc, bytes),
            Tok::Num(bytes) => {
                let start = doc.bytes.len();
                doc.bytes.extend_from_slice(bytes);
                doc.numbers.push(start..doc.bytes.len());
            }
            Tok::Str(segs) => {
                let start = doc.bytes.len();
                doc.bytes.push(b'"');
                for seg in segs {
                    doc.bytes.extend_from_slice(&seg.src);
                }
                doc.bytes.push(b'"');
                doc.strings.push((start, segs.clone()));
            }
        }
    }
    let gap = *rng.pick(&WHITESPACE);
    put_plain(&mut doc, gap);
    doc
}

/// A damaged document with numbers, duplicate keys and escaped and raw text.
/// `wrapped` puts at least one string inside an array first.
fn random_document(rng: &mut Rng, wrapped: bool) -> Built {
    let mut toks = Vec::new();
    if wrapped {
        toks.extend([plain(b"["), Tok::Str(gen_string(rng)), plain(b",")]);
        gen_value(rng, 1, true, &mut toks);
        toks.push(plain(b"]"));
    } else {
        gen_value(rng, 0, true, &mut toks);
    }
    damage(rng, &mut toks);
    build(rng, &toks)
}

// Independent checkers. Neither uses `scan`: one works from the generator's
// source segments, the other decodes the input and the output itself.

fn flip_digit(d: u8) -> u8 {
    if d == b'0' {
        b'1'
    } else {
        b'0'
    }
}

/// The documented number rule, written separately from the scanner: sign,
/// point and exponent marks stay; a lone integer zero stays; otherwise the
/// first integer digit becomes 1 (2 for 1) and every other digit flips 0/1.
fn expected_number(token: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(token.len());
    let mut at = 0;
    if token.first() == Some(&b'-') {
        out.push(b'-');
        at = 1;
    }
    let int_end = token[at..]
        .iter()
        .position(|b| !b.is_ascii_digit())
        .map_or(token.len(), |p| at + p);
    match &token[at..int_end] {
        [b'0'] => out.push(b'0'),
        [first, rest @ ..] => {
            out.push(if *first == b'1' { b'2' } else { b'1' });
            out.extend(rest.iter().map(|&d| flip_digit(d)));
        }
        [] => {}
    }
    out.extend(token[int_end..].iter().map(
        |&b| {
            if b.is_ascii_digit() {
                flip_digit(b)
            } else {
                b
            }
        },
    ));
    out
}

/// Decoded value of a masked scalar. A two-byte short escape cannot hold `x`,
/// so it decodes to `/` (`\` for an original `/`); every other form decodes to
/// the filler of its UTF-8 length class.
fn expected_decoded(c: char, short_escape: bool) -> char {
    if short_escape {
        return if c == '/' { '\\' } else { '/' };
    }
    match (c.len_utf8(), c) {
        (1, 'x') => 'y',
        (1, _) => 'x',
        (2, '\u{e4}') => '\u{f6}',
        (2, _) => '\u{e4}',
        (3, '\u{4e00}') => '\u{4e8c}',
        (3, _) => '\u{4e00}',
        (_, '\u{1f600}') => '\u{1f601}',
        _ => '\u{1f600}',
    }
}

/// One decoded scalar, how many source bytes spell it, and whether it is an
/// escape.
struct Piece {
    c: char,
    len: usize,
    escaped: bool,
}

/// Decode string content with the standard library only.
fn decode_content(content: &[u8]) -> Result<Vec<Piece>, String> {
    let hex4 = |at: usize| -> Option<u16> {
        let digits = content.get(at..at + 4)?;
        if !digits.iter().all(u8::is_ascii_hexdigit) {
            return None;
        }
        u16::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()
    };
    let mut pieces = Vec::new();
    let mut i = 0;
    while i < content.len() {
        if content[i] != b'\\' {
            let end = content[i..]
                .iter()
                .position(|&b| b == b'\\')
                .map_or(content.len(), |p| i + p);
            let text = std::str::from_utf8(&content[i..end]).map_err(|e| e.to_string())?;
            pieces.extend(text.chars().map(|c| Piece {
                c,
                len: c.len_utf8(),
                escaped: false,
            }));
            i = end;
            continue;
        }
        let short = |c: char| Some((c, 2));
        let (c, len) = match content.get(i + 1) {
            Some(b'"') => short('"'),
            Some(b'\\') => short('\\'),
            Some(b'/') => short('/'),
            Some(b'b') => short('\u{8}'),
            Some(b'f') => short('\u{c}'),
            Some(b'n') => short('\n'),
            Some(b'r') => short('\r'),
            Some(b't') => short('\t'),
            Some(b'u') => {
                let high = hex4(i + 2).ok_or("bad \\u escape")?;
                if (0xd800..0xdc00).contains(&high) {
                    let low = (content.get(i + 6..i + 8) == Some(&b"\\u"[..]))
                        .then(|| hex4(i + 8))
                        .flatten()
                        .ok_or("bad surrogate pair")?;
                    char::decode_utf16([high, low])
                        .next()
                        .and_then(Result::ok)
                        .map(|c| (c, 12))
                } else {
                    char::decode_utf16([high])
                        .next()
                        .and_then(Result::ok)
                        .map(|c| (c, 6))
                }
            }
            _ => None,
        }
        .ok_or("bad escape")?;
        pieces.push(Piece {
            c,
            len,
            escaped: true,
        });
        i += len;
    }
    Ok(pieces)
}

/// Content ranges of every string in `buf`, found by quote and escape rules
/// alone.
fn string_spans(buf: &[u8]) -> Result<Vec<std::ops::Range<usize>>, String> {
    let mut spans = Vec::new();
    let mut i = 0;
    while i < buf.len() {
        if buf[i] != b'"' {
            i += 1;
            continue;
        }
        let mut j = i + 1;
        loop {
            match buf.get(j) {
                None => return Err("unterminated string".into()),
                Some(b'"') => break,
                Some(b'\\') => j += 2,
                Some(_) => j += 1,
            }
        }
        spans.push(i + 1..j);
        i = j + 1;
    }
    Ok(spans)
}

/// Bytes outside strings: punctuation, spaces and literals are unchanged,
/// each number follows the documented rule.
fn check_outside(input: &[u8], out: &[u8]) -> Result<(), String> {
    let mut i = 0;
    while i < input.len() {
        if input[i].is_ascii_digit() || input[i] == b'-' {
            let end = input[i..]
                .iter()
                .position(|b| !matches!(b, b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-'))
                .map_or(input.len(), |p| i + p);
            if out[i..end] != expected_number(&input[i..end]) {
                return Err(format!("number at {i} not masked by the rule"));
            }
            i = end;
        } else {
            if out[i] != input[i] {
                return Err(format!("byte {i} outside strings changed"));
            }
            i += 1;
        }
    }
    Ok(())
}

/// Check any accepted input against its output without trusting the scanner:
/// string boundaries stay put, every string is decoded on both sides and each
/// scalar must differ, keep its UTF-8 length, source width and escape form,
/// and be the policy's filler; everything outside strings follows its rule.
fn reference_check(input: &[u8], out: &[u8]) -> Result<(), String> {
    if input.len() != out.len() {
        return Err(format!("length {} became {}", input.len(), out.len()));
    }
    let spans = string_spans(input)?;
    if spans != string_spans(out)? {
        return Err("string boundaries moved".into());
    }
    let mut at = 0;
    for span in &spans {
        // The outside part runs through the opening quote.
        check_outside(&input[at..span.start], &out[at..span.start])?;
        let (before, after) = (
            decode_content(&input[span.clone()])?,
            decode_content(&out[span.clone()])?,
        );
        if before.len() != after.len() {
            return Err(format!(
                "string at {} had {} scalars, now {}",
                span.start,
                before.len(),
                after.len()
            ));
        }
        for (n, (p, q)) in before.iter().zip(&after).enumerate() {
            let want = expected_decoded(p.c, p.escaped && p.len == 2);
            if q.len != p.len || q.escaped != p.escaped {
                return Err(format!(
                    "scalar {n} at {}: width or form changed",
                    span.start
                ));
            }
            if q.c == p.c || q.c.len_utf8() != p.c.len_utf8() || q.c != want {
                return Err(format!(
                    "scalar {n} at {}: not the expected filler",
                    span.start
                ));
            }
        }
        at = span.end;
    }
    check_outside(&input[at..], &out[at..])
}

/// Check a generated document's output from the generator's own segments: the
/// decoding is done by serde_json, one scalar at a time.
fn verify_built(doc: &Built, out: &[u8]) -> Result<(), String> {
    if out.len() != doc.bytes.len() {
        return Err(format!("length {} became {}", doc.bytes.len(), out.len()));
    }
    for r in &doc.plain {
        if out[r.clone()] != doc.bytes[r.clone()] {
            return Err(format!("plain bytes at {r:?} changed"));
        }
    }
    for r in &doc.numbers {
        if out[r.clone()] != expected_number(&doc.bytes[r.clone()]) {
            return Err(format!("number at {r:?} not masked by the rule"));
        }
    }
    for (n, (start, segs)) in doc.strings.iter().enumerate() {
        if out[*start] != b'"' {
            return Err(format!("string {n}: opening quote lost"));
        }
        let mut at = start + 1;
        for (k, seg) in segs.iter().enumerate() {
            let piece = &out[at..at + seg.src.len()];
            let escaped = seg.src[0] == b'\\';
            let fail = |why: &str| {
                Err(format!(
                    "string {n} scalar {k} ({:?} written {:?}) became {:?}: {why}",
                    seg.c,
                    String::from_utf8_lossy(&seg.src),
                    String::from_utf8_lossy(piece)
                ))
            };
            if (piece[0] == b'\\') != escaped {
                return fail("lexical form changed");
            }
            if escaped && (piece[1] == b'u') != (seg.src[1] == b'u') {
                return fail("escape kind changed");
            }
            let Ok(decoded) = serde_json::from_slice::<String>(&[b"\"", piece, b"\""].concat())
            else {
                return fail("not a valid string");
            };
            let mut chars = decoded.chars();
            let (Some(c), None) = (chars.next(), chars.next()) else {
                return fail("not exactly one scalar");
            };
            if c == seg.c {
                return fail("scalar unchanged");
            }
            if c.len_utf8() != seg.c.len_utf8() {
                return fail("UTF-8 width changed");
            }
            if c != expected_decoded(seg.c, escaped && seg.src.len() == 2) {
                return fail("not the expected filler");
            }
            at += seg.src.len();
        }
        if out[at] != b'"' {
            return Err(format!("string {n}: closing quote moved"));
        }
    }
    Ok(())
}

/// What a content-only leak check can see: parse the output as a document and
/// look at the strings it holds. Used here to show what that check misses.
fn value_check_detects_leak(out: &[u8]) -> bool {
    serde_json::from_slice::<Value>(out).is_ok_and(|v| !strings_are_masked(&v))
}

/// Whether anything in `input` would change: a non-empty string, or a number
/// other than `0` and `-0`. Found by deleting what never changes (empty
/// strings, literals, lone zeros) and looking for leftovers that are not
/// punctuation or spaces.
fn has_maskable(input: &[u8]) -> bool {
    let mut text = input.to_vec();
    for token in [&b"\"\""[..], b"true", b"false", b"null", b"-0", b"0"] {
        let mut kept = Vec::with_capacity(text.len());
        let mut i = 0;
        while i < text.len() {
            if text[i..].starts_with(token) {
                i += token.len();
            } else {
                kept.push(text[i]);
                i += 1;
            }
        }
        text = kept;
    }
    text.iter().any(|b| {
        !matches!(
            b,
            b' ' | b'\t' | b'\n' | b'\r' | b'{' | b'}' | b'[' | b']' | b',' | b':'
        )
    })
}

#[test]
fn structural_damage_keeps_parser_diagnostics_equivalent() {
    let mut rng = Rng(11);
    let (mut accepted, mut broken) = (0, 0);
    for case in 0..8_000 {
        // An array holding at least one string, so there is something to mask.
        let mut toks = vec![plain(b"["), Tok::Str(gen_string(&mut rng)), plain(b",")];
        let mut tail = Vec::new();
        gen_value(&mut rng, 1, false, &mut tail);
        toks.extend(tail);
        toks.push(plain(b"]"));
        damage(&mut rng, &mut toks);
        let input = build(&mut rng, &toks).bytes;
        // Strings are intact and there are no numbers, so only NoChange (no
        // string left) can refuse. Everything else must verify.
        match mask(&input) {
            Ok(out) => {
                accepted += 1;
                broken += usize::from(serde_json::from_slice::<Value>(&input).is_err());
                assert_eq!(
                    oracle::verify(&input, &out),
                    Ok(()),
                    "case {case}: {input:?}"
                );
            }
            Err(reason) => assert_eq!(reason, Reject::NoChange, "case {case}: {input:?}"),
        }
    }
    assert!(accepted > 6_000, "generator mostly rejected: {accepted}");
    assert!(broken > 1_500, "too few damaged documents: {broken}");
}

#[test]
fn every_string_occurrence_matches_its_source_segments() {
    // Duplicate and overwritten keys, strings after syntax errors, unbalanced
    // containers, mixed raw and escaped text, and originals that are already
    // filler scalars: every string is checked where it sits, so nothing a
    // parser would drop or never reach goes unexamined.
    let mut rng = Rng(21);
    let (mut checked, mut duplicate_keys, mut unparsable) = (0, 0, 0);
    for case in 0..8_000 {
        let doc = random_document(&mut rng, true);
        let out = match mask(&doc.bytes) {
            Ok(out) => out,
            // Damage can delete every string; then nothing is left to mask.
            Err(Reject::NoChange) => {
                assert!(doc.strings.is_empty(), "case {case}: strings but NoChange");
                continue;
            }
            Err(reason) => panic!("case {case}: {reason}: {:?}", doc.bytes),
        };
        verify_built(&doc, &out).unwrap_or_else(|e| panic!("case {case}: {e}"));
        reference_check(&doc.bytes, &out).unwrap_or_else(|e| panic!("case {case}: {e}"));
        checked += doc.strings.len();
        unparsable += usize::from(serde_json::from_slice::<Value>(&doc.bytes).is_err());
        let mut decoded: Vec<String> = doc
            .strings
            .iter()
            .map(|(_, segs)| segs.iter().map(|s| s.c).collect())
            .collect();
        let total = decoded.len();
        decoded.sort();
        decoded.dedup();
        duplicate_keys += usize::from(decoded.len() < total);
    }
    assert!(checked > 12_000, "too few strings checked: {checked}");
    assert!(
        duplicate_keys > 500,
        "too few repeated strings: {duplicate_keys}"
    );
    assert!(
        unparsable > 1_500,
        "too few unparsable documents: {unparsable}"
    );
}

#[test]
fn no_change_is_reported_exactly_when_nothing_is_maskable() {
    let mut rng = Rng(22);
    let (mut unchanged, mut changed) = (0, 0);
    for case in 0..8_000 {
        let doc = random_document(&mut rng, false);
        let live_number = doc
            .numbers
            .iter()
            .any(|r| expected_number(&doc.bytes[r.clone()]) != doc.bytes[r.clone()]);
        let maskable = !doc.strings.is_empty() || live_number;
        assert_eq!(has_maskable(&doc.bytes), maskable, "case {case}");
        match mask(&doc.bytes) {
            Err(Reject::NoChange) => {
                assert!(!maskable, "case {case}: refused though maskable");
                unchanged += 1;
            }
            Ok(_) => {
                assert!(maskable, "case {case}: masked though nothing to mask");
                changed += 1;
            }
            Err(other) => panic!("case {case}: {other}"),
        }
    }
    assert!(
        unchanged > 300 && changed > 3_000,
        "{unchanged} / {changed}"
    );
}

#[test]
fn no_change_table_matches_maskable_content() {
    let nothing: [&[u8]; 12] = [
        b"",
        b" \r\n",
        b"{}",
        b"[]",
        b"[\"\"]",
        b"[\"\",\"\"]",
        b"{\"\":\"\"}",
        b"[true,false,null]",
        b"[0]",
        b"[-0,0,-0]",
        b"{\"\":[],\"\":{}}",
        b"\"\" \"\"",
    ];
    for input in nothing {
        assert!(!has_maskable(input), "{input:?}");
        assert_eq!(mask(input), Err(Reject::NoChange), "{input:?}");
    }
    let something: [&[u8]; 14] = [
        b"[\"a\"]",
        b"[\"0\"]",
        b"[\"true\"]",
        b"[\"\\/\"]",
        b"{\"\":1}",
        b"[1]",
        b"[10]",
        b"[0.0]",
        b"[0e0]",
        b"[-0.5]",
        b"[-1]",
        b"[\"\",\"a\"]",
        b"[\"\\n\"]",
        b"[0,\"\"]\n[0,5]",
    ];
    for input in something {
        assert!(has_maskable(input), "{input:?}");
        assert!(mask(input).is_ok(), "{input:?}");
    }
}

#[test]
fn leaving_content_unmasked_is_detected() {
    // Test-only mutations of a correct output, each leaving something
    // sensitive as written: a whole suffix, one string, one scalar, an escape
    // rewritten as plain letters, a wrong filler, a lost byte. Both checkers
    // must reject every one. The content-only check is run alongside to show
    // what it misses.
    let mut rng = Rng(23);
    let (mut mutants, mut blind, mut by_kind) = (0, 0, [0usize; 6]);
    for case in 0..8_000 {
        let doc = random_document(&mut rng, true);
        let input = &doc.bytes;
        let Ok(out) = mask(input) else {
            assert!(doc.strings.is_empty(), "case {case}: strings but refused");
            continue;
        };
        verify_built(&doc, &out).unwrap();
        reference_check(input, &out).unwrap();
        let mut cases: Vec<(usize, Vec<u8>)> = Vec::new();
        for (start, segs) in &doc.strings {
            let width = |s: &[Seg]| s.iter().map(|seg| seg.src.len()).sum::<usize>();
            let end = start + 2 + width(segs);
            let k = rng.below(segs.len());
            let at = start + 1 + width(&segs[..k]);
            let len = segs[k].src.len();
            let mut m = out.clone();
            m[*start..].copy_from_slice(&input[*start..]);
            cases.push((0, m));
            let mut m = out.clone();
            m[*start..end].copy_from_slice(&input[*start..end]);
            cases.push((1, m));
            let mut m = out.clone();
            m[at..at + len].copy_from_slice(&input[at..at + len]);
            cases.push((2, m));
            if len == 1 {
                let mut m = out.clone();
                m[at] = b'z';
                cases.push((3, m));
            }
            if segs[k].src[0] == b'\\' {
                let mut m = out.clone();
                m[at..at + len].fill(b'x');
                cases.push((4, m));
            }
            let mut m = out.clone();
            m.remove(end - 1);
            cases.push((5, m));
        }
        for (kind, m) in cases {
            if m == out {
                continue;
            }
            mutants += 1;
            by_kind[kind] += 1;
            assert!(
                verify_built(&doc, &m).is_err(),
                "case {case} kind {kind}: segment check missed it"
            );
            assert!(
                reference_check(input, &m).is_err(),
                "case {case} kind {kind}: reference check missed it"
            );
            blind += usize::from(!value_check_detects_leak(&m));
        }
    }
    assert!(mutants > 30_000, "too few mutants: {mutants}");
    assert!(by_kind.iter().all(|&n| n > 300), "{by_kind:?}");
    assert!(
        blind > 1_000,
        "content-only check should miss many: {blind}"
    );
}

#[test]
fn a_content_only_check_cannot_see_overwritten_or_unparsable_strings() {
    // Two leaks the Value-based check passes. In the first a repeated key hides
    // the first value when the object is parsed. In the second a syntax error
    // keeps the document from parsing at all.
    let mut rng = Rng(24);
    let docs: [&[Tok]; 2] = [
        &[
            plain(b"{"),
            raw_str("k"),
            plain(b":"),
            raw_str("SECRET"),
            plain(b","),
            raw_str("k"),
            plain(b":"),
            raw_str("x"),
            plain(b"}"),
        ],
        &[
            plain(b"["),
            raw_str("a"),
            plain(b",,"),
            raw_str("SECRET"),
            plain(b"]"),
        ],
    ];
    for toks in docs {
        let doc = build(&mut rng, toks);
        let mut out = mask(&doc.bytes).unwrap();
        // Put the secret back, as written, where it sat.
        let at = doc.bytes.windows(6).position(|w| w == b"SECRET").unwrap();
        out[at..at + 6].copy_from_slice(b"SECRET");
        assert!(!value_check_detects_leak(&out), "content-only check saw it");
        assert!(verify_built(&doc, &out).is_err());
        assert!(reference_check(&doc.bytes, &out).is_err());
    }
}

const PIECES: [&[u8]; 46] = [
    b"a",
    b"~",
    b" ",
    b"{",
    b"\x7f",
    "é".as_bytes(),
    "中".as_bytes(),
    "😀".as_bytes(),
    br"\n",
    br#"\""#,
    br"\\",
    br"\/",
    br"\b",
    br"\f",
    br"\u0041",
    br"\u00e9",
    br"\uD83D",
    br"\uDE00",
    br"\ud800",
    br"\udc00",
    br"\u12",
    br"\u",
    br"\u12G4",
    br"\x",
    br"\a",
    br"\U0041",
    b"1f",
    b"00",
    b"\x01",
    b"\t",
    b"\n",
    b"\x80",
    b"\xbf",
    b"\xc3",
    b"\xc0\x80",
    b"\xe3\x81",
    b"\xf0\x9f\x98",
    b"\xff",
    b"\xed\xa0\x80",
    b"\xf4\x90\x80\x80",
    b"\xc3\xa9",
    b"\xe4\xb8\xad",
    b"\xf0\x9f\x98\x80",
    b"\xa9",
    b"\x9f\x98\x80",
    b"\xef\xbb\xbf",
];

#[test]
fn string_grammar_matches_serde_json() {
    let mut rng = Rng(13);
    let (mut yes, mut no) = (0, 0);
    for _ in 0..120_000 {
        // No piece contains a raw quote or ends in a lone backslash, so the
        // string always ends at the final quote and only its content varies.
        let mut input = b"[\"a\",\"".to_vec();
        for _ in 0..=rng.below(5) {
            input.extend_from_slice(rng.pick::<&[u8]>(&PIECES));
        }
        input.extend_from_slice(b"\"]");
        let ours = mask(&input).is_ok();
        let theirs = serde_json::from_slice::<Value>(&input).is_ok();
        assert_eq!(ours, theirs, "{input:?}");
        if ours {
            yes += 1;
            let out = mask(&input).unwrap();
            assert_eq!(out.len(), input.len());
            assert_eq!(oracle::verify(&input, &out), Ok(()), "{input:?}");
        } else {
            no += 1;
        }
    }
    assert!(
        yes > 10_000 && no > 10_000,
        "weak mix: {yes} accepted, {no} refused"
    );
}

/// What a sweep did. The counts are kept apart so that a skipped case is never
/// mistaken for a verified one: `enumerated = executed + excluded`, and
/// `failed` counts executed checks only.
#[derive(Clone, Debug, Default)]
struct Coverage {
    /// Sequences the sweep generated.
    enumerated: u64,
    /// Sequences that reached `mask()` and were checked.
    executed: u64,
    /// Sequences set aside without calling `mask()`.
    excluded: u64,
    /// Executed checks that found a violation.
    failed: u64,
    /// Of the executed checks, how many `mask()` accepted.
    accepted: u64,
    first_failure: Option<String>,
}

impl Coverage {
    fn merge(&mut self, other: Coverage) {
        self.enumerated += other.enumerated;
        self.executed += other.executed;
        self.excluded += other.excluded;
        self.failed += other.failed;
        self.accepted += other.accepted;
        if self.first_failure.is_none() {
            self.first_failure = other.first_failure;
        }
    }

    fn record(&mut self, outcome: Result<bool, String>) {
        self.executed += 1;
        match outcome {
            Ok(accepted) => self.accepted += u64::from(accepted),
            Err(message) => {
                self.failed += 1;
                self.first_failure.get_or_insert(message);
            }
        }
    }

    /// Consistent counts, some work done, nothing failed.
    fn verdict(&self) -> Result<(), String> {
        if self.enumerated != self.executed + self.excluded {
            return Err(format!("inconsistent counters: {self:?}"));
        }
        if self.failed > self.executed || self.accepted > self.executed {
            return Err(format!("impossible counters: {self:?}"));
        }
        if self.executed == 0 || self.accepted == 0 || self.accepted == self.executed {
            return Err(format!("sweep did no meaningful work: {self:?}"));
        }
        if self.failed > 0 {
            return Err(format!(
                "{} of {} executed checks failed, first: {:?}",
                self.failed, self.executed, self.first_failure
            ));
        }
        Ok(())
    }

    fn assert_clean(&self, what: &str) {
        if let Err(why) = self.verdict() {
            panic!("{what}: {why}");
        }
    }
}

/// Check one raw byte sequence placed as string content.
///
/// A sequence holding a quote or a backslash is not plain content: it ends the
/// string or starts an escape. Those are counted as excluded, never as
/// executed, and are covered by `quote_and_backslash_interactions`.
fn check_raw_bytes(seq: &[u8], cov: &mut Coverage) {
    cov.enumerated += 1;
    if seq.iter().any(|&b| b == b'"' || b == b'\\') {
        cov.excluded += 1;
        return;
    }
    cov.record(raw_bytes_outcome(seq));
}

/// Ok(true): accepted and masked as the policy says. Ok(false): refused, and
/// rightly. Err: a violation.
fn raw_bytes_outcome(seq: &[u8]) -> Result<bool, String> {
    let input = [b"[\"a\",\"", seq, b"\"]"].concat();
    let valid = std::str::from_utf8(seq).is_ok() && seq.iter().all(|&b| b >= 0x20);
    match mask(&input) {
        Ok(out) => {
            if !valid {
                return Err(format!("accepted {seq:x?}"));
            }
            if out.len() != input.len() {
                return Err(format!("length changed for {seq:x?}"));
            }
            // The frame around the content is masked as `["x","` and kept as `"]`.
            if !out.starts_with(b"[\"x\",\"") || !out.ends_with(b"\"]") {
                return Err(format!("frame changed for {seq:x?}"));
            }
            let masked = std::str::from_utf8(&out[6..out.len() - 2])
                .map_err(|_| format!("masked output is not UTF-8 for {seq:x?}"))?;
            let original = std::str::from_utf8(seq).map_err(|e| e.to_string())?;
            let expected: String = original
                .chars()
                .map(|c| expected_decoded(c, false))
                .collect();
            if masked != expected {
                return Err(format!("wrong filler for {seq:x?}"));
            }
            Ok(true)
        }
        Err(reason) if valid => Err(format!("refused valid {seq:x?}: {reason}")),
        Err(Reject::Utf8 | Reject::Control) => Ok(false),
        Err(reason) => Err(format!("refused {seq:x?} for the wrong reason: {reason}")),
    }
}

/// Sweep every sequence of `len` bytes whose first byte is in `leads`, with
/// each later byte stepping by `stride` (1 = exhaustive).
fn utf8_sweep(leads: std::ops::RangeInclusive<u8>, len: usize, stride: usize, cov: &mut Coverage) {
    let steps: Vec<u8> = (0..=255u8).step_by(stride).collect();
    let mut seq = vec![0u8; len];
    for lead in leads {
        seq[0] = lead;
        let mut idx = vec![0usize; len - 1];
        loop {
            for (slot, &i) in seq[1..].iter_mut().zip(&idx) {
                *slot = steps[i];
            }
            check_raw_bytes(&seq, cov);
            // Odometer over the trailing bytes.
            let mut pos = 0;
            while pos < idx.len() {
                idx[pos] += 1;
                if idx[pos] < steps.len() {
                    break;
                }
                idx[pos] = 0;
                pos += 1;
            }
            if pos == idx.len() {
                break;
            }
        }
    }
}

/// Every one-byte and every two-byte sequence.
fn sweep_short(cov: &mut Coverage) {
    for byte in 0..=255u8 {
        check_raw_bytes(&[byte], cov);
    }
    utf8_sweep(0..=255, 2, 1, cov);
}

/// The result of `sweep_short`, computed once for every test that starts from
/// it. The sweep is deterministic, so sharing it changes nothing.
fn short_sweep() -> Coverage {
    static SWEEP: OnceLock<Coverage> = OnceLock::new();
    SWEEP
        .get_or_init(|| {
            let mut cov = Coverage::default();
            sweep_short(&mut cov);
            cov
        })
        .clone()
}

#[test]
fn short_sweep_counters_are_exact() {
    let cov = short_sweep();
    // 256 one-byte and 65,536 two-byte sequences. Two one-byte and 1,020
    // two-byte sequences contain a quote or a backslash: 256^2 - 254^2.
    assert_eq!(cov.enumerated, 256 + 65_536);
    assert_eq!(cov.excluded, 2 + (65_536 - 254 * 254));
    assert_eq!(cov.executed, 254 + 254 * 254);
    cov.assert_clean("short sweep");
}

#[test]
fn coverage_counters_reject_inconsistent_totals() {
    let make = |enumerated, executed, excluded, failed, accepted| Coverage {
        enumerated,
        executed,
        excluded,
        failed,
        accepted,
        first_failure: None,
    };
    assert_eq!(make(10, 6, 4, 0, 3).verdict(), Ok(()));
    // Skipped cases must not be counted as run, or the other way round.
    assert!(make(10, 10, 4, 0, 3).verdict().is_err());
    assert!(make(10, 5, 4, 0, 3).verdict().is_err());
    // More failures or acceptances than executions is impossible.
    assert!(make(10, 6, 4, 7, 3).verdict().is_err());
    assert!(make(10, 6, 4, 0, 7).verdict().is_err());
    // A sweep that did nothing, or accepted or refused everything, is not
    // evidence.
    assert!(make(0, 0, 0, 0, 0).verdict().is_err());
    assert!(make(5, 0, 5, 0, 0).verdict().is_err());
    assert!(make(6, 6, 0, 0, 6).verdict().is_err());
    assert!(make(6, 6, 0, 0, 0).verdict().is_err());
    // A failure is reported, with the count.
    let mut failing = make(10, 6, 4, 0, 3);
    failing.record(Err("boom".into()));
    failing.enumerated += 1;
    let why = failing.verdict().unwrap_err();
    assert!(why.contains("1 of 7") && why.contains("boom"), "{why}");
}

#[test]
fn excluded_sequences_are_counted_as_excluded_not_executed() {
    let mut cov = Coverage::default();
    check_raw_bytes(b"\"", &mut cov);
    check_raw_bytes(b"\\", &mut cov);
    check_raw_bytes(b"a\"b", &mut cov);
    check_raw_bytes(b"\xc3\\", &mut cov);
    assert_eq!((cov.enumerated, cov.excluded, cov.executed), (4, 4, 0));
    check_raw_bytes(b"a", &mut cov);
    check_raw_bytes(b"\xff", &mut cov);
    assert_eq!((cov.enumerated, cov.excluded, cov.executed), (6, 4, 2));
    assert_eq!((cov.accepted, cov.failed), (1, 0));
}

#[test]
fn utf8_sweep_matches_std() {
    let mut cov = short_sweep();
    let mut expected = 256 + 65_536u64;
    // Every lead byte, every second byte, continuation bytes at the
    // boundaries of each range, plus a coarse sample in between.
    for (len, stride) in [(3usize, 3usize), (4, 17)] {
        let steps = 256u64.div_ceil(stride as u64);
        for lead in [
            0xe0u8, 0xe1, 0xec, 0xed, 0xee, 0xef, 0xf0, 0xf1, 0xf3, 0xf4, 0xf5, 0xc2,
        ] {
            utf8_sweep(lead..=lead, len, stride, &mut cov);
            expected += steps.pow(len as u32 - 1);
        }
    }
    // The exact boundary bytes of each three- and four-byte range.
    let edges = [0x00u8, 0x7f, 0x80, 0x8f, 0x90, 0x9f, 0xa0, 0xbf, 0xc0, 0xff];
    for lead in 0xe0..=0xf4u8 {
        for &b2 in &edges {
            for &b3 in &edges {
                check_raw_bytes(&[lead, b2, b3], &mut cov);
                expected += 1;
                for &b4 in &edges {
                    check_raw_bytes(&[lead, b2, b3, b4], &mut cov);
                    expected += 1;
                }
            }
        }
    }
    assert_eq!(cov.enumerated, expected);
    cov.assert_clean("utf8_sweep_matches_std");
}

/// Bytes for the quote and backslash sweep: the two special bytes, the
/// characters of `\u00e9`-style escapes, and fragments of two-, three- and
/// four-byte scalars, including a byte that is never valid.
const INTERACTION_ALPHABET: [u8; 17] = [
    b'"', b'\\', b'u', b'0', b'd', b'8', b'a', 0xc3, 0xa9, 0xe4, 0xb8, 0xad, 0xf0, 0x9f, 0x98,
    0x80, 0xff,
];

/// Whole documents `["a","` + body + `"]` for every body of up to `max_len`
/// bytes drawn from the alphabet, where the body may close the string early,
/// escape the closing quote, or split a scalar. Nothing is excluded: valid
/// JSON must be accepted, accepted output must be reproducible under the
/// parser and match the reference check, and `Length` must never fire.
fn quote_and_backslash_interactions(max_len: usize) -> Coverage {
    fn walk(body: &mut Vec<u8>, max_len: usize, cov: &mut Coverage) {
        let doc = [b"[\"a\",\"".as_slice(), body, b"\"]"].concat();
        cov.enumerated += 1;
        cov.record(interaction_outcome(&doc));
        if body.len() < max_len {
            for &b in &INTERACTION_ALPHABET {
                body.push(b);
                walk(body, max_len, cov);
                body.pop();
            }
        }
    }
    let mut cov = Coverage::default();
    walk(&mut Vec::new(), max_len, &mut cov);
    cov
}

fn interaction_outcome(doc: &[u8]) -> Result<bool, String> {
    let valid = serde_json::from_slice::<Value>(doc).is_ok();
    match mask(doc) {
        Ok(out) => {
            oracle::verify(doc, &out).map_err(|_| format!("oracle disagrees for {doc:?}"))?;
            reference_check(doc, &out).map_err(|e| format!("{e} for {doc:?}"))?;
            Ok(true)
        }
        Err(Reject::Length) => Err(format!("length guard fired for {doc:?}")),
        Err(reason) if valid => Err(format!("valid JSON refused ({reason}): {doc:?}")),
        Err(_) => Ok(false),
    }
}

#[test]
fn quote_and_backslash_interactions_are_exhaustive_to_four_bytes() {
    let cov = quote_and_backslash_interactions(4);
    // 1 + 17 + 17^2 + 17^3 + 17^4 documents, none excluded.
    assert_eq!(cov.enumerated, 88_741);
    assert_eq!(cov.excluded, 0);
    assert_eq!(cov.executed, cov.enumerated);
    cov.assert_clean("quote and backslash interactions");
}

#[test]
#[ignore = "about 2 s on 32 threads in release: ~856 million executed sequences"]
fn utf8_sweep_full() {
    // Domain: every 1- and 2-byte sequence, and every 3- and 4-byte sequence
    // led by 0xc2..=0xf5 (the other leads are decided by the lead byte alone).
    // 20,341,966 of the enumerated sequences hold a quote or a backslash; they
    // are excluded here, not verified here, and the quote and backslash sweep
    // below covers that interaction separately.
    const ENUMERATED: u64 = 256 + 65_536 + 52 * (65_536 + 16_777_216);
    const EXCLUDED: u64 =
        2 + (65_536 - 254 * 254) + 52 * ((65_536 - 254 * 254) + (16_777_216 - 254 * 254 * 254));
    assert_eq!((ENUMERATED, EXCLUDED), (875_888_896, 20_341_966));

    let start = Instant::now();
    let mut cov = Coverage::default();
    sweep_short(&mut cov);
    let parts: Vec<Coverage> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0xc2..=0xf5u8)
            .map(|lead| {
                scope.spawn(move || {
                    let mut part = Coverage::default();
                    utf8_sweep(lead..=lead, 3, 1, &mut part);
                    utf8_sweep(lead..=lead, 4, 1, &mut part);
                    part
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    for part in parts {
        cov.merge(part);
    }
    assert_eq!(cov.enumerated, ENUMERATED);
    assert_eq!(cov.excluded, EXCLUDED);
    assert_eq!(cov.executed, ENUMERATED - EXCLUDED);
    cov.assert_clean("utf8_sweep_full");
    println!(
        "utf8_sweep_full: enumerated={} executed={} excluded={} failed={} \
         (accepted={} refused={}) in {:?}; the excluded sequences hold a quote \
         or backslash and are not counted as verified",
        cov.enumerated,
        cov.executed,
        cov.excluded,
        cov.failed,
        cov.accepted,
        cov.executed - cov.accepted,
        start.elapsed()
    );

    let start = Instant::now();
    let cov = quote_and_backslash_interactions(5);
    cov.assert_clean("quote and backslash interactions");
    println!(
        "quote_and_backslash_interactions(max_len=5): enumerated={} executed={} \
         excluded={} failed={} (accepted={} refused={}) in {:?}",
        cov.enumerated,
        cov.executed,
        cov.excluded,
        cov.failed,
        cov.accepted,
        cov.executed - cov.accepted,
        start.elapsed()
    );
}

/// Every non-ASCII scalar or escape a masked string may decode to.
const ALLOWED: &str = "xy/\\\u{e4}\u{f6}\u{4e00}\u{4e8c}\u{1f600}\u{1f601}";

#[derive(Clone, Default)]
struct Stats {
    cases: u64,
    accepted: u64,
    valid_inputs: u64,
    refused: [u64; 9],
    number_range_mismatches: u64,
}

fn reject_slot(r: Reject) -> usize {
    match r {
        Reject::Token => 0,
        Reject::Number => 1,
        Reject::Escape => 2,
        Reject::Surrogate => 3,
        Reject::Utf8 => 4,
        Reject::Control => 5,
        Reject::Unterminated => 6,
        Reject::NoChange => 7,
        Reject::Length => 8,
    }
}

fn strings_are_masked(value: &Value) -> bool {
    match value {
        Value::String(s) => s.chars().all(|c| ALLOWED.contains(c)),
        Value::Array(items) => items.iter().all(strings_are_masked),
        Value::Object(map) => map
            .iter()
            .all(|(k, v)| k.chars().all(|c| ALLOWED.contains(c)) && strings_are_masked(v)),
        _ => true,
    }
}

/// All properties that must hold for any input whatsoever.
fn check_case(input: &[u8], stats: &mut Stats) {
    stats.cases += 1;
    let original = serde_json::from_slice::<Value>(input);
    let out = match mask(input) {
        Err(reason) => {
            stats.refused[reject_slot(reason)] += 1;
            assert_ne!(reason, Reject::Length, "{input:?}");
            // Fail closed, but never refuse valid JSON for a reason other than
            // having nothing to hide, and say "nothing to hide" only when that
            // is true.
            if original.is_ok() {
                assert_eq!(reason, Reject::NoChange, "valid JSON refused: {input:?}");
            }
            if reason == Reject::NoChange {
                assert!(!has_maskable(input), "NoChange but maskable: {input:?}");
            }
            return;
        }
        Ok(out) => out,
    };
    stats.accepted += 1;
    assert_eq!(out.len(), input.len(), "{input:?}");
    assert_ne!(out, input, "{input:?}");
    assert!(
        has_maskable(input),
        "masked but nothing maskable: {input:?}"
    );
    // Every string occurrence and every number, decoded and checked by code
    // that shares nothing with the scanner.
    reference_check(input, &out).unwrap_or_else(|why| panic!("{why}: {input:?}"));
    assert!(
        std::str::from_utf8(input).is_ok(),
        "accepted bad UTF-8: {input:?}"
    );
    assert!(
        std::str::from_utf8(&out).is_ok(),
        "emitted bad UTF-8: {input:?}"
    );
    // Newline, carriage return and tab bytes keep their offsets, both ways:
    // none moves and none is created.
    for (i, (&a, &b)) in input.iter().zip(&out).enumerate() {
        if matches!(a, b'\n' | b'\r' | b'\t') || matches!(b, b'\n' | b'\r' | b'\t') {
            assert_eq!(a, b, "offset {i}: {input:?}");
        }
    }
    // The output is itself well formed in the scanner's language.
    let again = mask(&out).unwrap_or_else(|r| panic!("remask failed ({r}): {input:?}"));
    assert_eq!(again.len(), out.len());

    if original.is_ok() {
        stats.valid_inputs += 1;
        // Valid input masks to valid or number-range-invalid output, and every
        // decoded string is built from the filler set only.
        match serde_json::from_slice::<Value>(&out) {
            Ok(masked) => assert!(strings_are_masked(&masked), "leak: {input:?}"),
            Err(e) => assert!(
                e.to_string().contains("number out of range"),
                "valid input became invalid ({e}): {input:?}"
            ),
        }
    }
    // The parser comparison may refuse only because a masked number left the
    // f64 range (or the original had one); anything else is a real mismatch.
    if oracle::verify(input, &out).is_err() {
        let range = |r: &Result<Value, serde_json::Error>| {
            r.as_ref()
                .is_err_and(|e| e.to_string().contains("number out of range"))
        };
        let masked = serde_json::from_slice::<Value>(&out);
        assert!(
            range(&original) || range(&masked),
            "oracle mismatch: {input:?}"
        );
        stats.number_range_mismatches += 1;
    }
}

const SEEDS: [&[u8]; 14] = [
    br#"{"key": "PRIVATE", "n": [1, 2.5e+3, -0, true, null]}"#,
    "[\"é\", \"中文\", \"😀\", \"مرحبا\"]".as_bytes(),
    br#"["a\"b", "\\", "\/", "\b\f\n\r\t", "\u0041\u00e9\u4e2d"]"#,
    br#"["\ud83d\ude00", "\uD83C\uDF89", "x\ud800\udc00y"]"#,
    "{\"名前\": \"値\", \"é\": [\"ü\", \"\\n\"]}".as_bytes(),
    "{\r\n\t\"k\" : \"v\",\r\n\t\"e\\u0301\" : [ \"e\u{301}\" ]\r\n}\r\n".as_bytes(),
    br#"["a",,"b" "c" 1]"#,
    "[\"a\" \"é\" ,]".as_bytes(),
    br#"{"a" 1, "b": }"#,
    br#"["unterminated"#,
    br#"[[[[[["deep"]]]]]]"#,
    "[\"\u{2028}\u{85}\u{feff}\u{7f}\", \"\u{10ffff}\"]".as_bytes(),
    br#"[1e999, "a"]"#,
    b"\"top\" \"level\"",
];

const DICTIONARY: [&[u8]; 28] = [
    br"\u",
    br"\ud83d",
    br"\ude00",
    br"\n",
    br#"\""#,
    br"\\",
    br"\u00e9",
    br"\ud800",
    b"\"",
    b",",
    b":",
    b"[",
    b"{",
    b"]",
    b"}",
    b"\r\n",
    b"\t",
    b" ",
    b"1e5",
    b"-0.5",
    b"true",
    b"null",
    "é".as_bytes(),
    "中".as_bytes(),
    "😀".as_bytes(),
    b"\xc3",
    b"\xf0\x9f",
    b"\xe2\x80",
];

const INTERESTING: [u8; 20] = [
    0x00, 0x01, 0x1f, 0x20, 0x22, 0x5c, 0x7e, 0x7f, 0x80, 0xbf, 0xc0, 0xc2, 0xdf, 0xe0, 0xed, 0xef,
    0xf0, 0xf4, 0xf5, 0xff,
];

fn mutate(rng: &mut Rng, data: &mut Vec<u8>) {
    for _ in 0..=rng.below(4) {
        let len = data.len();
        match rng.below(9) {
            0 if len > 0 => data[rng.below(len)] ^= 1 << rng.below(8),
            1 => data.insert(rng.below(len + 1), *rng.pick(&INTERESTING)),
            2 => {
                let at = rng.below(len + 1);
                data.splice(at..at, rng.pick(&DICTIONARY).iter().copied());
            }
            3 if len > 0 => {
                let at = rng.below(len);
                data.drain(at..(at + 1 + rng.below(3)).min(len));
            }
            4 if len > 0 => data.truncate(rng.below(len)),
            5 if len > 0 => {
                let at = rng.below(len);
                let end = (at + 1 + rng.below(8)).min(len);
                let chunk = data[at..end].to_vec();
                data.splice(at..at, chunk);
            }
            6 if len > 0 => data[rng.below(len)] = rng.next() as u8,
            7 if len > 0 => {
                let at = rng.below(len);
                let end = (at + 1 + rng.below(4)).min(len);
                data.splice(at..end, rng.pick(&DICTIONARY).iter().copied());
            }
            _ => data.push(*rng.pick(&INTERESTING)),
        }
    }
}

fn fuzz_input(rng: &mut Rng) -> Vec<u8> {
    match rng.below(10) {
        // Pure arbitrary bytes, with and without a JSON-ish frame.
        0 => (0..rng.below(64)).map(|_| rng.next() as u8).collect(),
        1 => {
            let mut data = b"[\"".to_vec();
            data.extend((0..rng.below(24)).map(|_| rng.next() as u8));
            data.extend_from_slice(b"\"]");
            data
        }
        // A seed document, or a generated one, then mutated.
        2..=5 => {
            let mut data = rng.pick(&SEEDS).to_vec();
            mutate(rng, &mut data);
            data
        }
        _ => {
            let mut toks = Vec::new();
            gen_value(rng, 0, true, &mut toks);
            let mut data = build(rng, &toks).bytes;
            if rng.below(3) > 0 {
                mutate(rng, &mut data);
            }
            data
        }
    }
}

fn run_fuzz(seed: u64, budget: impl Fn(&Stats) -> bool) -> Stats {
    let mut rng = Rng(seed);
    let mut stats = Stats::default();
    while budget(&stats) {
        check_case(&fuzz_input(&mut rng), &mut stats);
    }
    stats
}

// Campaign configuration. Absent variables mean the defaults; a present one
// must be well formed. Nothing is silently replaced, and a run that did no
// work is a failure.

const DEFAULT_SECS: u64 = 10;
const MAX_SECS: u64 = 86_400;
const DEFAULT_SEED: u64 = 1;
/// A campaign runs at least this many cases whatever the time limit, so its
/// coverage checks do not depend on how fast the machine is.
const MIN_CASES: u64 = 20_000;

#[derive(Debug, PartialEq, Eq)]
struct Campaign {
    secs: u64,
    seed: u64,
}

fn parse_number(name: &str, value: &str) -> Result<u64, String> {
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!(
            "{name} must be an unsigned decimal integer, got {value:?}"
        ));
    }
    value
        .parse()
        .map_err(|_| format!("{name} does not fit in 64 bits, got {value:?}"))
}

impl Campaign {
    fn from_values(secs: Option<&str>, seed: Option<&str>) -> Result<Self, String> {
        let secs = match secs {
            None => DEFAULT_SECS,
            Some(v) => parse_number("JSONHUSH_FUZZ_SECS", v)?,
        };
        if !(1..=MAX_SECS).contains(&secs) {
            return Err(format!(
                "JSONHUSH_FUZZ_SECS must be between 1 and {MAX_SECS}, got {secs}"
            ));
        }
        let seed = match seed {
            None => DEFAULT_SEED,
            Some(v) => parse_number("JSONHUSH_FUZZ_SEED", v)?,
        };
        Ok(Campaign { secs, seed })
    }

    fn from_env() -> Result<Self, String> {
        fn read(name: &str) -> Result<Option<String>, String> {
            match std::env::var(name) {
                Ok(v) => Ok(Some(v)),
                Err(std::env::VarError::NotPresent) => Ok(None),
                Err(std::env::VarError::NotUnicode(_)) => {
                    Err(format!("{name} is not valid Unicode"))
                }
            }
        }
        let (secs, seed) = (read("JSONHUSH_FUZZ_SECS")?, read("JSONHUSH_FUZZ_SEED")?);
        Campaign::from_values(secs.as_deref(), seed.as_deref())
    }
}

/// Keep going until both the minimum case count and the time limit are met.
fn keep_going(cases: u64, elapsed: Duration, limit: Duration) -> bool {
    cases < MIN_CASES || elapsed < limit
}

/// A run is evidence only if it did real work on both sides: accepted and
/// refused inputs of every kind, with consistent counters and no length
/// failure.
fn meaningful(stats: &Stats) -> Result<(), String> {
    const NAMES: [&str; 9] = [
        "token",
        "number",
        "escape",
        "surrogate",
        "utf8",
        "control",
        "unterminated",
        "nochange",
        "length",
    ];
    if stats.cases < MIN_CASES {
        return Err(format!("ran {} cases, need {MIN_CASES}", stats.cases));
    }
    let refused: u64 = stats.refused.iter().sum();
    if stats.accepted + refused != stats.cases {
        return Err(format!("counters disagree: {} + {refused}", stats.accepted));
    }
    if stats.accepted * 50 < stats.cases {
        return Err(format!(
            "only {} of {} accepted",
            stats.accepted, stats.cases
        ));
    }
    if stats.valid_inputs == 0 {
        return Err("no valid JSON inputs".into());
    }
    if stats.refused[8] != 0 {
        return Err("the length guard fired".into());
    }
    for (slot, name) in NAMES.iter().enumerate().take(8) {
        if stats.refused[slot] == 0 {
            return Err(format!("no {name} refusals"));
        }
    }
    Ok(())
}

#[test]
fn campaign_configuration_defaults_when_absent() {
    assert_eq!(
        Campaign::from_values(None, None),
        Ok(Campaign {
            secs: DEFAULT_SECS,
            seed: DEFAULT_SEED
        })
    );
    assert_eq!(
        Campaign::from_values(Some("1"), Some("0")),
        Ok(Campaign { secs: 1, seed: 0 })
    );
    assert_eq!(
        Campaign::from_values(Some("86400"), Some("18446744073709551615")),
        Ok(Campaign {
            secs: 86_400,
            seed: u64::MAX
        })
    );
}

#[test]
fn leading_zeros_are_accepted_and_the_range_applies_to_the_number() {
    // Documented in docs/development.md: digits only, any number of leading zeros.
    assert_eq!(
        Campaign::from_values(Some("007"), Some("0042")),
        Ok(Campaign { secs: 7, seed: 42 })
    );
    assert_eq!(
        Campaign::from_values(Some("0000000000000000000000000086400"), Some("000")),
        Ok(Campaign {
            secs: 86_400,
            seed: 0
        })
    );
    assert_eq!(
        Campaign::from_values(None, Some("018446744073709551615")),
        Ok(Campaign {
            secs: DEFAULT_SECS,
            seed: u64::MAX
        })
    );
    // Zeros do not hide a zero duration or an overflow.
    for bad in ["0", "000", "0086401"] {
        let why = Campaign::from_values(Some(bad), None).unwrap_err();
        assert!(why.contains("between 1"), "{bad}: {why}");
    }
    let why = Campaign::from_values(None, Some("018446744073709551616")).unwrap_err();
    assert!(why.contains("does not fit in 64 bits"), "{why}");
}

#[test]
fn zero_duration_and_malformed_campaign_configuration_is_rejected() {
    // A zero budget would run no case and pass.
    let why = Campaign::from_values(Some("0"), None).unwrap_err();
    assert!(
        why.contains("JSONHUSH_FUZZ_SECS") && why.contains("between 1"),
        "{why}"
    );
    for bad in [
        "",
        " ",
        " 5",
        "5 ",
        "abc",
        "-1",
        "+5",
        "1.5",
        "1e3",
        "0x10",
        "٣",
        "00x",
        "5s",
        "99999999999999999999",
        "86401",
    ] {
        let why = Campaign::from_values(Some(bad), None)
            .expect_err(&format!("seconds {bad:?} must be rejected"));
        assert!(why.contains("JSONHUSH_FUZZ_SECS"), "{bad:?}: {why}");
    }
    for bad in ["", "x", "-1", "+1", "1.0", " 1", "18446744073709551616"] {
        let why = Campaign::from_values(None, Some(bad))
            .expect_err(&format!("seed {bad:?} must be rejected"));
        assert!(why.contains("JSONHUSH_FUZZ_SEED"), "{bad:?}: {why}");
    }
    // One bad value is enough, whatever the other says.
    assert!(Campaign::from_values(Some("5"), Some("x")).is_err());
    assert!(Campaign::from_values(Some("x"), Some("5")).is_err());
}

#[test]
fn the_time_limit_never_cuts_a_run_below_the_minimum() {
    let (zero, hour) = (Duration::ZERO, Duration::from_secs(3_600));
    assert!(keep_going(0, hour, zero));
    assert!(keep_going(MIN_CASES - 1, hour, zero));
    assert!(!keep_going(MIN_CASES, zero, zero));
    assert!(!keep_going(MIN_CASES, hour, Duration::from_secs(1)));
    assert!(keep_going(MIN_CASES, Duration::from_secs(1), hour));
}

#[test]
fn a_run_that_did_no_work_is_not_meaningful() {
    assert!(meaningful(&Stats::default()).is_err());
    let real = run_fuzz(31, |s| s.cases < MIN_CASES);
    assert_eq!(meaningful(&real), Ok(()));
    // Every scenario edits its own copy of the one real run.
    let tamper = |edit: &dyn Fn(&mut Stats)| {
        let mut stats = real.clone();
        edit(&mut stats);
        meaningful(&stats)
    };
    // Each edit keeps the totals consistent, so only the named rule can fire.
    let why = |edit: &dyn Fn(&mut Stats)| tamper(edit).unwrap_err();
    assert!(why(&|s| s.cases = MIN_CASES - 1).contains("need"));
    assert!(why(&|s| {
        s.refused[0] += s.accepted;
        s.accepted = 0;
    })
    .contains("accepted"));
    assert!(why(&|s| s.valid_inputs = 0).contains("valid"));
    assert!(why(&|s| {
        s.accepted += s.refused[4];
        s.refused[4] = 0;
    })
    .contains("utf8"));
    assert!(why(&|s| {
        s.accepted += s.refused[7];
        s.refused[7] = 0;
    })
    .contains("nochange"));
    assert!(why(&|s| {
        s.refused[0] -= 1;
        s.refused[8] = 1;
    })
    .contains("length"));
    assert!(why(&|s| s.accepted += 1).contains("disagree"));
}

#[test]
fn campaign_coverage_holds_for_many_seeds() {
    for seed in 1..=8 {
        let stats = run_fuzz(seed, |s| s.cases < MIN_CASES);
        meaningful(&stats).unwrap_or_else(|why| panic!("seed {seed}: {why}"));
    }
}

#[test]
fn arbitrary_byte_fuzz_keeps_every_invariant() {
    let stats = run_fuzz(17, |s| s.cases < 60_000);
    meaningful(&stats).unwrap();
    assert!(
        stats.accepted > 8_000,
        "too few accepted cases: {}",
        stats.accepted
    );
    assert!(
        stats.refused[4] > 500,
        "too few UTF-8 refusals: {:?}",
        stats.refused
    );
    assert!(
        stats.valid_inputs > 4_000,
        "too few valid inputs: {}",
        stats.valid_inputs
    );
}

#[test]
#[ignore = "bounded campaign; set JSONHUSH_FUZZ_SECS (1 to 86400) and JSONHUSH_FUZZ_SEED"]
fn fuzz_campaign() {
    let config = Campaign::from_env().unwrap_or_else(|why| panic!("bad fuzz configuration: {why}"));
    let limit = Duration::from_secs(config.secs);
    let start = Instant::now();
    let stats = run_fuzz(config.seed, |s| {
        s.cases % 1024 != 0 || keep_going(s.cases, start.elapsed(), limit)
    });
    meaningful(&stats).unwrap_or_else(|why| panic!("campaign proved nothing: {why}"));
    println!(
        "fuzz_campaign seed={} secs={:.1} cases={} accepted={} valid_inputs={} \
         number_range_mismatches={} refused[token,number,escape,surrogate,utf8,control,\
         unterminated,nochange,length]={:?}",
        config.seed,
        start.elapsed().as_secs_f64(),
        stats.cases,
        stats.accepted,
        stats.valid_inputs,
        stats.number_range_mismatches,
        stats.refused
    );
}

// Throughput (not an assertion): `cargo test --release -- --ignored --nocapture`.

fn fixture(name: &str, unit: &[u8], open: &[u8], close: &[u8]) -> (String, Vec<u8>) {
    let mut data = open.to_vec();
    while data.len() + unit.len() + close.len() <= 8 * 1024 * 1024 {
        data.extend_from_slice(unit);
    }
    data.extend_from_slice(close);
    (name.to_owned(), data)
}

#[test]
#[ignore = "benchmark; run in release with --nocapture"]
fn throughput_report() {
    let fixtures = [
        fixture("ascii string", b"abcdefgh", b"\"", b"\""),
        fixture("2-byte string", "é".as_bytes(), b"\"", b"\""),
        fixture("3-byte string", "中".as_bytes(), b"\"", b"\""),
        fixture("4-byte string", "😀".as_bytes(), b"\"", b"\""),
        fixture("\\u escapes", br"\u00e9", b"\"", b"\""),
        fixture("surrogate pairs", br"\ud83d\ude00", b"\"", b"\""),
        fixture("short escapes", br"\n", b"\"", b"\""),
        fixture("array of strings", b"\"abc\",", b"[", b"1]"),
        fixture("array of 2-byte strings", "\"éé\",".as_bytes(), b"[", b"1]"),
        fixture("array of numbers", b"1.5e3,", b"[", b"1]"),
        fixture("object", b"\"k\":\"v\",", b"{", b"\"z\":1}"),
    ];
    for (name, data) in &fixtures {
        let best = |f: &dyn Fn() -> usize| {
            (0..5)
                .map(|_| {
                    let t = Instant::now();
                    std::hint::black_box(f());
                    t.elapsed()
                })
                .min()
                .unwrap()
        };
        let scan = best(&|| mask(data).map(|v| v.len()).unwrap_or(0));
        let out = mask(data).unwrap();
        let verify = best(&|| usize::from(oracle::verify(data, &out).is_ok()));
        let mb = data.len() as f64 / (1024.0 * 1024.0);
        println!(
            "{name:<24} {mb:5.2} MiB  scan {:7.2} ms ({:7.0} MiB/s)  oracle {:7.2} ms ({:6.0} MiB/s)",
            scan.as_secs_f64() * 1e3,
            mb / scan.as_secs_f64(),
            verify.as_secs_f64() * 1e3,
            mb / verify.as_secs_f64()
        );
    }
}
