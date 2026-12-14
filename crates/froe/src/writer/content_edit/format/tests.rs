use std::path::PathBuf;

use super::{
    FormatProblem, MAXIMUM_LINE_BYTES, MAXIMUM_NESTING_DEPTH, parse_batch, parse_node_spec,
    parse_operation, parse_property, print_node_spec, print_operation, print_property,
};
use crate::content::property::PropertyType;
use crate::journal::parse_record_identifier_text;
use crate::writer::content_edit::model::{
    BinarySource, Condition, ContentPath, NodeSpec, Operation, PathProblem, TypedProperty,
    TypedValue, ValueProblem, canonical_decimal,
};

/// A small deterministic generator, so a failing case reproduces.
struct Generator(u64);

impl Generator {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, bound: u64) -> usize {
        (self.next() % bound) as usize
    }

    fn pick<'item>(&mut self, items: &[&'item str]) -> &'item str {
        items[self.below(items.len() as u64)]
    }

    fn text(&mut self) -> String {
        const PIECES: [&str; 12] = [
            "a", "Z", " ", "\"", "\\", "\n", "\t", "\u{1}", "é", "日本", "🦀", "/",
        ];
        (0..self.below(6)).map(|_| self.pick(&PIECES)).collect()
    }

    fn name(&mut self) -> String {
        const NAMES: [&str; 8] = [
            "jcr:title",
            "sling:resourceType",
            "a",
            "cq:tags",
            "x y",
            "é",
            "n1",
            "jcr:content",
        ];
        self.pick(&NAMES).to_owned()
    }

    fn path(&mut self) -> ContentPath {
        let mut path = ContentPath::root();
        for _ in 0..self.below(4) {
            path = path.child(&self.name()).unwrap();
        }
        path
    }

    fn value(&mut self, property_type: PropertyType) -> TypedValue {
        let text = |kind, text: &str| TypedValue::from_text(kind, text).unwrap();
        match property_type {
            PropertyType::String => TypedValue::String(self.text()),
            PropertyType::Uri => TypedValue::Uri(self.text()),
            PropertyType::Binary => TypedValue::Binary(self.binary()),
            PropertyType::Long => TypedValue::Long(self.next() as i64),
            PropertyType::Double => TypedValue::Double(
                [
                    0.0,
                    -0.0,
                    1.5,
                    1e-300,
                    1e300,
                    f64::NAN,
                    f64::INFINITY,
                    f64::NEG_INFINITY,
                ][self.below(8)],
            ),
            PropertyType::Boolean => TypedValue::Boolean(self.next().is_multiple_of(2)),
            PropertyType::Date => text(
                PropertyType::Date,
                self.pick(&["2026-12-08T10:00:00.000Z", "-0001-01-01T00:00:00.000+05:30"]),
            ),
            PropertyType::Decimal => text(
                PropertyType::Decimal,
                self.pick(&["1.50", "-1E+3", "0.0000001", "12345678901234567890.1"]),
            ),
            other => TypedValue::from_text(other, &format!("v{}", self.text())).unwrap(),
        }
    }

    fn binary(&mut self) -> BinarySource {
        match self.below(4) {
            0 => BinarySource::File(PathBuf::from("./x.png")),
            1 => BinarySource::Inline((0..self.below(7)).map(|_| self.next() as u8).collect()),
            2 => BinarySource::Preserved {
                record: parse_record_identifier_text(
                    "f81378fb-92b1-4b52-a5c8-e0a67152ed2c.000221a8",
                )
                .unwrap(),
                length: self.next() >> 1,
            },
            _ => BinarySource::External {
                identifier: "0123abcd#42".to_owned(),
            },
        }
    }

    fn property(&mut self) -> TypedProperty {
        let property_type = PropertyType::from_tag(self.below(12) as u8 + 1).unwrap();
        if self.next().is_multiple_of(2) {
            TypedProperty::single(self.value(property_type))
        } else {
            let values = (0..self.below(4))
                .map(|_| self.value(property_type))
                .collect();
            TypedProperty::multiple(property_type, values).unwrap()
        }
    }

    fn node(&mut self, depth: usize) -> NodeSpec {
        let mut node = NodeSpec {
            primary_type: (!self.next().is_multiple_of(3)).then(|| "nt:unstructured".to_owned()),
            mixins: (0..self.below(3))
                .map(|index| format!("mix:m{index}"))
                .collect(),
            ..NodeSpec::default()
        };
        for index in 0..self.below(4) {
            node.properties.push((format!("p{index}"), self.property()));
        }
        if depth > 0 {
            for index in 0..self.below(3) {
                node.children
                    .push((format!("c{index}"), self.node(depth - 1)));
            }
        }
        node
    }

    fn operation(&mut self) -> Operation {
        match self.below(15) {
            0 => Operation::Test {
                path: self.path(),
                condition: Condition::Exists(self.next().is_multiple_of(2)),
            },
            1 => Operation::Test {
                path: self.path(),
                condition: Condition::PropertyEquals {
                    name: self.name(),
                    property: self.property(),
                },
            },
            2 => Operation::Test {
                path: self.path(),
                condition: Condition::PropertyAbsent { name: self.name() },
            },
            3 => Operation::TestHead {
                head: parse_record_identifier_text("f81378fb-92b1-4b52-a5c8-e0a67152ed2c:7")
                    .unwrap(),
            },
            4 => Operation::Set {
                path: self.path(),
                name: self.name(),
                property: self.property(),
            },
            5 => Operation::RemoveProperty {
                path: self.path(),
                name: self.name(),
            },
            6 => Operation::AddNode {
                path: self.path().child("new").unwrap(),
                node: self.node(2),
            },
            7 => Operation::RemoveNode { path: self.path() },
            8 => Operation::Move {
                from: self.path(),
                to: self.path(),
            },
            9 => Operation::Copy {
                from: self.path(),
                to: self.path(),
            },
            10 => Operation::OrderBefore {
                path: self.path(),
                before: (self.next().is_multiple_of(2)).then(|| self.name()),
            },
            12 => Operation::SetPrimaryType {
                path: self.path(),
                primary_type: "nt:folder".to_owned(),
            },
            13 => Operation::Lock {
                path: self.path(),
                deep: self.next().is_multiple_of(2),
            },
            14 => Operation::Unlock { path: self.path() },
            _ => {
                if self.next().is_multiple_of(2) {
                    Operation::Rename {
                        path: self.path(),
                        name: self.name(),
                    }
                } else {
                    Operation::SetMixins {
                        path: self.path(),
                        mixins: vec!["mix:referenceable".to_owned()],
                    }
                }
            }
        }
    }
}

