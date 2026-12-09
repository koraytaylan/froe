//! froe's midi extraction against the image's Tika.
//!
//! The corpus (`tests/fixtures/tika/midi.zip`) is its generator's output (see
//! `tests/fixtures/tika/midi/README.md`) and its `.expected` texts are what Tika 1.28.5
//! wrote inside the running apache/sling:14 image (`extract.jsp`).

mod tika_leaf;

#[test]
fn midi_matches_the_images_tika() {
    tika_leaf::check_corpus("midi", froe::tika::midi::parse_midi, 0, true);
}
