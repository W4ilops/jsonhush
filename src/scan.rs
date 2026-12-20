//! Linear byte scanner that masks string and number tokens.
//!
//! The scanner never calls a JSON parser. It either accounts for every input
//! byte or rejects the whole input, so no suffix is ever copied unchanged.
//!
//! String policy: every decoded Unicode scalar is replaced by a filler scalar
//! with the same UTF-8 length, written in the same lexical form as the source
//! (raw, short escape, `\uXXXX`, or a surrogate pair) and with the same source
//! byte length. See [`filler`] and docs/masking.md.

use std::fmt;

/// Why the scanner refused an input. Messages are fixed text: they never
/// contain input bytes or offsets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reject {
    /// A byte outside JSON whitespace, punctuation, strings, numbers and literals.
    Token,
    /// A number that is not a complete JSON number.
    Number,
    /// A backslash sequence that is not a complete standard JSON escape.
    Escape,
    /// A `\u` surrogate escape that is not part of a high-then-low pair.
    Surrogate,
    /// Malformed or truncated UTF-8 inside a string.
    Utf8,
    /// A raw byte below 0x20 inside a string (JSON requires an escape).
    Control,
    /// A string with no closing quote.
    Unterminated,
    /// The masked output equals the input, so nothing would be hidden.
    NoChange,
    /// The masked length differs from the input length. Unreachable by
    /// construction; checked in release builds because every offset promise
    /// depends on it.
    Length,
}

impl fmt::Display for Reject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Reject::Token => "unsupported byte or bare word",
            Reject::Number => "unsupported or incomplete number",
            Reject::Escape => "invalid or incomplete string escape",
            Reject::Surrogate => "unpaired UTF-16 surrogate escape",
            Reject::Utf8 => "malformed or truncated UTF-8 in a string",
            Reject::Control => "raw control byte in a string",
            Reject::Unterminated => "unterminated string",
            Reject::NoChange => "nothing to mask",
            Reject::Length => "internal length check failed",
        })
    }
}

/// Mask `input`, returning a buffer of identical length.
pub fn mask(input: &[u8]) -> Result<Vec<u8>, Reject> {
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        let b = input[i];
        i = match b {
            b' ' | b'\t' | b'\n' | b'\r' | b'{' | b'}' | b'[' | b']' | b',' | b':' => {
                out.push(b);
                i + 1
            }
            b'"' => string(input, i, &mut out)?,
            b'-' | b'0'..=b'9' => number(input, i, &mut out)?,
            b't' => literal(input, i, b"true", &mut out)?,
            b'f' => literal(input, i, b"false", &mut out)?,
            b'n' => literal(input, i, b"null", &mut out)?,
            _ => return Err(Reject::Token),
        };
    }
    if out.len() != input.len() {
        return Err(Reject::Length);
    }
    if out == input {
        return Err(Reject::NoChange);
    }
    Ok(out)
}

/// Mask the string starting at the opening quote `input[start]`.
/// Returns the index after the closing quote.
fn string(input: &[u8], start: usize, out: &mut Vec<u8>) -> Result<usize, Reject> {
    out.push(b'"');
    let mut i = start + 1;
    while let Some(&b) = input.get(i) {
        match b {
            b'"' => {
                out.push(b'"');
                return Ok(i + 1);
            }
            b'\\' => i = escape(input, i, out)?,
            0x00..=0x1f => return Err(Reject::Control),
            // Printable ASCII and DEL (a legal raw JSON character).
            0x20..=0x7f => {
                out.push(filler(char::from(b)) as u8);
                i += 1;
            }
            _ => i = raw_scalar(input, i, out)?,
        }
    }
    Err(Reject::Unterminated)
}

/// The filler for a decoded scalar: one fixed scalar per UTF-8 length class,
/// or its alternate when the original already is that filler, so that every
/// scalar changes. The class is a UTF-8 length, not a display width.
fn filler(c: char) -> char {
    let (main, alternate) = match c.len_utf8() {
        1 => ('x', 'y'),
        2 => ('\u{e4}', '\u{f6}'),
        3 => ('\u{4e00}', '\u{4e8c}'),
        _ => ('\u{1f600}', '\u{1f601}'),
    };
    if c == main {
        alternate
    } else {
        main
    }
}

