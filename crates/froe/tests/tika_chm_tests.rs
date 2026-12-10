//! froe's CHM extraction against the image's Tika `ChmParser`.
//!
//! The corpus (`tests/fixtures/tika/chm.zip`) is `gen_chm.py`'s output — CHM
//! files laid out as HTML Help Workshop writes them, and mutations — and
//! its `.expected` texts are what Tika 1.28.5 wrote inside the running
//! apache/sling:14 image (`extract.jsp`): every parse throws, with no text.
//! `chm/throwables.txt` holds what each parse threw (`OakParse`, Oak's
//! `AutoDetectParser` in the pinned image's JVM).

use froe::java_charset::JdkCharsets;
use froe::tika::{ExtractionError, Metadata, Options};

mod tika_leaf;

#[test]
fn chm_matches_the_images_tika() {
    tika_leaf::check_corpus("chm", froe::tika::chm::parse_chm, 0, true);
}

/// Each parse fails with the throwable the image's did: the extractor's
/// `TikaException` or `ChmParsingException`, a `RuntimeException` that
/// `CompositeParser` wraps (its message ends in the parser's identity
/// hash, the JVM's), or `new HtmlParser()`'s `NoClassDefFoundError` for a
/// file the extractor reads.
#[test]
fn every_chm_parse_throws_what_the_image_threw() {
    let root = tika_leaf::root();
    let archive = std::fs::read(root.join("chm.zip")).expect("the corpus");
    let files = froe::tika::zip::read_archive(&archive).expect("the archive");
    let thrown = std::fs::read_to_string(root.join("chm/throwables.txt")).expect("the record");
    let mut checked = 0;
    for line in thrown.lines() {
        let (name, image) = line.split_once('\t').expect("a name and a throwable");
        let content = files
            .iter()
            .find(|(file, _)| *file == format!("{name}.bin"))
            .map(|(_, bytes)| bytes)
            .expect("the vector");
        let options = Options {
            write_limit: None,
            charsets: &JdkCharsets,
        };
        let result = froe::tika::chm::parse_chm(
            content,
            "application/vnd.ms-htmlhelp",
            &mut Metadata::new(),
            options,
        );
        let Err(ExtractionError::Failed { reason }) = result else {
            panic!("{name}: {result:?}");
        };
        let identity = |text: &str| {
            text.split_once('@')
                .map_or(text, |(head, _)| head)
                .to_owned()
        };
        assert_eq!(identity(&reason), identity(image), "{name}");
        checked += 1;
    }
    assert_eq!(checked, 300);
}
