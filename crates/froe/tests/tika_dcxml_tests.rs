//! froe's `application/xml` and `image/svg+xml` extraction (`DcXMLParser`)
//! against the image's Tika.
//!
//! The corpus (`tests/fixtures/tika/<parser>.zip`) is its generator's output
//! (see `fixtures/tika/<parser>/README.md`) and its `.expected` texts are what Tika
//! 1.28.5 wrote inside the running apache/sling:14 image (`extract.jsp`).

mod tika_leaf;

#[test]
fn xml_matches_the_images_tika() {
    // 6 refusals: 4 write limits that split a surrogate pair and 2 odd
    // UCS-2 inputs that read a recycled buffer. Every document in a JDK
    // charset decodes through `java_charset`.
    tika_leaf::check_corpus("xml", froe::tika::dcxml::parse_xml, 6, true);
}

#[test]
fn svg_matches_the_images_tika() {
    tika_leaf::check_corpus("svg", froe::tika::dcxml::parse_xml, 0, true);
}
