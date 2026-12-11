//! `java.net` against what `NetProbe.java` recorded in the pinned image
//! (`tests/fixtures/clean-room/wp12-java-net/`), and Oak's URI verdicts.
//!
//! Spec: `docs/clean-room/spec-java-net-uri-url.md`. Written clean-room;
//! no JDK or prior-port source consulted.

use super::escape::UNPAIRED_SURROGATE_MESSAGE;
use super::{Uri, Url, normalize_file_path, parse_int};
use crate::clean_room::{self, Case, Outcome, VectorFile};

const DIRECTORY: &str = "wp12-java-net";

/// The probe's rendering of a value: `<null>` for none.
fn field(value: Option<&[u16]>) -> Vec<u16> {
    value.map_or_else(|| "<null>".encode_utf16().collect(), <[u16]>::to_vec)
}

fn text(value: impl std::fmt::Display) -> Vec<u16> {
    value.to_string().encode_utf16().collect()
}

/// The probe's ` | ` join.
fn join(fields: &[Vec<u16>]) -> Vec<u16> {
    let mut out = Vec::new();
    for (index, part) in fields.iter().enumerate() {
        if index > 0 {
            out.extend(" | ".encode_utf16());
        }
        out.extend_from_slice(part);
    }
    out
}

/// The `NullPointerException` `toASCIIString` throws for an unpaired
/// surrogate. Once the JIT has compiled the throwing site, the pinned
/// image throws its preallocated exception without a message instead; a
/// vector that recorded that form is matched in that form.
fn unpaired_surrogate(case: &Case) -> Vec<u16> {
    let fast = "!java.lang.NullPointerException: <null>";
    let recorded = match &case.expected {
        Outcome::Returned { result } => result.contains(fast),
        Outcome::Threw { .. } => false,
    };
    if recorded {
        fast.encode_utf16().collect()
    } else {
        format!("!java.lang.NullPointerException: {UNPAIRED_SURROGATE_MESSAGE}")
            .encode_utf16()
            .collect()
    }
}

fn ascii(uri: &Uri, case: &Case) -> Vec<u16> {
    uri.to_ascii_string()
        .unwrap_or_else(|_| unpaired_surrogate(case))
}

/// The probe's `uriFields`.
fn uri_fields(uri: &Uri, case: &Case) -> Vec<u16> {
    join(&[
        field(uri.scheme.as_deref()),
        uri.scheme_specific_part.clone(),
        field(uri.authority.as_deref()),
        field(uri.user_info()),
        field(uri.host()),
        text(uri.port()),
        field(uri.path.as_deref()),
        field(uri.query.as_deref()),
        field(uri.fragment.as_deref()),
        uri.decoded_scheme_specific_part(),
        field(uri.decoded_authority().as_deref()),
        field(uri.decoded_user_info().as_deref()),
        field(uri.decoded_path().as_deref()),
        field(uri.decoded_query().as_deref()),
        field(uri.decoded_fragment().as_deref()),
        uri.text.clone(),
        ascii(uri, case),
        text(uri.opaque),
        text(uri.is_absolute()),
        uri.normalize().text,
    ])
}

fn syntax_error(error: &super::uri::UriSyntaxError) -> Outcome {
    Outcome::Threw {
        class: "java.net.URISyntaxException".to_owned(),
        message: clean_room::escape::escape_utf16(&error.message()),
    }
}

fn uri_case(case: &Case) -> Outcome {
    let input = case.input_utf16().expect("escaped input");
    match Uri::parse(&input) {
        Ok(uri) => Outcome::returned_utf16(&uri_fields(&uri, case)),
        Err(error) => syntax_error(&error),
    }
}

fn hex_units(text: &str) -> Vec<u16> {
    (0..text.len())
        .step_by(4)
        .map(|at| u16::from_str_radix(&text[at..at + 4], 16).expect("four hex digits"))
        .collect()
}

fn resolve_case(case: &Case) -> Outcome {
    let (base, child) = case.input.split_once(',').expect("base,child");
    let (base, child) = (hex_units(base), hex_units(child));
    let base = match Uri::parse(&base) {
        Ok(base) => base,
        Err(error) => return syntax_error(&error),
    };
    let child = match Uri::parse(&child) {
        Ok(child) => child,
        Err(error) => return syntax_error(&error),
    };
    let resolved = base.resolve(&child);
    Outcome::returned_utf16(&join(&[
        resolved.text.clone(),
        field(resolved.authority.as_deref()),
        field(resolved.path.as_deref()),
        field(resolved.host()),
        text(resolved.port()),
        field(resolved.user_info()),
        ascii(&resolved, case),
    ]))
}

