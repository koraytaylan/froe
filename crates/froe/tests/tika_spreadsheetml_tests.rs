//! froe's `SpreadsheetML` (Excel 2003 XML) extraction (`SpreadsheetMLParser`)
//! against the image's Tika.
//!
//! The corpus (`tests/fixtures/tika/<parser>.zip`) is its generator's output
//! (see `fixtures/tika/<parser>/README.md`) and its `.expected` texts are what Tika
//! 1.28.5 wrote inside the running apache/sling:14 image (`extract.jsp`).

mod tika_leaf;

#[test]
fn spreadsheetml_matches_the_images_tika() {
    tika_leaf::check_corpus(
        "spreadsheetml",
        froe::tika::spreadsheetml::parse_spreadsheetml,
        2,
        true,
    );
}
