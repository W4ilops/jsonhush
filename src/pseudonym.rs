//! Opt-in mode: per-run consistent, collision-free string pseudonyms.
//!
//! The scanner runs first and decides what is accepted, so every scanner
//! refusal and every byte outside string bodies is unchanged. This module then
//! replaces the body of every string, keys included, as follows.
//!
//! * Equality is equality of decoded scalar sequences, with no normalisation.
//!   Raw text, short escapes, `\uXXXX` and surrogate pairs that decode alike
//!   are one string. Distinct decoded strings get distinct pseudonyms.
//! * A pseudonym has the same number of scalars as its original. Every scalar
//!   differs from the original at that position and has the same UTF-8 length.
//! * Every scalar keeps its source form and byte width, so offsets and parser
//!   diagnostics line up exactly as in the default mode. A slot written raw holds a raw
//!   scalar, a short escape holds a short escape, `\u` holds `\u`, a pair holds
//!   a pair. All spellings of one string share one pseudonym, so each scalar
//!   must be writable in every spelling that occurs for it.
//! * Candidates are drawn from fixed alphabets (see `allowed`), starting at a
//!   position derived from a per-run seed. The assignment is an exact
//!   bipartite matching (augmenting paths), not a greedy pass: it fails only
//!   when no assignment exists or a stated limit is reached.
//! * Nothing is stored between runs.

use crate::scan::{self, Reject};
use std::collections::hash_map::RandomState;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::hash::BuildHasher;
use std::ops::Range;

#[cfg(test)]
mod tests;

/// Source forms of one scalar inside a string body.
const RAW: u8 = 1;
const SHORT: u8 = 2;
const UNIT: u8 = 4;
const PAIR: u8 = 8;

/// Longest chain of displaced strings one placement may follow. A deeper
/// search is cut off and reported as a work limit, never as "impossible".
const MAX_DEPTH: usize = 512;

/// Resource limits. Exceeding one is a refusal.
#[derive(Debug, Clone, Copy)]
struct Limits {
    /// Distinct decoded strings.
    max_groups: usize,
    /// Source bytes in any one string body, checked before the body is decoded.
    max_body_bytes: usize,
    /// Decoded scalars summed over the distinct strings.
    max_scalars: usize,
    /// Candidate-generation work, in scalars.
    max_steps: u64,
}

const LIMITS: Limits = Limits {
    max_groups: 1 << 18,
    max_body_bytes: 1 << 22,
    max_scalars: 1 << 22,
    max_steps: 100_000_000,
};

/// Why pseudonym mode refused an input. Messages are fixed text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The scanner refused the input.
    Scan(Reject),
    /// No assignment of distinct pseudonyms satisfies the constraints.
    Impossible,
    /// More distinct strings than the memory limit allows.
    TooManyStrings,
    /// One string body is longer than the memory limit allows.
    StringTooLong,
    /// The distinct strings hold more scalars than the memory limit allows.
    TooManyScalars,
    /// The search for an assignment hit its work or depth limit.
    TooComplex,
    /// An internal consistency check failed. Unreachable by construction.
    Internal,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refusal::Scan(reject) => write!(f, "{reject}"),
            Refusal::Impossible => f.write_str("pseudonym constraints cannot be satisfied"),
            Refusal::TooManyStrings => f.write_str("too many distinct strings for pseudonyms"),
            Refusal::StringTooLong => f.write_str("a string body is too long for pseudonyms"),
            Refusal::TooManyScalars => {
                f.write_str("distinct strings hold too many characters for pseudonyms")
            }
            Refusal::TooComplex => f.write_str("pseudonym assignment exceeded its work limit"),
            Refusal::Internal => f.write_str("internal pseudonym check failed"),
        }
    }
}

/// A seed for one run, taken from `RandomState`, whose keys the standard
/// library draws from the operating system, so no dependency is needed.
pub fn fresh_seed() -> u64 {
    RandomState::new().hash_one(0u8)
}

/// Mask `input` with pseudonyms, returning a buffer of identical length.
/// Nothing is returned unless the finished buffer passed `verify`.
pub fn mask(input: &[u8], seed: u64) -> Result<Vec<u8>, Refusal> {
    mask_with(input, seed, LIMITS)
}