/// The probe's `chain`.
fn url_chain(error: &super::UrlError) -> Vec<u16> {
    let mut out = error.to_units();
    let mut cause = error.cause.as_deref();
    while let Some(at) = cause {
        out.extend(" | ".encode_utf16());
        out.extend(at.to_units());
        cause = at.cause.as_deref();
    }
    out
}

fn url_case(case: &Case) -> Outcome {
    let input = case.input_utf16().expect("escaped input");
    let rendered = match Url::parse(&input) {
        Ok(url) => join(&[
            text(&url.protocol),
            field(url.authority.as_deref()),
            field(url.user_info.as_deref()),
            url.host.clone(),
            text(url.port),
            text(url.default_port()),
            field(url.path.as_deref()),
            field(url.query.as_deref()),
            field(url.reference.as_deref()),
            field(url.file().as_deref()),
            url.external_form(),
        ]),
        Err(error) => {
            // The jar handler's null-pointer failures lose their message
            // once HotSpot compiles the throwing path (as `toASCIIString`'s
            // do); a vector that recorded that form is matched in it.
            let fast =
                "!java.net.MalformedURLException: <null> | java.lang.NullPointerException: <null>";
            let recorded_fast =
                matches!(&case.expected, Outcome::Returned { result } if result == fast);
            let null_pointer = error
                .cause
                .as_deref()
                .is_some_and(|cause| cause.class == "java.lang.NullPointerException");
            if recorded_fast && null_pointer {
                return Outcome::returned(fast);
            }
            let mut out: Vec<u16> = "!".encode_utf16().collect();
            out.extend(url_chain(&error));
            out
        }
    };
    Outcome::returned_utf16(&rendered)
}

fn file_case(case: &Case) -> Outcome {
    let input = case.input_utf16().expect("escaped input");
    let path = normalize_file_path(&input);
    // The probe ran in a scratch container whose files are not the
    // image's: of the probed names only those naming `/` exist there.
    let mut depth = 0usize;
    let mut root = path.first() == Some(&u16::from(b'/')) && !path.contains(&0);
    for segment in path.split(|&unit| unit == u16::from(b'/')) {
        match segment {
            [] | [0x2E] => {}
            [0x2E, 0x2E] => depth = depth.saturating_sub(1),
            _ => depth += 1,
        }
    }
    root &= depth == 0;
    Outcome::returned_utf16(&join(&[path, text(root)]))
}

fn parse_int_case(case: &Case) -> Outcome {
    let input = case.input_utf16().expect("escaped input");
    match parse_int(&input) {
        Ok(value) => Outcome::returned_display(value),
        Err(error) => Outcome::Threw {
            class: "java.lang.NumberFormatException".to_owned(),
            message: clean_room::escape::escape_utf16(&error.message),
        },
    }
}

fn check(name: &str, implementation: fn(&Case) -> Outcome) {
    clean_room::load(&format!("{DIRECTORY}/{name}"))
        .compare(implementation)
        .assert_conforms();
}

#[test]
fn hand_picked_uris_parse_as_in_the_image() {
    check("uri.tsv.gz", uri_case);
}

#[test]
fn every_latin_unit_in_every_component_parses_as_in_the_image() {
    check("uri-sweep-0000-02ff.tsv.gz", uri_case);
}

#[test]
fn sampled_bmp_units_in_every_component_parse_as_in_the_image() {
    check("uri-sweep-0300-ffff-step-251.tsv.gz", uri_case);
}

#[test]
fn random_uris_parse_as_in_the_image() {
    let file = clean_room::load(&format!("{DIRECTORY}/uri-fuzz-seed-20261210.tsv.gz"));
    assert_eq!(file.seed(), Some(20_261_210));
    file.compare(uri_case).assert_conforms();
}

#[test]
fn lone_surrogates_in_every_uri_part_parse_as_in_the_image() {
    check("uri-lone.tsv.gz", uri_case);
}

#[test]
fn sampled_supplementary_code_points_in_every_uri_part_parse_as_in_the_image() {
    check("uri-supplementary-step-4099.tsv.gz", uri_case);
}

#[test]
fn lone_surrogates_in_every_url_part_parse_as_in_the_image() {
    check("url-lone.tsv.gz", url_case);
}

#[test]
fn sampled_supplementary_code_points_in_every_url_part_parse_as_in_the_image() {
    check("url-supplementary-step-4099.tsv.gz", url_case);
}

