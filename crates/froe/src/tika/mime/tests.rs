use super::*;

/// No charset beyond what the XML port decodes itself.
struct NoCharsets;

impl JavaCharsets for NoCharsets {
    fn decode(&self, _: &str, _: &[u8]) -> Option<Vec<u16>> {
        None
    }
}

fn detected(content: &[u8], name: Option<&str>) -> String {
    detect(content, name, &NoCharsets).unwrap()
}

#[test]
fn reads_the_whole_registry() {
    let types = types();
    // Every `match` directly under a `magic` is one `Magic`.
    assert_eq!(types.magics.len(), 697);
    assert!(
        types
            .magics
            .windows(2)
            .all(|pair| pair[0].priority >= pair[1].priority)
    );
    assert_eq!(
        types
            .index("image/svg+xml")
            .map(|kind| types.root_xml[kind].len()),
        Some(1)
    );
}

#[test]
fn detects_by_magic_root_and_name() {
    assert_eq!(
        detected(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR", None),
        "image/png"
    );
    assert_eq!(detected(b"", Some("Pictures/a.png")), "image/png");
    assert_eq!(
        detected(
            b"<?xml version=\"1.0\"?><svg xmlns=\"http://www.w3.org/2000/svg\"/>",
            None
        ),
        "image/svg+xml"
    );
    assert_eq!(
        detected(b"<?xml version=\"1.0\"?><a/>", None),
        "application/xml"
    );
    assert_eq!(detected(b"plain words", None), "text/plain");
    assert_eq!(
        detected(b"plain words", Some("Pictures/x.xml")),
        "application/xml"
    );
    assert_eq!(
        detected(&[0, 1, 2, 3, 0xFF], None),
        "application/octet-stream"
    );
}

#[test]
fn walks_supertypes_as_composite_parser() {
    let found = composite_lookup("application/rdf+xml", |name| {
        (name == "application/xml").then_some(())
    });
    assert_eq!(found, Some(()));
    assert_eq!(composite_lookup("image/x-unknown", |_| None::<()>), None);
}

/// `tika::detect`'s generated supertype table and this registry agree on
/// every registered type.
#[test]
fn supertypes_agree_with_the_detector_tables() {
    let types = types();
    let differing: Vec<String> = types
        .names
        .iter()
        .filter_map(|name| {
            let parsed = MediaType::parse(name)?;
            let here = types.supertype(&parsed).map(|found| found.to_string());
            let there = crate::tika::detect::supertype(name);
            (here != there).then(|| format!("{name}: {here:?} != {there:?}"))
        })
        .collect();
    assert!(types.names.len() > 1500);
    assert!(differing.is_empty(), "{differing:#?}");
}