fn mask_with(input: &[u8], seed: u64, limits: Limits) -> Result<Vec<u8>, Refusal> {
    let mut out = scan::mask(input).map_err(Refusal::Scan)?;
    let bodies = string_bodies(input).ok_or(Refusal::Internal)?;
    let (groups, owner_of) = collect(input, &bodies, &limits)?;
    let pseudo = assign(&groups, seed, limits.max_steps)?;
    apply(input, &mut out, &bodies, &owner_of, &pseudo)?;
    verify(input, &out, &bodies, &owner_of, &groups, &pseudo)?;
    if out.len() != input.len() || out == input {
        return Err(Refusal::Internal);
    }
    Ok(out)
}

/// One decoded scalar and how it is written.
struct Piece {
    c: char,
    form: u8,
    len: u8,
}

/// Body ranges (between the quotes) of every string. The scanner has accepted
/// the buffer, so every string ends; `None` means that assumption failed.
fn string_bodies(buf: &[u8]) -> Option<Vec<Range<usize>>> {
    let mut bodies = Vec::new();
    let mut i = 0;
    while i < buf.len() {
        if buf[i] != b'"' {
            i += 1;
            continue;
        }
        let mut j = i + 1;
        while j < buf.len() && buf[j] != b'"' {
            j += if buf[j] == b'\\' { 2 } else { 1 };
        }
        if j >= buf.len() {
            return None;
        }
        bodies.push(i + 1..j);
        i = j + 1;
    }
    Some(bodies)
}

/// Decode a string body scalar by scalar, keeping each scalar's source form.
fn pieces(body: &[u8]) -> Option<Vec<Piece>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < body.len() {
        let b = body[i];
        let piece = if b == b'\\' {
            escape_piece(body, i)?
        } else {
            let len: u8 = match b {
                0x20..=0x7f => 1,
                0xc2..=0xdf => 2,
                0xe0..=0xef => 3,
                0xf0..=0xf4 => 4,
                _ => return None,
            };
            let bytes = body.get(i..i + usize::from(len))?;
            let c = std::str::from_utf8(bytes).ok()?.chars().next()?;
            Piece { c, form: RAW, len }
        };
        i += usize::from(piece.len);
        out.push(piece);
    }
    Some(out)
}

fn escape_piece(body: &[u8], i: usize) -> Option<Piece> {
    let short = |c: char| {
        Some(Piece {
            c,
            form: SHORT,
            len: 2,
        })
    };
    match *body.get(i + 1)? {
        b'"' => short('"'),
        b'\\' => short('\\'),
        b'/' => short('/'),
        b'b' => short('\u{8}'),
        b'f' => short('\u{c}'),
        b'n' => short('\n'),
        b'r' => short('\r'),
        b't' => short('\t'),
        b'u' => {
            let unit = hex4(body, i + 2)?;
            if (0xd800..0xdc00).contains(&unit) {
                if body.get(i + 6..i + 8) != Some(b"\\u") {
                    return None;
                }
                let low = hex4(body, i + 8)?;
                if !(0xdc00..0xe000).contains(&low) {
                    return None;
                }
                let c = char::from_u32(0x10000 + ((unit - 0xd800) << 10) + (low - 0xdc00))?;
                Some(Piece {
                    c,
                    form: PAIR,
                    len: 12,
                })
            } else {
                Some(Piece {
                    c: char::from_u32(unit)?,
                    form: UNIT,
                    len: 6,
                })
            }
        }
        _ => None,
    }
}

fn hex4(body: &[u8], at: usize) -> Option<u32> {
    let digits = body.get(at..at + 4)?;
    digits
        .iter()
        .try_fold(0u32, |acc, &d| Some(acc * 16 + char::from(d).to_digit(16)?))
}

/// All spellings of one decoded string.
struct Group {
    decoded: Vec<char>,
    /// Per scalar, which of `RAW` and `SHORT` some spelling of it uses.
    forms: Vec<u8>,
}

impl Group {
    /// Number of distinct candidates, saturating. `Impossible` when some
    /// position has no candidate at all.
    fn candidate_count(&self) -> Result<u64, Refusal> {
        let mut count = 1u64;
        let mut sets = AllowedCache::new();
        for (&original, &forms) in self.decoded.iter().zip(&self.forms) {
            match sets.get(forms, original)?.count() {
                0 => return Err(Refusal::Impossible),
                n => count = count.saturating_mul(u64::from(n)),
            }
        }
        Ok(count)
    }
}

