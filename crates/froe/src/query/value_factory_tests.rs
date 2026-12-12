//! The image's `ValueFactory` outcomes (the probe's `vf` lines, probe
//! follow-up 2 of plan 0013) against [`ValueFactory::create_text_value`].

use super::*;

/// A factory over the image's registry, as far as the cases use it.
fn factory() -> ValueFactory {
    ValueFactory {
        namespaces: SessionNamespaces::from_pairs(&[
            ("jcr", "http://www.jcp.org/jcr/1.0"),
            ("nt", "http://www.jcp.org/jcr/nt/1.0"),
            ("rep", "internal"),
        ]),
    }
}

/// `ok <Oak text>`, or `<class>: <message>[ || cause <class>: <message>]`,
/// as the probe's `vf` lines print the image's factory. The probe printed
/// `Value.getString()`, the JCR form, which for these cases is the Oak
/// form except that the empty path prints as `.` (`getJcrPath("")`).
fn outcome(property_type: PropertyType, text: &str) -> String {
    match factory()
        .create_text_value(property_type, text)
        .expect("a text type")
    {
        Ok(value) => match &value.values[..] {
            [Value::String(text)] if value.property_type == property_type => {
                format!("ok {}", text.lossy())
            }
            other => panic!("one {property_type:?} string: {other:?}"),
        },
        Err(error) => {
            assert_eq!(error.phase, crate::query::ErrorPhase::WhileIterating);
            let mut text = error.to_string();
            if let Some(cause) = &error.cause {
                text = format!("{text} || cause {cause}");
            }
            text
        }
    }
}

fn check(property_type: PropertyType, cases: &[(&str, String)]) {
    for (text, expected) in cases {
        assert_eq!(&outcome(property_type, text), expected, "{text:?}");
    }
}

const VFE: &str = "javax.jcr.ValueFormatException: ";

fn ok(text: &str) -> String {
    format!("ok {text}")
}

#[test]
fn names_are_mapped_and_validated_as_the_factory_does() {
    let invalid = |text: &str| format!("{VFE}Invalid name: {text}");
    check(
        PropertyType::Name,
        &[
            ("", invalid("")),
            ("a:", invalid("a:")),
            (":a", invalid(":a")),
            ("{http://www.jcp.org/jcr/1.0}title", ok("jcr:title")),
            (
                "{http://unknown.example/x}a",
                invalid("{http://unknown.example/x}a"),
            ),
            ("a/b", invalid("a/b")),
            ("[x]", invalid("[x]")),
            ("a b", ok("a b")),
            (" a", ok(" a")),
            ("{}x", ok("x")),
            ("{internal}x", ok("rep:x")),
            ("jcr:title", ok("jcr:title")),
            ("foo:bar", ok("foo:bar")),
            ("a[1]", invalid("a[1]")),
            ("{x}y", ok("{x}y")),
            (".", invalid(".")),
            ("..", invalid("..")),
            (
                "{http://www.jcp.org/jcr/1.0}",
                invalid("{http://www.jcp.org/jcr/1.0}"),
            ),
            ("{http:x", invalid("{http:x")),
        ],
    );
}

#[test]
fn paths_are_mapped_and_validated_as_the_factory_does() {
    let invalid = |text: &str| format!("{VFE}Invalid path: {text}");
    check(
        PropertyType::Path,
        &[
            // The probe printed `.`, `getJcrPath("")`.
            ("", ok("")),
            ("/", ok("/")),
            ("//", invalid("//")),
            ("a/../..", ok("..")),
            ("/a[0]", ok("/a")),
            // An identifier path is kept as given, never resolved.
            ("[x]", ok("[x]")),
            ("[]", ok("[]")),
            ("[", invalid("[")),
            ("a[", invalid("a[")),
            ("/a/./b", ok("/a/b")),
            ("{http://www.jcp.org/jcr/1.0}x/y", ok("jcr:x/y")),
            ("..", ok("..")),
            ("/..", invalid("/..")),
            ("a:b:c", invalid("a:b:c")),
            ("a/[x]", invalid("a/[x]")),
            ("/a/", ok("/a")),
            (
                "{http://unknown.example/x}a",
                invalid("{http://unknown.example/x}a"),
            ),
        ],
    );
}

#[test]
fn references_are_uuids_as_the_factory_checks_them() {
    for (text, valid) in [
        ("", false),
        ("x", false),
        ("1-2-3-4-5", true),
        ("00000000-0000-0000-0000-000000000000", true),
        ("123456789-0-0-0-0", true),
        ("0-0-0-0-0-0", false),
        ("-1-0-0-0-0", false),
        ("+1-0-0-0-0", true),
        ("1-2-3-4-1234567890123", true),
        ("00000000-0000-0000-0000-0000000000000", false),
    ] {
        let expected = if valid {
            ok(text)
        } else {
            format!("{VFE}Invalid reference value {text}")
        };
        assert_eq!(outcome(PropertyType::Reference, text), expected, "{text:?}");
    }
    let invalid = |text: &str| format!("{VFE}Invalid weak reference value {text}");
    check(
        PropertyType::WeakReference,
        &[
            ("", invalid("")),
            ("x", invalid("x")),
            ("1-2-3-4-5", ok("1-2-3-4-5")),
        ],
    );
}

#[test]
fn uris_are_parsed_by_the_clean_room_java_net_uri() {
    let invalid = |text: &str, cause: &str| {
        format!(
            "{VFE}Invalid value {text} for type URI || cause java.net.URISyntaxException: \
             {cause}: {text}"
        )
    };
    check(
        PropertyType::Uri,
        &[
            (
                "a b",
                invalid("a b", "Illegal character in path at index 1"),
            ),
            (
                "http://",
                invalid("http://", "Expected authority at index 7"),
            ),
            (":x", invalid(":x", "Expected scheme name at index 0")),
            ("%zz", invalid("%zz", "Malformed escape pair at index 0")),
            (
                "http://[::1",
                invalid(
                    "http://[::1",
                    "Expected closing bracket for IPv6 address at index 11",
                ),
            ),
            (
                "mailto:",
                invalid("mailto:", "Expected scheme-specific part at index 7"),
            ),
            ("", ok("")),
            (
                "http://a/b c",
                invalid("http://a/b c", "Illegal character in path at index 10"),
            ),
            ("urn:isbn:1", ok("urn:isbn:1")),
            (
                "a#b#c",
                invalid("a#b#c", "Illegal character in fragment at index 3"),
            ),
        ],
    );
}

#[test]
fn other_types_are_left_to_the_caller() {
    assert_eq!(outcome(PropertyType::String, "[x] a"), ok("[x] a"));
    for other in [
        PropertyType::Binary,
        PropertyType::Long,
        PropertyType::Double,
        PropertyType::Decimal,
        PropertyType::Boolean,
        PropertyType::Date,
    ] {
        assert!(factory().create_text_value(other, "1").is_none());
    }
}
