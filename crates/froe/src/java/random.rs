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

    /// `nextInt(bound)` for a positive `bound`, following the procedure the
    /// Javadoc of `Random.nextInt(int)` publishes: a power-of-two bound scales
    /// one 31-bit draw and keeps its high bits; any other bound reduces a
    /// 31-bit draw modulo `bound` and draws again while the draw falls in the
    /// incomplete last block of `bound` values (detected as 32-bit overflow).
    ///
    /// Written clean-room from `docs/clean-room/spec-java-random.md` and the
    /// public Javadoc; probe vectors under
    /// `tests/fixtures/clean-room/r58-random/`.
    ///
    /// # Panics
    ///
    /// When `bound` is not positive, as Java throws
    /// `IllegalArgumentException: bound must be positive`; froe never asks.
    pub(crate) fn next_int(&mut self, bound: i32) -> i32 {
        assert!(bound > 0, "bound must be positive");
        if bound & (bound - 1) == 0 {
            let scaled = (i64::from(bound) * i64::from(self.next(31))) >> 31;
            #[expect(
                clippy::cast_possible_truncation,
                reason = "the product of a 31-bit draw and bound <= 2^30, shifted by 31, is below bound"
            )]
            return scaled as i32;
        }
        loop {
            let draw = self.next(31);
            let candidate = draw % bound;
            // `draw - candidate` is the start of the block of `bound` values
            // holding `draw`; a block that would run past `i32::MAX` is
            // incomplete and therefore biased, so its draws are rejected.
            if (draw - candidate).checked_add(bound - 1).is_some() {
                return candidate;
            }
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
    use crate::clean_room::{self, Case, Outcome};

    /// `RandomProbe.SCRIPT_BOUNDS`.
    const SCRIPT_BOUNDS: [i32; 10] = [
        1,
        2,
        3,
        10,
        64,
        100,
        100_000,
        1 << 30,
        (1 << 30) + 1,
        i32::MAX,
    ];

    fn script(case: &Case) -> Outcome {
        let mut random = JavaRandom::new(case.input.parse().expect("a seed"));
        let mut drawn: Vec<String> = SCRIPT_BOUNDS
            .iter()
            .map(|&bound| random.next_int(bound).to_string())
            .collect();
        drawn.push(random.next_long().to_string());
        Outcome::returned(&drawn.join(","))
    }

    fn five_draws(case: &Case) -> Outcome {
        let bound: i32 = case.input.parse().expect("a bound");
        let drawn = std::panic::catch_unwind(|| {
            let mut random = JavaRandom::new(20_261_209);
            (0..5)
                .map(|_| random.next_int(bound).to_string())
                .collect::<Vec<_>>()
                .join(",")
        });
        match drawn {
            Ok(drawn) => Outcome::returned(&drawn),
            Err(panic) => {
                let message = panic
                    .downcast_ref::<&str>()
                    .map(ToString::to_string)
                    .or_else(|| panic.downcast_ref::<String>().cloned())
                    .unwrap_or_default();
                Outcome::threw("java.lang.IllegalArgumentException", &message)
            }
        }
    }

    /// The named seeds of spec-java-random §4 and 5,000 seeded random seeds,
    /// each through the fixed draw script (inventory R58).
    #[test]
    fn draw_scripts_match_the_image() {
        clean_room::load("r58-random/scripts-seed-20261211.tsv.gz")
            .compare(script)
            .assert_conforms();
    }

    /// `nextInt(bound)` five times for every bound of `RandomProbe.bounds()`,
    /// including the refused non-positive ones.
    #[test]
    fn bounds_match_the_image() {
        clean_room::load("r58-random/bounds.tsv.gz")
            .compare(five_draws)
            .assert_conforms();
    }

    /// Every `*.tsv.gz` (`scripts` runs) in `FROE_R58_FUZZ_DIRECTORY`: the
    /// uncommitted full parity corpus (process.md §4.5).
    #[test]
    #[ignore = "runs the uncommitted full corpus; set FROE_R58_FUZZ_DIRECTORY"]
    fn full_parity_corpus_matches_the_image() {
        let directory =
            std::env::var("FROE_R58_FUZZ_DIRECTORY").expect("set FROE_R58_FUZZ_DIRECTORY");
        let cases = clean_room::compare_directory(&directory, script);
        eprintln!("{cases} cases conform");
    }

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