/// Group every string occurrence by its decoded scalars. Returns the groups and,
/// for each occurrence in order, the index of its group.
fn collect(
    input: &[u8],
    bodies: &[Range<usize>],
    limits: &Limits,
) -> Result<(Vec<Group>, Vec<usize>), Refusal> {
    let mut index: HashMap<Vec<char>, usize> = HashMap::new();
    let mut forms: Vec<Vec<u8>> = Vec::new();
    let mut owner_of = Vec::with_capacity(bodies.len());
    let mut scalars = 0usize;
    for body in bodies {
        // Checked on the source bytes, before anything is decoded.
        if body.len() > limits.max_body_bytes {
            return Err(Refusal::StringTooLong);
        }
        let ps = pieces(&input[body.clone()]).ok_or(Refusal::Internal)?;
        let key: Vec<char> = ps.iter().map(|p| p.c).collect();
        let id = match index.get(&key) {
            Some(&id) => id,
            None => {
                if forms.len() >= limits.max_groups {
                    return Err(Refusal::TooManyStrings);
                }
                if scalars + key.len() > limits.max_scalars {
                    return Err(Refusal::TooManyScalars);
                }
                scalars += key.len();
                let id = forms.len();
                forms.push(vec![0; key.len()]);
                index.insert(key, id);
                id
            }
        };
        for (slot, p) in forms[id].iter_mut().zip(&ps) {
            *slot |= p.form & (RAW | SHORT);
        }
        owner_of.push(id);
    }
    let mut decoded = vec![Vec::new(); forms.len()];
    for (key, id) in index {
        decoded[id] = key;
    }
    let groups = decoded
        .into_iter()
        .zip(forms)
        .map(|(decoded, forms)| Group { decoded, forms })
        .collect();
    Ok((groups, owner_of))
}

/// Capacity of `Ranges`. The widest set, printable ASCII cut by the raw-slot
/// alphabet and then by one original, has ten ranges.
const MAX_RANGES: usize = 16;

/// A range `lo..=hi` that holds only Unicode scalar values: `lo <= hi`, both
/// ends are scalars, and the surrogates are not spanned, so that `nth` can rely
/// on `lo + k` being a scalar for every `k` inside it.
const fn valid(lo: u32, hi: u32) -> bool {
    let spans_surrogates = lo < 0xd800 && hi > 0xdfff;
    lo <= hi && char::from_u32(lo).is_some() && char::from_u32(hi).is_some() && !spans_surrogates
}

/// A short ordered list of inclusive ranges of Unicode scalar values.
#[derive(Clone, Copy)]
struct Ranges {
    items: [(u32, u32); MAX_RANGES],
    len: usize,
}

impl Ranges {
    const fn empty() -> Self {
        Ranges {
            items: [(0, 0); MAX_RANGES],
            len: 0,
        }
    }

    /// Build a set from constant ranges. Evaluated at compile time for the
    /// alphabets below, so an ill-formed or oversized list fails the build.
    const fn of(list: &[(u32, u32)]) -> Self {
        assert!(list.len() <= MAX_RANGES, "too many ranges");
        let mut ranges = Ranges::empty();
        let mut i = 0;
        while i < list.len() {
            let (lo, hi) = list[i];
            assert!(valid(lo, hi), "ill-formed range");
            ranges.items[i] = (lo, hi);
            i += 1;
        }
        ranges.len = list.len();
        ranges
    }

    /// Append a sub-range of a range that is already `valid`, as `intersect`
    /// and `without` do. Refused when the list is full.
    fn append(&mut self, range: (u32, u32)) -> Result<(), Refusal> {
        if self.len == MAX_RANGES {
            return Err(Refusal::Internal);
        }
        self.items[self.len] = range;
        self.len += 1;
        Ok(())
    }

