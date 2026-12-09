//! froe's `OneNote` extraction against the image's Tika `OneNoteParser`.
//!
//! The corpus (`tests/fixtures/tika/onenote.zip`) is `gen_onenote.py`'s
//! output — [MS-ONESTORE] section files, alternative-packaging (FSSHTTPB)
//! files, their truncations and mutations — and its `.expected` texts are
//! what Tika 1.28.5 wrote inside the running apache/sling:14 image
//! (`extract.jsp`, under `OSGi`).

mod tika_leaf;

#[test]
fn onenote_matches_the_images_tika() {
    tika_leaf::check_corpus("onenote", froe::tika::onenote::parse_onenote, 1, true);
}
