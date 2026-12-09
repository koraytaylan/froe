//! froe's audio extraction against the image's Tika.
//!
//! The corpus (`tests/fixtures/tika/audio.zip`) is its generator's output (see
//! `tests/fixtures/tika/audio/README.md`) and its `.expected` texts are what Tika 1.28.5
//! wrote inside the running apache/sling:14 image (`extract.jsp`).

mod tika_leaf;

#[test]
fn audio_matches_the_images_tika() {
    tika_leaf::check_corpus("audio", froe::tika::audio::parse_audio, 0, true);
}