    fn iter(&self) -> impl Iterator<Item = (u32, u32)> + '_ {
        self.items[..self.len].iter().copied()
    }

    fn count(&self) -> u32 {
        self.iter().map(|(lo, hi)| hi - lo + 1).sum()
    }

    /// The `k`-th scalar, counting through the ranges in order. `None` when
    /// `k >= count()`.
    fn nth(&self, mut k: u32) -> Option<char> {
        for (lo, hi) in self.iter() {
            let size = hi - lo + 1;
            if k < size {
                return char::from_u32(lo + k);
            }
            k -= size;
        }
        None
    }

    fn intersect(&self, other: &[(u32, u32)]) -> Result<Ranges, Refusal> {
        let mut ranges = Ranges::empty();
        for (lo, hi) in self.iter() {
            for &(other_lo, other_hi) in other {
                let (a, b) = (lo.max(other_lo), hi.min(other_hi));
                if a <= b {
                    ranges.append((a, b))?;
                }
            }
        }
        Ok(ranges)
    }

    fn without(&self, c: char) -> Result<Ranges, Refusal> {
        let x = c as u32;
        let mut ranges = Ranges::empty();
        for (lo, hi) in self.iter() {
            if x < lo || x > hi {
                ranges.append((lo, hi))?;
                continue;
            }
            if x > lo {
                ranges.append((lo, x - 1))?;
            }
            if x < hi {
                ranges.append((x + 1, hi))?;
            }
        }
        Ok(ranges)
    }
}

/// Printable ASCII, letters and digits first. 95 scalars.
const ALPHA1: [(u32, u32); 7] = [
    (0x61, 0x7a),
    (0x41, 0x5a),
    (0x30, 0x39),
    (0x20, 0x2f),
    (0x3a, 0x40),
    (0x5b, 0x60),
    (0x7b, 0x7e),
];
/// Latin, Greek, Cyrillic, Hebrew and Arabic letters of two UTF-8 bytes. 608.
const ALPHA2: [(u32, u32); 8] = [
    (0xc0, 0xd6),
    (0xd8, 0xf6),
    (0xf8, 0x2af),
    (0x3b1, 0x3c9),
    (0x430, 0x44f),
    (0x5d0, 0x5ea),
    (0x627, 0x63a),
    (0x641, 0x64a),
];
/// CJK ideographs and Hangul syllables of three UTF-8 bytes. 32,164.
const ALPHA3: [(u32, u32); 2] = [(0x4e00, 0x9fff), (0xac00, 0xd7a3)];
/// CJK extension B ideographs of four UTF-8 bytes. 42,720.
const ALPHA4: [(u32, u32); 1] = [(0x20000, 0x2a6df)];
/// What a raw one-byte slot may hold: no quote, backslash, control or DEL.
const RAW1: [(u32, u32); 3] = [(0x20, 0x21), (0x23, 0x5b), (0x5d, 0x7e)];
/// What a short escape can write: `\b \t \n \f \r \" / \\`.
const SHORT8: [(u32, u32); 5] = [
    (0x8, 0xa),
    (0xc, 0xd),
    (0x22, 0x22),
    (0x2f, 0x2f),
    (0x5c, 0x5c),
];

static ALPHABET: [Ranges; 4] = [
    Ranges::of(&ALPHA1),
    Ranges::of(&ALPHA2),
    Ranges::of(&ALPHA3),
    Ranges::of(&ALPHA4),
];
static SHORT_ESCAPES: Ranges = Ranges::of(&SHORT8);

/// Scalars a position may take: the alphabet for the original's UTF-8 length,
/// cut down to what every spelling of it can hold, without the original.
/// `forms` holds the `RAW` and `SHORT` bits of the spellings seen. `\u` and
/// pair slots hold every scalar of the alphabets, so they add no limit.
fn allowed(forms: u8, original: char) -> Result<Ranges, Refusal> {
    let len = original.len_utf8();
    let base = if forms & SHORT != 0 {
        SHORT_ESCAPES
    } else {
        ALPHABET[len - 1]
    };
    let base = if forms & RAW != 0 && len == 1 {
        base.intersect(&RAW1)?
    } else {
        base
    };
    base.without(original)
}

/// `allowed` for consecutive positions of one string. Text repeats scalars, and
/// a long string would otherwise rebuild the same set for every position.
struct AllowedCache {
    last: Option<((u8, char), Ranges)>,
}

impl AllowedCache {
    fn new() -> Self {
        AllowedCache { last: None }
    }

