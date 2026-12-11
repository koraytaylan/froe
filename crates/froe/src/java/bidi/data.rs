//! The Unicode 15.0 bidi data `java.text.Bidi` reads in the pinned image:
//! every code point's `Bidi_Class` (unassigned code points included, as
//! `DerivedBidiClass.txt` defaults them) and the `Bidi_Paired_Bracket`
//! pairs, parsed once from `classes.txt` and `brackets.txt`
//! (`tests/fixtures/clean-room/wp10-bidi/make-bidi-tables.sh`).
//!
//! Spec: `docs/clean-room/spec-java-bidi.md` §2.3. Written clean-room; no
//! JDK or prior-port source consulted.

use std::sync::OnceLock;

/// A `Bidi_Class` value (UAX #9 table 4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[expect(
    clippy::upper_case_acronyms,
    reason = "UAX #9's own class abbreviations, as the rules name them"
)]
pub(crate) enum Class {
    L,
    R,
    AL,
    EN,
    ES,
    ET,
    AN,
    CS,
    NSM,
    BN,
    B,
    S,
    WS,
    ON,
    LRE,
    LRO,
    RLE,
    RLO,
    PDF,
    LRI,
    RLI,
    FSI,
    PDI,
}

impl Class {
    /// Every class, in declaration order.
    pub(crate) const ALL: [Class; 23] = [
        Class::L,
        Class::R,
        Class::AL,
        Class::EN,
        Class::ES,
        Class::ET,
        Class::AN,
        Class::CS,
        Class::NSM,
        Class::BN,
        Class::B,
        Class::S,
        Class::WS,
        Class::ON,
        Class::LRE,
        Class::LRO,
        Class::RLE,
        Class::RLO,
        Class::PDF,
        Class::LRI,
        Class::RLI,
        Class::FSI,
        Class::PDI,
    ];

    /// The class with the UCD short name `name`.
    fn named(name: &str) -> Class {
        let names = [
            "L", "R", "AL", "EN", "ES", "ET", "AN", "CS", "NSM", "BN", "B", "S", "WS", "ON", "LRE",
            "LRO", "RLE", "RLO", "PDF", "LRI", "RLI", "FSI", "PDI",
        ];
        let at = names
            .iter()
            .position(|candidate| *candidate == name)
            .unwrap_or_else(|| panic!("classes.txt: unknown class {name}"));
        Class::ALL[at]
    }

    /// The `Character.DIRECTIONALITY_*` number of the class.
    pub(crate) fn java_directionality(self) -> u8 {
        Class::ALL
            .iter()
            .position(|&class| class == self)
            .expect("every class is in ALL") as u8
    }

    /// LRI, RLI or FSI.
    pub(crate) fn is_isolate_initiator(self) -> bool {
        matches!(self, Class::LRI | Class::RLI | Class::FSI)
    }

    /// The classes rule X9 removes: the embedding and override controls,
    /// PDF and BN.
    pub(crate) fn is_removed_by_x9(self) -> bool {
        matches!(
            self,
            Class::LRE | Class::RLE | Class::LRO | Class::RLO | Class::PDF | Class::BN
        )
    }
}

struct Data {
    /// Runs of a class other than L: `(first, last, class)`, ascending.
    runs: Vec<(u32, u32, Class)>,
    /// `(opening, closing)` bracket pairs, sorted by opening bracket.
    openers: Vec<(u32, u32)>,
    /// The same pairs sorted by closing bracket.
    closers: Vec<(u32, u32)>,
}

static DATA: OnceLock<Data> = OnceLock::new();

fn hex(field: &str) -> u32 {
    u32::from_str_radix(field, 16).expect("bidi data holds hex code points")
}

fn data() -> &'static Data {
    DATA.get_or_init(|| {
        let mut runs = Vec::new();
        for line in include_str!("classes.txt").lines() {
            if line.starts_with('#') || line.is_empty() {
                continue;
            }
            let fields: Vec<&str> = line.split(' ').collect();
            runs.push((hex(fields[0]), hex(fields[1]), Class::named(fields[2])));
        }
        let mut openers = Vec::new();
        for line in include_str!("brackets.txt").lines() {
            if line.starts_with('#') || line.is_empty() {
                continue;
            }
            let (open, close) = line.split_once(' ').expect("brackets.txt: a pair");
            openers.push((hex(open), hex(close)));
        }
        openers.sort_unstable();
        let mut closers = openers.clone();
        closers.sort_unstable_by_key(|&(_, close)| close);
        Data {
            runs,
            openers,
            closers,
        }
    })
}

/// The `Bidi_Class` of a code point (a surrogate-range value is an unpaired
/// unit); L outside the table, values above U+10FFFF included.
pub(crate) fn class(point: u32) -> Class {
    let runs = &data().runs;
    let at = runs.partition_point(|&(_, last, _)| last < point);
    match runs.get(at) {
        Some(&(first, _, class)) if first <= point => class,
        _ => Class::L,
    }
}

/// A bracket's identity for pairing: U+2329 and U+232A stand for their
/// canonical equivalents U+3008 and U+3009 (UAX #9 BD16).
fn canonical(point: u32) -> u32 {
    match point {
        0x2329 => 0x3008,
        0x232A => 0x3009,
        other => other,
    }
}

/// The paired bracket's key when `point` is an opening bracket: the
/// canonical form of its closing bracket.
pub(crate) fn opening_key(point: u32) -> Option<u32> {
    let openers = &data().openers;
    openers
        .binary_search_by_key(&point, |&(open, _)| open)
        .ok()
        .map(|at| canonical(openers[at].1))
}

/// The key a closing bracket matches an opening one with, when `point` is
/// a closing bracket.
pub(crate) fn closing_key(point: u32) -> Option<u32> {
    let closers = &data().closers;
    closers
        .binary_search_by_key(&point, |&(_, close)| close)
        .ok()
        .map(|_| canonical(point))
}

/// Every `(opening, closing)` pair of the table, for the tests.
#[cfg(test)]
pub(crate) fn bracket_pairs() -> &'static [(u32, u32)] {
    &data().openers
}
