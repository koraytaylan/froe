//! Generation of fresh segment identifiers.
//!
//! Oak assigns every new segment a random UUID that is syntactically a
//! version 4 RFC 4122 identifier, with the variant nibble replaced by the
//! segment kind marker: `0xA` for data segments, `0xB` for bulk segments.
//! A collision with any existing segment in the repository would silently
//! alias two different segments and corrupt content, so both 64-bit halves
//! of every identifier come *directly* from the operating system's
//! cryptographic entropy source — matching Oak's use of `SecureRandom` —
//! never from a seeded pseudo-random stream whose whole output a single
//! seed determines. Without that source there is no safe way to write:
//! the writable store refuses to open, and a failure after a successful
//! open fails the write with a panic rather than degrade — equivalent to
//! a crash, which the store's durability ordering already tolerates.

use std::io::Read;
use std::sync::Mutex;
use std::sync::OnceLock;

use crate::error::{Error, Result};
use crate::segment::identifier::SegmentIdentifier;

/// A process-wide buffered reader over the operating system entropy
/// source, refilled in bulk to keep the per-identifier cost to a memory
/// copy rather than a system call.
static ENTROPY: OnceLock<Mutex<EntropyBuffer>> = OnceLock::new();

/// The bulk read size from the entropy source.
const ENTROPY_CHUNK: usize = 4096;

/// A refillable buffer of operating system entropy.
struct EntropyBuffer {
    source: Option<std::fs::File>,
    buffer: [u8; ENTROPY_CHUNK],
    position: usize,
}

impl EntropyBuffer {
    fn new() -> Self {
        Self {
            source: std::fs::File::open("/dev/urandom").ok(),
            buffer: [0u8; ENTROPY_CHUNK],
            position: ENTROPY_CHUNK,
        }
    }

    /// Fills `target` with entropy, refilling the buffer as needed. Fails
    /// when the operating system entropy source is unavailable.
    fn try_fill(&mut self, target: &mut [u8]) -> std::io::Result<()> {
        let mut written = 0;
        while written < target.len() {
            if self.position >= ENTROPY_CHUNK {
                self.try_refill()?;
            }
            let available = ENTROPY_CHUNK - self.position;
            let take = available.min(target.len() - written);
            target[written..written + take]
                .copy_from_slice(&self.buffer[self.position..self.position + take]);
            self.position += take;
            written += take;
        }
        Ok(())
    }

    /// Refills the buffer from the entropy source.
    fn try_refill(&mut self) -> std::io::Result<()> {
        let source = self.source.as_mut().ok_or_else(|| {
            std::io::Error::other("no operating system entropy source is available")
        })?;
        source.read_exact(&mut self.buffer)?;
        self.position = 0;
        Ok(())
    }
}

/// Runs `operation` on the process-wide entropy buffer.
fn with_entropy_buffer<T>(operation: impl FnOnce(&mut EntropyBuffer) -> T) -> T {
    let buffer = ENTROPY.get_or_init(|| Mutex::new(EntropyBuffer::new()));
    operation(
        &mut buffer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    )
}

/// Confirms the operating system entropy source works, drawing a probe
/// from it. The writable store calls this at open and refuses to proceed
/// without it: segment identifiers from anything weaker could collide and
/// silently alias two different segments.
pub(crate) fn verify_entropy_source() -> Result<()> {
    let mut probe = [0u8; 16];
    with_entropy_buffer(|buffer| buffer.try_fill(&mut probe)).map_err(|source| {
        Error::InvalidFormat {
            details: format!(
                "cannot open a store for writing: the operating system entropy source \
                 needed for safe segment identifiers is unavailable ({source})"
            ),
        }
    })
}

/// Draws sixteen fresh entropy bytes as two 64-bit halves.
///
/// The entropy source was verified when the writable store opened; a
/// failure here means it broke mid-session, and failing the write with a
/// panic is the only response that cannot corrupt the repository (no
/// journal line ever references a segment that was not durably written).
fn draw_uuid_halves() -> (u64, u64) {
    let mut bytes = [0u8; 16];
    with_entropy_buffer(|buffer| buffer.try_fill(&mut bytes)).expect(
        "the operating system entropy source failed; refusing to generate segment \
         identifiers from anything weaker",
    );
    (
        u64::from_be_bytes(bytes[0..8].try_into().expect("8 bytes")),
        u64::from_be_bytes(bytes[8..16].try_into().expect("8 bytes")),
    )
}

