//! `java.util.Random`: the 48-bit linear congruential generator, exactly.

/// `java.util.Random`.
#[derive(Clone, Debug)]
pub(crate) struct JavaRandom {
    /// The 48-bit state.
    seed: i64,
}

impl JavaRandom {
    /// The state mask.
    const MASK: i64 = (1 << 48) - 1;
    /// The multiplier.
    const MULTIPLIER: i64 = 0x5_DEEC_E66D;

    /// `new Random(seed)`.
    pub(crate) fn new(seed: i64) -> Self {
        Self {
            seed: (seed ^ Self::MULTIPLIER) & Self::MASK,
        }
    }

    /// `next(bits)`.
    fn next(&mut self, bits: u32) -> i32 {
        self.seed = self.seed.wrapping_mul(Self::MULTIPLIER).wrapping_add(0xB) & Self::MASK;
        // The top `bits` of the 48-bit state, as Java's `(int) (seed >>> (48
        // - bits))` truncates them.
        #[expect(
            clippy::cast_possible_truncation,
            reason = "Java truncates the shifted state to an int"
        )]
        let value = (self.seed >> (48 - bits)) as i32;
        value
    }

    /// `nextInt(bound)` for a positive `bound`.
    pub(crate) fn next_int(&mut self, bound: i32) -> i32 {
        let mut random = self.next(31);
        let mask = bound - 1;
        if bound & mask == 0 {
            #[expect(
                clippy::cast_possible_truncation,
                reason = "Java's `(int) ((bound * (long) r) >> 31)` is below `bound`"
            )]
            let value = ((i64::from(bound) * i64::from(random)) >> 31) as i32;
            return value;
        }
        let mut unsigned = random;
        loop {
            random = unsigned % bound;
            if unsigned.wrapping_sub(random).wrapping_add(mask) >= 0 {
                return random;
            }
            unsigned = self.next(31);
        }
    }

    /// `nextLong()`.
    pub(crate) fn next_long(&mut self) -> i64 {
        let high = i64::from(self.next(32)) << 32;
        high.wrapping_add(i64::from(self.next(32)))
    }
}

#[cfg(test)]
mod tests {
    use super::JavaRandom;

    /// `new Random(seed)` then `nextInt(100)`, `nextInt(3)`, `nextInt(64)`,
    /// `nextInt(1)`, `nextLong()` twice and `nextInt(100000)`, as the pinned
    /// image's JDK answers them.
    #[test]
    fn draws_match_the_images_jdk() {
        for (seed, expected) in [
            (
                42,
                (
                    30,
                    0,
                    43,
                    0,
                    5_694_868_678_511_409_995,
                    5_111_195_811_822_994_797,
                    55_519,
                ),
            ),
            (
                -7,
                (
                    62,
                    0,
                    43,
                    0,
                    -8_826_958_116_857_042_465,
                    -2_732_364_192_705_608_872,
                    35_245,
                ),
            ),
            (
                123_456_789_012_345,
                (
                    74,
                    2,
                    55,
                    0,
                    -2_184_844_392_376_802_456,
                    1_596_561_836_080_580_602,
                    32_479,
                ),
            ),
        ] {
            let mut random = JavaRandom::new(seed);
            let drawn = (
                random.next_int(100),
                random.next_int(3),
                random.next_int(64),
                random.next_int(1),
                random.next_long(),
                random.next_long(),
                random.next_int(100_000),
            );
            assert_eq!(drawn, expected, "seed {seed}");
        }
    }
}