    fn get(&mut self, forms: u8, original: char) -> Result<&Ranges, Refusal> {
        let hit = matches!(&self.last, Some((key, _)) if *key == (forms, original));
        if !hit {
            self.last = Some(((forms, original), allowed(forms, original)?));
        }
        match &self.last {
            Some((_, set)) => Ok(set),
            None => Err(Refusal::Internal),
        }
    }
}

fn mix(value: u64) -> u64 {
    let mut z = value.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// One level of the displacement search: `group` found every candidate taken
/// and is moving the owners of its candidates away, one at a time.
struct Frame {
    group: usize,
    /// Number of candidates of `group` that are examined.
    limit: u64,
    /// Index of the next candidate to examine.
    next: u64,
    /// The candidate whose owner is being moved. `group` takes it once that
    /// owner has found another pseudonym.
    claimed: Option<Vec<char>>,
}

/// How entering or continuing a group ended.
enum Step {
    /// The group has a pseudonym.
    Placed,
    /// No placement was found in this branch, or the depth limit was reached.
    Failed,
    /// The group pushed a frame, or its frame has more candidates to try.
    Pending,
}

struct Solver<'a> {
    groups: &'a [Group],
    seed: u64,
    /// Candidates per group (saturating product of the position counts).
    caps: Vec<u64>,
    pseudo: Vec<Option<Vec<char>>>,
    owner: HashMap<Vec<char>, usize>,
    /// Round in which a group was last displaced, to visit each group once.
    stamp: Vec<u32>,
    round: u32,
    steps: u64,
    max_steps: u64,
    max_depth: usize,
    /// Set when a search was cut at `max_depth`: a failure is then not proof
    /// that no assignment exists.
    cut: bool,
    /// Deepest displacement chain followed, for tests.
    #[cfg(test)]
    deepest: usize,
}

impl<'a> Solver<'a> {
    fn new(groups: &'a [Group], seed: u64, max_steps: u64) -> Result<Self, Refusal> {
        let caps = groups
            .iter()
            .map(Group::candidate_count)
            .collect::<Result<_, _>>()?;
        Ok(Solver {
            groups,
            seed,
            caps,
            pseudo: vec![None; groups.len()],
            owner: HashMap::new(),
            stamp: vec![0; groups.len()],
            round: 0,
            steps: 0,
            max_steps,
            max_depth: MAX_DEPTH,
            cut: false,
            #[cfg(test)]
            deepest: 0,
        })
    }

    /// Give every group a pseudonym, most constrained groups first. Ties keep
    /// the order of first appearance.
    fn solve(&mut self) -> Result<(), Refusal> {
        let mut order: Vec<usize> = (0..self.groups.len()).collect();
        order.sort_by_key(|&g| self.caps[g]);
        for g in order {
            self.round += 1;
            if !self.place(g)? {
                return Err(if self.cut {
                    Refusal::TooComplex
                } else {
                    Refusal::Impossible
                });
            }
        }
        Ok(())
    }

    fn into_assignment(self) -> Result<Vec<Vec<char>>, Refusal> {
        self.pseudo
            .into_iter()
            .map(|p| p.ok_or(Refusal::Internal))
            .collect()
    }

    /// Candidates examined per group. A group with at least as many candidates
    /// as there are groups can never be blocked, so looking at that many is
    /// exact: if any assignment exists, one exists inside this prefix.
    fn limit(&self, g: usize) -> u64 {
        self.caps[g].min(self.groups.len() as u64)
    }

    /// The `k`-th candidate of group `g`. The sequence starts at a random
    /// point of the candidate space (random digits per position) and counts
    /// upward with carry, so `k < caps[g]` gives distinct candidates.
    fn candidate(&mut self, g: usize, k: u64) -> Result<Vec<char>, Refusal> {
        if k >= self.caps[g] {
            return Err(Refusal::Internal);
        }
        let groups = self.groups;
        let group = &groups[g];
        self.steps += group.decoded.len() as u64 + 1;
        if self.steps > self.max_steps {
            return Err(Refusal::TooComplex);
        }
        let mut carry = k;
        let mut out = Vec::with_capacity(group.decoded.len());
        let mut sets = AllowedCache::new();
        for (i, (&original, &forms)) in group.decoded.iter().zip(&group.forms).enumerate() {
            let set = sets.get(forms, original)?;
            let count = u64::from(set.count());
            if count == 0 {
                return Err(Refusal::Impossible);
            }
            let start = mix(mix(self.seed ^ g as u64) ^ i as u64) % count;
            let value = start + carry;
            let digit = u32::try_from(value % count).map_err(|_| Refusal::Internal)?;
            out.push(set.nth(digit).ok_or(Refusal::Internal)?);
            carry = value / count;
        }
        Ok(out)
    }

