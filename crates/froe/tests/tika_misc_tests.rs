//! froe's ports of the image's small Tika leaf parsers (fonts, Java
//! classes, owner files, ANPA wire messages, DBF tables, `AppleSingle` files
//! and mailboxes) against the image's own results.
//!
//! Each corpus `tests/fixtures/tika/<parser>.zip` was written by the
//! generator in `tests/fixtures/tika/<parser>/` and parsed by Tika 1.28.5 inside the running
//! apache/sling:14 image (see each directory's README); froe must agree at
//! four write limits, refusing only the few inputs the bound allows.

mod tika_leaf;

#[test]
fn ms_owner_matches_the_images_tika() {
    tika_leaf::check_corpus("msowner", froe::tika::msowner::parse_ms_owner, 0, true);
}

/// The expected text of a vector: whether the parse threw, and the text.
fn expected(content: &[u8]) -> (bool, Vec<u16>) {
    let content = std::str::from_utf8(content).unwrap();
    let (status, hex) = content.split_once('\n').unwrap();
    let digits: String = hex.chars().filter(char::is_ascii_hexdigit).collect();
    let units = digits
        .as_bytes()
        .chunks(4)
        .map(|unit| u16::from_str_radix(std::str::from_utf8(unit).unwrap(), 16).unwrap())
        .collect();
    (status.starts_with("ERROR"), units)
}

#[test]
fn anpa_matches_the_images_tika() {
    tika_leaf::check_corpus("anpa", froe::tika::anpa::parse_anpa, 14, true);
}

/// The ANPA parser keeps its wire format from one parse to the next; the
/// image parsed the corpus in name order with vector 0000 naming Reuters,
/// so every vector's inherited format is known and none is refused. (The
/// archive holds the whole corpus: dropping a vector would change what the
/// next one inherits.)
#[test]
fn anpa_matches_the_images_tika_with_the_inherited_format() {
    use froe::tika::anpa::{WireFormat, parse_anpa_after, wire_format};
    use froe::tika::{ExtractionError, Metadata, Options};
    let charsets = froe::java_charset::JdkCharsets;
    let archive = std::fs::read(tika_leaf::root().join("anpa.zip")).unwrap();
    let files: std::collections::BTreeMap<String, Vec<u8>> =
        froe::tika::zip::read_archive(&archive)
            .unwrap()
            .into_iter()
            .collect();
    let inputs: Vec<&str> = files
        .keys()
        .filter_map(|name| name.strip_suffix(".bin"))
        .collect();
    let mut state = WireFormat::Anpa1312;
    let mut differing = Vec::new();
    for input in &inputs {
        let content = &files[&format!("{input}.bin")];
        let (failed, units) = expected(&files[&format!("{input}.expected")]);
        let mut metadata = Metadata::new();
        let options = Options {
            write_limit: None,
            charsets: &charsets,
        };
        let result = parse_anpa_after(content, "text/vnd.iptc.anpa", &mut metadata, options, state);
        let agrees = match result {
            Ok(text) => !failed && text.units() == units.as_slice(),
            Err(ExtractionError::Failed { .. }) => failed,
            Err(ExtractionError::Unsupported { .. } | ExtractionError::Undecidable { .. }) => false,
        };
        if !agrees {
            differing.push((*input).to_owned());
        }
        state = wire_format(content, state);
    }
    assert!(
        differing.is_empty(),
        "{} differ: {differing:#?}",
        differing.len()
    );
}

#[test]
fn afm_matches_the_images_tika() {
    tika_leaf::check_corpus("afm", froe::tika::afm::parse_afm, 0, true);
}

