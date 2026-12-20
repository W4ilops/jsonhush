//! Scanner tests: Unicode, escapes, malformed input and parser equivalence.
//!
//! Expected outputs are written out literally from the policy in docs/masking.md,
//! not computed with `filler`, so a wrong policy cannot agree with itself.

use super::*;
use crate::oracle;
use serde_json::Value;

fn masked(input: &[u8]) -> Vec<u8> {
    mask(input).unwrap()
}

fn rejected(input: &[u8]) -> Reject {
    mask(input).unwrap_err()
}

/// A document whose last string holds `body`; the leading "a" guarantees a
/// changed byte so only the string rules decide the outcome.
fn doc(body: &[u8]) -> Vec<u8> {
    [b"[\"a\",\"", body, b"\"]"].concat()
}

/// Mask `body` as the content of a string and return the masked content.
fn body(body: &[u8]) -> Vec<u8> {
    let out = masked(&doc(body));
    out[6..out.len() - 2].to_vec()
}

fn error_of(input: &[u8]) -> serde_json::Error {
    serde_json::from_slice::<Value>(input).unwrap_err()
}

/// Policy for an escaped scalar, written as literals per UTF-8 length class.
fn expected_escape(c: char) -> &'static str {
    match (c.len_utf8(), c) {
        (1, 'x') => r"\u0079",
        (1, _) => r"\u0078",
        (2, '\u{e4}') => r"\u00f6",
        (2, _) => r"\u00e4",
        (3, '\u{4e00}') => r"\u4e8c",
        (3, _) => r"\u4e00",
        (_, '\u{1f600}') => r"\ud83d\ude01",
        _ => r"\ud83d\ude00",
    }
}

/// Policy for a raw scalar, written as literals per UTF-8 length class.
fn expected_raw(c: char) -> &'static str {
    match (c.len_utf8(), c) {
        (1, 'x') => "y",
        (1, _) => "x",
        (2, '\u{e4}') => "\u{f6}",
        (2, _) => "\u{e4}",
        (3, '\u{4e00}') => "\u{4e8c}",
        (3, _) => "\u{4e00}",
        (_, '\u{1f600}') => "\u{1f601}",
        _ => "\u{1f600}",
    }
}

#[test]
fn scripts_keep_byte_length_and_change_every_scalar() {
    let table = [
        // Arabic, right to left: every letter is two bytes.
        ("مرحبا", "äääää"),
        // French: accents are two bytes, the rest ASCII (a space is ASCII).
        ("café crème", "xxxäxxxäxx"),
        ("Zoë à Noël", "xxäxäxxxäx"),
        // Cyrillic and Greek behave like the other two-byte scripts.
        ("Привет", "ääääää"),
        ("αβγ", "äää"),
        // The filler itself maps to its alternate, never to itself.
        ("äö", "öä"),
        // Chinese and Japanese: three bytes per character.
        ("你好，世界", "一一一一一"),
        ("日本語のテキスト", "一一一一一一一一"),
        ("カタカナー", "一一一一一"),
        ("一二三", "二一一"),
        ("한국어", "一一一"),
        ("สวัสดี", "一一一一一一"),
        // Emoji and supplementary characters: four bytes.
        ("😀", "😁"),
        ("😁😀", "😀😁"),
        ("🎉🚀", "😀😀"),
        ("𠀀𝒳", "😀😀"),
        ("🇫🇷", "😀😀"),
        ("👍🏽", "😀😀"),
        // A ZWJ family: five emoji-class scalars joined by three-byte joiners.
        ("👨\u{200d}👩\u{200d}👧", "😀一😀一😀"),
        // Combining marks are ordinary scalars: base + mark become two fillers.
        ("e\u{301}", "xä"),
        ("\u{1100}\u{1161}\u{11a8}", "一一一"),
        ("ا\u{64e}", "ää"),
        // Mixed widths in one string.
        ("aé中😀", "xä一😁"),
        ("xé", "yä"),
    ];
    for (input, expected) in table {
        let out = body(input.as_bytes());
        assert_eq!(String::from_utf8(out.clone()).unwrap(), expected, "{input}");
        assert_eq!(out.len(), input.len(), "{input}");
        let (a, b) = (input.chars(), expected.chars());
        assert_eq!(a.clone().count(), b.clone().count(), "{input}");
        for (x, y) in a.zip(b) {
            assert_eq!(x.len_utf8(), y.len_utf8(), "{input}");
            assert_ne!(x, y, "{input}");
        }
    }
}

