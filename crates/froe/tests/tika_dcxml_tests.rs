//! froe's `application/xml` and `image/svg+xml` extraction (`DcXMLParser`)
//! against the image's Tika.
//!
//! The corpus (`tests/fixtures/tika/<parser>.zip`) is its generator's output
//! (see `fixtures/tika/<parser>/README.md`) and its `.expected` texts are what Tika
//! 1.28.5 wrote inside the running apache/sling:14 image (`extract.jsp`).

mod tika_leaf;

#[test]
fn xml_matches_the_images_tika() {
    // 89 refusals: 85 documents in multi-byte JDK charsets (until the JDK
    // charset decoders plug into `xml::decoder::jdk_decoder`), 2 write
    // limits that split a surrogate pair and 2 odd UCS-2 inputs that read
    // a recycled buffer.
    tika_leaf::check_corpus("xml", froe::tika::dcxml::parse_xml, 89, true);
}

#[test]
fn svg_matches_the_images_tika() {
    tika_leaf::check_corpus("svg", froe::tika::dcxml::parse_xml, 0, true);
}
