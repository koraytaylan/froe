//! froe's XLIFF 1.2 extraction (`XLIFF12Parser`) against the image's Tika.
//!
//! The corpus (`tests/fixtures/tika/<parser>.zip`) is its generator's output
//! (see `fixtures/tika/<parser>/README.md`) and its `.expected` texts are what Tika
//! 1.28.5 wrote inside the running apache/sling:14 image (`extract.jsp`).

mod tika_leaf;

#[test]
fn xliff_matches_the_images_tika() {
    tika_leaf::check_corpus("xliff", froe::tika::xliff::parse_xliff, 4, true);
}
