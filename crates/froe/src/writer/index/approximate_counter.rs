//! Oak's approximate counter, as a rebuild writes it.
//!
//! `oak-core`, `plugins/index/counter/ApproximateCounter.java`, specified in
//! `docs/analysis/index-property-storage.md` §11. Every insert calls
//! `adjustCountSync(node, 1)`, and the mirror strategy calls it on exactly
//! two nodes — the `:index` node and the key node — while the unique
//! strategy calls it on the `:index` node alone.
//!
//! # Why a rebuild writes them at all
//!
//! froe's first reindex deliberately wrote none, on the reasoning that
//! their absence is "a state Oak reads without complaint". Oak does read it
//! without complaint — and then **stops choosing the index**. Its cost
//! model prices a property index through `getCountSync`, which answers
//! `-1` when no counter is present, so a rebuilt index Oak can no longer
//! price loses to a full traversal. The interop query probe caught it: over
//! Oak's own rebuild of the fixture Oak planned
//! `property uuid … estimatedCost: 3102.0`, and over froe's rebuild of the
//! same entries it planned `traverse allNodes (warning: slow)`.
//!
//! An index that is correct and no longer used is the worst outcome a
//! maintenance command can have, because nothing reports it. So froe runs
//! Oak's own algorithm over a random source of its own (`CounterRandom`):
//! the name, the presence and the value are each drawn from Oak's static
//! `RANDOM` and `UUID.randomUUID()`, whose state depends on the JVM's
//! history, so two Oak reindexes of one tree disagree on them. The offline
//! rebuilds draw from the operating system (`OsEntropy`); a content edit
//! draws from a `java.util.Random` seeded by one generated value, so its
//! plan, its apply and a `--generated` replay write the same counters.

use crate::error::Result;

/// `ApproximateCounter.COUNT_PROPERTY_PREFIX`.
pub const COUNT_PROPERTY_PREFIX: &str = ":count_";

/// `ApproximateCounter.COUNT_RESOLUTION`.
const COUNT_RESOLUTION: i32 = 100;

/// `ApproximateCounter.COUNT_MAX`.
const COUNT_MAX: i64 = 10_000_000;

/// Where the counter's random draws come from: Oak's static
/// `ApproximateCounter.RANDOM` for the gates and `UUID.randomUUID()` for a
/// counter's property name.
pub(crate) trait CounterRandom {
    /// `RANDOM.nextInt(bound)` for a positive bound.
    fn next_int(&mut self, bound: i32) -> i32;
    /// A fresh `UUID.randomUUID()`, as Oak renders it in a property name.
    fn uuid(&mut self) -> String;
}

impl<Random: CounterRandom + ?Sized> CounterRandom for &mut Random {
    fn next_int(&mut self, bound: i32) -> i32 {
        (**self).next_int(bound)
    }

    fn uuid(&mut self) -> String {
        (**self).uuid()
    }
}

/// The operating system's entropy, for the offline rebuilds.
pub(crate) struct OsEntropy;

impl CounterRandom for OsEntropy {
    /// Java's own `nextInt` rejects the biased tail of the range; this
    /// draws a 32-bit value and reduces it modulo the bound. The bias is at
    /// most one part in 2^32 over a bound never larger than 100,000, and
    /// the counter is an estimate whose whole point is that it is
    /// approximate.
    fn next_int(&mut self, bound: i32) -> i32 {
        if bound <= 1 {
            return 0;
        }
        let bound = u32::try_from(bound).unwrap_or(1);
        i32::try_from(crate::writer::identifier_generator::random_u32() % bound).unwrap_or(0)
    }

    /// The same entropy stream every other identifier draws from, with a
    /// proper random variant nibble in place of the segment kind marker.
    fn uuid(&mut self) -> String {
        let identifier = crate::writer::identifier_generator::new_data_segment_identifier();
        uuid_text(
            identifier.most_significant_bits,
            identifier.least_significant_bits,
        )
    }
}

/// A seeded `java.util.Random` serves every draw — the gates and the
/// names — so a batch's counters follow from its one generated seed.
impl CounterRandom for crate::java::JavaRandom {
    /// Java's `nextInt(1)` still consumes a draw (and answers 0), so the
    /// second gate over a small node advances the stream as Oak's does.
    fn next_int(&mut self, bound: i32) -> i32 {
        crate::java::JavaRandom::next_int(self, bound.max(1))
    }

    fn uuid(&mut self) -> String {
        let most = self.next_long().cast_unsigned();
        let least = self.next_long().cast_unsigned();
        // Version 4, as `UUID.randomUUID` marks it; [`uuid_text`] sets the
        // variant.
        uuid_text((most & !0xF000) | 0x4000, least)
    }
}

/// A UUID's text, the IETF variant bits set in `least`.
fn uuid_text(most: u64, least: u64) -> String {
    let least = (least & 0x3FFF_FFFF_FFFF_FFFF) | 0x8000_0000_0000_0000;
    format!(
        "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
        most >> 32,
        (most >> 16) & 0xFFFF,
        most & 0xFFFF,
        least >> 48,
        least & 0xFFFF_FFFF_FFFF,
    )
}

/// The positive counters accumulated on one node during a rebuild.
///
/// A rebuild only ever adds, so every value is positive and `getMaxCount`
/// reduces to the largest of them.
#[derive(Default)]
pub struct ApproximateCounter {
    values: Vec<i64>,
}

