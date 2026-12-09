//! froe's CHM extraction against the image's Tika `ChmParser`.
//!
//! The corpus (`tests/fixtures/tika/chm.zip`) is `gen_chm.py`'s output — CHM
//! files laid out as HTML Help Workshop writes them, and mutations — and
//! its `.expected` texts are what Tika 1.28.5 wrote inside the running
//! apache/sling:14 image (`extract.jsp`): every parse throws, with no text.

mod tika_leaf;

#[test]
fn chm_matches_the_images_tika() {
    tika_leaf::check_corpus("chm", froe::tika::chm::parse_chm, 0, true);
}
