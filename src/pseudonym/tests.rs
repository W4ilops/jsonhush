//! Pseudonym tests. The checkers here decode strings with serde_json and a few lines
//! of byte arithmetic; they share no code with the module under test.

use super::*;
use crate::scan::{self, Reject};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

fn run(input: &[u8], seed: u64) -> Vec<u8> {
    mask(input, seed).unwrap_or_else(|why| panic!("{why:?}: {:?}", String::from_utf8_lossy(input)))
}

/// Body ranges (between the quotes) of every string of a well-formed buffer.
fn spans(buf: &[u8]) -> Vec<Range<usize>> {
    let mut spans = Vec::new();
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
        spans.push(i + 1..j);
        i = j + 1;
    }
    spans
}

fn decoded(buf: &[u8], span: &Range<usize>) -> String {
    let mut quoted = vec![b'"'];
    quoted.extend_from_slice(&buf[span.clone()]);
    quoted.push(b'"');
    serde_json::from_slice(&quoted).unwrap()
}

fn strings(buf: &[u8]) -> Vec<String> {
    spans(buf).iter().map(|s| decoded(buf, s)).collect()
}

fn distinct(items: &[String]) -> usize {
    items.iter().collect::<HashSet<_>>().len()
}

/// Byte length and lexical kind of every scalar of a string body: raw,
/// short escape, `\u` unit or surrogate pair.
fn shape(body: &[u8]) -> Vec<(usize, char)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < body.len() {
        let (len, kind) = if body[i] == b'\\' {
            if body[i + 1] == b'u' {
                let hex = std::str::from_utf8(&body[i + 2..i + 6]).unwrap();
                let unit = u32::from_str_radix(hex, 16).unwrap();
                if (0xd800..0xdc00).contains(&unit) {
                    (12, 'p')
                } else {
                    (6, 'u')
                }
            } else {
                (2, 's')
            }
        } else {
            let len = match body[i] {
                0..=0x7f => 1,
                0xc0..=0xdf => 2,
                0xe0..=0xef => 3,
                _ => 4,
            };
            (len, 'r')
        };
        out.push((len, kind));
        i += len;
    }
    out
}

/// Everything pseudonym mode promises for one accepted document.
fn check(input: &[u8], out: &[u8]) {
    assert_eq!(out.len(), input.len(), "length");
    assert!(std::str::from_utf8(out).is_ok(), "output is not UTF-8");
    let (before, after) = (spans(input), spans(out));
    assert_eq!(before, after, "string boundaries moved");
    let mut forward: HashMap<String, String> = HashMap::new();
    let mut backward: HashMap<String, String> = HashMap::new();
    for span in &before {
        let (x, y) = (decoded(input, span), decoded(out, span));
        assert_eq!(
            shape(&input[span.clone()]),
            shape(&out[span.clone()]),
            "lexical form or width changed: {x:?} -> {y:?}"
        );
        assert_eq!(x.chars().count(), y.chars().count(), "{x:?} -> {y:?}");
        for (p, q) in x.chars().zip(y.chars()) {
            assert_ne!(p, q, "a scalar survived: {x:?} -> {y:?}");
            assert_eq!(p.len_utf8(), q.len_utf8(), "{x:?} -> {y:?}");
        }
        let f = forward.entry(x.clone()).or_insert_with(|| y.clone());
        assert_eq!(*f, y, "one string, two pseudonyms: {x:?}");
        let b = backward.entry(y.clone()).or_insert_with(|| x.clone());
        assert_eq!(*b, x, "two strings, one pseudonym: {y:?}");
    }
    // Outside strings the bytes follow the default masking rules.
    let plain = scan::mask(input).unwrap();
    let mut inside = vec![false; input.len()];
    for span in &before {
        for flag in &mut inside[span.clone()] {
            *flag = true;
        }
    }
    for (i, (&got, &want)) in out.iter().zip(&plain).enumerate() {
        if !inside[i] {
            assert_eq!(got, want, "offset {i} outside strings");
        }
    }
}

