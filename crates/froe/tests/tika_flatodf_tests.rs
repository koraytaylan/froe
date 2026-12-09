//! The image's Tika against froe's port for the `flatodf` vectors under
//! `tests/fixtures/tika/flatodf/` (see the README there).

mod tika_leaf;

use std::collections::BTreeMap;

#[test]
fn flatodf_matches_the_images_tika() {
    let tally = tika_leaf::check_corpus("flatodf", froe::tika::flatodf::parse_flat_odf, 3, true);
    let mut reasons: BTreeMap<&str, usize> = BTreeMap::new();
    for line in &tally.refused {
        let reason = line
            .split_once(".bin: ")
            .map_or(line.as_str(), |(_, reason)| reason);
        *reasons.entry(reason).or_default() += 1;
    }
    for (reason, count) in &reasons {
        eprintln!("{count:5} refused: {reason}");
    }
}