/// Draws a fresh 32-bit value from the same entropy source.
///
/// The counter index's seed needs one. Oak draws 64 bits and then reads
/// only 32 of them back on every run after the first, which makes the run
/// that created the seed disagree with every later one about where hits
/// fall; froe draws 32 to begin with, so both readings agree.
///
/// # Panics
///
/// Fills `target` with operating-system entropy.
///
/// As [`new_data_segment_identifier`]: the store verifies the source at
/// open and refuses rather than proceeding without it. A Lucene index
/// file's `uniqueKey` must be unpredictable, so an unavailable source is a
/// refusal rather than a weaker draw.
pub(crate) fn random_bytes(target: &mut [u8]) -> Result<()> {
    with_entropy_buffer(|buffer| buffer.try_fill(target)).map_err(|error| Error::InvalidFormat {
        details: format!(
            "the operating system entropy source is unavailable: {error}; a Lucene \
                 index file's uniqueKey must be unpredictable, and a predictable one is \
                 worse than a refusal"
        ),
    })
}

/// A random 32-bit value, for a counter seed.
///
/// # Panics
///
/// When the operating system entropy source fails. A seed drawn from
/// anything weaker is worse than a refusal.
#[must_use]
pub fn random_u32() -> u32 {
    let mut bytes = [0u8; 4];
    with_entropy_buffer(|buffer| buffer.try_fill(&mut bytes)).expect(
        "the operating system entropy source failed; refusing to draw a counter seed \
         from anything weaker",
    );
    u32::from_be_bytes(bytes)
}

/// Generates a fresh *data* segment identifier:
/// `xxxxxxxx-xxxx-4xxx-Axxx-xxxxxxxxxxxx`.
///
/// # Panics
///
/// Panics whenever the operating system entropy source is unavailable
/// or fails — including on platforms without `/dev/urandom` when called
/// directly.
/// [`WritableRepository::open`](crate::writer::store_writer::WritableRepository::open)
/// verifies the source up front and refuses to open instead, so the
/// panic is unreachable through the store API in normal use.
#[must_use]
pub fn new_data_segment_identifier() -> SegmentIdentifier {
    new_segment_identifier(0xA)
}

/// Generates a fresh *bulk* segment identifier:
/// `xxxxxxxx-xxxx-4xxx-Bxxx-xxxxxxxxxxxx`.
///
/// # Panics
///
/// Panics whenever the operating system entropy source is unavailable
/// or fails — including on platforms without `/dev/urandom` when called
/// directly.
/// [`WritableRepository::open`](crate::writer::store_writer::WritableRepository::open)
/// verifies the source up front and refuses to open instead, so the
/// panic is unreachable through the store API in normal use.
#[must_use]
pub fn new_bulk_segment_identifier() -> SegmentIdentifier {
    new_segment_identifier(0xB)
}

/// A fresh *data* segment identifier that `SegmentId.compareTo` orders
/// after `floor`: a draw among those Oak could make, for a write whose
/// records must sort after `floor`'s (`MapEntry.compareTo` between map
/// entries of one hash and key). Up to 64 fresh draws, then the next
/// identifier above `floor` — itself a possible draw.
///
/// # Panics
///
/// As [`new_data_segment_identifier`]; and when no data segment
/// identifier orders after `floor` (it is the largest there is).
#[must_use]
pub fn new_data_segment_identifier_after(floor: SegmentIdentifier) -> SegmentIdentifier {
    for _ in 0..64 {
        let drawn = new_data_segment_identifier();
        if drawn.oak_order(&floor) == std::cmp::Ordering::Greater {
            return drawn;
        }
    }
    next_data_segment_identifier(floor)
        .expect("a data segment identifier orders after every other but the largest")
}

/// The smallest data segment identifier `SegmentId.compareTo` orders
/// after `floor`, keeping the version nibble 4 and the variant nibble `A`.
#[expect(
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    reason = "Java's signed longs over the identifier's bits"
)]
fn next_data_segment_identifier(floor: SegmentIdentifier) -> Option<SegmentIdentifier> {
    const VARIANT: u64 = 0xA << 60;
    const LOW_RANDOM: u64 = 0x0FFF_FFFF_FFFF_FFFF;
    let msb = (floor.most_significant_bits & 0xFFFF_FFFF_FFFF_0FFF) | 0x4000;
    let floor_high = floor.most_significant_bits as i64;
    // The next upper half above `msb`'s twelve low bits and version
    // nibble: the 48 bits above them, incremented.
    let above_high = |msb: u64| -> Option<u64> {
        let high = (msb as i64) >> 16;
        (high < i64::MAX >> 16).then(|| (((high + 1) << 16) as u64) | 0x4000)
    };
    match (msb as i64).cmp(&floor_high) {
        std::cmp::Ordering::Greater => Some(SegmentIdentifier::new(msb, VARIANT)),
        std::cmp::Ordering::Less => above_high(msb).map(|msb| SegmentIdentifier::new(msb, VARIANT)),
        std::cmp::Ordering::Equal => {
            let floor_low = floor.least_significant_bits;
            if (VARIANT as i64) > floor_low as i64 {
                return Some(SegmentIdentifier::new(msb, VARIANT));
            }
            if floor_low >> 60 == 0xA && floor_low & LOW_RANDOM < LOW_RANDOM {
                return Some(SegmentIdentifier::new(msb, floor_low + 1));
            }
            let next = if msb & 0xFFF < 0xFFF {
                Some(msb + 1)
            } else {
                above_high(msb)
            };
            next.map(|msb| SegmentIdentifier::new(msb, VARIANT))
        }
    }
}