#[test]
fn precomposed_and_decomposed_text_both_keep_their_byte_length() {
    // No normalisation: "é" is two bytes, "e" + U+0301 is three.
    assert_eq!(body("é".as_bytes()), "ä".as_bytes());
    assert_eq!(body("e\u{301}".as_bytes()), "xä".as_bytes());
}

#[test]
fn display_width_is_not_preserved() {
    // Byte length is the invariant; terminal columns are not. A zero-width
    // combining mark becomes a visible letter, a narrow half-width katakana
    // becomes a wide ideograph, and a wide emoji stays wide while a narrow
    // two-byte letter stays narrow.
    assert_eq!(body("\u{301}".as_bytes()), "ä".as_bytes());
    assert_eq!(body("ｱ".as_bytes()), "一".as_bytes());
    assert_eq!(body("\u{200b}".as_bytes()), "一".as_bytes());
    // Right-to-left letters become left-to-right ones.
    assert_eq!(body("ש".as_bytes()), "ä".as_bytes());
}

#[test]
fn keys_use_the_same_policy_as_values() {
    let out = masked("{\"é\\n\": \"ü\", \"名前\": [\"😀\"]}".as_bytes());
    assert_eq!(out, "{\"ä\\/\": \"ä\", \"一一\": [\"😁\"]}".as_bytes());
}