/// A `StartCharMetrics` count sizes `new ArrayList(count)` before any
/// metric is read. The image's JVM refuses `Object[]` lengths of
/// `Integer.MAX_VALUE - 1` and more with `OutOfMemoryError: Requested
/// array size exceeds VM limit` whatever its heap (probed: `- 2` gives
/// `Java heap space` under `-Xmx64m`); an array over 64 MiB is left to the
/// heap; a smaller one is allocated and the truncated file fails as usual.
#[test]
fn a_huge_char_metrics_count_fails_as_the_jvm_does() {
    use froe::java_charset::JdkCharsets;
    use froe::tika::{ExtractionError, Metadata, Options, Undecidable};
    let parse = |count: i64| {
        let content = format!("StartFontMetrics 4.1\nStartCharMetrics {count}\nEndFontMetrics\n");
        let options = Options {
            write_limit: None,
            charsets: &JdkCharsets,
        };
        froe::tika::afm::parse_afm(
            content.as_bytes(),
            "application/x-font-adobe-metric",
            &mut Metadata::new(),
            options,
        )
    };
    for count in [2_147_483_647, 2_147_483_646] {
        let failed = parse(count).expect_err("throws");
        assert!(failed.is_java_error(), "{count}: {failed:?}");
        assert_eq!(
            failed,
            ExtractionError::Failed {
                reason: "java.lang.OutOfMemoryError: Requested array size exceeds VM limit".into()
            }
        );
    }
    for count in [2_147_483_645, 16_777_213] {
        assert!(
            matches!(
                parse(count),
                Err(ExtractionError::Undecidable {
                    cause: Undecidable::Heap,
                    ..
                })
            ),
            "{count}"
        );
    }
    let failed = parse(16_777_212).expect_err("throws");
    assert!(
        matches!(failed, ExtractionError::Failed { .. }) && !failed.is_java_error(),
        "{failed:?}"
    );
}

#[test]
fn dbf_matches_the_images_tika() {
    tika_leaf::check_corpus("dbf", froe::tika::dbf::parse_dbf, 0, true);
}

#[test]
fn mbox_matches_the_images_tika() {
    tika_leaf::check_corpus("mbox", froe::tika::mbox::parse_mbox, 0, true);
}

#[test]
fn applefile_matches_the_images_tika() {
    tika_leaf::check_corpus("applefile", froe::tika::applefile::parse_applefile, 0, true);
}

#[test]
fn class_matches_the_images_tika() {
    tika_leaf::check_corpus("class", froe::tika::class::parse_class, 0, true);
}

/// Dynamic constants as a static field's `ConstantValue` (nested, with a
/// null-string handle, a non-handle bootstrap method, an index past the
/// bootstrap methods, an argument that is the constant itself) and
/// attribute lengths that point back, so ASM loops through a cycle 65 535
/// times (`tests/fixtures/tika/class-asm`, `gen_asm.py`'s classes as the
/// image's `ClassParser` read them).
#[test]
fn dynamic_constants_and_attribute_cycles_match_the_images_tika() {
    tika_leaf::check_corpus("class-asm", froe::tika::class::parse_class, 0, true);
}

#[test]
fn ttf_matches_the_images_tika() {
    tika_leaf::check_corpus("ttf", froe::tika::ttf::parse_ttf, 0, true);
}

/// The ANPA vectors of 16511 bytes and more as a data-store binary (or a
/// `ByteArrayInputStream`) presents them: `available()` answers what
/// remains, so the sections are read.
#[test]
fn anpa_over_a_stream_answering_what_remains_matches_the_images_tika() {
    use froe::tika::anpa::parse_anpa_from;
    use froe::tika::oakstream::BlobStream;
    fn parse_remaining(
        content: &[u8],
        media_type: &str,
        metadata: &mut froe::tika::Metadata,
        options: froe::tika::Options<'_>,
    ) -> Result<froe::tika::JavaString, froe::tika::ExtractionError> {
        parse_anpa_from(
            content,
            media_type,
            metadata,
            options,
            None,
            BlobStream::Remaining,
        )
    }
    tika_leaf::check_corpus("anpa-datastore", parse_remaining, 0, false);
}