fn singles(chars: impl Iterator<Item = u8>) -> Vec<u8> {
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

/// Every raw ASCII character a string may hold: 0x20 to 0x7f without the quote
/// and the backslash. 0x7f is DEL, which the pseudonym alphabet never uses.
fn raw_ascii() -> impl Iterator<Item = u8> {
    (0x20u8..=0x7f).filter(|&b| b != b'"' && b != b'\\')
}

#[test]
fn equal_strings_share_a_pseudonym_across_keys_and_values() {
    let input = br#"{"alice":"bob","bob":"alice","carol":"bob"}"#;
    let out = run(input, 1);
    check(input, &out);
    let s = strings(&out);
    assert_eq!(s.len(), 6);
    assert_eq!(s[0], s[3], "alice as key and as value");
    assert_eq!(s[1], s[2], "bob as value and as key");
    assert_eq!(s[2], s[5], "bob twice as value");
    assert_eq!(distinct(&s), 3);
}

#[test]
fn pseudonym_mode_keeps_apart_strings_that_the_default_mode_merges() {
    let input = br#"["ab","cd","ab","xy"]"#;
    let plain = strings(&scan::mask(input).unwrap());
    assert_eq!(
        distinct(&plain),
        2,
        "the default mode maps ab, cd and xy alike"
    );
    let out = run(input, 2);
    check(input, &out);
    let s = strings(&out);
    assert_eq!(s[0], s[2]);
    assert_eq!(distinct(&s), 3);
}

#[test]
fn spellings_of_one_decoded_string_stay_one_string() {
    let docs = [
        r#"["a","\u0061","\u0061","a","\u0041"]"#,
        r#"["é","\u00e9","\u00E9","é"]"#,
        r#"["😀","\ud83d\ude00","\uD83D\uDE00","😀"]"#,
        r#"["\n","\u000a","\u000A","\n"]"#,
        r#"["k","k","\u006b"]"#,
        r#"["日本","\u65e5\u672c","日\u672c","\u65e5本"]"#,
        r#"["a\n","a\u000a","a\u000A"]"#,
        r#"{"k\u00e9":1,"ké":2,"k\u00e9":3}"#,
        r#"["\/","\u002f","\u002F"]"#,
        r#"["\ud83d\ude00x","😀\u0078"]"#,
    ];
    for doc in docs {
        for seed in 0..20 {
            let out = run(doc.as_bytes(), seed);
            check(doc.as_bytes(), &out);
            let (a, b) = (strings(doc.as_bytes()), strings(&out));
            assert_eq!(distinct(&a), distinct(&b), "{doc}");
        }
    }
}

#[test]
fn decoded_equality_has_no_normalisation() {
    // Precomposed and decomposed text are different scalar sequences, and so
    // are other canonical equivalents and case variants.
    let doc =
        "[\"\u{e9}\",\"e\u{301}\",\"\\u00e9\",\"e\\u0301\",\"A\",\"a\",\"\u{212b}\",\"\u{c5}\"]";
    let out = run(doc.as_bytes(), 3);
    check(doc.as_bytes(), &out);
    let (a, b) = (strings(doc.as_bytes()), strings(&out));
    assert_eq!(distinct(&a), 6);
    assert_eq!(distinct(&b), 6);
    assert_eq!(b[0], b[2]);
    assert_eq!(b[1], b[3]);
    assert_ne!(b[0], b[1]);
}

#[test]
fn surrogate_pairs_are_single_scalars() {
    let doc = r#"["\ud83d\ude00","😀","\ud83d\ude01","😁"]"#;
    let out = run(doc.as_bytes(), 4);
    check(doc.as_bytes(), &out);
    let s = strings(&out);
    assert_eq!(s[0], s[1]);
    assert_eq!(s[2], s[3]);
    assert_ne!(s[0], s[2]);
    assert_eq!(s[0].chars().count(), 1);
    // The pair spelling stays an escape of twelve source bytes: a `\u` unit,
    // four hex digits, a second `\u` unit and four more hex digits.
    assert_eq!(&out[2..4], b"\\u");
    assert_eq!(&out[8..10], b"\\u");
    assert_eq!(out[14], b'"');
}

#[test]
fn equal_spellings_of_a_short_escape_and_a_raw_slash_cannot_be_kept_apart() {
    // `/` raw can only hold printable text and `\/` only a short escape, so
    // the one common candidate is `/` itself, which is the original.
    let docs = [
        r#"["/","\/"]"#,
        r#"["\/","/"]"#,
        r#"{"\/":1,"/":2}"#,
        r#"["x","a/","b","a\/"]"#,
        r#"["a/b","a\/b"]"#,
    ];
    for doc in docs {
        assert_eq!(mask(doc.as_bytes(), 1), Err(Refusal::Impossible), "{doc}");
    }
    // The same text through `\u002f` has room.
    for doc in [r#"["/","\u002f"]"#, r#"["\/","\u002f"]"#, r#"["/","/"]"#] {
        let out = run(doc.as_bytes(), 1);
        check(doc.as_bytes(), &out);
    }
}

#[test]
fn more_distinct_short_strings_than_pseudonyms_is_impossible() {
    // 94 distinct raw one-byte strings, 93 raw pseudonyms.
    let doc = singles(raw_ascii());
    assert_eq!(doc.len(), 94 * 4 + 1);
    for seed in 0..5 {
        assert_eq!(mask(&doc, seed), Err(Refusal::Impossible));
    }
}

#[test]
fn a_tight_derangement_is_found_whatever_the_seed() {
    // 93 one-byte keys and exactly 93 pseudonyms, none allowed to equal its own
    // key: every pseudonym is used once. A greedy pass fails on the last key.
    let chars: Vec<u8> = raw_ascii().filter(|&b| b != 0x7f).collect();
    assert_eq!(chars.len(), 93);
    let doc = singles(chars.iter().copied());
    for seed in 0..60 {
        let out = run(&doc, seed);
        check(&doc, &out);
        let s = strings(&out);
        assert_eq!(distinct(&s), 93, "seed {seed}");
    }
    // The same keys in object position, each with a value.
    let mut object = b"{".to_vec();
    for (n, c) in chars.iter().enumerate() {
        if n > 0 {
            object.push(b',');
        }
        object.extend([b'"', *c, b'"', b':', b'1']);
    }
    object.push(b'}');
    for seed in 0..10 {
        let out = run(&object, seed);
        check(&object, &out);
        let before: Value = serde_json::from_slice(&object).unwrap();
        let after: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(before.as_object().unwrap().len(), 93);
        assert_eq!(after.as_object().unwrap().len(), 93, "seed {seed}");
    }
}

#[test]
fn the_eight_short_escapes_permute_among_themselves() {
    // Each of these can only be written with a short escape, so its pseudonym
    // is one of the other seven. Eight strings, seven candidates each.
    let doc = r#"["\b","\t","\n","\f","\r","\"","\\","\/"]"#;
    for seed in 0..60 {
        let out = run(doc.as_bytes(), seed);
        check(doc.as_bytes(), &out);
        let s = strings(&out);
        assert_eq!(distinct(&s), 8, "seed {seed}");
        let allowed: HashSet<char> = "\u{8}\t\n\u{c}\r\"\\/".chars().collect();
        for text in &s {
            assert!(text.chars().all(|c| allowed.contains(&c)), "{text:?}");
        }
    }
    // Raw strings next to them can take `/` as well, so they compete for the
    // same decoded text.
    let doc = r#"["\b","\t","\n","\f","\r","\"","\\","\/","x","y"]"#;
    for seed in 0..20 {
        let out = run(doc.as_bytes(), seed);
        check(doc.as_bytes(), &out);
        assert_eq!(distinct(&strings(&out)), 10);
    }
}

#[test]
fn keys_that_the_default_mode_merges_stay_separate_members() {
    let doc = br#"{"ab":1,"cd":2,"\u0061b":3}"#;
    let plain: Value = serde_json::from_slice(&scan::mask(doc).unwrap()).unwrap();
    assert_eq!(
        plain.as_object().unwrap().len(),
        1,
        "the default mode merges all keys"
    );
    let before: Value = serde_json::from_slice(doc).unwrap();
    assert_eq!(before.as_object().unwrap().len(), 2);
    for seed in 0..20 {
        let out = run(doc, seed);
        check(doc, &out);
        let after: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(after.as_object().unwrap().len(), 2, "seed {seed}");
    }
}

#[test]
fn duplicate_keys_keep_their_duplicates() {
    // Two members with one decoded key stay two members with one decoded key,
    // so the later value still wins, as in the original.
    let doc = br#"{"id":1,"\u0069d":2,"other":3,"id":4}"#;
    let before: Value = serde_json::from_slice(doc).unwrap();
    assert_eq!(before.as_object().unwrap().len(), 2);
    let out = run(doc, 9);
    check(doc, &out);
    let s = strings(&out);
    assert_eq!(s[0], s[1]);
    assert_eq!(s[0], s[3]);
    assert_ne!(s[0], s[2]);
    let after: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(after.as_object().unwrap().len(), 2);
}

#[test]
fn malformed_documents_are_masked_everywhere_and_consistently() {
    let docs: [&[u8]; 8] = [
        br#"["a",,"a" "b" "a"]"#,
        br#"{"k" "v" "k": "v"}"#,
        br#"["a" "b""#,
        br#"["x","x",]"#,
        br#"{"a": "b", "b" "a", }"#,
        br#"["a"]] "a" "b" [["#,
        b"[\"a\",\r\n\t\"b\" \"a\"\r\n",
        br#"["a\u0062" "b" "\u0061b""#,
    ];
    for doc in docs {
        for seed in 0..10 {
            let out = run(doc, seed);
            check(doc, &out);
        }
    }
}

#[test]
fn a_malformed_suffix_refuses_the_whole_document() {
    let cases: [(&[u8], Reject); 6] = [
        (br#"["a","a","b\q"]"#, Reject::Escape),
        (br#"["a","a","\ud800"]"#, Reject::Surrogate),
        (b"[\"a\",\"a\",\"\xff\"]", Reject::Utf8),
        (br#"["a","a","b"#, Reject::Unterminated),
        (b"[\"a\",,\"a\",\"x\ty\"]", Reject::Control),
        (br#"["a" "a" @"#, Reject::Token),
    ];
    for (doc, reason) in cases {
        assert_eq!(mask(doc, 1), Err(Refusal::Scan(reason)), "{doc:?}");
    }
    assert_eq!(mask(b"[]", 1), Err(Refusal::Scan(Reject::NoChange)));
    assert_eq!(mask(b"", 1), Err(Refusal::Scan(Reject::NoChange)));
}

#[test]
fn empty_strings_stay_empty_and_alone() {
    let doc = br#"["","a","","b"]"#;
    let out = run(doc, 5);
    check(doc, &out);
    let s = strings(&out);
    assert_eq!(s[0], "");
    assert_eq!(s[2], "");
    assert_ne!(s[1], s[3]);
    assert_eq!(&out[2..4], b"\",");
}

#[test]
fn pseudonyms_come_from_the_documented_alphabets() {
    let in_ranges = |c: char, ranges: &[(u32, u32)]| {
        ranges
            .iter()
            .any(|&(lo, hi)| (lo..=hi).contains(&(c as u32)))
    };
    let doc = "[\"abc\",\"\u{e9}\u{fc}\",\"\\u00e9\",\"\u{4e2d}\u{6587}\",\"\\u65e5\",\"\u{1f600}\u{1f601}\",\"\\ud83d\\ude00\"]";
    for seed in 0..30 {
        let out = run(doc.as_bytes(), seed);
        check(doc.as_bytes(), &out);
        for text in strings(&out) {
            for c in text.chars() {
                let ok = match c.len_utf8() {
                    1 => (0x20..=0x7e).contains(&(c as u32)),
                    2 => in_ranges(
                        c,
                        &[
                            (0xc0, 0xd6),
                            (0xd8, 0xf6),
                            (0xf8, 0x2af),
                            (0x3b1, 0x3c9),
                            (0x430, 0x44f),
                            (0x5d0, 0x5ea),
                            (0x627, 0x63a),
                            (0x641, 0x64a),
                        ],
                    ),
                    3 => in_ranges(c, &[(0x4e00, 0x9fff), (0xac00, 0xd7a3)]),
                    _ => in_ranges(c, &[(0x20000, 0x2a6df)]),
                };
                assert!(ok, "{c:?} is outside the alphabets (seed {seed})");
            }
        }
    }
}

#[test]
fn raw_slots_never_receive_a_quote_backslash_or_control() {
    // Raw one-byte strings only: the output must stay printable raw text.
    let doc = singles(raw_ascii());
    let short = singles(raw_ascii().take(40));
    for seed in 0..10 {
        let out = run(&short, seed);
        check(&short, &out);
        for &b in &out[2..out.len() - 2] {
            assert!(b == b'"' || b == b',' || (0x20..=0x7e).contains(&b));
            assert_ne!(b, b'\\');
        }
    }
    assert_eq!(mask(&doc, 0), Err(Refusal::Impossible));
}

#[test]
fn every_distinct_two_three_and_four_byte_key_gets_its_own_pseudonym() {
    // 500 two-byte, 500 three-byte and 500 four-byte scalars as one-scalar keys.
    let mut doc = String::from("[");
    let mut count = 0;
    for start in [0x100u32, 0x4e00, 0x20000] {
        for c in (start..start + 500).filter_map(char::from_u32) {
            if count > 0 {
                doc.push(',');
            }
            doc.push('"');
            doc.push(c);
            doc.push('"');
            count += 1;
        }
    }
    doc.push(']');
    // 0x100 to 0x2f3 are two-byte scalars; the two-byte alphabet has 608
    // letters, so 500 keys fit with room to spare.
    let out = run(doc.as_bytes(), 11);
    check(doc.as_bytes(), &out);
    assert_eq!(distinct(&strings(&out)), 1500);
}

#[test]
fn one_seed_repeats_and_different_seeds_vary() {
    let doc =
        br#"{"customer_name":"Margaret Hamilton","city":"Cambridge","note":"Margaret Hamilton"}"#;
    let outputs: Vec<Vec<u8>> = (0..20).map(|seed| run(doc, seed)).collect();
    for (seed, out) in outputs.iter().enumerate() {
        check(doc, out);
        assert_eq!(&run(doc, seed as u64), out, "seed {seed} must repeat");
    }
    // Seeds are fixed, so this is a property of the generator, not of luck.
    let distinct: HashSet<&Vec<u8>> = outputs.iter().collect();
    assert_eq!(distinct.len(), outputs.len(), "two seeds gave one output");
}

#[test]
fn nothing_is_remembered_between_calls() {
    // The same document masked after a different one gives the same bytes: the
    // only state is the seed.
    let first = br#"["alpha","beta","alpha"]"#;
    let second = br#"["beta","gamma"]"#;
    let alone = run(second, 7);
    let _ = run(first, 7);
    assert_eq!(run(second, 7), alone);
}

const WIDE: Limits = Limits {
    max_groups: 4,
    max_body_bytes: 100,
    max_scalars: 100,
    max_steps: 1_000_000,
};

#[test]
fn group_limit_is_independent_of_the_other_limits() {
    let doc = br#"["a","b","c","d"]"#;
    assert!(mask_with(doc, 1, WIDE).is_ok());
    let few = Limits {
        max_groups: 3,
        ..WIDE
    };
    assert_eq!(mask_with(doc, 1, few), Err(Refusal::TooManyStrings));
    // A repeated string costs a group once.
    let repeated = br#"["a","a","a","a","a","a"]"#;
    let one = Limits {
        max_groups: 1,
        ..WIDE
    };
    assert!(mask_with(repeated, 1, one).is_ok());
    // Spellings of one decoded string are one group too.
    assert!(mask_with(br#"["a","\u0061","a"]"#, 1, one).is_ok());
}

#[test]
fn body_limit_counts_source_bytes_and_is_checked_before_decoding() {
    let at = Limits {
        max_body_bytes: 8,
        ..WIDE
    };
    assert!(mask_with(br#"["abcdefgh"]"#, 1, at).is_ok());
    assert_eq!(
        mask_with(br#"["abcdefghi"]"#, 1, at),
        Err(Refusal::StringTooLong)
    );
    // One escape is six source bytes but one scalar: the body limit sees
    // bytes, the scalar limit sees scalars.
    assert!(mask_with(
        br#"["\u0061"]"#,
        1,
        Limits {
            max_body_bytes: 6,
            ..WIDE
        }
    )
    .is_ok());
    assert_eq!(
        mask_with(
            br#"["\u0061"]"#,
            1,
            Limits {
                max_body_bytes: 5,
                ..WIDE
            }
        ),
        Err(Refusal::StringTooLong)
    );
    let one_scalar = Limits {
        max_scalars: 1,
        ..WIDE
    };
    assert!(mask_with(br#"["\u0061"]"#, 1, one_scalar).is_ok());
    // A body that breaks both limits is reported as too long: bytes come first.
    let both = Limits {
        max_body_bytes: 2,
        max_scalars: 2,
        ..WIDE
    };
    assert_eq!(
        mask_with(br#"["abcd"]"#, 1, both),
        Err(Refusal::StringTooLong)
    );
}

#[test]
fn scalar_limit_sums_distinct_strings_and_ignores_repeats() {
    let at = Limits {
        max_scalars: 4,
        ..WIDE
    };
    assert!(mask_with(br#"["ab","cd"]"#, 1, at).is_ok());
    assert_eq!(
        mask_with(br#"["ab","cd","e"]"#, 1, at),
        Err(Refusal::TooManyScalars)
    );
    assert!(mask_with(br#"["ab","cd","ab","cd"]"#, 1, at).is_ok());
    // A body of exactly the limit passes; one scalar more does not, though the
    // body limit would still allow it.
    let one = Limits {
        max_scalars: 3,
        ..WIDE
    };
    assert!(mask_with(br#"["abc"]"#, 1, one).is_ok());
    assert_eq!(
        mask_with(br#"["abcd"]"#, 1, one),
        Err(Refusal::TooManyScalars)
    );
}

#[test]
fn the_default_limits_are_the_documented_ones() {
    assert_eq!(LIMITS.max_groups, 262_144);
    assert_eq!(LIMITS.max_body_bytes, 4_194_304);
    assert_eq!(LIMITS.max_scalars, 4_194_304);
    assert_eq!(LIMITS.max_steps, 100_000_000);
    assert_eq!(MAX_DEPTH, 512);
}

#[test]
fn the_work_budget_refuses_instead_of_degrading() {
    let tight = singles(raw_ascii().filter(|&b| b != 0x7f));
    let starved = Limits {
        max_groups: 1000,
        max_body_bytes: 1000,
        max_scalars: 1000,
        max_steps: 50,
    };
    assert_eq!(mask_with(&tight, 1, starved), Err(Refusal::TooComplex));
    let funded = Limits {
        max_steps: 10_000_000,
        ..starved
    };
    assert!(mask_with(&tight, 1, funded).is_ok());
}

#[test]
fn refusals_have_distinct_fixed_messages_without_input() {
    let messages = [
        (Refusal::Impossible, "cannot be satisfied"),
        (Refusal::TooManyStrings, "too many distinct strings"),
        (Refusal::StringTooLong, "string body is too long"),
        (Refusal::TooManyScalars, "too many characters"),
        (Refusal::TooComplex, "work limit"),
        (Refusal::Internal, "check failed"),
    ];
    let mut seen = HashSet::new();
    for (refusal, text) in messages {
        let message = refusal.to_string();
        assert!(message.contains(text), "{message}");
        assert!(seen.insert(message), "two refusals share a message");
    }
    let doc = br#"["PRIVATE/","PRIVATE\/"]"#;
    let why = mask(doc, 1).unwrap_err().to_string();
    assert!(!why.contains("PRIVATE"), "{why}");
}

/// Small deterministic generator for random documents.
struct Rng(u64);

impl Rng {
    fn draw(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.draw() % n as u64) as usize
    }
}

const POOL: [char; 22] = [
    'a', 'b', 'x', 'y', 'Z', '0', ' ', '~', 'é', 'ü', 'ä', '中', '日', '一', '😀', '😁', '𠀀', '/',
    '\\', '"', '\n', '\t',
];

fn spell(rng: &mut Rng, c: char) -> String {
    let short = match c {
        '"' => Some("\\\""),
        '\\' => Some("\\\\"),
        '/' => Some("\\/"),
        '\n' => Some("\\n"),
        '\t' => Some("\\t"),
        _ => None,
    };
    let raw_ok = c >= ' ' && c != '"' && c != '\\';
    let pick = rng.below(4);
    if pick == 0 && raw_ok {
        return c.to_string();
    }
    if pick == 1 {
        if let Some(text) = short {
            return text.to_string();
        }
    }
    let upper = rng.below(2) == 0;
    let mut units = [0u16; 2];
    c.encode_utf16(&mut units)
        .iter()
        .map(|u| {
            if upper {
                format!("\\u{u:04X}")
            } else {
                format!("\\u{u:04x}")
            }
        })
        .collect()
}

#[test]
fn random_documents_keep_every_relationship() {
    let mut rng = Rng(33);
    let (mut accepted, mut impossible) = (0, 0);
    for case in 0..1500 {
        let mut texts: Vec<Vec<char>> = Vec::new();
        let mut doc = String::from("[");
        for n in 0..2 + rng.below(7) {
            if n > 0 {
                doc.push(',');
            }
            let text = if !texts.is_empty() && rng.below(3) == 0 {
                texts[rng.below(texts.len())].clone()
            } else {
                let fresh: Vec<char> = (0..rng.below(5))
                    .map(|_| POOL[rng.below(POOL.len())])
                    .collect();
                texts.push(fresh.clone());
                fresh
            };
            doc.push('"');
            for c in text {
                doc.push_str(&spell(&mut rng, c));
            }
            doc.push('"');
        }
        doc.push(']');
        // Documents of empty strings have nothing to hide and are refused.
        match mask(doc.as_bytes(), case) {
            Ok(out) => {
                accepted += 1;
                check(doc.as_bytes(), &out);
            }
            Err(Refusal::Impossible) => impossible += 1,
            Err(Refusal::Scan(Reject::NoChange)) => {}
            Err(other) => panic!("case {case}: {other:?}: {doc}"),
        }
    }
    assert!(accepted > 1000, "too few accepted: {accepted}");
    assert!(impossible < 400, "too many impossible: {impossible}");
}

#[test]
fn saturation_reproduces_the_originals_only_when_they_are_the_alphabet() {
    // The 93 printable raw ASCII candidates, each as a one-character string.
    let alphabet: Vec<u8> = raw_ascii().filter(|&b| b != 0x7f).collect();
    assert_eq!(alphabet.len(), 93);
    let doc = singles(alphabet.iter().copied());
    let out = run(&doc, 5);
    check(&doc, &out);
    let outputs: HashSet<String> = strings(&out).into_iter().collect();
    let originals: HashSet<String> = strings(&doc).into_iter().collect();
    assert_eq!(
        outputs, originals,
        "saturating the alphabet gives the set back"
    );

    // Replace `a` with raw DEL: still 93 distinct originals and a full
    // assignment exists, but every output holds `a` and none holds DEL.
    let swapped: Vec<u8> = alphabet
        .iter()
        .map(|&b| if b == b'a' { 0x7f } else { b })
        .collect();
    let doc = singles(swapped.iter().copied());
    for seed in 0..8 {
        let out = run(&doc, seed);
        check(&doc, &out);
        let outputs: HashSet<String> = strings(&out).into_iter().collect();
        let originals: HashSet<String> = strings(&doc).into_iter().collect();
        assert_eq!(outputs.len(), 93);
        assert!(outputs.contains("a"), "seed {seed}");
        assert!(!outputs.contains("\u{7f}"), "seed {seed}");
        assert_ne!(outputs, originals, "seed {seed}");
    }
}

#[test]
fn what_pseudonyms_still_reveal() {
    // Not guarantees but the documented limits: repetition, counts, string
    // lengths, scalar widths and spelling forms all survive.
    let doc = br#"["aaa","aaa","bb","aaa","\u0063\u0063"]"#;
    let out = run(doc, 12);
    check(doc, &out);
    let s = strings(&out);
    let counts = |items: &[String]| {
        let mut m: HashMap<&String, usize> = HashMap::new();
        for item in items {
            *m.entry(item).or_default() += 1;
        }
        let mut sizes: Vec<usize> = m.values().copied().collect();
        sizes.sort_unstable();
        sizes
    };
    assert_eq!(counts(&s), counts(&strings(doc)));
    assert_eq!(s[0].len(), 3);
    assert_eq!(s[2].len(), 2);
    // Digits and structure follow the default masking rules, so number shapes show.
    let numbers = br#"["a",123456,"a"]"#;
    let out = run(numbers, 1);
    assert_eq!(&out[5..11], b"200000");
}

// The displacement search runs on an explicit stack. These tests pin its
// behaviour to the recursive search it replaced and to its documented limits.

fn groups_of(input: &[u8]) -> Vec<Group> {
    let bodies = string_bodies(input).unwrap();
    collect(input, &bodies, &LIMITS).unwrap().0
}

fn scalars_of(ranges: &[(u32, u32)]) -> Vec<char> {
    ranges
        .iter()
        .flat_map(|&(lo, hi)| lo..=hi)
        .map(|c| char::from_u32(c).unwrap())
        .collect()
}

/// `["c","d",...]` with each scalar its own raw string.
fn one_scalar_strings(chars: &[char]) -> Vec<u8> {
    let items: Vec<String> = chars.iter().map(|c| format!("\"{c}\"")).collect();
    format!("[{}]", items.join(",")).into_bytes()
}

/// `count` distinct two-byte scalars starting at U+0080.
fn two_byte_range(count: u32) -> Vec<u8> {
    let chars: Vec<char> = (0x80..0x80 + count).filter_map(char::from_u32).collect();
    one_scalar_strings(&chars)
}

fn on_stack<T: Send + 'static>(bytes: usize, work: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(bytes)
        .spawn(work)
        .unwrap()
        .join()
        .unwrap()
}

/// Stack for the recursive reference, which nests at most `MAX_DEPTH + 1`
/// calls. Measured on an unoptimized build, one call costs about 0.65 KiB and
/// the 609-string case below, which reaches the full depth, overflows 256 KiB
/// and passes 384 KiB. 2 MiB leaves about five times that; an optimized build
/// needs less.
const REFERENCE_STACK: usize = 2 << 20;

/// What a finished search leaves behind, for comparing two implementations:
/// the result, the assignment, the work count and the cut flag. Candidate and
/// visit order are not recorded, so they are compared only through these.
type Outcome = (Result<(), Refusal>, Vec<Option<Vec<char>>>, u64, bool);

fn outcome(solver: Solver, result: Result<(), Refusal>) -> Outcome {
    (result, solver.pseudo, solver.steps, solver.cut)
}

impl Solver<'_> {
    /// The recursive search that the explicit stack replaced, kept as a
    /// reference for the final assignment, work and cut accounting. It shares
    /// `candidate` and `put` with the explicit search.
    fn place_recursive(&mut self, g: usize, depth: usize) -> Result<bool, Refusal> {
        let limit = self.limit(g);
        for k in 0..limit {
            let candidate = self.candidate(g, k)?;
            if !self.owner.contains_key(&candidate) {
                self.put(g, candidate);
                return Ok(true);
            }
        }
        if depth >= self.max_depth {
            self.cut = true;
            return Ok(false);
        }
        for k in 0..limit {
            let candidate = self.candidate(g, k)?;
            let Some(&other) = self.owner.get(&candidate) else {
                continue;
            };
            if self.stamp[other] == self.round {
                continue;
            }
            self.stamp[other] = self.round;
            if self.place_recursive(other, depth + 1)? {
                self.put(g, candidate);
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn solve_recursive(&mut self) -> Result<(), Refusal> {
        let mut order: Vec<usize> = (0..self.groups.len()).collect();
        order.sort_by_key(|&g| self.caps[g]);
        for g in order {
            self.round += 1;
            if !self.place_recursive(g, 0)? {
                return Err(if self.cut {
                    Refusal::TooComplex
                } else {
                    Refusal::Impossible
                });
            }
        }
        Ok(())
    }
}

/// After any search, each placed group owns exactly its pseudonym and the owner
/// map holds nothing else. The reference search shares `put`, so equality with
/// it cannot show a stale or missing entry; this does.
fn assert_consistent(solver: &Solver) {
    let placed: Vec<(usize, &Vec<char>)> = solver
        .pseudo
        .iter()
        .enumerate()
        .filter_map(|(g, text)| text.as_ref().map(|text| (g, text)))
        .collect();
    assert_eq!(
        solver.owner.len(),
        placed.len(),
        "stale or missing owner entries"
    );
    for (g, text) in placed {
        assert_eq!(solver.owner.get(text), Some(&g), "group {g}");
    }
}

/// The explicit and the recursive search on one input, and the deepest chain
/// the explicit one followed.
fn both_outcomes(
    input: &[u8],
    seed: u64,
    max_depth: usize,
    max_steps: u64,
) -> (Outcome, Outcome, usize) {
    let groups = groups_of(input);
    let mut iterative = Solver::new(&groups, seed, max_steps).unwrap();
    iterative.max_depth = max_depth;
    let result = iterative.solve();
    let deepest = iterative.deepest;
    let iterative = outcome(iterative, result);
    let input = input.to_vec();
    let recursive = on_stack(REFERENCE_STACK, move || {
        let groups = groups_of(&input);
        let mut solver = Solver::new(&groups, seed, max_steps).unwrap();
        solver.max_depth = max_depth;
        let result = solver.solve_recursive();
        outcome(solver, result)
    });
    (iterative, recursive, deepest)
}

#[test]
fn explicit_stack_matches_the_recursive_search_exactly() {
    let alphabet2 = scalars_of(&ALPHA2);
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("93 raw ASCII", singles(raw_ascii().filter(|&b| b != 0x7f))),
        ("94 raw ASCII", singles(raw_ascii())),
        (
            "eight escapes",
            br#"["\b","\t","\n","\f","\r","\"","\\","\/"]"#.to_vec(),
        ),
        ("alphabet 2", one_scalar_strings(&alphabet2)),
        ("alphabet 2 minus 1", one_scalar_strings(&alphabet2[1..])),
        ("two-byte 400", two_byte_range(400)),
    ];
    for (name, doc) in &cases {
        for seed in 0..3 {
            for (max_depth, max_steps) in [
                (MAX_DEPTH, 100_000_000),
                (7, 100_000_000),
                (MAX_DEPTH, 20_000),
            ] {
                let (iterative, recursive, _) = both_outcomes(doc, seed, max_depth, max_steps);
                assert_eq!(
                    iterative, recursive,
                    "{name}: seed {seed}, depth {max_depth}, steps {max_steps}"
                );
            }
        }
    }
}

#[test]
fn explicit_stack_matches_the_recursive_search_at_the_full_depth_limit() {
    // 609 distinct two-byte strings drive both searches to the displacement
    // limit: the explicit stack to 512 frames, the reference to 513 calls.
    let doc = two_byte_range(609);
    let (iterative, recursive, deepest) = both_outcomes(&doc, 0, MAX_DEPTH, 100_000_000);
    assert_eq!(deepest, MAX_DEPTH);
    assert_eq!(iterative.0, Err(Refusal::TooComplex));
    assert_eq!(iterative, recursive);
}

#[test]
fn explicit_stack_matches_the_recursive_search_on_random_documents() {
    // The eight short escapes need a displacement for about one seed in eight.
    // Random neighbours add competition for the shared `/` through `a/` and repeated or
    // multi-scalar strings change the order in which groups are placed.
    let escapes = r#""\b","\t","\n","\f","\r","\"","\\","\/""#;
    let extras = ["x", "y", "xy", "a/", r"\u0061", r"\n\t", r"\b\b", "é", "z"];
    let mut rng = Rng(77);
    let (mut displaced, mut refused) = (0, 0);
    for case in 0..300 {
        let mut doc = format!("[{escapes}");
        for _ in 0..rng.below(5) {
            doc.push_str(&format!(",\"{}\"", extras[rng.below(extras.len())]));
        }
        doc.push(']');
        let (iterative, recursive, deepest) =
            both_outcomes(doc.as_bytes(), case, MAX_DEPTH, 100_000_000);
        assert_eq!(iterative, recursive, "case {case}: {doc}");
        displaced += usize::from(deepest > 0);
        refused += usize::from(iterative.0.is_err());
    }
    assert!(displaced > 20, "few cases displaced a group: {displaced}");
    assert!(refused < 300, "every case was refused");
}

#[test]
fn saturating_the_two_byte_alphabet_maps_it_onto_itself() {
    let alphabet = scalars_of(&ALPHA2);
    assert_eq!(alphabet.len(), 608);
    let doc = one_scalar_strings(&alphabet);
    let originals: HashSet<String> = strings(&doc).into_iter().collect();
    for seed in 0..40 {
        let out = on_stack(128 * 1024, {
            let doc = doc.clone();
            move || run(&doc, seed)
        });
        check(&doc, &out);
        let outputs: HashSet<String> = strings(&out).into_iter().collect();
        assert_eq!(outputs, originals, "a full alphabet maps onto itself");
    }
}

#[test]
fn feasible_inputs_that_need_a_displacement_are_placed_by_the_explicit_stack() {
    // The last of the eight short escapes is blocked whenever the one free
    // pseudonym is its own spelling: about one seed in eight.
    let doc = br#"["\b","\t","\n","\f","\r","\"","\\","\/"]"#;
    let mut chains = 0;
    for seed in 0..200 {
        let (iterative, recursive, deepest) = both_outcomes(doc, seed, MAX_DEPTH, LIMITS.max_steps);
        assert_eq!(iterative.0, Ok(()), "seed {seed}");
        assert_eq!(iterative, recursive, "seed {seed}");
        chains += usize::from(deepest > 0);
    }
    assert!(chains > 10, "displacement was rare or absent: {chains}");
    // Every search, with or without a displacement, leaves a consistent matching.
    let groups = groups_of(doc);
    for seed in 0..200 {
        let mut solver = Solver::new(&groups, seed, LIMITS.max_steps).unwrap();
        solver.solve().unwrap();
        assert_consistent(&solver);
        assert_eq!(solver.owner.len(), groups.len());
    }
}

#[test]
fn six_hundred_and_nine_two_byte_strings_are_refused_on_a_small_stack() {
    let doc = two_byte_range(609);
    for seed in 0..4 {
        let doc = doc.clone();
        let result = on_stack(128 * 1024, move || mask(&doc, seed));
        assert_eq!(result, Err(Refusal::TooComplex), "seed {seed}");
    }
}

#[test]
fn an_exhausted_search_deeper_than_the_default_depth_proves_impossibility() {
    // 609 strings cannot fit 608 two-byte candidates. With the default depth
    // the search is cut and reports a work limit. With room for every group on
    // the chain it exhausts the graph and may say "impossible". Both run on a
    // stack that a recursive search of that depth would overflow.
    let doc = two_byte_range(609);
    let (cut, deepest) = on_stack(128 * 1024, {
        let doc = doc.clone();
        move || {
            let groups = groups_of(&doc);
            let mut solver = Solver::new(&groups, 3, LIMITS.max_steps).unwrap();
            let result = solver.solve();
            (result, solver.deepest)
        }
    });
    assert_eq!(cut, Err(Refusal::TooComplex));
    assert_eq!(deepest, MAX_DEPTH, "the default depth budget was used up");
    let (full, deepest) = on_stack(128 * 1024, move || {
        let groups = groups_of(&doc);
        let mut solver = Solver::new(&groups, 3, LIMITS.max_steps).unwrap();
        solver.max_depth = 100_000;
        let result = solver.solve();
        (result, solver.deepest)
    });
    assert_eq!(full, Err(Refusal::Impossible));
    assert!(deepest > MAX_DEPTH, "{deepest}");
}

#[test]
fn a_depth_budget_cut_is_a_work_limit_never_impossible() {
    // Feasible, but only through a displacement for some seeds. Without room
    // for any displacement the answer is a work limit, never "impossible".
    let doc = br#"["\b","\t","\n","\f","\r","\"","\\","\/"]"#;
    let groups = groups_of(doc);
    let (mut cut, mut placed) = (0, 0);
    for seed in 0..200 {
        let mut solver = Solver::new(&groups, seed, LIMITS.max_steps).unwrap();
        solver.max_depth = 0;
        match solver.solve() {
            Ok(()) => placed += 1,
            Err(Refusal::TooComplex) => {
                assert!(solver.cut);
                cut += 1;
            }
            Err(other) => panic!("seed {seed}: {other:?}"),
        }
        assert_consistent(&solver);
        let mut deep = Solver::new(&groups, seed, LIMITS.max_steps).unwrap();
        assert_eq!(deep.solve(), Ok(()), "seed {seed}");
        assert!(!deep.cut);
    }
    assert!(cut > 0 && placed > 0, "cut {cut}, placed {placed}");
    // One chain link of room is enough for these eight.
    for seed in 0..200 {
        let mut solver = Solver::new(&groups, seed, LIMITS.max_steps).unwrap();
        solver.max_depth = 3;
        assert_eq!(solver.solve(), Ok(()), "seed {seed}");
    }
    // A failed search with no cut is the only "impossible".
    let groups = groups_of(&singles(raw_ascii()));
    let mut solver = Solver::new(&groups, 1, LIMITS.max_steps).unwrap();
    assert_eq!(solver.solve(), Err(Refusal::Impossible));
    assert!(!solver.cut);
    let mut shallow = Solver::new(&groups, 1, LIMITS.max_steps).unwrap();
    shallow.max_depth = 0;
    assert_eq!(shallow.solve(), Err(Refusal::TooComplex));
    assert!(shallow.cut);
}

#[test]
fn the_work_budget_stops_a_long_chain_search_at_the_same_point_as_before() {
    let doc = two_byte_range(609);
    for max_steps in [1, 1_000, 100_000, 1_000_000] {
        let (iterative, recursive, _) = both_outcomes(&doc, 5, MAX_DEPTH, max_steps);
        assert_eq!(iterative.0, Err(Refusal::TooComplex), "{max_steps}");
        assert_eq!(iterative, recursive, "{max_steps}");
    }
}

#[test]
fn a_failed_branch_leaves_every_assignment_unchanged() {
    let doc = singles(raw_ascii());
    let groups = groups_of(&doc);
    let mut solver = Solver::new(&groups, 9, LIMITS.max_steps).unwrap();
    assert_eq!(solver.solve(), Err(Refusal::Impossible));
    // Whatever was placed before the failing group is still a valid matching:
    // distinct pseudonyms, each owned by its own group.
    assert_consistent(&solver);
    let placed: Vec<&Vec<char>> = solver.pseudo.iter().flatten().collect();
    assert_eq!(placed.len(), 93);
    assert_eq!(placed.iter().collect::<HashSet<_>>().len(), 93);
}

#[test]
fn alphabets_have_the_documented_cardinality_and_widths() {
    for (name, ranges, width, count) in [
        ("ALPHA1", &ALPHA1[..], 1, 95),
        ("ALPHA2", &ALPHA2[..], 2, 608),
        ("ALPHA3", &ALPHA3[..], 3, 32_164),
        ("ALPHA4", &ALPHA4[..], 4, 42_720),
    ] {
        let chars = scalars_of(ranges);
        let distinct: HashSet<char> = chars.iter().copied().collect();
        assert_eq!(chars.len(), count, "{name}");
        assert_eq!(distinct.len(), count, "{name} has a repeated scalar");
        assert!(chars.iter().all(|c| c.len_utf8() == width), "{name} width");
        assert_eq!(Ranges::of(ranges).count() as usize, count, "{name}");
    }
    // Raw one-byte slots exclude the quote, backslash, controls and DEL.
    let raw = scalars_of(&RAW1);
    assert_eq!(raw.len(), 93);
    assert!(raw
        .iter()
        .all(|&c| c != '"' && c != '\\' && c >= ' ' && c != '\u{7f}'));
    assert_eq!(scalars_of(&SHORT8).len(), 8);
}

#[test]
fn nth_visits_every_scalar_of_a_set_once_and_nothing_beyond_it() {
    for ranges in [
        &ALPHA1[..],
        &ALPHA2[..],
        &RAW1[..],
        &SHORT8[..],
        &ALPHA4[..],
    ] {
        let set = Ranges::of(ranges);
        let visited: Vec<char> = (0..set.count()).map(|k| set.nth(k).unwrap()).collect();
        let distinct: HashSet<char> = visited.iter().copied().collect();
        assert_eq!(visited.len(), distinct.len());
        let expected: HashSet<char> = scalars_of(ranges).into_iter().collect();
        assert_eq!(distinct, expected);
        assert_eq!(set.nth(set.count()), None);
        assert_eq!(set.nth(u32::MAX), None);
    }
    assert_eq!(Ranges::empty().nth(0), None);
}

#[test]
fn every_allowed_set_is_exact_for_every_form_and_width() {
    // Exhaustive over originals for the one-byte, two-byte and short-escape
    // alphabets: every scalar of each, in every combination of the forms that
    // narrow a set. The three- and four-byte alphabets are too large for that,
    // so only selected originals are tried: the ends of the first three-byte
    // range and of the four-byte range, plus the boundary scalars of each width
    // class, which lie outside every alphabet. For each original tried, the
    // whole candidate set is compared.
    let mut originals: Vec<char> = Vec::new();
    for ranges in [&ALPHA1[..], &ALPHA2[..], &SHORT8[..]] {
        originals.extend(scalars_of(ranges));
    }
    originals.extend([
        '\u{0}', '\u{7f}', '\u{80}', '\u{7ff}', '\u{800}', '\u{d7ff}',
    ]);
    originals.extend(['\u{e000}', '\u{ffff}', '\u{10000}', '\u{10ffff}']);
    originals.extend(['\u{4e00}', '\u{9fff}', '\u{20000}', '\u{2a6df}']);
    let mut widest = 0;
    for original in originals {
        for forms in [0, RAW, SHORT, RAW | SHORT] {
            let set = allowed(forms, original).unwrap();
            widest = widest.max(set.len);
            let base: Vec<char> = if forms & SHORT != 0 {
                scalars_of(&SHORT8)
            } else {
                scalars_of(match original.len_utf8() {
                    1 => &ALPHA1[..],
                    2 => &ALPHA2[..],
                    3 => &ALPHA3[..],
                    _ => &ALPHA4[..],
                })
            };
            let expected: HashSet<char> = base
                .into_iter()
                .filter(|&c| c != original)
                .filter(|&c| {
                    forms & RAW == 0 || original.len_utf8() != 1 || scalars_of(&RAW1).contains(&c)
                })
                .collect();
            let got: HashSet<char> = (0..set.count()).map(|k| set.nth(k).unwrap()).collect();
            assert_eq!(got, expected, "{original:?} forms {forms}");
            assert!(!got.contains(&original));
        }
    }
    assert!(widest <= MAX_RANGES, "{widest}");
}

#[test]
fn range_failures_are_explicit() {
    // Capacity: the seventeenth range is refused, not dropped.
    let mut full = Ranges::empty();
    for n in 0..MAX_RANGES as u32 {
        assert_eq!(full.append((n * 4, n * 4 + 1)), Ok(()));
    }
    assert_eq!(full.append((1000, 1001)), Err(Refusal::Internal));
    assert_eq!(full.len, MAX_RANGES);
    // Ill-formed ranges, which `Ranges::of` turns into a compile-time error.
    for (lo, hi, why) in [
        (5, 4, "reversed"),
        (0xd800, 0xd800, "surrogate"),
        (0x41, 0xd800, "ends in a surrogate"),
        (0xdfff, 0xe000, "starts in a surrogate"),
        (0x41, 0xe000, "spans the surrogates"),
        (0x110000, 0x110000, "beyond Unicode"),
        (0x10ffff, 0x110000, "ends beyond Unicode"),
    ] {
        assert!(!valid(lo, hi), "{why}");
    }
    for (lo, hi) in [
        (0, 0),
        (0x41, 0xd7ff),
        (0xe000, 0xe001),
        (0x10ffff, 0x10ffff),
    ] {
        assert!(valid(lo, hi), "{lo:x}..{hi:x}");
    }
    // Every shipped alphabet is valid, ordered into disjoint ranges.
    for list in [&ALPHA1[..], &ALPHA2, &ALPHA3, &ALPHA4, &RAW1, &SHORT8] {
        assert!(list.iter().all(|&(lo, hi)| valid(lo, hi)));
    }
    // Indices past the end give nothing, and sets work across the surrogate gap.
    let mut set = Ranges::empty();
    set.append((0xe000, 0xe001)).unwrap();
    set.append((0x10ffff, 0x10ffff)).unwrap();
    assert_eq!(set.count(), 3);
    assert_eq!(set.nth(2), Some('\u{10ffff}'));
    assert_eq!(set.nth(3), None);
    assert_eq!(set.intersect(&[(0xe001, 0xe001)]).unwrap().count(), 1);
    assert_eq!(set.without('\u{e000}').unwrap().count(), 2);
    // A derived set that no longer fits is an error, not a silent truncation.
    let mut crowded = Ranges::empty();
    for n in 0..MAX_RANGES as u32 {
        crowded.append((n * 4, n * 4 + 2)).unwrap();
    }
    assert_eq!(crowded.without('\u{1}').err(), Some(Refusal::Internal));
    assert!(
        crowded.without('\u{0}').is_ok(),
        "trimming an end needs no room"
    );
}

#[test]
fn candidates_are_complete_distinct_and_never_the_original() {
    // Two short escapes: 7 * 7 candidates, all of them reachable by index.
    let groups = groups_of(br#"["\b\t"]"#);
    for seed in [0, 1, 99] {
        let mut solver = Solver::new(&groups, seed, LIMITS.max_steps).unwrap();
        assert_eq!(solver.caps[0], 49);
        let seen: HashSet<Vec<char>> = (0..49).map(|k| solver.candidate(0, k).unwrap()).collect();
        let allowed = scalars_of(&SHORT8);
        let expected: HashSet<Vec<char>> = allowed
            .iter()
            .filter(|&&a| a != '\u{8}')
            .flat_map(|&a| {
                allowed
                    .iter()
                    .filter(|&&b| b != '\t')
                    .map(move |&b| vec![a, b])
            })
            .collect();
        assert_eq!(seen, expected, "seed {seed}");
        assert_eq!(
            solver.candidate(0, 49),
            Err(Refusal::Internal),
            "past the end"
        );
        assert_eq!(solver.candidate(0, u64::MAX), Err(Refusal::Internal));
    }
    // A mixed-width string: two-byte then one-byte raw, 607 * 92 candidates.
    let groups = groups_of("[\"ab\u{e9}\"]".as_bytes());
    let mut solver = Solver::new(&groups, 5, LIMITS.max_steps).unwrap();
    assert_eq!(solver.caps[0], 92 * 92 * 607);
    let mut seen = HashSet::new();
    for k in 0..solver.limit(0).min(5000) {
        let candidate = solver.candidate(0, k).unwrap();
        assert!(candidate[0] != 'a' && candidate[1] != 'b' && candidate[2] != '\u{e9}');
        assert!(seen.insert(candidate));
    }
}

#[test]
fn a_position_without_candidates_is_impossible_not_a_panic() {
    // One decoded string spelled raw and as a short escape: only `/` fits both
    // slots, and it is the original.
    let groups = groups_of(br#"["/","\/"]"#);
    assert_eq!(groups.len(), 1);
    assert!(matches!(
        groups[0].candidate_count(),
        Err(Refusal::Impossible)
    ));
    assert!(matches!(
        Solver::new(&groups, 1, 1000),
        Err(Refusal::Impossible)
    ));
}

#[test]
fn the_allowed_cache_never_returns_a_set_for_another_position() {
    let mut cache = AllowedCache::new();
    let keys = [
        (0, 'a'),
        (0, 'a'),
        (RAW, 'a'),
        (RAW, 'b'),
        (SHORT, '\n'),
        (SHORT, '\n'),
        (RAW | SHORT, '\\'),
        (0, 'é'),
        (0, '中'),
        (0, '😀'),
        (0, 'a'),
    ];
    for (forms, original) in keys {
        let want = allowed(forms, original).unwrap();
        let got = cache.get(forms, original).unwrap();
        assert_eq!(got.count(), want.count(), "{forms} {original:?}");
        let both: Vec<_> = (0..want.count())
            .map(|k| (got.nth(k), want.nth(k)))
            .collect();
        assert!(both.iter().all(|(a, b)| a == b), "{forms} {original:?}");
    }
}