    fn put(&mut self, g: usize, candidate: Vec<char>) {
        if let Some(old) = self.pseudo[g].take() {
            self.owner.remove(&old);
        }
        self.owner.insert(candidate.clone(), g);
        self.pseudo[g] = Some(candidate);
    }

    /// Give group `root` a pseudonym, moving other groups along an augmenting
    /// path if every candidate of `root` is taken. `Ok(false)` means no path.
    ///
    /// This is a depth-first search over displaced groups, kept on an explicit
    /// stack of at most `max_depth` frames. A recursive search would use stack
    /// proportional to the chain length, which input alone can make hundreds
    /// of frames long. Nothing is modified until a chain ends in a free
    /// candidate; a failed branch leaves every assignment as it was.
    fn place(&mut self, root: usize) -> Result<bool, Refusal> {
        let mut stack: Vec<Frame> = Vec::new();
        let mut step = self.enter(root, &mut stack)?;
        loop {
            let placed = match step {
                Step::Pending => {
                    step = self.advance(&mut stack)?;
                    continue;
                }
                Step::Placed => true,
                Step::Failed => false,
            };
            let Some(parent) = stack.last_mut() else {
                return Ok(placed);
            };
            if placed {
                let claimed = parent.claimed.take().ok_or(Refusal::Internal)?;
                let group = parent.group;
                stack.pop();
                self.put(group, claimed);
                step = Step::Placed;
            } else {
                parent.claimed = None;
                step = Step::Pending;
            }
        }
    }

    /// Start placing `g`: take a free candidate if there is one. Otherwise push
    /// a frame for it, unless the stack is already `max_depth` deep.
    fn enter(&mut self, g: usize, stack: &mut Vec<Frame>) -> Result<Step, Refusal> {
        let limit = self.limit(g);
        for k in 0..limit {
            let candidate = self.candidate(g, k)?;
            if !self.owner.contains_key(&candidate) {
                self.put(g, candidate);
                return Ok(Step::Placed);
            }
        }
        if stack.len() >= self.max_depth {
            self.cut = true;
            return Ok(Step::Failed);
        }
        stack.push(Frame {
            group: g,
            limit,
            next: 0,
            claimed: None,
        });
        #[cfg(test)]
        {
            self.deepest = self.deepest.max(stack.len());
        }
        Ok(Step::Pending)
    }

    /// Continue the top frame: claim the next candidate whose owner has not
    /// been visited this round and try to place that owner. `Step::Failed` when
    /// the frame has no candidates left.
    fn advance(&mut self, stack: &mut Vec<Frame>) -> Result<Step, Refusal> {
        let frame = stack.last_mut().ok_or(Refusal::Internal)?;
        while frame.next < frame.limit {
            let candidate = self.candidate(frame.group, frame.next)?;
            frame.next += 1;
            let Some(&other) = self.owner.get(&candidate) else {
                continue;
            };
            if self.stamp[other] == self.round {
                continue;
            }
            self.stamp[other] = self.round;
            frame.claimed = Some(candidate);
            return self.enter(other, stack);
        }
        stack.pop();
        Ok(Step::Failed)
    }
}

/// One pseudonym per group, all distinct, in group order.
fn assign(groups: &[Group], seed: u64, max_steps: u64) -> Result<Vec<Vec<char>>, Refusal> {
    let mut solver = Solver::new(groups, seed, max_steps)?;
    solver.solve()?;
    solver.into_assignment()
}

fn short_letter(c: char) -> Option<u8> {
    match c {
        '"' => Some(b'"'),
        '\\' => Some(b'\\'),
        '/' => Some(b'/'),
        '\u{8}' => Some(b'b'),
        '\u{c}' => Some(b'f'),
        '\n' => Some(b'n'),
        '\r' => Some(b'r'),
        '\t' => Some(b't'),
        _ => None,
    }
}

