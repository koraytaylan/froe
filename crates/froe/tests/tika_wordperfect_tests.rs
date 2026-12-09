//! froe's `WordPerfect` extraction against the image's Tika
//! `WordPerfectParser`.
//!
//! The corpus (`tests/fixtures/tika/wordperfect.zip`) is
//! `gen_wordperfect.py`'s output and its `.expected` texts are what Tika
//! 1.28.5 wrote inside the running apache/sling:14 image (`extract.jsp`).

mod tika_leaf;

#[test]
fn wordperfect_matches_the_images_tika() {
    tika_leaf::check_corpus(
        "wordperfect",
        froe::tika::wordperfect::parse_wordperfect,
        0,
        true,
    );
}
