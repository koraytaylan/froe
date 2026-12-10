//! The image's Tika against froe's port for the `idml` vectors under
//! `tests/fixtures/tika/idml/` (see the README there).

mod tika_leaf;

use std::collections::BTreeMap;

#[test]
fn idml_matches_the_images_tika() {
    let tally = tika_leaf::check_corpus("idml", froe::tika::idml::parse_idml, 0, true);
    let mut reasons: BTreeMap<&str, usize> = BTreeMap::new();
    for line in &tally.refused {
        let reason = line
            .split_once(".bin: ")
            .map_or(line.as_str(), |(_, reason)| reason);
        *reasons.entry(reason).or_default() += 1;
    }
    for (reason, count) in &reasons {
        eprintln!("{count:5} refused: {reason}");
    }
}

/// The vectors whose spread carries no `PageCount`, so `IDMLParser` calls
/// `Integer.parseInt(null)`: the root cause the image's own `IDMLParser`
/// threw for each of them, run directly on its JDK 21.0.10, is
/// `java.lang.NumberFormatException: Cannot parse null string` — the
/// wording JDK 21 uses, with no `: null` suffix (the corpus's `.expected`
/// files record only the throwable's class, so the message is pinned here).
#[test]
fn a_missing_page_count_fails_with_jdk_21s_message() {
    const NULL_PAGE_COUNT: [&str; 16] = [
        "idml-0012",
        "idml-0072",
        "idml-0122",
        "idml-0166",
        "idml-0175",
        "idml-0202",
        "idml-0217",
        "idml-0222",
        "idml-0235",
        "idml-0238",
        "idml-0259",
        "idml-0269",
        "idml-0345",
        "idml-0404",
        "idml-0414",
        "idml-0489",
    ];
    let archive = std::fs::read(tika_leaf::root().join("idml.zip")).unwrap();
    let files: BTreeMap<String, Vec<u8>> = froe::tika::zip::read_archive(&archive)
        .unwrap()
        .into_iter()
        .map(|(name, bytes)| (name.rsplit('/').next().unwrap_or(&name).to_owned(), bytes))
        .collect();
    for name in NULL_PAGE_COUNT {
        let media_type = String::from_utf8_lossy(&files[&format!("{name}.type")])
            .trim()
            .to_owned();
        let result = froe::tika::idml::parse_idml(
            &files[&format!("{name}.bin")],
            &media_type,
            &mut froe::tika::Metadata::new(),
            froe::tika::Options {
                write_limit: None,
                charsets: &froe::java_charset::JdkCharsets,
            },
        );
        match result {
            Err(froe::tika::ExtractionError::Failed { reason }) => assert!(
                reason.ends_with("java.lang.NumberFormatException: Cannot parse null string"),
                "{name}: {reason}"
            ),
            other => panic!("{name}: {other:?}"),
        }
    }
}
