//! froe's jbig2 extraction against the image's Tika.
//!
//! The corpus (`tests/fixtures/tika/jbig2.zip`) is its generator's output (see
//! `tests/fixtures/tika/jbig2/README.md`) and its `.expected` texts are what Tika 1.28.5
//! wrote inside the running apache/sling:14 image (`extract.jsp`).

mod tika_leaf;

#[test]
fn jbig2_matches_the_images_tika() {
    tika_leaf::check_corpus("jbig2", froe::tika::jbig2::parse_jbig2, 0, true);
}
