//! Parser oracle: both buffers must fail, or succeed, in the same way.
//!
//! Comparison happens in memory only. Diagnostics are never printed.

use serde_json::error::Category;
use serde_json::{Error, Value};

/// The original and masked buffers do not behave alike under the parser.
#[derive(Debug, PartialEq, Eq)]
pub struct Mismatch;

/// Parse both complete buffers as `serde_json::Value` with default limits.
///
/// Valid/valid passes. Invalid/invalid passes only when both errors are
/// syntax or end-of-input errors with the same category, text, line and
/// column. Every other outcome is a mismatch.
pub fn verify(original: &[u8], masked: &[u8]) -> Result<(), Mismatch> {
    // Each tree is dropped as soon as its parse ends, so only one decoded
    // document is alive at a time. Only the outcome is kept for comparison.
    let first = serde_json::from_slice::<Value>(original).map(drop);
    let second = serde_json::from_slice::<Value>(masked).map(drop);
    match (first, second) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(a), Err(b)) if same_failure(&a, &b) => Ok(()),
        _ => Err(Mismatch),
    }
}

fn same_failure(a: &Error, b: &Error) -> bool {
    let reproducible = matches!(a.classify(), Category::Syntax | Category::Eof);
    reproducible
        && a.classify() == b.classify()
        && a.line() == b.line()
        && a.column() == b.column()
        // Display carries the diagnostic text, so a different message at the
        // same position is still a mismatch.
        && a.to_string() == b.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn err(input: &[u8]) -> Error {
        serde_json::from_slice::<Value>(input).unwrap_err()
    }

    #[test]
    fn valid_pairs_pass() {
        assert_eq!(verify(b"[\"a\", 1]", b"[\"x\", 2]"), Ok(()));
    }

    #[test]
    fn identical_failures_pass() {
        assert_eq!(verify(b"[\"a\",]", b"[\"x\",]"), Ok(()));
        assert_eq!(verify(b"[\"a\"", b"[\"x\""), Ok(()));
        assert_eq!(verify(b"{\"a\" 1}", b"{\"x\" 2}"), Ok(()));
        assert_eq!(verify(b"{\"a\":1 \"b\":2}", b"{\"x\":2 \"x\":2}"), Ok(()));
    }

    #[test]
    fn valid_to_invalid_and_back_is_a_mismatch() {
        assert_eq!(verify(b"[1]", b"[1,]"), Err(Mismatch));
        assert_eq!(verify(b"[1,]", b"[1]"), Err(Mismatch));
        // Out-of-range float: invalid for serde_json, but its masked form is fine.
        assert_eq!(verify(b"[\"a\",1e999]", b"[\"x\",2e000]"), Err(Mismatch));
    }

    #[test]
    fn same_location_different_message_is_a_mismatch() {
        let (a, b) = (b"[1,]".as_slice(), b"[1,x]".as_slice());
        let (ea, eb) = (err(a), err(b));
        assert_eq!((ea.line(), ea.column()), (eb.line(), eb.column()));
        assert_eq!(ea.classify(), eb.classify());
        assert_ne!(ea.to_string(), eb.to_string());
        assert_eq!(verify(a, b), Err(Mismatch));
    }

    #[test]
    fn same_message_at_a_changed_location_is_a_mismatch() {
        let (a, b) = (b"[1,x]".as_slice(), b"[1, x]".as_slice());
        let (ea, eb) = (err(a), err(b));
        assert_eq!(ea.classify(), eb.classify());
        assert_eq!(
            ea.to_string().split(" at ").next(),
            eb.to_string().split(" at ").next()
        );
        assert_ne!((ea.line(), ea.column()), (eb.line(), eb.column()));
        assert_eq!(verify(a, b), Err(Mismatch));
        // A line shift counts too.
        assert_eq!(verify(b"[1,\nx]", b"[1,x]"), Err(Mismatch));
    }

    #[test]
    fn syntax_and_eof_categories_do_not_mix() {
        assert_eq!(err(b"[1").classify(), Category::Eof);
        assert_eq!(err(b"[1,]").classify(), Category::Syntax);
        assert_eq!(verify(b"[1", b"[1,]"), Err(Mismatch));
    }

    #[test]
    fn trailing_content_is_checked() {
        assert_eq!(verify(b"[1] 2", b"[1] 2"), Ok(()));
        assert_eq!(verify(b"[1] 2", b"[1]"), Err(Mismatch));
    }

    #[test]
    fn nesting_limit_is_part_of_the_comparison() {
        let nested = |depth: usize| [vec![b'['; depth], vec![b']'; depth]].concat();
        assert_eq!(verify(&nested(127), &nested(127)), Ok(()));
        // serde_json stops at its recursion limit, so 128 and 129 levels give
        // the same first error. Only scanner coverage makes that acceptable.
        assert_eq!(verify(&nested(128), &nested(129)), Ok(()));
        assert_eq!(verify(&nested(127), &nested(128)), Err(Mismatch));
        assert_eq!(verify(&nested(128), &nested(127)), Err(Mismatch));
    }

    #[test]
    fn non_syntax_categories_are_never_reproducible() {
        // Value parsing cannot produce a Data error, but the guard stays
        // explicit so such an error could never match itself.
        let data = serde_json::from_slice::<u8>(b"\"a\"").unwrap_err();
        assert_eq!(data.classify(), Category::Data);
        assert!(!same_failure(&data, &data));
    }
}