#[test]
fn the_ipv6_literal_grid_parses_as_in_the_image() {
    check("uri-ipv6.tsv.gz", uri_case);
}

#[test]
fn random_ipv6_literals_parse_as_in_the_image() {
    let file = clean_room::load(&format!("{DIRECTORY}/uri-ipv6-fuzz-seed-20261211.tsv.gz"));
    assert_eq!(file.seed(), Some(20_261_211));
    file.compare(uri_case).assert_conforms();
}

#[test]
fn hand_picked_references_resolve_as_in_the_image() {
    check("resolve.tsv.gz", resolve_case);
}

#[test]
fn random_references_resolve_as_in_the_image() {
    check("resolve-fuzz-seed-20261210.tsv.gz", resolve_case);
}

#[test]
fn hand_picked_urls_parse_as_in_the_image() {
    check("url.tsv.gz", url_case);
}

#[test]
fn every_latin_unit_in_every_url_part_parses_as_in_the_image() {
    check("url-sweep-0000-02ff.tsv.gz", url_case);
}

#[test]
fn sampled_bmp_units_in_every_url_part_parse_as_in_the_image() {
    check("url-sweep-0300-ffff-step-251.tsv.gz", url_case);
}

#[test]
fn random_urls_parse_as_in_the_image() {
    check("url-fuzz-seed-20261210.tsv.gz", url_case);
}

#[test]
fn file_paths_normalize_as_in_the_image() {
    check("file.tsv.gz", file_case);
}

#[test]
fn ports_parse_as_in_the_image() {
    check("parse-int.tsv.gz", parse_int_case);
}

/// Oak's verdicts on `new URI(value)` for `URI`-typed values: 1,505 strings
/// (`tests/fixtures/java-uri-verdicts.tsv`), as UTF-16 units.
#[test]
fn uri_values_meet_oaks_verdicts() {
    let verdicts = include_str!("../../../tests/fixtures/java-uri-verdicts.tsv");
    let mut count = 0;
    for line in verdicts.lines().filter(|line| !line.starts_with('#')) {
        let (verdict, units) = line.split_once('\t').expect("verdict and input");
        let units: Vec<u16> = if units == "-" {
            Vec::new()
        } else {
            units
                .split(' ')
                .map(|unit| u16::from_str_radix(unit, 16).expect("hex unit"))
                .collect()
        };
        let wanted = verdict == "true";
        assert_eq!(Uri::parse(&units).is_ok(), wanted, "{units:04x?}");
        if let Ok(text) = String::from_utf16(&units) {
            assert_eq!(super::is_valid_java_uri(&text), wanted, "{text:?}");
        }
        count += 1;
    }
    assert_eq!(count, 1_505);
}

/// The local parity corpora (not committed): every `*.tsv.gz` or `*.tsv`
/// under `FROE_WP12_PARITY_DIRECTORY`, compared by the mode its name
/// starts with (`uri-`, `resolve-`, `url-`).
#[test]
#[ignore = "needs the local parity corpus: FROE_WP12_PARITY_DIRECTORY"]
fn the_local_parity_corpus_matches_the_image() {
    let directory = std::env::var("FROE_WP12_PARITY_DIRECTORY")
        .expect("FROE_WP12_PARITY_DIRECTORY names the corpus directory");
    let mut entries: Vec<_> = std::fs::read_dir(&directory)
        .expect("readable corpus directory")
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            let name = path.to_string_lossy();
            name.ends_with(".tsv") || name.ends_with(".tsv.gz")
        })
        .collect();
    entries.sort();
    assert!(!entries.is_empty(), "no *.tsv or *.tsv.gz in {directory}");
    for path in entries {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let implementation: fn(&Case) -> Outcome = if name.starts_with("uri-") {
            uri_case
        } else if name.starts_with("resolve-") {
            resolve_case
        } else if name.starts_with("url-") {
            url_case
        } else {
            continue;
        };
        let bytes = std::fs::read(&path).expect("readable corpus file");
        let bytes = if path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("gz"))
        {
            clean_room::gzip::gunzip(&bytes).unwrap_or_else(|error| panic!("{name}: {}", error.0))
        } else {
            bytes
        };
        let content = String::from_utf8(bytes).expect("UTF-8 corpus");
        let file = VectorFile::parse(&name, &content).unwrap_or_else(|reason| panic!("{reason}"));
        let comparison = file.compare(implementation);
        eprintln!(
            "{name}: {} cases, {} divergent fields",
            comparison.compared,
            comparison.divergences.len()
        );
        comparison.assert_conforms();
    }
}
