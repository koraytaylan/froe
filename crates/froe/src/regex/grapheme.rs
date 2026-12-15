//! Extended grapheme clusters as Java 21's `\X` and `\b{g}` see them
//! (spec §7.4): UAX #29 (Unicode 15.0) without rule `GB9c`, over a
//! classification of every code point that was dumped from the pinned
//! image by probe rather than read from `GraphemeBreakProperty.txt`
//! (`data/graph.txt`; `RegexDataProbe graph`).
//!
//! Two observations shape the rules below. `SpacingMark` and `Extend` answer
//! identically in every context the probe tried, GB11 included, so they
//! are one class here. GB11 (an emoji ZWJ sequence) joins only when the
//! cluster's first code point is `Extended_Pictographic`.
//!
//! Written clean-room; no JDK or prior-port source consulted.

use std::sync::OnceLock;

/// A code point's grapheme-break class in Java's eyes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    Other,
    Control,
    CarriageReturn,
    LineFeed,
    /// `Extend` and `SpacingMark`.
    Extend,
    ZeroWidthJoiner,
    RegionalIndicator,
    Prepend,
    Pictographic,
    LeadingJamo,
    VowelJamo,
    TrailingJamo,
    SyllableLv,
    SyllableLvt,
}

const TABLE: &str = include_str!("data/graph.txt");

fn runs() -> &'static [(u32, u32, Class)] {
    static RUNS: OnceLock<Vec<(u32, u32, Class)>> = OnceLock::new();
    RUNS.get_or_init(|| {
        TABLE
            .lines()
            .filter_map(|line| {
                let mut fields = line.split(' ');
                let start = u32::from_str_radix(fields.next()?, 16).ok()?;
                let end = u32::from_str_radix(fields.next()?, 16).ok()?;
                let class = match fields.next()? {
                    "C" => Class::Control,
                    "R" => Class::CarriageReturn,
                    "N" => Class::LineFeed,
                    "E" => Class::Extend,
                    "Z" => Class::ZeroWidthJoiner,
                    "I" => Class::RegionalIndicator,
                    "B" => Class::Prepend,
                    "P" => Class::Pictographic,
                    "L" => Class::LeadingJamo,
                    "V" => Class::VowelJamo,
                    "T" => Class::TrailingJamo,
                    "S" => Class::SyllableLv,
                    "X" => Class::SyllableLvt,
                    _ => Class::Other,
                };
                Some((start, end, class))
            })
            .collect()
    })
}

fn class_of(point: u32) -> Class {
    let runs = runs();
    let after = runs.partition_point(|run| run.0 <= point);
    match after.checked_sub(1).map(|at| runs[at]) {
        Some((_, end, class)) if point <= end => class,
        _ => Class::Other,
    }
}

/// The code point at `at` (a pair read whole) and its length in units.
pub(super) fn code_point_at(text: &[u16], at: usize) -> (u32, usize) {
    let unit = u32::from(text[at]);
    if (0xD800..0xDC00).contains(&unit)
        && let Some(&next) = text.get(at + 1)
        && (0xDC00..0xE000).contains(&next)
    {
        let point = 0x1_0000 + ((unit - 0xD800) << 10) + (u32::from(next) - 0xDC00);
        return (point, 2);
    }
    (unit, 1)
}

/// Whether no cluster boundary falls between `before` and `after`.
fn joins(before: Class, after: Class, cluster: &ClusterState) -> bool {
    use Class::{
        CarriageReturn, Control, Extend, LeadingJamo, LineFeed, Pictographic, Prepend,
        RegionalIndicator, SyllableLv, SyllableLvt, TrailingJamo, VowelJamo, ZeroWidthJoiner,
    };
    match (before, after) {
        (CarriageReturn, LineFeed) => true,
        (Control | CarriageReturn | LineFeed, _) | (_, Control | CarriageReturn | LineFeed) => {
            false
        }
        (LeadingJamo, LeadingJamo | VowelJamo | SyllableLv | SyllableLvt)
        | (SyllableLv | VowelJamo, VowelJamo | TrailingJamo)
        | (SyllableLvt | TrailingJamo, TrailingJamo)
        | (_, Extend | ZeroWidthJoiner)
        | (Prepend, _) => true,
        (ZeroWidthJoiner, Pictographic) => cluster.first == Pictographic,
        (RegionalIndicator, RegionalIndicator) => cluster.regional_indicators % 2 == 1,
        _ => false,
    }
}

struct ClusterState {
    first: Class,
    regional_indicators: usize,
}

fn walk_cluster(
    text: &[u16],
    start: usize,
    mut on_point: impl FnMut(u32, usize, bool) -> bool,
) -> usize {
    let (point, length) = code_point_at(text, start);
    let first = class_of(point);
    let mut cluster = ClusterState {
        first,
        regional_indicators: usize::from(first == Class::RegionalIndicator),
    };
    let mut before = first;
    let mut at = start + length;
    if !on_point(point, at, first == Class::Extend) {
        return at;
    }
    while at < text.len() {
        let (point, length) = code_point_at(text, at);
        let after = class_of(point);
        if !joins(before, after, &cluster) {
            break;
        }
        if after == Class::RegionalIndicator {
            cluster.regional_indicators += 1;
        }
        before = after;
        at += length;
        if !on_point(point, at, after == Class::Extend) {
            return at;
        }
    }
    at
}

/// The end of the extended grapheme cluster that starts at `start`
/// (`start < text.len()`).
#[cfg(test)]
pub(super) fn cluster_end(text: &[u16], start: usize) -> usize {
    walk_cluster(text, start, |_, _, _| true)
}

/// The end of the extended grapheme cluster starting at `start`
/// (`start < text.len()`), together with whether every code point in
/// `start..end` is `Class::Extend`.
pub(super) fn cluster_end_all_extend(text: &[u16], start: usize) -> (usize, bool) {
    let mut all_extend = true;
    let end = walk_cluster(text, start, |_, _, is_extend| {
        all_extend &= is_extend;
        true
    });
    (end, all_extend)
}

/// Collects up to `max_points` code points and their UTF-16 end offsets from
/// the extended grapheme cluster starting at `start` (`start < text.len()`).
pub(super) fn cluster_prefix(
    text: &[u16],
    start: usize,
    max_points: usize,
) -> (Vec<u32>, Vec<usize>) {
    let mut points = Vec::new();
    let mut ends = Vec::new();
    if max_points == 0 {
        return (points, ends);
    }
    walk_cluster(text, start, |point, end, _| {
        points.push(point);
        ends.push(end);
        points.len() < max_points
    });
    (points, ends)
}