fn new_segment_identifier(kind_nibble: u64) -> SegmentIdentifier {
    let (random_high, random_low) = draw_uuid_halves();
    // Force the version nibble of the upper half to 4 and the variant
    // nibble of the lower half to the segment kind, like Oak's
    // SegmentIdFactory — every other bit is fresh operating system entropy.
    let most_significant_bits = (random_high & 0xFFFF_FFFF_FFFF_0FFF) | 0x0000_0000_0000_4000;
    let least_significant_bits = (random_low & 0x0FFF_FFFF_FFFF_FFFF) | (kind_nibble << 60);
    SegmentIdentifier::new(most_significant_bits, least_significant_bits)
}

#[cfg(test)]
mod tests {
    use super::{
        new_bulk_segment_identifier, new_data_segment_identifier,
        new_data_segment_identifier_after, next_data_segment_identifier,
    };
    use crate::segment::identifier::SegmentIdentifier;
    use std::cmp::Ordering;

    #[test]
    fn the_next_data_identifier_is_the_smallest_ordering_after_the_floor() {
        let cases = [
            // Same upper half, a smaller variant-A lower half: one more.
            (
                SegmentIdentifier::new(0x1234_5678_9ABC_4DEF, 0xA000_0000_0000_0005),
                SegmentIdentifier::new(0x1234_5678_9ABC_4DEF, 0xA000_0000_0000_0006),
            ),
            // A positive lower half (above every variant A): the next upper half.
            (
                SegmentIdentifier::new(0x1234_5678_9ABC_4DEF, 0x1000_0000_0000_0000),
                SegmentIdentifier::new(0x1234_5678_9ABC_4DF0, 0xA000_0000_0000_0000),
            ),
            // A version nibble above 4: the 48 bits above it, incremented.
            (
                SegmentIdentifier::new(0x1234_5678_9ABC_5000, 0xA000_0000_0000_0000),
                SegmentIdentifier::new(0x1234_5678_9ABD_4000, 0xA000_0000_0000_0000),
            ),
            // A version nibble below 4: version 4 orders after it already.
            (
                SegmentIdentifier::new(0x1234_5678_9ABC_3FFF, 0xB000_0000_0000_0000),
                SegmentIdentifier::new(0x1234_5678_9ABC_4FFF, 0xA000_0000_0000_0000),
            ),
            // Signed: a negative upper half orders before a positive one.
            (
                SegmentIdentifier::new(0xFFFF_FFFF_FFFF_4FFF, 0xAFFF_FFFF_FFFF_FFFF),
                SegmentIdentifier::new(0x0000_0000_0000_4000, 0xA000_0000_0000_0000),
            ),
        ];
        for (floor, next) in cases {
            assert_eq!(next_data_segment_identifier(floor), Some(next), "{floor}");
            assert!(next.is_data_segment());
            assert_eq!(next.oak_order(&floor), Ordering::Greater, "{floor}");
        }
        let largest = SegmentIdentifier::new(0x7FFF_FFFF_FFFF_4FFF, 0xAFFF_FFFF_FFFF_FFFF);
        assert_eq!(next_data_segment_identifier(largest), None);
    }

    #[test]
    fn identifiers_drawn_after_a_floor_order_after_it() {
        let near_top = SegmentIdentifier::new(0x7FFF_FFFF_FFFF_4FFF, 0xA000_0000_0000_0000);
        let after = new_data_segment_identifier_after(near_top);
        assert_eq!(after.oak_order(&near_top), Ordering::Greater);
        let mut floor = new_data_segment_identifier();
        for _ in 0..64 {
            let next = new_data_segment_identifier_after(floor);
            assert!(next.is_data_segment());
            assert_eq!(next.oak_order(&floor), Ordering::Greater);
            floor = next;
        }
    }

    #[test]
    fn generated_identifiers_carry_the_correct_markers() {
        for _ in 0..64 {
            let data = new_data_segment_identifier();
            assert!(data.is_data_segment());
            assert_eq!(
                (data.most_significant_bits >> 12) & 0xF,
                4,
                "version nibble must be 4"
            );
            let bulk = new_bulk_segment_identifier();
            assert!(bulk.is_bulk_segment());
        }
    }

    #[test]
    fn generated_identifiers_are_distinct() {
        let mut seen = std::collections::HashSet::new();
        for _ in 0..100_000 {
            assert!(
                seen.insert(new_data_segment_identifier()),
                "collision in 100000 draws"
            );
        }
    }
}