#[test]
fn printing_then_parsing_returns_every_generated_operation() {
    let mut generator = Generator(0x9E37_79B9_7F4A_7C15);
    let mut batch = String::new();
    let mut expected = Vec::new();
    for _ in 0..2_000 {
        let operation = generator.operation();
        let line = print_operation(&operation);
        assert_eq!(parse_operation(&line).unwrap(), operation, "line: {line}");
        batch.push_str(&line);
        batch.push('\n');
        expected.push(operation);
    }
    assert_eq!(parse_batch(batch.as_bytes()).unwrap(), expected);
}

#[test]
fn printing_then_parsing_returns_every_generated_node_and_property() {
    let mut generator = Generator(0xD1B5_4A32_D192_ED03);
    for _ in 0..500 {
        let node = generator.node(3);
        assert_eq!(parse_node_spec(&print_node_spec(&node)).unwrap(), node);
        let property = generator.property();
        assert_eq!(
            parse_property(&print_property(&property)).unwrap(),
            property
        );
    }
}

#[test]
fn a_single_value_and_a_one_element_array_stay_distinct() {
    let single = parse_property(r#"{"type":"String","value":"a"}"#).unwrap();
    let multiple = parse_property(r#"{"type":"String","values":["a"]}"#).unwrap();
    assert!(!single.is_multiple());
    assert!(multiple.is_multiple());
    assert_ne!(single, multiple);
    let empty = parse_property(r#"{"type":"Long","values":[]}"#).unwrap();
    assert_eq!(empty.property_type(), PropertyType::Long);
    assert_eq!(empty.values(), []);
}

#[test]
fn a_long_is_read_exactly_beyond_double_precision() {
    let property = parse_property(r#"{"type":"Long","value":9007199254740993}"#).unwrap();
    assert_eq!(property.values(), [TypedValue::Long(9_007_199_254_740_993)]);
}

#[test]
fn decimals_render_as_big_decimal_to_string() {
    for (input, expected) in [
        ("1.50", "1.50"),
        ("-0.00", "0.00"),
        ("+5", "5"),
        ("00012", "12"),
        (".5", "0.5"),
        ("5.", "5"),
        ("1e3", "1E+3"),
        ("1.5E+3", "1.5E+3"),
        ("12e-3", "0.012"),
        ("0.000001", "0.000001"),
        ("0.0000001", "1E-7"),
        ("-123.45e-10", "-1.2345E-8"),
        ("0E+3", "0E+3"),
        // `Character.digit`: Arabic-Indic and fullwidth digits, exponent too.
        ("\u{0661}\u{0662}.\u{0665}", "12.5"),
        ("\u{ff11}E\u{ff13}", "1E+3"),
    ] {
        assert_eq!(
            canonical_decimal(input).as_deref(),
            Some(expected),
            "{input}"
        );
    }
    for input in [
        "",
        "-",
        ".",
        "1e",
        "abc",
        "1.2.3",
        "1e2147483648",
        "NaN",
        "1_0",
        " 1",
        // A supplementary digit is a surrogate pair to Java, not a digit.
        "\u{1d7cf}",
    ] {
        assert_eq!(canonical_decimal(input), None, "{input:?}");
    }
}

fn problem(line: &str) -> (String, FormatProblem) {
    let error = parse_operation(line).unwrap_err();
    (error.field, error.problem)
}

#[test]
fn malformed_json_names_the_offset() {
    assert!(matches!(
        problem(r#"{"op":"remove-node","path":"/a""#).1,
        FormatProblem::MalformedJson { offset: 31, .. }
    ));
    assert!(matches!(
        problem("{} x").1,
        FormatProblem::MalformedJson { .. }
    ));
    assert!(matches!(
        problem(r#"{"op":"x\ud800"}"#).1,
        FormatProblem::MalformedJson { .. }
    ));
    assert!(matches!(
        problem("{\"op\":\"a\u{1}\"}").1,
        FormatProblem::MalformedJson { .. }
    ));
    assert!(matches!(
        problem(r#"{"a":01}"#).1,
        FormatProblem::MalformedJson { .. }
    ));
}

#[test]
fn unknown_and_duplicate_fields_are_refused() {
    assert_eq!(
        problem(r#"{"op":"remove-node","path":"/a","recursive":true}"#),
        ("recursive".to_owned(), FormatProblem::UnknownField)
    );
    assert_eq!(
        problem(r#"{"op":"remove-node","path":"/a","path":"/b"}"#).1,
        FormatProblem::DuplicateKey("path".to_owned())
    );
    assert_eq!(
        problem(
            r#"{"op":"set","path":"/a","property":"p","value":{"type":"Long","value":1,"vlaue":2}}"#
        ),
        ("value.vlaue".to_owned(), FormatProblem::UnknownField)
    );
    assert_eq!(
        problem(r#"{"op":"frobnicate"}"#).1,
        FormatProblem::UnknownOperation("frobnicate".to_owned())
    );
    assert_eq!(
        problem(r#"{"op":"remove-node"}"#),
        ("path".to_owned(), FormatProblem::MissingField)
    );
}

#[test]
fn invalid_paths_and_names_are_refused() {
    for (path, expected) in [
        ("a/b", PathProblem::NotAbsolute),
        ("/a/", PathProblem::TrailingSlash),
    ] {
        let line = format!(r#"{{"op":"remove-node","path":"{path}"}}"#);
        assert_eq!(problem(&line).1, FormatProblem::InvalidPath(expected));
    }
    for path in [
        "/a//b", "/a/../b", "/a/./b", "/:hidden", "/a[2]", "/a|b", "/a*",
    ] {
        let line = format!(r#"{{"op":"remove-node","path":"{path}"}}"#);
        assert!(
            matches!(
                problem(&line).1,
                FormatProblem::InvalidPath(PathProblem::InvalidSegment { .. })
            ),
            "{path}"
        );
    }
    assert!(matches!(
        problem(r#"{"op":"rename","path":"/a","name":"b/c"}"#),
        (field, FormatProblem::InvalidName { .. }) if field == "name"
    ));
    assert!(matches!(
        problem(r#"{"op":"add-node","path":"/a","children":{":x":{}}}"#),
        (field, FormatProblem::InvalidName { .. }) if field == "children.:x"
    ));
}

#[test]
fn values_of_the_wrong_type_or_grammar_are_refused() {
    let set = |value: &str| {
        problem(&format!(
            r#"{{"op":"set","path":"/a","property":"p","value":{value}}}"#
        ))
    };
    assert_eq!(
        set(r#"{"type":"Long","value":1.5}"#),
        (
            "value.value".to_owned(),
            FormatProblem::InvalidValue(ValueProblem::Unparseable {
                property_type: PropertyType::Long,
                details: "not an integer within 64 bits"
            })
        )
    );
    let invalid_values = [
        r#"{"type":"Double","value":"1.5"}"#,
        r#"{"type":"Double","value":1e400}"#,
        r#"{"type":"Date","value":"2026-12-08"}"#,
        r#"{"type":"Decimal","value":"1,5"}"#,
        r#"{"type":"Name","value":""}"#,
        r#"{"type":"Binary","value":{"base64":"QQ="}}"#,
        r#"{"type":"Binary","value":{"base64":"QR=="}}"#,
        r#"{"type":"Binary","value":{"record":"x","length":1}}"#,
    ];
    for value in invalid_values {
        assert!(
            matches!(set(value).1, FormatProblem::InvalidValue(_)),
            "{value}"
        );
    }
    let wrong_shapes = [
        r#"{"type":"Long","value":"1"}"#,
        r#"{"type":"Boolean","value":"true"}"#,
        r#"{"type":"Binary","value":{}}"#,
        r#"{"type":"String"}"#,
    ];
    for value in wrong_shapes {
        assert!(
            matches!(set(value).1, FormatProblem::WrongShape { .. }),
            "{value}"
        );
    }
    assert_eq!(
        set(r#"{"type":"string","value":"a"}"#).1,
        FormatProblem::UnknownType("string".to_owned())
    );
    assert_eq!(
        set(r#"{"type":"String","value":"a","values":["b"]}"#),
        ("value.values".to_owned(), FormatProblem::UnknownField)
    );
}

#[test]
fn type_and_mixin_properties_have_their_own_fields() {
    assert!(matches!(
        problem(r#"{"op":"set","path":"/a","property":"jcr:primaryType","value":{"type":"Name","value":"nt:base"}}"#).1,
        FormatProblem::ReservedProperty(_)
    ));
    assert!(matches!(
        problem(r#"{"op":"add-node","path":"/a","properties":{"jcr:mixinTypes":{"type":"Name","values":[]}}}"#).1,
        FormatProblem::ReservedProperty(_)
    ));
}

#[test]
fn a_test_takes_exactly_one_condition() {
    for line in [
        r#"{"op":"test","path":"/a"}"#,
        r#"{"op":"test","path":"/a","exists":true,"property":"p"}"#,
        r#"{"op":"test","path":"/a","property":"p"}"#,
        r#"{"op":"test","path":"/a","exists":true,"absent":true}"#,
    ] {
        assert_eq!(problem(line).1, FormatProblem::AmbiguousCondition, "{line}");
    }
}

#[test]
fn nesting_beyond_the_bound_is_refused() {
    let deep = "[".repeat(MAXIMUM_NESTING_DEPTH + 2);
    assert_eq!(problem(&deep).1, FormatProblem::TooDeep);
}

#[test]
fn a_line_beyond_the_bound_is_refused_as_too_long() {
    // One byte over, newline included in the read: only the parser's own
    // bound sees it. The JSON is otherwise valid (a string).
    let just_over = format!("\"{}\"\n", "a".repeat(MAXIMUM_LINE_BYTES - 1));
    let error = parse_batch(just_over.as_bytes()).unwrap_err();
    assert_eq!((error.line, error.problem), (1, FormatProblem::LineTooLong));
    // Far over: the line reader stops at the bound rather than buffer it.
    let far_over = format!("\"{}\"\n", "a".repeat(MAXIMUM_LINE_BYTES + 100));
    let error = parse_batch(far_over.as_bytes()).unwrap_err();
    assert_eq!((error.line, error.problem), (1, FormatProblem::LineTooLong));
}

#[test]
fn a_batch_names_the_failing_line_and_skips_blank_ones() {
    let batch = "\n{\"op\":\"remove-node\",\"path\":\"/a\"}\r\n\n{\"op\":\"remove-node\"}\n";
    let error = parse_batch(batch.as_bytes()).unwrap_err();
    assert_eq!(error.line, 4);
    assert_eq!(error.to_string(), "line 4: path: required but missing");
    assert_eq!(parse_batch(&b"\n  \n"[..]).unwrap(), Vec::new());
    let error = parse_batch(&b"{\"op\":\"remove-node\",\"path\":\"/\xff\"}"[..]).unwrap_err();
    assert_eq!((error.line, error.problem), (1, FormatProblem::NotUtf8));
}

#[test]
fn content_paths_navigate() {
    let path = ContentPath::parse("/content/site/en").unwrap();
    assert_eq!(path.name(), Some("en"));
    assert_eq!(path.parent().unwrap().as_str(), "/content/site");
    assert_eq!(
        ContentPath::parse("/a").unwrap().parent(),
        Some(ContentPath::root())
    );
    assert_eq!(
        path.segments().collect::<Vec<_>>(),
        ["content", "site", "en"]
    );
    assert!(path.is_same_or_descendant_of(&ContentPath::parse("/content").unwrap()));
    assert!(
        !ContentPath::parse("/contents")
            .unwrap()
            .is_same_or_descendant_of(&ContentPath::parse("/content").unwrap())
    );
    assert!(path.is_same_or_descendant_of(&ContentPath::root()));
    assert_eq!(ContentPath::root().segments().count(), 0);
}

#[test]
fn the_session_operations_decode_with_their_defaults() {
    let path = ContentPath::parse("/content/a").unwrap();
    assert_eq!(
        parse_operation(r#"{"op":"lock","path":"/content/a"}"#).unwrap(),
        Operation::Lock {
            path: path.clone(),
            deep: false
        }
    );
    assert_eq!(
        parse_operation(r#"{"op":"unlock","path":"/content/a"}"#).unwrap(),
        Operation::Unlock { path: path.clone() }
    );
    assert_eq!(
        parse_operation(
            r#"{"op":"set-primary-type","path":"/content/a","primaryType":"nt:folder"}"#
        )
        .unwrap(),
        Operation::SetPrimaryType {
            path: path.clone(),
            primary_type: "nt:folder".to_owned()
        }
    );
    let Operation::AddNode { node, .. } =
        parse_operation(r#"{"op":"add-node","path":"/content/a"}"#).unwrap()
    else {
        panic!("not an add-node");
    };
    assert_eq!(node.primary_type, None);
    assert!(parse_operation(r#"{"op":"set-primary-type","path":"/content/a"}"#).is_err());
}

#[test]
fn registration_operations_print_and_parse_back() {
    use crate::writer::content_edit::model::{
        ChildDefinitionTemplate, NodeTypeSource, NodeTypeTemplate, OnParentVersion,
        PropertyDefinitionTemplate, TypedProperty, TypedValue,
    };
    let mut property = PropertyDefinitionTemplate::new("ex:size");
    property.required_type = Some(crate::content::property::PropertyType::Long);
    property.mandatory = true;
    property.on_parent_version = OnParentVersion::ALL[4];
    property.value_constraints = Some(vec!["[0,)".to_owned()]);
    property.default_values = Some(
        TypedProperty::multiple(
            crate::content::property::PropertyType::Long,
            vec![TypedValue::Long(1)],
        )
        .unwrap(),
    );
    property.query_operators = vec!["jcr.operator.like".to_owned()];
    let mut undefined = PropertyDefinitionTemplate::new("*");
    undefined.required_type = None;
    let mut template = NodeTypeTemplate::new("ex:Thing");
    template.supertypes = vec!["nt:base".to_owned()];
    template.primary_item = Some("ex:size".to_owned());
    template.properties = vec![property, undefined];
    template.children = vec![ChildDefinitionTemplate {
        name: "ex:child".to_owned(),
        required_primary_types: Some(vec!["nt:folder".to_owned()]),
        default_primary_type: Some("nt:folder".to_owned()),
        same_name_siblings: true,
        ..ChildDefinitionTemplate::default()
    }];
    let operations = [
        Operation::RegisterNamespace {
            prefix: "ex".to_owned(),
            uri: "http://example.com/1.0".to_owned(),
        },
        Operation::UnregisterNamespace {
            prefix: "ex".to_owned(),
        },
        Operation::RegisterNodeTypes {
            source: NodeTypeSource::Cnd {
                text: "[ex:a]\n- p".to_owned(),
                reregister_existing: true,
            },
        },
        Operation::RegisterNodeTypes {
            source: NodeTypeSource::Templates {
                types: vec![template],
                allow_update: true,
            },
        },
        Operation::UnregisterNodeTypes {
            names: vec!["ex:Thing".to_owned()],
        },
        Operation::RegisterPrivilege {
            name: "ex:publish".to_owned(),
            is_abstract: true,
            aggregates: vec!["jcr:read".to_owned()],
        },
    ];
    for operation in operations {
        let line = print_operation(&operation);
        assert_eq!(parse_operation(&line).unwrap(), operation, "line: {line}");
    }
}

#[test]
fn access_control_operations_print_and_parse_back() {
    let lines = [
        r#"{"op":"add-ace","path":"/content","principal":"a","allow":true,"privileges":["jcr:read"],"restrictions":{"rep:glob":{"type":"String","value":"/x"},"rep:ntNames":{"type":"Name","values":["nt:file"]}}}"#,
        r#"{"op":"remove-ace","path":null,"principal":"a","allow":false,"privileges":["jcr:all"]}"#,
        r#"{"op":"order-ace","path":"/content","entry":{"principal":"a","allow":true,"privileges":["jcr:read"]},"before":null}"#,
        r#"{"op":"order-ace","path":"/content","entry":{"principal":"a","allow":true,"privileges":["jcr:read"]},"before":{"principal":"b","allow":false,"privileges":["jcr:write"]}}"#,
        r#"{"op":"set-acl","path":"/","entries":[]}"#,
        r#"{"op":"set-acl","path":"/","entries":[{"principal":"a","allow":true,"privileges":["jcr:read","jcr:write"]}]}"#,
        r#"{"op":"remove-acl","path":"/content"}"#,
        r#"{"op":"add-principal-entry","principal":"s","effectivePath":"/content","privileges":["jcr:read"],"restrictions":{"rep:glob":{"type":"String","value":"/x"}}}"#,
        r#"{"op":"remove-principal-entry","principal":"s","effectivePath":null,"privileges":["jcr:read"]}"#,
        r#"{"op":"order-principal-entry","principal":"s","entry":{"effectivePath":null,"privileges":["jcr:read"]},"before":null}"#,
        r#"{"op":"set-principal-policy","principal":"s","entries":[{"effectivePath":"/","privileges":["jcr:read"]}]}"#,
        r#"{"op":"remove-principal-policy","principal":"s"}"#,
    ];
    for line in lines {
        let operation = parse_operation(line).unwrap();
        let printed = print_operation(&operation);
        assert_eq!(
            parse_operation(&printed).unwrap(),
            operation,
            "line: {printed}"
        );
    }
    for line in [
        r#"{"op":"add-ace","principal":"a","allow":true,"privileges":["jcr:read"]}"#,
        r#"{"op":"add-ace","path":"/content","principal":"a","allow":"yes","privileges":["jcr:read"]}"#,
        r#"{"op":"remove-acl","path":"/content","extra":1}"#,
        r#"{"op":"add-principal-entry","principal":"s","privileges":["jcr:read"]}"#,
    ] {
        assert!(parse_operation(line).is_err(), "{line}");
    }
}

#[test]
fn user_management_operations_print_and_parse_back() {
    let hash = "{SHA-256}f9b9efb34cf72c90-1000-8d69f62925e0422a0d54308d09ce6916a94717b186e0540390affe94c9a3455c";
    let lines = [
        r#"{"op":"create-user","id":"bob"}"#.to_owned(),
        r#"{"op":"create-user","id":"bob","password":"secret","principal":"Bob","intermediatePath":"team","nodeName":"abcdefghijklmnopqrstu","created":"2026-01-02T03:04:05.006Z","createdBy":"sling"}"#.to_owned(),
        format!(r#"{{"op":"create-user","id":"bob","passwordHash":"{hash}"}}"#),
        r#"{"op":"create-system-user","id":"svc","intermediatePath":"system/sling"}"#.to_owned(),
        r#"{"op":"create-group","id":"g","principal":"G"}"#.to_owned(),
        r#"{"op":"add-members","group":"g","members":["a","b"]}"#.to_owned(),
        r#"{"op":"remove-members","group":"g","members":["a"]}"#.to_owned(),
        r#"{"op":"set-password","id":"bob","password":"x"}"#.to_owned(),
        format!(r#"{{"op":"set-password","id":"bob","passwordHash":"{hash}"}}"#),
        r#"{"op":"disable-user","id":"bob","reason":"gone"}"#.to_owned(),
        r#"{"op":"disable-user","id":"bob","reason":null}"#.to_owned(),
        r#"{"op":"grant-impersonation","id":"bob","principal":"svc"}"#.to_owned(),
        r#"{"op":"revoke-impersonation","id":"bob","principal":"svc"}"#.to_owned(),
        r#"{"op":"set-authorizable-property","id":"bob","property":"profile/age","value":{"type":"Long","value":7}}"#.to_owned(),
        r#"{"op":"remove-authorizable-property","id":"bob","property":"profile/age"}"#.to_owned(),
        r#"{"op":"remove-authorizable","id":"bob"}"#.to_owned(),
    ];
    for line in &lines {
        let operation = parse_operation(line).unwrap();
        let printed = print_operation(&operation);
        assert_eq!(
            parse_operation(&printed).unwrap(),
            operation,
            "line: {printed}"
        );
    }
    for line in [
        r#"{"op":"create-user"}"#.to_owned(),
        r#"{"op":"create-user","id":"bob","password":"a","passwordHash":"b"}"#.to_owned(),
        r#"{"op":"create-user","id":"bob","passwordHash":"{SHA-1}00-1000-ab"}"#.to_owned(),
        r#"{"op":"create-user","id":"bob","nodeName":"short"}"#.to_owned(),
        r#"{"op":"create-user","id":"bob","created":"yesterday"}"#.to_owned(),
        r#"{"op":"create-system-user","id":"svc","password":"x"}"#.to_owned(),
        r#"{"op":"add-members","group":"g","members":[""]}"#.to_owned(),
        r#"{"op":"disable-user","id":"bob"}"#.to_owned(),
        r#"{"op":"set-authorizable-property","id":"bob","property":"/abs","value":{"type":"Long","value":7}}"#.to_owned(),
    ] {
        assert!(parse_operation(&line).is_err(), "{line}");
    }
}

#[test]
fn version_operations_print_and_parse_back() {
    let lines = [
        r#"{"op":"checkin","path":"/content/v"}"#,
        r#"{"op":"checkout","path":"/content/v"}"#,
        r#"{"op":"checkpoint","path":"/content/v"}"#,
        r#"{"op":"restore","path":"/content/v","version":"1.0"}"#,
        r#"{"op":"add-version-label","path":"/content/v","version":"1.0","label":"launch"}"#,
        r#"{"op":"add-version-label","path":"/content/v","version":"1.1","label":"{http://example.com/}x","move":true}"#,
        r#"{"op":"remove-version-label","path":"/content/v","label":"launch"}"#,
        r#"{"op":"remove-version","path":"/content/v","version":"1.0"}"#,
    ];
    for line in lines {
        let operation = parse_operation(line).unwrap();
        let printed = print_operation(&operation);
        assert_eq!(
            parse_operation(&printed).unwrap(),
            operation,
            "line: {printed}"
        );
    }
    for line in [
        r#"{"op":"checkin"}"#,
        r#"{"op":"restore","path":"/content/v"}"#,
        r#"{"op":"add-version-label","path":"/content/v","version":"1.0","label":"l","move":"yes"}"#,
        r#"{"op":"remove-version","path":"/content/v","version":"a/b"}"#,
    ] {
        assert!(parse_operation(line).is_err(), "{line}");
    }
}

#[test]
fn generated_values_are_read_from_entries_and_from_an_outcome() {
    use crate::writer::content_edit::{GeneratedKind, parse_generated};

    let input = concat!(
        r#"{"path":"/content/n","property":"jcr:uuid","kind":"identifier","value":"0f1e2d3c-4b5a-4978-8695-a4b3c2d1e0f9"}"#,
        "\n\n",
        r#"{"dry_run":true,"head_before":"x","changes":[],"generated":[{"path":"/content/n","property":"jcr:created","kind":"time","value":"2024-01-31T12:00:00.000Z"},{"path":"/home/users/a/abcdefghijklmnopqrstu","property":"","kind":"node-name","value":"abcdefghijklmnopqrstu"},{"path":"/home/users/a/abcdefghijklmnopqrstu","property":"rep:password","kind":"salt","value":"f9b9efb34cf72c90"},{"path":"/oak:index/counter","property":"seed","kind":"seed","value":"-42"}]}"#,
        "\n",
    );
    let values = parse_generated(input.as_bytes()).unwrap();
    let kinds: Vec<GeneratedKind> = values.iter().map(|value| value.kind).collect();
    assert_eq!(
        kinds,
        [
            GeneratedKind::Identifier,
            GeneratedKind::Time,
            GeneratedKind::NodeName,
            GeneratedKind::Salt,
            GeneratedKind::Seed
        ]
    );
    assert_eq!(values[1].property, "jcr:created");
    for (line, field) in [
        (
            r#"{"path":"/n","property":"jcr:uuid","kind":"identifier","value":"not-a-uuid"}"#,
            "value",
        ),
        (
            r#"{"path":"/n","property":"jcr:created","kind":"time","value":"2024-01-31T12:00:00Z"}"#,
            "value",
        ),
        (
            r#"{"path":"/n","property":"","kind":"node-name","value":"short"}"#,
            "value",
        ),
        (
            r#"{"path":"/n","property":"p","kind":"salt","value":"F9B9EFB34CF72C90"}"#,
            "value",
        ),
        (
            r#"{"path":"/n","property":"seed","kind":"seed","value":"1.5"}"#,
            "value",
        ),
        (
            r#"{"path":"/n","property":"p","kind":"random","value":"x"}"#,
            "kind",
        ),
        (
            r#"{"path":"n","property":"p","kind":"user","value":"x"}"#,
            "path",
        ),
        (
            r#"{"path":"/n","property":"p","kind":"user","value":"x","extra":1}"#,
            "extra",
        ),
        (r#"{"generated":[{"path":"/n"}]}"#, "generated[0].property"),
    ] {
        let error = parse_generated(format!("\n{line}\n").as_bytes()).unwrap_err();
        assert_eq!((error.line, error.field.as_str()), (2, field), "{line}");
    }
}

#[test]
fn unicode_escape_with_leading_plus_is_rejected_by_batch_parser() {
    let line =
        br#"{"op":"set","path":"/a","property":"p","value":{"type":"String","value":"\u+041"}}"#;
    let error = parse_batch(&line[..]).expect_err(r"\u+041 must be rejected");
    assert_eq!(error.line, 1);
    assert!(matches!(error.problem, FormatProblem::MalformedJson { .. }));
}