/// Write `\uXXXX` (lower-case hex) for one UTF-16 code unit into `buf[..6]`.
fn put_unit(buf: &mut [u8], unit: u16) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    buf[0] = b'\\';
    buf[1] = b'u';
    for (n, shift) in [12, 8, 4, 0].into_iter().enumerate() {
        buf[2 + n] = HEX[usize::from(unit >> shift & 0xf)];
    }
}

/// Spell `c` in `form`, returning the number of bytes written to `buf`.
fn render(c: char, form: u8, buf: &mut [u8; 12]) -> Option<usize> {
    match form {
        RAW => Some(c.encode_utf8(&mut buf[..4]).len()),
        SHORT => {
            buf[0] = b'\\';
            buf[1] = short_letter(c)?;
            Some(2)
        }
        UNIT => {
            put_unit(buf, u16::try_from(u32::from(c)).ok()?);
            Some(6)
        }
        PAIR => {
            let mut units = [0u16; 2];
            if c.encode_utf16(&mut units).len() != 2 {
                return None;
            }
            put_unit(&mut buf[..6], units[0]);
            put_unit(&mut buf[6..], units[1]);
            Some(12)
        }
        _ => None,
    }
}

/// Overwrite every string body of `out` (the default mask of `input`) with the
/// pseudonym of its group, spelled like the original.
fn apply(
    input: &[u8],
    out: &mut [u8],
    bodies: &[Range<usize>],
    owner_of: &[usize],
    pseudo: &[Vec<char>],
) -> Result<(), Refusal> {
    for (body, &g) in bodies.iter().zip(owner_of) {
        let ps = pieces(&input[body.clone()]).ok_or(Refusal::Internal)?;
        let target = &pseudo[g];
        if ps.len() != target.len() {
            return Err(Refusal::Internal);
        }
        let mut at = body.start;
        for (piece, &c) in ps.iter().zip(target) {
            let mut buf = [0u8; 12];
            let len = render(c, piece.form, &mut buf).ok_or(Refusal::Internal)?;
            if len != usize::from(piece.len) {
                return Err(Refusal::Internal);
            }
            out[at..at + len].copy_from_slice(&buf[..len]);
            at += len;
        }
    }
    Ok(())
}

/// Decode every occurrence of the output again and compare with the input and
/// the assignment, in both directions:
///
/// * the decoded input of an occurrence is its group's string, and the
///   decoded output is its group's pseudonym;
/// * no two groups share a decoded string, and no two share a pseudonym.
///
/// Together these give: two occurrences are equal before masking exactly when
/// they are equal after. Spelling form, source width and UTF-8 length of every
/// scalar, and that every scalar changed, are checked as well.
fn verify(
    input: &[u8],
    out: &[u8],
    bodies: &[Range<usize>],
    owner_of: &[usize],
    groups: &[Group],
    pseudo: &[Vec<char>],
) -> Result<(), Refusal> {
    if input.len() != out.len() || string_bodies(out).as_deref() != Some(bodies) {
        return Err(Refusal::Internal);
    }
    let mut plain_seen: HashSet<&[char]> = HashSet::new();
    let mut pseudo_seen: HashSet<&[char]> = HashSet::new();
    for (group, text) in groups.iter().zip(pseudo) {
        if !plain_seen.insert(group.decoded.as_slice()) || !pseudo_seen.insert(text.as_slice()) {
            return Err(Refusal::Internal);
        }
    }
    for (body, &g) in bodies.iter().zip(owner_of) {
        let before = pieces(&input[body.clone()]).ok_or(Refusal::Internal)?;
        let after = pieces(&out[body.clone()]).ok_or(Refusal::Internal)?;
        let (plain, text) = (&groups[g].decoded, &pseudo[g]);
        if before.len() != plain.len() || after.len() != text.len() || before.len() != after.len() {
            return Err(Refusal::Internal);
        }
        for (i, (p, q)) in before.iter().zip(&after).enumerate() {
            let sound = p.c == plain[i]
                && q.c == text[i]
                && p.form == q.form
                && p.len == q.len
                && p.c != q.c
                && p.c.len_utf8() == q.c.len_utf8();
            if !sound {
                return Err(Refusal::Internal);
            }
        }
    }
    Ok(())
}
