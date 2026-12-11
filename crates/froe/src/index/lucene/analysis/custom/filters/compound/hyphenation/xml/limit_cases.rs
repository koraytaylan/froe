//! The `jdk.xml` limit cases of `XmlLimitsProbe` for the hyphenation
//! reader's parser (`c4/`), against what the image's plain SAX parser did
//! with a counting handler: the start-element events and the characters
//! delivered before the outcome, and the outcome — `OK` or the
//! `SAXParseException`'s text. Names, expansions and attributes at the
//! image's values (`cases`), the entity sizes and node counts at its values
//! (`large`) and at the lowered values the probe sets as system properties
//! (`reduced`, the seeded `c4fuzz` subset).

use super::super::super::super::super::error::JavaException;
use super::limits::with_lowered;
use super::{Attribute, Handler, XmlError};
use crate::clean_room::{self, Outcome};
use crate::java_charset::JdkCharsets;

/// What the probe's counting handler counts.
#[derive(Default)]
struct Counting {
    starts: usize,
    characters: usize,
}

impl Handler for Counting {
    fn start_element(&mut self, _: &[u16], _: &[Attribute]) -> Result<(), JavaException> {
        self.starts += 1;
        Ok(())
    }

    fn end_element(&mut self, _: &[u16]) -> Result<(), JavaException> {
        Ok(())
    }

    fn characters(&mut self, text: &[u16]) -> Result<(), JavaException> {
        self.characters += text.len();
        Ok(())
    }
}

/// `s=STARTS;c=CHARS|OUTCOME` for `bytes` parsed as the probe parses them
/// (`hyph.xml` in `/opt/sling`).
fn outcome(bytes: &[u8]) -> String {
    let mut handler = Counting::default();
    let parsed = super::parse(
        bytes,
        None,
        "hyph.xml",
        &super::user_directory_uri("/opt/sling"),
        &JdkCharsets,
        &mut handler,
    );
    let outcome = match parsed {
        Ok(()) => "OK".to_owned(),
        Err(XmlError::Fatal(fatal)) => {
            let mut text = "E:org.xml.sax.SAXParseException".to_owned();
            if let Some(system_id) = &fatal.system_id {
                text.push_str("; systemId: ");
                text.push_str(system_id);
            }
            format!(
                "{text}; lineNumber: {}; columnNumber: {}; {}",
                fatal.line, fatal.column, fatal.message
            )
        }
        Err(XmlError::Handler(exception)) => format!("handler: {exception}"),
        Err(XmlError::Unsupported(what)) => format!("unsupported: {}", what.0),
        Err(XmlError::Undecidable(_, what)) => format!("unsupported: {what}"),
        Err(XmlError::Rerun) => "rerun".to_owned(),
    };
    format!("s={};c={}|{outcome}", handler.starts, handler.characters)
}

/// What the comparison keeps of `s=;c=[;w=]|OUTCOME`: the counts of a
/// parse that ends normally, without the ignorable whitespace count, which
/// the hyphenation reader's handler has no event for; of a failed parse
/// only its outcome. The events before a failure are lost with the grammar
/// `loadPatterns` throws away, and the image groups characters across an
/// entity's end into one event where the port delivers each entity's own.
fn kept(result: &str) -> String {
    let (counts, outcome) = result.split_once('|').unwrap_or((result, ""));
    if outcome != "OK" {
        return outcome.to_owned();
    }
    let counts: Vec<&str> = counts
        .split(';')
        .filter(|count| !count.starts_with("w="))
        .collect();
    format!("{}|{outcome}", counts.join(";"))
}

/// Compares every `c4/` case of `path` but the ones `skip` names.
fn compare(path: &str, skip: &dyn Fn(&str) -> bool) {
    let file = clean_room::load(path);
    let mut compared = 0;
    let mut failures = Vec::new();
    for case in &file.cases {
        let Some(rest) = case.identifier.strip_prefix("c4/") else {
            continue;
        };
        if skip(rest) {
            continue;
        }
        let Outcome::Returned { result } = &case.expected else {
            panic!("{}: the probe threw", case.identifier);
        };
        let image = clean_room::escape::unescape(result)
            .map_or_else(|_| result.clone(), |image| kept(&image));
        let port = kept(&outcome(&case.input_bytes().expect("hex input")));
        if port != image {
            failures.push(format!(
                "{}\n  image {image}\n  port  {port}",
                case.identifier
            ));
        }
        compared += 1;
    }
    assert!(compared > 0, "{path}: no c4 case");
    assert!(
        failures.is_empty(),
        "{path}: {} of {compared} differ:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn grammars_meet_the_limits_where_the_image_does() {
    compare("wp13-jdk-xml/cases.tsv.gz", &|rest| {
        rest.starts_with("stax/") || rest.starts_with("ucs/")
    });
}

#[test]
fn grammars_meet_the_entity_size_and_node_limits_where_the_image_does() {
    compare("wp13-jdk-xml/large.tsv.gz", &|_| false);
}

#[test]
fn grammars_meet_lowered_limits_where_the_image_does() {
    with_lowered(|| compare("wp13-jdk-xml/reduced.tsv.gz", &|_| false));
}

#[test]
fn nodes_are_counted_where_the_image_counts_them() {
    with_lowered(|| compare("wp13-jdk-xml/nodes.tsv.gz", &|_| false));
}

#[test]
fn an_entity_value_the_stream_ends_in_fails_where_the_image_does() {
    with_lowered(|| compare("wp13-jdk-xml/literal-end.tsv.gz", &|_| false));
}

#[test]
fn limits_trip_where_the_image_does_at_every_load_alignment() {
    with_lowered(|| compare("wp13-jdk-xml/align.tsv.gz", &|_| false));
}

#[test]
fn random_grammars_meet_lowered_limits_where_the_image_does() {
    with_lowered(|| compare("wp13-jdk-xml/c4-fuzz-seed-20261213.tsv.gz", &|_| false));
}

/// A larger corpus from the probe (`c4fuzz SEED COUNT`), run locally:
/// `HX_C4_FUZZ=/absolute/path.tsv.gz`.
#[test]
fn local_fuzz_run() {
    let Ok(path) = std::env::var("HX_C4_FUZZ") else {
        return;
    };
    with_lowered(|| compare(&path, &|_| false));
}