#[test]
fn every_short_escape_is_masked() {
    let out = masked(br#"["\"","\\","\/","\b","\f","\n","\r","\t"]"#);
    assert_eq!(out, br#"["\/","\/","\\","\/","\/","\/","\/","\/"]"#);
    // Escapes inside longer strings keep their two-byte width.
    assert_eq!(body(br"a\nb\tc\\d\/e"), br"x\/x\/x\/x\\x");
}

#[test]
fn unicode_escapes_keep_their_form_and_width() {
    let table: [(&[u8], &[u8]); 16] = [
        (br"\u0041", br"\u0078"),
        (br"\u0078", br"\u0079"),
        (br"\u0000", br"\u0078"),
        (br"\u001f", br"\u0078"),
        (br"\u0022", br"\u0078"),
        (br"\u005c", br"\u0078"),
        (br"\u007f", br"\u0078"),
        (br"\u0080", br"\u00e4"),
        (br"\u00e9", br"\u00e4"),
        (br"\u07ff", br"\u00e4"),
        (br"\u0800", br"\u4e00"),
        (br"\u4e2d", br"\u4e00"),
        (br"\uffff", br"\u4e00"),
        // Hex digits are accepted in either case; output hex is lower case.
        (br"\u00E4", br"\u00f6"),
        (br"\u4E00", br"\u4e8c"),
        (br"\u4e8C", br"\u4e00"),
    ];
    for (input, expected) in table {
        assert_eq!(body(input), expected, "{}", String::from_utf8_lossy(input));
    }
}

#[test]
fn valid_surrogate_pairs_are_masked_as_pairs() {
    let table: [(&[u8], &[u8]); 7] = [
        (br"\ud83d\ude00", br"\ud83d\ude01"),
        (br"\ud83d\ude01", br"\ud83d\ude00"),
        (br"\uD83C\uDF89", br"\ud83d\ude00"),
        (br"\ud83D\uDe00", br"\ud83d\ude01"),
        // Lowest and highest supplementary scalars.
        (br"\ud800\udc00", br"\ud83d\ude00"),
        (br"\udbff\udfff", br"\ud83d\ude00"),
        (br"\ud840\udc00", br"\ud83d\ude00"),
    ];
    for (input, expected) in table {
        assert_eq!(body(input), expected, "{}", String::from_utf8_lossy(input));
        assert_eq!(input.len(), 12);
    }
}

#[test]
fn raw_and_escaped_scalars_mix_in_one_string() {
    let input = "a\\n\\u00e9é\\ud83d\\ude00😀\\\"中\\u4e2d";
    let expected = "x\\/\\u00e4ä\\ud83d\\ude01😁\\/一\\u4e00";
    assert_eq!(body(input.as_bytes()), expected.as_bytes());
}

#[test]
fn an_escaped_quote_or_backslash_never_ends_or_extends_a_string() {
    assert_eq!(masked(br#"["a\"b", "c"]"#), br#"["x\/x", "x"]"#);
    // `\\` is a complete escape, so the next quote closes the string.
    assert_eq!(masked(br#"["\\", 1]"#), br#"["\/", 2]"#);
    assert_eq!(masked(br#"["\\\"", 1]"#), br#"["\/\/", 2]"#);
    assert_eq!(masked(br#"{"k\"": "v\\"}"#), br#"{"x\/": "x\/"}"#);
    // An odd run leaves the quote escaped, so the string is unterminated.
    assert_eq!(rejected(br#"["\\\"]"#), Reject::Unterminated);
}

#[test]
fn invalid_and_incomplete_escapes_are_rejected() {
    let bad: [&[u8]; 18] = [
        br"\x",
        br"\a",
        br"\0",
        br"\'",
        br"\U0041",
        br"\ ",
        br"\u",
        br"\u1",
        br"\u12",
        br"\u123",
        br"\u123g",
        br"\u12 3",
        br"\u+123",
        br"\u-123",
        "\\é".as_bytes(),
        "\\u00é9".as_bytes(),
        // A short high-surrogate tail is an incomplete escape, not a pair.
        br"\ud83d\ude0",
        br"\ud83d\u",
    ];
    for body in bad {
        assert_eq!(rejected(&doc(body)), Reject::Escape, "{body:?}");
    }
    // Truncated at the end of input.
    for tail in [&b"\\"[..], b"\\u", b"\\u00", b"\\u004"] {
        assert_eq!(rejected(&[b"[\"a\",\"", tail].concat()), Reject::Escape);
    }
}

#[test]
fn invalid_surrogates_are_rejected() {
    let bad: [&[u8]; 14] = [
        br"\ud800",
        br"\udbff",
        br"\udc00",
        br"\udfff",
        br"\uDC00",
        br"\ud800\ud800",
        br"\ud800\ud7ff",
        br"\ud800\ue000",
        br"\ud800\u0041",
        br"\ud800a",
        br"\ud800\n",
        br"\ud800\\udc00",
        br"\udc00\ud800",
        "\\ud83d😀".as_bytes(),
    ];
    for body in bad {
        assert_eq!(rejected(&doc(body)), Reject::Surrogate, "{body:?}");
    }
    // A high surrogate cut off by the end of input.
    assert_eq!(rejected(b"[\"a\",\"\\ud83d"), Reject::Surrogate);
    assert_eq!(rejected(b"[\"a\",\"\\ud83d\\"), Reject::Surrogate);
    assert_eq!(rejected(b"[\"a\",\"\\ud83d\\u"), Reject::Escape);
}

#[test]
fn malformed_utf8_is_rejected() {
    let bad: [&[u8]; 18] = [
        // Stray continuation bytes and bytes that never occur in UTF-8.
        b"\x80",
        b"\xbf",
        b"\xc0",
        b"\xc1",
        b"\xf5",
        b"\xfe",
        b"\xff",
        // Overlong encodings.
        b"\xc0\x80",
        b"\xc1\xbf",
        b"\xe0\x80\x80",
        b"\xe0\x9f\xbf",
        b"\xf0\x80\x80\x80",
        b"\xf0\x8f\xbf\xbf",
        // UTF-16 surrogates encoded directly, and values above U+10FFFF.
        b"\xed\xa0\x80",
        b"\xed\xbf\xbf",
        b"\xf4\x90\x80\x80",
        // Bad continuation bytes.
        b"\xc3\x28",
        b"\xe3\x81\x28",
    ];
    for body in bad {
        assert_eq!(rejected(&doc(body)), Reject::Utf8, "{body:x?}");
    }
}

#[test]
fn truncated_utf8_is_rejected_at_every_prefix() {
    for sample in ["é", "中", "😀"] {
        let bytes = sample.as_bytes();
        for cut in 1..bytes.len() {
            let prefix = &bytes[..cut];
            // Cut off by the closing quote, by other content, and by the end
            // of the input.
            assert_eq!(rejected(&doc(prefix)), Reject::Utf8, "{prefix:x?}");
            assert_eq!(rejected(&doc(&[prefix, b"ab"].concat())), Reject::Utf8);
            assert_eq!(
                rejected(&[b"[\"a\",\"", prefix].concat()),
                Reject::Utf8,
                "{prefix:x?} at end"
            );
        }
    }
}

#[test]
fn every_raw_control_byte_is_rejected_in_strings() {
    for b in 0u8..0x20 {
        assert_eq!(rejected(&doc(&[b])), Reject::Control, "{b:#x}");
    }
}

#[test]
fn non_ascii_outside_strings_is_still_unsupported() {
    let bad: [&[u8]; 4] = [
        "[\"a\", é]".as_bytes(),
        "é[\"a\"]".as_bytes(),
        "[\"a\"]\u{a0}".as_bytes(),
        "[\"a\"]\u{2028}".as_bytes(),
    ];
    for input in bad {
        assert_eq!(rejected(input), Reject::Token, "{input:?}");
    }
}

#[test]
fn malformed_strings_after_an_earlier_syntax_error_are_still_rejected() {
    // The parser's first diagnostic sits before the malformed content, so the
    // oracle alone would accept these; the scanner must refuse them itself.
    let cases: [(&[u8], Reject); 8] = [
        (b"[\"a\",,\"\xff\"]", Reject::Utf8),
        (b"[\"a\" \"\xc3\"]", Reject::Utf8),
        (b"{\"a\" \"b\\ud800\"}", Reject::Surrogate),
        (b"[1 2 \"\\q\"]", Reject::Escape),
        (b"[\"a\",]\"\xf0\x9f\x98\"", Reject::Utf8),
        (b"[\"a\" \"\\u12\"]", Reject::Escape),
        (b"{\"k\" \"v\"} \"x\ty\"", Reject::Control),
        (b"[\"a\",, \"SECRET\\udc00\"]", Reject::Surrogate),
    ];
    for (input, reason) in cases {
        let first = error_of(input);
        let bad_at = input
            .iter()
            .position(|&b| b == 0xff || b == 0xc3 || b == 0xf0 || b == b'\\' || b == b'\t')
            .unwrap();
        assert!(
            first.column() <= bad_at,
            "first error must precede the bad byte"
        );
        assert_eq!(rejected(input), reason, "{input:?}");
    }
}

#[test]
fn well_formed_strings_after_an_earlier_syntax_error_are_masked() {
    let input = "[\"a\",,\"é\\n\\ud83d\\ude00中\"]".as_bytes();
    let out = masked(input);
    assert_eq!(out, "[\"x\",,\"ä\\/\\ud83d\\ude01一\"]".as_bytes());
    assert_eq!(oracle::verify(input, &out), Ok(()));
}

#[test]
fn diagnostics_survive_unicode_and_escapes() {
    let docs: [&[u8]; 10] = [
        "[\"é\",]".as_bytes(),
        "{\"名前\" \"値\"}".as_bytes(),
        "[\"😀\" \"b\"]".as_bytes(),
        "[\"\\u00e9\", \"\\ud83d\\ude00\",,]".as_bytes(),
        "[\"a\\\"b\", \"\\\\\" 1]".as_bytes(),
        "{\"é\": \"ü\",}".as_bytes(),
        "[\"中文\", [\"日本\"]".as_bytes(),
        "{\"k\": \"v\"}\r\n{\"é\": 1}".as_bytes(),
        "[\r\n\t\"é\",\r\n\t\"😀\",\r\n\t,\r\n]".as_bytes(),
        "[\"é\\n\" \"\\u4e2d\"]".as_bytes(),
    ];
    for input in docs {
        let out = masked(input);
        let (a, b) = (error_of(input), error_of(&out));
        assert_eq!(a.classify(), b.classify(), "{input:?}");
        assert_eq!(a.to_string(), b.to_string(), "{input:?}");
        assert_eq!((a.line(), a.column()), (b.line(), b.column()), "{input:?}");
        assert_eq!(oracle::verify(input, &out), Ok(()), "{input:?}");
    }
}

#[test]
fn a_length_change_would_break_the_diagnostic_and_the_oracle_notices() {
    // Columns count bytes. Replacing a two-byte scalar with one byte moves the
    // error from column 7 to 6, which is exactly what the masking must avoid.
    assert_eq!(error_of("[\"é\",]".as_bytes()).column(), 7);
    assert_eq!(
        oracle::verify("[\"é\",]".as_bytes(), b"[\"x\",]"),
        Err(oracle::Mismatch)
    );
    assert_eq!(
        oracle::verify("[\"é\",]".as_bytes(), "[\"ä\",]".as_bytes()),
        Ok(())
    );
}

#[test]
fn whitespace_and_newline_offsets_survive_unicode() {
    let input = "{\r\n\t\"名前\" :\t\"é\u{2028}\u{85}\\n\",\r\n\n \"k\" : \"😀\" }\r\n";
    let out = masked(input.as_bytes());
    assert_eq!(out.len(), input.len());
    for (i, (&a, &b)) in input.as_bytes().iter().zip(&out).enumerate() {
        // Line-break and tab bytes sit at the same offsets in both buffers.
        if matches!(a, b'\r' | b'\n' | b'\t') || matches!(b, b'\r' | b'\n' | b'\t') {
            assert_eq!(a, b, "offset {i}");
        }
    }
    // U+2028 and U+0085 look like line breaks to some tools. They are masked
    // like any other scalar, so no look-alike survives.
    let text = String::from_utf8(out).unwrap();
    assert!(!text.contains('\u{2028}') && !text.contains('\u{85}'));
    assert_eq!(
        text,
        "{\r\n\t\"一一\" :\t\"ä一ä\\/\",\r\n\n \"x\" : \"😁\" }\r\n"
    );
}

#[test]
fn del_noncharacters_and_bom_are_ordinary_scalars_inside_strings() {
    let table = [
        ("\u{7f}", "x"),
        ("\u{fffe}\u{ffff}\u{fdd0}", "一一一"),
        ("\u{feff}", "一"),
        ("\u{10ffff}\u{1fffe}", "😀😀"),
        ("\u{80}\u{9f}\u{7ff}", "äää"),
    ];
    for (input, expected) in table {
        assert_eq!(body(input.as_bytes()), expected.as_bytes());
        // The oracle agrees that all of these are valid string content.
        assert!(serde_json::from_slice::<Value>(&doc(input.as_bytes())).is_ok());
    }
}

#[test]
fn masked_unicode_output_is_valid_utf8_and_stable_under_remasking() {
    let input = "[\"é中😀\\ud83d\\ude00\\n\\u00e9\", {\"ключ\": \"значение\"}, 1.5]";
    let out = masked(input.as_bytes());
    assert!(std::str::from_utf8(&out).is_ok());
    let again = masked(&out);
    assert_eq!(again.len(), out.len());
    assert_ne!(again, out);
}

#[test]
fn filler_is_total_and_never_a_fixed_point() {
    for c in (0..=0x10ffff).filter_map(char::from_u32) {
        let f = filler(c);
        assert_ne!(f, c, "{:#x}", c as u32);
        assert_eq!(f.len_utf8(), c.len_utf8(), "{:#x}", c as u32);
    }
}

#[test]
fn every_scalar_is_masked_raw_and_escaped_by_the_policy_table() {
    for c in (0..=0x10ffff).filter_map(char::from_u32) {
        // Raw form: everything except controls, the quote and the backslash.
        if c >= ' ' && c != '"' && c != '\\' {
            let mut text = [0u8; 4];
            let raw = c.encode_utf8(&mut text).as_bytes();
            assert_eq!(body(raw), expected_raw(c).as_bytes(), "raw {:#x}", c as u32);
        }
        // Escaped form: every scalar has a \u form (a pair above the BMP).
        let mut units = [0u16; 2];
        let escaped: String = c
            .encode_utf16(&mut units)
            .iter()
            .map(|u| format!("\\u{u:04x}"))
            .collect();
        assert_eq!(
            body(escaped.as_bytes()),
            expected_escape(c).as_bytes(),
            "escaped {:#x}",
            c as u32
        );
    }
}

#[test]
fn every_unicode_escape_unit_is_accepted_or_refused_like_serde_json() {
    for unit in 0..=0xffffu32 {
        for text in [format!("\\u{unit:04x}"), format!("\\u{unit:04X}")] {
            let input = doc(text.as_bytes());
            let surrogate = (0xd800..=0xdfff).contains(&unit);
            assert_eq!(mask(&input).is_ok(), !surrogate, "{text}");
            assert_eq!(
                serde_json::from_slice::<Value>(&input).is_ok(),
                !surrogate,
                "{text}"
            );
        }
    }
}

#[test]
fn every_surrogate_pair_is_masked_and_every_mismatched_pair_is_refused() {
    for high in 0xd800..=0xdbffu32 {
        for low in 0xdc00..=0xdfffu32 {
            let text = format!("\\u{high:04x}\\u{low:04x}");
            // U+1F600 is the filler itself, so it alone maps to U+1F601.
            let expected: &[u8] = if (high, low) == (0xd83d, 0xde00) {
                br"\ud83d\ude01"
            } else {
                br"\ud83d\ude00"
            };
            assert_eq!(body(text.as_bytes()), expected, "{text}");
        }
        // A high surrogate followed by anything but a low one.
        for other in [0x0000u32, 0x0041, 0xd7ff, 0xd800, 0xdbff, 0xe000, 0xffff] {
            let text = format!("\\u{high:04x}\\u{other:04x}");
            assert_eq!(rejected(&doc(text.as_bytes())), Reject::Surrogate, "{text}");
        }
    }
}

#[test]
fn every_byte_after_a_backslash_is_a_standard_escape_or_refused() {
    for b in 0..=0xffu8 {
        let input = doc(&[b'\\', b, b'0', b'0', b'4', b'1']);
        let standard = matches!(
            b,
            b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' | b'u'
        );
        assert_eq!(mask(&input).is_ok(), standard, "{b:#x}");
        assert_eq!(
            serde_json::from_slice::<Value>(&input).is_ok(),
            standard,
            "{b:#x}"
        );
    }
}
