//! froe's DIF XML extraction (`DIFParser`) against the image's Tika.
//!
//! The corpus (`tests/fixtures/tika/<parser>.zip`) is its generator's output
//! (see `fixtures/tika/<parser>/README.md`) and its `.expected` texts are what Tika
//! 1.28.5 wrote inside the running apache/sling:14 image (`extract.jsp`).

mod tika_leaf;

#[test]
fn dif_matches_the_images_tika() {
    tika_leaf::check_corpus("dif", froe::tika::dif::parse_dif, 0, true);
}
