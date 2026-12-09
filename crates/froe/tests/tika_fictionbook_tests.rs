//! froe's `FictionBook` 2 extraction (`FictionBookParser`) against the
//! image's Tika.
//!
//! The corpus (`tests/fixtures/tika/<parser>.zip`) is its generator's output
//! (see `fixtures/tika/<parser>/README.md`) and its `.expected` texts are what Tika
//! 1.28.5 wrote inside the running apache/sling:14 image (`extract.jsp`).

mod tika_leaf;

#[test]
fn fictionbook_matches_the_images_tika() {
    // 3 refusals: write limits that split a surrogate pair.
    tika_leaf::check_corpus(
        "fictionbook",
        froe::tika::fictionbook::parse_fictionbook,
        3,
        true,
    );
}
