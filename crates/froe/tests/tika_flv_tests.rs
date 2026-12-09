//! froe's flv extraction against the image's Tika.
//!
//! The corpus (`tests/fixtures/tika/flv.zip`) is its generator's output (see
//! `tests/fixtures/tika/flv/README.md`) and its `.expected` texts are what
//! Tika 1.28.5 wrote inside the running apache/sling:14 image
//! (`extract.jsp`).

mod tika_leaf;

#[test]
fn flv_matches_the_images_tika() {
    tika_leaf::check_corpus("flv", froe::tika::flv::parse_flv, 0, true);
}
