//! The ports against the image's glibc (`tests/fixtures/tika/pdf-dct/libm.txt`).

use super::{exp, log, log10, pow, with_variant};

/// Each line: the function (`e`, `l`, `g` for `log10`, `p`), its
/// arguments' bits, then the result bits with FMA and without (glibc's
/// ifuncs masked through `GLIBC_TUNABLES`), all in hex.
#[test]
fn image_glibc() {
    let text = crate::tika::test_fixtures::text("pdf-dct", "libm.txt");
    let (mut checked, mut split, mut failures) = (0, 0, Vec::new());
    for line in text.lines() {
        let fields: Vec<&str> = line.split(' ').collect();
        let value = |index: usize| f64::from_bits(u64::from_str_radix(fields[index], 16).unwrap());
        let call = |fused: bool| {
            with_variant(fused, || match fields[0] {
                "e" => exp(value(1)),
                "l" => log(value(1)),
                "g" => log10(value(1)),
                "p" => pow(value(1), value(2)),
                other => panic!("unknown function {other}"),
            })
            .0
        };
        let count = fields.len();
        for (fused, expected) in [(true, fields[count - 2]), (false, fields[count - 1])] {
            let actual = call(fused);
            let expected = f64::from_bits(u64::from_str_radix(expected, 16).unwrap());
            // NaN payloads are not compared: nothing downstream looks at them.
            let same =
                actual.to_bits() == expected.to_bits() || (actual.is_nan() && expected.is_nan());
            if !same {
                failures.push(format!("{line} fused={fused}: {:016x}", actual.to_bits()));
            }
        }
        if fields[count - 2] != fields[count - 1] {
            split += 1;
        }
        checked += 1;
    }
    assert!(checked > 1000, "only {checked} vectors");
    assert!(
        failures.is_empty(),
        "{} of {checked} differ:\n{}",
        failures.len(),
        failures
            .iter()
            .take(30)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert!(split > 0, "no input tells the two builds apart");
}

/// `lcms::evaluate` reports glibc calls and reads beyond a table, each
/// run on its own, and selects the build.
#[test]
fn evaluate_reports() {
    use super::super::{evaluate, out_of_bounds};
    let ((), run) = evaluate(true, out_of_bounds);
    assert!(run.beyond && !run.libm);
    let (value, run) = evaluate(true, || 1.0 + 2.0);
    assert!(!run.beyond && !run.libm && value > 0.0);
    // `pow(0x1.87e2e5dcadc5cp-2, 0x1.32c4c5cbec935p+2)`: the builds differ.
    let x = f64::from_bits(0x3fd8_7e2e_5dca_dc5c);
    let y = f64::from_bits(0x4013_2c4c_5cbe_c935);
    let (fused, run) = evaluate(true, || pow(x, y));
    assert!(run.libm && !run.beyond);
    let (rounded, _) = evaluate(false, || pow(x, y));
    assert_eq!(fused.to_bits(), 0x3f84_8167_d024_0275);
    assert_eq!(rounded.to_bits(), 0x3f84_8167_d024_0274);
}