impl ApproximateCounter {
    /// `adjustCountSync(node, 1)`: one insert, drawn from `random`.
    pub(crate) fn record_one_insert(&mut self, random: &mut dyn CounterRandom) {
        if let Some(value) = adjust_once(&self.values, true, random) {
            self.values.push(value);
        }
    }

    /// The counters as properties, each under a fresh random name.
    pub(crate) fn properties<Sink: crate::writer::record_writer::SegmentSink>(
        &self,
        writer: &mut crate::writer::record_writer::RecordWriter<Sink>,
        random: &mut dyn CounterRandom,
    ) -> Result<Vec<crate::writer::record_writer::PropertyToWrite>> {
        use crate::writer::record_writer::{PropertyToWrite, PropertyValuesToWrite};

        let mut properties = Vec::with_capacity(self.values.len());
        for value in &self.values {
            let written = writer.write_string(&value.to_string())?;
            properties.push(PropertyToWrite {
                name: counter_property_name(random),
                property_type: crate::PropertyType::Long,
                values: PropertyValuesToWrite::Single(written),
            });
        }
        Ok(properties)
    }
}

/// One `adjustCountSync(node, ±1)` draw over a node whose `:count_*`
/// values are `existing`: the signed value of the counter property to add
/// under a fresh name ([`counter_property_name`]), or `None` when the draw
/// writes nothing — which it does with probability at least 99/100.
///
/// `getMaxCount(node, added)` considers only the counters of the same
/// sign, as Oak's does. Both gates are `RANDOM.nextInt(n) != 0` / `> 0`,
/// so each passes with probability `1/n`.
pub(crate) fn adjust_once(
    existing: &[i64],
    added: bool,
    random: &mut dyn CounterRandom,
) -> Option<i64> {
    if random.next_int(COUNT_RESOLUTION) != 0 {
        return None;
    }
    let max = existing
        .iter()
        .filter(|value| added == (**value > 0))
        .map(|value| value.unsigned_abs())
        .max()
        .map_or(0, |max| {
            i64::try_from(max.min(i32::MAX as u64)).unwrap_or(i64::from(i32::MAX))
        });
    if max >= COUNT_MAX {
        return None;
    }
    // `Math.max(COUNT_RESOLUTION, max * 2) / COUNT_RESOLUTION`, in integer
    // arithmetic as Java does it.
    let resolution = i64::from(COUNT_RESOLUTION);
    let x = resolution.max(max.saturating_mul(2)) / resolution;
    if random.next_int(i32::try_from(x).unwrap_or(i32::MAX)) > 0 {
        return None;
    }
    let value = x * resolution;
    Some(if added { value } else { -value })
}

/// A fresh `:count_<uuid>` property name.
pub(crate) fn counter_property_name(random: &mut dyn CounterRandom) -> String {
    format!("{COUNT_PROPERTY_PREFIX}{}", random.uuid())
}

#[cfg(test)]
mod tests {
    use super::{CounterRandom, adjust_once, counter_property_name};
    use crate::java::JavaRandom;

    /// A seeded draw is a function of its seed: the gates of
    /// `adjustCountSync` and the `:count_` name, as `java.util.Random`
    /// gives them.
    #[test]
    fn a_seeded_counter_replays() {
        let draws = |seed| {
            let mut random = JavaRandom::new(seed);
            let mut written = Vec::new();
            for _ in 0..2000 {
                if let Some(value) = adjust_once(&[], true, &mut random) {
                    written.push((value, counter_property_name(&mut random)));
                }
            }
            written
        };
        let first = draws(42);
        assert!(!first.is_empty(), "about one draw in a hundred writes");
        assert_eq!(first, draws(42));
        assert_ne!(first, draws(43));
        let (_, name) = &first[0];
        assert_eq!(name.len(), ":count_".len() + 36);
        assert_eq!(&name[":count_".len() + 14..=":count_".len() + 14], "4");
        // `new Random(42).nextInt(100)` is 30: no counter on the first draw.
        assert_eq!(JavaRandom::new(42).next_int(100), 30);
        assert_eq!(
            adjust_once(
                &[],
                true,
                &mut JavaRandom::new(42) as &mut dyn CounterRandom
            ),
            None
        );
    }

    /// `nextInt(1)` consumes a draw, as in the pinned image's JDK 21.0.10:
    /// `new Random(42)` gives `nextInt(1)` = 0 and then `nextInt(100)` = 63,
    /// `48`; and Oak's two gates over an empty node, run 2000 times from
    /// `new Random(7)`, write on exactly these iterations.
    #[test]
    fn the_second_gate_consumes_a_draw_as_java_does() {
        let mut random = JavaRandom::new(42);
        let random: &mut dyn CounterRandom = &mut random;
        assert_eq!(random.next_int(1), 0);
        assert_eq!(random.next_int(100), 63);
        assert_eq!(random.next_int(100), 48);

        let mut random = JavaRandom::new(7);
        let hits: Vec<usize> = (0..2000)
            .filter(|_| adjust_once(&[], true, &mut random).is_some())
            .collect();
        assert_eq!(
            hits,
            [
                10, 26, 268, 273, 547, 754, 817, 840, 899, 1007, 1277, 1362, 1483, 1572, 1674, 1735
            ]
        );
    }
}
