//! froe's mp3 extraction against the image's Tika.
//!
//! The corpus (`tests/fixtures/tika/mp3.zip`) is its generator's output (see
//! `tests/fixtures/tika/mp3/README.md`) and its `.expected` texts are what
//! Tika 1.28.5 wrote inside the running apache/sling:14 image
//! (`extract.jsp`).

mod tika_leaf;

#[test]
fn mp3_matches_the_images_tika() {
    tika_leaf::check_corpus("mp3", froe::tika::mp3::parse_mp3, 0, true);
}