/// Mask one raw non-ASCII scalar at `input[i]`, which is at least 0x80.
/// The scalar is validated by the standard library on exactly the bytes its
/// lead byte announces, so overlong forms, surrogates, values above U+10FFFF
/// and truncated sequences are all refused.
fn raw_scalar(input: &[u8], i: usize, out: &mut Vec<u8>) -> Result<usize, Reject> {
    let len = match input[i] {
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => return Err(Reject::Utf8),
    };
    let bytes = input.get(i..i + len).ok_or(Reject::Utf8)?;
    let c = std::str::from_utf8(bytes)
        .ok()
        .and_then(|s| s.chars().next())
        .ok_or(Reject::Utf8)?;
    out.extend_from_slice(filler(c).encode_utf8(&mut [0; 4]).as_bytes());
    Ok(i + len)
}

/// Mask the escape sequence whose backslash is `input[i]`. Standard short
/// escapes become `\/` (`\\` for an original `\/`); `\uXXXX` and surrogate
/// pairs become the escaped filler of the decoded scalar. Output hex is lower
/// case whatever the input case.
fn escape(input: &[u8], i: usize, out: &mut Vec<u8>) -> Result<usize, Reject> {
    match input.get(i + 1) {
        Some(b'"' | b'\\' | b'b' | b'f' | b'n' | b'r' | b't') => {
            out.extend_from_slice(b"\\/");
            Ok(i + 2)
        }
        Some(b'/') => {
            out.extend_from_slice(b"\\\\");
            Ok(i + 2)
        }
        Some(b'u') => {
            let unit = hex4(input, i + 2)?;
            let (c, end) = match unit {
                0xd800..=0xdbff => {
                    if input.get(i + 6..i + 8) != Some(b"\\u") {
                        return Err(Reject::Surrogate);
                    }
                    let low = hex4(input, i + 8)?;
                    if !(0xdc00..=0xdfff).contains(&low) {
                        return Err(Reject::Surrogate);
                    }
                    let scalar = 0x10000 + ((unit - 0xd800) << 10) + (low - 0xdc00);
                    (char::from_u32(scalar), i + 12)
                }
                0xdc00..=0xdfff => return Err(Reject::Surrogate),
                _ => (char::from_u32(unit), i + 6),
            };
            let c = c.ok_or(Reject::Escape)?;
            for unit in filler(c).encode_utf16(&mut [0; 2]) {
                push_unicode_escape(out, *unit);
            }
            Ok(end)
        }
        _ => Err(Reject::Escape),
    }
}

/// Parse four hex digits (either case) at `input[at..at + 4]`.
fn hex4(input: &[u8], at: usize) -> Result<u32, Reject> {
    let digits = input.get(at..at + 4).ok_or(Reject::Escape)?;
    digits.iter().try_fold(0u32, |acc, &d| {
        let v = char::from(d).to_digit(16).ok_or(Reject::Escape)?;
        Ok(acc << 4 | v)
    })
}

/// Append `\uXXXX` (lower-case hex) for one UTF-16 code unit.
fn push_unicode_escape(out: &mut Vec<u8>, unit: u16) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    out.extend_from_slice(b"\\u");
    for shift in [12, 8, 4, 0] {
        out.push(HEX[usize::from(unit >> shift & 0xf)]);
    }
}

/// Mask the number starting at `input[start]`, which is `-` or a digit.
/// Grammar: `-? (0 | [1-9][0-9]*) (. [0-9]+)? ([eE] [+-]? [0-9]+)?`.
fn number(input: &[u8], start: usize, out: &mut Vec<u8>) -> Result<usize, Reject> {
    let at = |i: usize| input.get(i).copied();
    let mut i = start;
    if at(i) == Some(b'-') {
        out.push(b'-');
        i += 1;
    }
    match at(i) {
        Some(b'0') => {
            out.push(b'0');
            i += 1;
        }
        Some(d @ b'1'..=b'9') => {
            out.push(if d == b'1' { b'2' } else { b'1' });
            i += 1;
            i = digits(input, i, out);
        }
        _ => return Err(Reject::Number),
    }
    if at(i) == Some(b'.') {
        out.push(b'.');
        let end = digits(input, i + 1, out);
        if end == i + 1 {
            return Err(Reject::Number);
        }
        i = end;
    }
    if matches!(at(i), Some(b'e' | b'E')) {
        out.push(input[i]);
        i += 1;
        if let Some(sign @ (b'+' | b'-')) = at(i) {
            out.push(sign);
            i += 1;
        }
        let end = digits(input, i, out);
        if end == i {
            return Err(Reject::Number);
        }
        i = end;
    }
    if is_boundary(at(i)) {
        Ok(i)
    } else {
        Err(Reject::Number)
    }
}

/// Mask a run of digits starting at `from` (nonzero -> 0, zero -> 1) and
/// return the index after the run.
fn digits(input: &[u8], from: usize, out: &mut Vec<u8>) -> usize {
    let mut i = from;
    while let Some(&d @ b'0'..=b'9') = input.get(i) {
        out.push(if d == b'0' { b'1' } else { b'0' });
        i += 1;
    }
    i
}

/// Copy the literal `word` if it sits at `start` and ends at a boundary.
fn literal(input: &[u8], start: usize, word: &[u8], out: &mut Vec<u8>) -> Result<usize, Reject> {
    let end = start + word.len();
    if input[start..].starts_with(word) && is_boundary(input.get(end).copied()) {
        out.extend_from_slice(word);
        Ok(end)
    } else {
        Err(Reject::Token)
    }
}

/// A number or literal may only be followed by end of input, JSON whitespace,
/// structural punctuation or a quote. Anything else would continue the token.
fn is_boundary(next: Option<u8>) -> bool {
    match next {
        None => true,
        Some(b) => matches!(
            b,
            b' ' | b'\t' | b'\n' | b'\r' | b'{' | b'}' | b'[' | b']' | b',' | b':' | b'"'
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn masked(input: &[u8]) -> Vec<u8> {
        mask(input).unwrap()
    }

    fn rejected(input: &[u8]) -> Reject {
        mask(input).unwrap_err()
    }

    /// Mask a number token in a context that always changes (a string).
    fn number_mask(token: &str) -> String {
        let input = format!("[\"a\",{token}]");
        let out = String::from_utf8(masked(input.as_bytes())).unwrap();
        out.strip_prefix("[\"x\",")
            .unwrap()
            .strip_suffix(']')
            .unwrap()
            .to_owned()
    }

    #[test]
    fn strings_and_keys_are_masked() {
        assert_eq!(masked(br#"{"key": "a b~!"}"#), br#"{"xxx": "xxxxx"}"#);
        assert_eq!(masked(br#"["x","xx","axb"]"#), br#"["y","yy","xyx"]"#);
        assert_eq!(masked(br#"["", "a"]"#), br#"["", "x"]"#);
    }

    #[test]
    fn numbers_follow_the_digit_rules() {
        let table = [
            ("0", "0"),
            ("-0", "-0"),
            ("1", "2"),
            ("2", "1"),
            ("9", "1"),
            ("10", "21"),
            ("19", "20"),
            ("105", "210"),
            ("0.0", "0.1"),
            ("0.5", "0.0"),
            ("-15.09e+3", "-20.10e+0"),
            ("1E-07", "2E-10"),
            ("1e5", "2e0"),
            ("0e0", "0e1"),
            ("12.50E+10", "20.01E+01"),
            (
                "123456789012345678901234567890",
                "200000000100000000010000000001",
            ),
        ];
        for (token, expected) in table {
            assert_eq!(number_mask(token), expected, "{token}");
        }
    }

    #[test]
    fn exponent_digits_have_no_special_leading_digit() {
        assert_eq!(number_mask("1e1"), "2e0");
        assert_eq!(number_mask("1e0"), "2e1");
        assert_eq!(number_mask("1e-100"), "2e-011");
    }

    #[test]
    fn incomplete_or_invalid_numbers_are_rejected() {
        let bad = [
            "01",
            "00",
            "-01",
            "-",
            "--1",
            "-a",
            "1.",
            "1.e5",
            "1e",
            "1e+",
            "1E-",
            "1.5.5",
            "1a",
            "0x1",
            "1e5.5",
            "-Infinity",
            "-NaN",
            "1_0",
        ];
        for token in bad {
            let input = format!("[\"a\",{token}]");
            assert_eq!(rejected(input.as_bytes()), Reject::Number, "{token}");
            // Also at end of input, where the number is the last token.
            let input = format!("\"a\" {token}");
            assert_eq!(rejected(input.as_bytes()), Reject::Number, "{token} at end");
        }
    }

    #[test]
    fn numbers_may_end_at_end_of_input_and_before_punctuation() {
        assert_eq!(masked(b"\"a\" 42"), b"\"x\" 10");
        assert_eq!(masked(b"[\"a\" 1\"b\"]"), b"[\"x\" 2\"x\"]");
        assert_eq!(masked(b"{\"a\":7}"), b"{\"x\":1}");
        assert_eq!(masked(b"[\"a\",\r\n5\t]"), b"[\"x\",\r\n1\t]");
    }

    #[test]
    fn literals_are_kept_when_complete() {
        assert_eq!(
            masked(b"[true,false,null,\"a\"]"),
            b"[true,false,null,\"x\"]"
        );
        assert_eq!(masked(b"\"a\" true"), b"\"x\" true");
        assert_eq!(masked(b"\"a\"true"), b"\"x\"true");
    }

    #[test]
    fn partial_wrong_case_and_glued_literals_are_rejected() {
        let bad = [
            "t",
            "tru",
            "truee",
            "truex",
            "True",
            "TRUE",
            "fals",
            "falsey",
            "nul",
            "nulll",
            "null1",
            "true1",
            "nan",
            "undefined",
            "x",
            "'a'",
            "@",
        ];
        for word in bad {
            let input = format!("[\"a\",{word}]");
            assert_eq!(rejected(input.as_bytes()), Reject::Token, "{word}");
        }
    }

    #[test]
    fn number_lookalikes_without_a_valid_start_are_unknown_bytes() {
        for token in [".5", "+1", "Infinity", "NaN"] {
            let input = format!("[\"a\",{token}]");
            assert_eq!(rejected(input.as_bytes()), Reject::Token, "{token}");
        }
    }

    /// Complete standard escapes are masked (`unicode_tests` covers them in
    /// depth); incomplete ones are rejected.
    #[test]
    fn escapes_are_masked_and_incomplete_escapes_are_rejected() {
        assert_eq!(masked(br#"["a\n"]"#), br#"["x\/"]"#);
        assert_eq!(masked(br#"["\u0041"]"#), br#"["\u0078"]"#);
        assert_eq!(masked(br#"["a\""]"#), br#"["x\/"]"#);
        assert_eq!(rejected(b"[\"a\\"), Reject::Escape);
        // `\"` is a complete escape: the string never closes.
        assert_eq!(rejected(b"[\"a\\\""), Reject::Unterminated);
    }

    /// DEL (0x7f) is legal raw JSON and valid UTF-8 is masked, but a byte that
    /// is not valid UTF-8 is refused as `Utf8`.
    #[test]
    fn raw_control_bytes_in_strings_are_rejected() {
        let bad: [&[u8]; 5] = [
            b"[\"a\tb\"]",
            b"[\"a\nb\"]",
            b"[\"a\rb\"]",
            b"[\"a\x00b\"]",
            b"[\"a\x1fb\"]",
        ];
        for input in bad {
            assert_eq!(rejected(input), Reject::Control, "{input:?}");
        }
        assert_eq!(rejected(b"[\"\xff\"]"), Reject::Utf8);
        assert_eq!(masked(b"[\"a\x7fb\"]"), b"[\"xxx\"]");
        assert_eq!(masked(b"[\"caf\xc3\xa9\"]"), "[\"xxx\u{e4}\"]".as_bytes());
    }

    #[test]
    fn unterminated_strings_are_rejected() {
        assert_eq!(rejected(b"\""), Reject::Unterminated);
        assert_eq!(rejected(b"[\"abc"), Reject::Unterminated);
        assert_eq!(rejected(b"[\"a\", \"b"), Reject::Unterminated);
    }

    #[test]
    fn unknown_bytes_outside_strings_are_rejected() {
        let bad: [&[u8]; 8] = [
            b"\x0c[\"a\"]",
            b"\x0b[\"a\"]",
            b"\xef\xbb\xbf[\"a\"]",
            b"[\"a\"]\xc2\xa0",
            b"[\"a\"] // c",
            b"[\"a\"]\x00",
            b"[\"a\"]\xff",
            b"[\"a\"];",
        ];
        for input in bad {
            assert_eq!(rejected(input), Reject::Token, "{input:?}");
        }
    }

    #[test]
    fn samples_with_no_changed_bytes_are_rejected() {
        let same: [&[u8]; 8] = [
            b"",
            b" ",
            b"{}",
            b"[]",
            b"[true,null]",
            b"[0]",
            b"[\"\"]",
            b"\r\n",
        ];
        for input in same {
            assert_eq!(rejected(input), Reject::NoChange, "{input:?}");
        }
    }

    #[test]
    fn error_is_never_followed_by_unmasked_suffix() {
        // A valid prefix does not rescue a bad tail.
        assert_eq!(rejected(b"[\"SECRET\", @ \"SECRET\"]"), Reject::Token);
        assert_eq!(rejected(b"[\"a\", 01, \"SECRET\"]"), Reject::Number);
        assert_eq!(rejected(b"[\"a\", \"b\\q\", \"SECRET\"]"), Reject::Escape);
        assert_eq!(rejected(b"[\"a\", \"\xff\", \"SECRET\"]"), Reject::Utf8);
        assert_eq!(
            rejected(b"[\"a\", \"\\ud800\", \"SECRET\"]"),
            Reject::Surrogate
        );
    }

    #[test]
    fn whitespace_tabs_and_crlf_keep_their_offsets() {
        let input = b"{\r\n\t\"key\" :\t\"v\"\r\n,\n \"k2\":-1.5e+2 }\r\n";
        let out = masked(input);
        assert_eq!(out.len(), input.len());
        for (i, &b) in input.iter().enumerate() {
            if matches!(b, b'\r' | b'\n' | b'\t' | b' ') {
                assert_eq!(out[i], b, "offset {i}");
            }
        }
        assert_eq!(
            out,
            b"{\r\n\t\"xxx\" :\t\"x\"\r\n,\n \"xx\":-2.0e+0 }\r\n".to_vec()
        );
    }

    /// Deterministic token soup, including malformed shapes.
    fn generated(seed: u64) -> Vec<u8> {
        const PIECES: [&[u8]; 22] = [
            b"{",
            b"}",
            b"[",
            b"]",
            b",",
            b":",
            b" ",
            b"\t",
            b"\r\n",
            b"\n",
            b"\"abc_x~\"",
            b"\"\"",
            b"true",
            b"false",
            b"null",
            b"0",
            b"-12",
            b"3.50",
            b"1e+9",
            b"-0.0E-1",
            b"\"k\"",
            b"99",
        ];
        let mut state = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let mut out = Vec::new();
        for _ in 0..(seed % 40 + 1) {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            out.extend_from_slice(PIECES[(state >> 33) as usize % PIECES.len()]);
            // Tokens need a separator or they fuse into unsupported words.
            out.push(b' ');
        }
        out
    }

    #[test]
    fn generated_inputs_keep_layout_and_length() {
        let mut accepted = 0;
        for seed in 0..2000 {
            let input = generated(seed);
            let Ok(out) = mask(&input) else { continue };
            accepted += 1;
            assert_eq!(out.len(), input.len(), "seed {seed}");
            assert_ne!(out, input, "seed {seed}");
            for (i, &b) in input.iter().enumerate() {
                if matches!(
                    b,
                    b'\r' | b'\n' | b'\t' | b' ' | b'{' | b'}' | b'[' | b']' | b',' | b':' | b'"'
                ) {
                    assert_eq!(out[i], b, "seed {seed} offset {i}");
                }
            }
        }
        assert!(accepted > 1500, "generator mostly rejected: {accepted}");
    }

    #[test]
    fn a_bad_byte_anywhere_rejects_the_whole_input() {
        for seed in 0..300 {
            let input = generated(seed);
            if mask(&input).is_err() {
                continue;
            }
            // A lone backslash is not a bad byte (`"a\b"` is a valid escape),
            // so the tamper set is bytes and pairs that are invalid at every
            // position: bad UTF-8, a control byte, a bad escape.
            let tampers: [&[u8]; 4] = [b"\xff", b"\xc3", b"\x01", b"\\q"];
            for bad in tampers {
                for at in 0..=input.len() {
                    let mut tampered = input.clone();
                    tampered.splice(at..at, bad.iter().copied());
                    assert!(
                        mask(&tampered).is_err(),
                        "seed {seed} bytes {bad:x?} at {at}"
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod fuzz;
#[cfg(test)]
mod unicode_tests;
