use super::*;
use crate::java::unicode::character::{to_lower_case, to_upper_case};

/// A node of the tests' tree: its STRING properties and children.
#[derive(Clone, Default)]
struct Node {
    properties: Vec<(String, Vec<String>)>,
    children: Vec<(String, Node)>,
}

impl Node {
    fn with(properties: &[(&str, &[&str])]) -> Self {
        Self {
            properties: properties
                .iter()
                .map(|(name, values)| {
                    let values = values.iter().map(|&value| value.to_owned()).collect();
                    ((*name).to_owned(), values)
                })
                .collect(),
            children: Vec::new(),
        }
    }
}

impl ExcerptTree for Node {
    fn string_properties(&self) -> Result<Vec<(String, Vec<String>)>, QueryError> {
        Ok(self.properties.clone())
    }

    fn child(&self, name: &str) -> Result<Option<Self>, QueryError> {
        Ok(self
            .children
            .iter()
            .find(|(child, _)| child == name)
            .map(|(_, node)| node.clone()))
    }
}

/// The probe's `\uXXXX` escapes as UTF-16 units; anything else as is.
fn unescape(text: &str) -> Vec<u16> {
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut out = Vec::new();
    let mut at = 0;
    while at < units.len() {
        if units[at] == u16::from(b'\\') && units.get(at + 1) == Some(&u16::from(b'u')) {
            let hex = String::from_utf16(&units[at + 2..at + 6]).unwrap();
            out.push(u16::from_str_radix(&hex, 16).unwrap());
            at += 6;
        } else {
            out.push(units[at]);
            at += 1;
        }
    }
    out
}

fn text(units: &[u16]) -> String {
    String::from_utf16(units).unwrap()
}

fn literal(text: &str) -> StaticOperand {
    StaticOperand::Literal(string_value(text.into()))
}

fn contains(text: &str, negated: bool) -> Constraint {
    Constraint::FullTextSearch {
        selector_name: "s".to_owned(),
        relative_path: None,
        property_name: None,
        expression: literal(text),
        negated,
    }
}

fn existence() -> Constraint {
    Constraint::PropertyExistence {
        selector_name: "s".to_owned(),
        property_name: "k".into(),
    }
}

fn string_of(value: &PropertyValue) -> &str {
    match value.values.as_slice() {
        [Value::String(text)] => text.lossy(),
        other => panic!("not a single string: {other:?}"),
    }
}

/// `query-excerpts.md` §6: every row the probe recorded against Oak's
/// own `SimpleExcerptProvider` and `String.equalsIgnoreCase` in the
/// pinned image.
#[test]
fn every_probe_row_matches_oak() {
    for row in PROBE.lines() {
        let (input, expected) = row.split_once('\t').unwrap();
        let fields: Vec<String> = input
            .split('|')
            .map(|field| text(&unescape(field)))
            .collect();
        let expected = if expected == "<empty>" {
            Vec::new()
        } else {
            unescape(expected)
        };
        let actual: Vec<u16> = match fields[0].as_str() {
            "hl" => highlight(
                &fields[1].encode_utf16().collect::<Vec<_>>(),
                &fields[2..],
                false,
            ),
            "prop" => match extract_excerpt_property(&fields[1]) {
                Ok(Some(property)) => property.encode_utf16().collect(),
                Ok(None) => "null".encode_utf16().collect(),
                Err(error) => format!("threw {}: {}", error.java_class, error.message.lossy())
                    .encode_utf16()
                    .collect(),
            },
            "idx" => {
                let excerpt = index_excerpt(&string_value(fields[1].clone().into())).unwrap();
                // Exactly, an unpaired surrogate included.
                match excerpt.values.as_slice() {
                    [Value::String(text)] => text.units().into_owned(),
                    other => panic!("not a single string: {other:?}"),
                }
            }
            "eic" => equals_ignore_case(&fields[1], &fields[2])
                .to_string()
                .encode_utf16()
                .collect(),
            other => panic!("unknown probe row {other}"),
        };
        assert_eq!(
            String::from_utf16_lossy(&actual),
            String::from_utf16_lossy(&expected),
            "{row}"
        );
        assert_eq!(actual, expected, "{row}");
    }
}

/// A highlight that splits a pair (probe row `hl|ab𝐀 cd|a*`)
/// reaches the row's value with both halves unpaired, as Oak's
/// `PropertyValues.newString` holds them (plan 0013, the UTF-16
/// follow-up).
#[test]
fn a_split_pair_reaches_the_row_value_exactly() {
    let node = Node::with(&[("text", &["ab\u{1D400} cd"])]);
    let constraint = Constraint::And(vec![existence(), contains("a*", false)]);
    let value = unselected_excerpt(
        "rep:excerpt(text)",
        "/x",
        Some(&node),
        None,
        Some(&constraint),
        &Settings::IMAGE,
    )
    .expect("an excerpt");
    let mut expected: Vec<u16> = "<div><span><strong>ab".encode_utf16().collect();
    expected.push(0xD835);
    expected.extend("</strong>".encode_utf16());
    expected.push(0xDC00);
    expected.extend(" cd</span></div>".encode_utf16());
    assert_eq!(
        value.values,
        [Value::String(JavaText::from_units(&expected))]
    );
}

/// `query-excerpts.md` §7: the node of QL §12.8, through
/// `Row.getValue` of columns the statement did not select.
#[test]
fn unselected_columns_answer_as_the_image_did() {
    let path = "/content/oracle/x/e1";
    let html = "x <b>Alpha</b> & 'alphas' \"q\" alpha-beta ALPHA";
    let node = Node::with(&[
        ("html", &[html]),
        ("kind", &["x"]),
        ("text", &["alpha"]),
        ("html2", &["second alpha"]),
    ]);
    let constraint = Constraint::And(vec![existence(), contains("alpha", false)]);
    let settings = Settings::IMAGE;
    let value = |column: &str| {
        unselected_excerpt(
            column,
            path,
            Some(&node),
            None,
            Some(&constraint),
            &settings,
        )
        .map(|value| string_of(&value).to_owned())
    };
    let escaped = "x &lt;b&gt;<strong>Alpha</strong>&lt;/b&gt; &amp; &apos;alphas&apos; \
                       &quot;q&quot; <strong>alpha</strong>-beta <strong>ALPHA</strong>";
    let error = value("rep:excerpt").unwrap_err();
    assert_eq!(
        error.java_class,
        "java.lang.StringIndexOutOfBoundsException"
    );
    assert_eq!(error.message, "Range [0, -1) out of bounds for length 11");
    assert_eq!(
        value("rep:excerpt(.)").unwrap(),
        format!(
            "<div><span>{escaped} x <strong>alpha</strong> second <strong>alpha</strong></span></div>"
        )
    );
    assert_eq!(
        value("rep:excerpt(text)").unwrap(),
        "<div><span><strong>alpha</strong></span></div>"
    );
    assert_eq!(
        value("rep:excerpt(HTML)").unwrap(),
        format!("<div><span>{escaped}</span></div>")
    );
    assert_eq!(value("rep:excerpt(nothing)").unwrap(), path);
}

/// `query-excerpts.md` §7: what `getFallbackExcerpt` does without a
/// node, with a selected excerpt, and with relative property paths.
#[test]
fn the_fallbacks_follow_result_row_impl() {
    let settings = Settings::IMAGE;
    let path = "/a";
    let mut node = Node::with(&[("t", &["one", "two"]), ("u", &["x"])]);
    let mut child = Node::with(&[("t", &["inner"])]);
    child
        .children
        .push(("d".to_owned(), Node::with(&[("t", &["deep"])])));
    node.children.push(("c".to_owned(), child));
    let selected = string_value(" a , b ".into());
    let answer = |column: &str, tree: Option<&Node>, selected: Option<&PropertyValue>| {
        unselected_excerpt(column, path, tree, selected, None, &settings)
            .map(|value| string_of(&value).to_owned())
    };
    // No tree: null before the column is read, so no exception.
    assert_eq!(answer("rep:excerpt", None, None).unwrap(), path);
    assert_eq!(
        answer("rep:excerpt", None, Some(&selected)).unwrap(),
        "<div><span>ab</span></div>"
    );
    // A selected `rep:excerpt` answers `rep:excerpt(.)` (exact case)
    // without the node.
    assert_eq!(
        answer("rep:excerpt(.)", Some(&node), Some(&selected)).unwrap(),
        "<div><span>ab</span></div>"
    );
    assert_eq!(
        answer("REP:EXCERPT(.)", Some(&node), Some(&selected)).unwrap(),
        "<div><span>onetwo x</span></div>"
    );
    // An empty simple excerpt (24 units) falls back to the selected
    // value, then to the path.
    assert_eq!(
        answer("rep:excerpt(none)", Some(&node), Some(&selected)).unwrap(),
        "<div><span>ab</span></div>"
    );
    assert_eq!(answer("rep:excerpt()", Some(&node), None).unwrap(), path);
    // Multi-valued strings join without a separator.
    assert_eq!(
        answer("rep:excerpt(T)", Some(&node), None).unwrap(),
        "<div><span>onetwo</span></div>"
    );
    // Relative paths walk children; a missing one is null.
    assert_eq!(
        answer("rep:excerpt(c/t)", Some(&node), None).unwrap(),
        "<div><span>inner</span></div>"
    );
    assert_eq!(
        answer("rep:excerpt(c/d/t)", Some(&node), None).unwrap(),
        "<div><span>deep</span></div>"
    );
    assert_eq!(
        answer("rep:excerpt(/t)", Some(&node), None).unwrap(),
        "<div><span>onetwo</span></div>"
    );
    assert_eq!(answer("rep:excerpt(x/t)", Some(&node), None).unwrap(), path);
    assert_eq!(answer("rep:excerpt(c/)", Some(&node), None).unwrap(), path);
    assert_eq!(
        answer("rep:excerpt(c//t)", Some(&node), None).unwrap(),
        "<div><span>inner</span></div>"
    );
    assert_eq!(
        answer("rep:excerpt(c//d/t)", Some(&node), None).unwrap(),
        path
    );
}

/// `query-excerpts.md` §4: the literals `extractFulltext` collects.
#[test]
fn search_tokens_come_from_literal_full_text_conditions() {
    let settings = Settings::IMAGE;
    let node = Node::with(&[("t", &["one two three"])]);
    let excerpt = |constraint: &Constraint| {
        let units = simple_excerpt("rep:excerpt(.)", Some(&node), Some(constraint), &settings)
            .unwrap()
            .unwrap();
        text(&units)
    };
    let both = Constraint::Or(vec![
        contains("one", false),
        Constraint::And(vec![existence(), contains("three", true)]),
    ]);
    assert_eq!(
        excerpt(&both),
        "<div><span><strong>one</strong> two <strong>three</strong></span></div>"
    );
    // Not through `NotImpl`, and not from a bind variable.
    let hidden = Constraint::And(vec![
        Constraint::Not(Box::new(contains("one", false))),
        Constraint::FullTextSearch {
            selector_name: "s".to_owned(),
            relative_path: None,
            property_name: None,
            expression: StaticOperand::BindVariable("x".to_owned()),
            negated: false,
        },
    ]);
    assert_eq!(excerpt(&hidden), "<div><span>one two three</span></div>");
    // A non-string literal is highlighted by its string form.
    let number = Constraint::FullTextSearch {
        selector_name: "s".to_owned(),
        relative_path: None,
        property_name: None,
        expression: StaticOperand::Literal(PropertyValue::single(
            PropertyType::Long,
            Value::Long(2),
        )),
        negated: false,
    };
    let node = Node::with(&[("t", &["1 2 3"])]);
    let units = simple_excerpt("rep:excerpt(.)", Some(&node), Some(&number), &settings)
        .unwrap()
        .unwrap();
    assert_eq!(
        text(&units),
        "<div><span>1 <strong>2</strong> 3</span></div>"
    );
    // A cast literal is the converted literal Oak's parser built
    // (review follow-up 3, task 1375: no longer `not_built`).
    let cast = |value: &str, target| Constraint::FullTextSearch {
        selector_name: "s".to_owned(),
        relative_path: None,
        property_name: None,
        expression: StaticOperand::Cast {
            value: string_value(value.into()),
            target,
        },
        negated: false,
    };
    let units = simple_excerpt(
        "rep:excerpt(.)",
        Some(&node),
        Some(&cast("03", Some(PropertyType::Long))),
        &settings,
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        text(&units),
        "<div><span>1 2 <strong>3</strong></span></div>"
    );
    // A conversion that fails is the parser's exception.
    let error = simple_excerpt(
        "rep:excerpt(.)",
        Some(&node),
        Some(&cast("x", Some(PropertyType::Long))),
        &settings,
    )
    .expect_err("the conversion fails");
    assert!(error.refusal.is_none(), "{error}");
}

/// `query-excerpts.md` §5: `oak.query.caseSensitiveHighlight`.
#[test]
fn case_sensitive_highlight_uses_index_of() {
    let units: Vec<u16> = "Fox fox".encode_utf16().collect();
    let searched = ["fox".to_owned()];
    assert_eq!(
        text(&highlight(&units, &searched, true)),
        "<div><span>Fox <strong>fox</strong></span></div>"
    );
    assert_eq!(
        text(&highlight(&units, &searched, false)),
        "<div><span><strong>Fox</strong> <strong>fox</strong></span></div>"
    );
}

/// The ASCII-only folding agrees with froe's clean-room
/// `java.util.regex` on `(?i)` literals over the BMP's first block of
/// cased letters and every ASCII unit.
#[test]
fn folding_agrees_with_the_regex_port() {
    for first in 0u32..0x250 {
        let Some(first) = char::from_u32(first) else {
            continue;
        };
        let pattern = crate::regex::Pattern::compile(&format!("(?i)\\Q{first}\\E")).unwrap();
        let partners = [
            char::from_u32(to_upper_case(u32::from(first))),
            char::from_u32(to_lower_case(u32::from(first))),
            Some(first),
            Some('a'),
        ];
        for second in partners.into_iter().flatten() {
            let haystack: Vec<u16> = second.to_string().encode_utf16().collect();
            let needle: Vec<u16> = first.to_string().encode_utf16().collect();
            let ours = index_of(&haystack, &needle, 0, false) == Some(0);
            let theirs = pattern.matches(&second.to_string()).unwrap();
            assert_eq!(ours, theirs, "{first:?} against {second:?}");
        }
    }
}

/// A mark can split a surrogate pair; the value shows the unpaired
/// surrogates as U+FFFD.
#[test]
fn a_split_pair_reads_as_replacement_characters() {
    let node = Node::with(&[("t", &["ab\u{1D400} cd"])]);
    let constraint = contains("a*", false);
    let value = unselected_excerpt(
        "rep:excerpt(.)",
        "/n",
        Some(&node),
        None,
        Some(&constraint),
        &Settings::IMAGE,
    )
    .unwrap();
    assert_eq!(
        string_of(&value),
        "<div><span><strong>ab\u{FFFD}</strong>\u{FFFD} cd</span></div>"
    );
}

/// `PathUtils` with assertions off, on the shapes a column can take.
#[test]
fn path_utils_follow_oak() {
    assert_eq!(parent_path("a/b"), "a");
    assert_eq!(parent_path("/b"), "/");
    assert_eq!(parent_path("a/"), "a");
    assert_eq!(parent_path("a//b"), "a/");
    assert_eq!(parent_path("/"), "/");
    assert_eq!(name("a/b"), "b");
    assert_eq!(name("a/"), "");
    assert_eq!(name("/"), "");
    assert_eq!(elements("/a/b"), ["a", "b"]);
    assert_eq!(elements("a//b"), ["a", "", "b"]);
    assert_eq!(elements("a/"), ["a"]);
    assert_eq!(elements("/"), Vec::<&str>::new());
}

/// The probe of `query-excerpts.md` §6, as it printed: the input
/// (`|`-separated, `\uXXXX` escapes), a tab, and Oak's answer
/// (`<empty>` for the empty string).
const PROBE: &str = r#"hl|fox is jumping and dancing foxtrot|Fox	<div><span><strong>fox</strong> is jumping and dancing foxtrot</span></div>
hl|fox is jumping|jUmP*	<div><span>fox is <strong>jumping</strong></span></div>
hl|fox is jumping|fox *	<div><span><strong>fox</strong> is jumping</span></div>
hl|10 * 10|fox *	<div><span>10 * 10</span></div>
hl|To be, or not to be. That is the question!|quest*|b*	<div><span>To <strong>be</strong>, or not to <strong>be</strong>. That is the <strong>question</strong>!</span></div>
hl|x <b>Alpha</b> & 'alphas' "q" alpha-beta ALPHA x alpha second alpha|alpha	<div><span>x &lt;b&gt;<strong>Alpha</strong>&lt;/b&gt; &amp; &apos;alphas&apos; &quot;q&quot; <strong>alpha</strong>-beta <strong>ALPHA</strong> x <strong>alpha</strong> second <strong>alpha</strong></span></div>
hl|a & b|amp	<div><span>a &<strong>amp</strong>; b</span></div>
hl|a & b|amp;	<div><span>a &<strong>amp;</strong> b</span></div>
hl|a < b|lt	<div><span>a &<strong>lt</strong>; b</span></div>
hl|a < b|<	<div><span>a &lt; b</span></div>
hl|a<b|a	<div><span><strong>a</strong>&lt;b</span></div>
hl|ab\uD835\uDC00 cd|a*	<div><span><strong>ab\uD835</strong>\uDC00 cd</span></div>
hl|\uD835\uDC00fox|fox	<div><span>\uD835\uDC00<strong>fox</strong></span></div>
hl|fox\uD835\uDC00|fox	<div><span>fox\uD835\uDC00</span></div>
hl|\uD835\uDC00\uD835\uDC01 x|\uD835\uDC00*	<div><span><strong>\uD835\uDC00\uD835</strong>\uDC01 x</span></div>
hl|\uD835\uDC00\uD835\uDC01 x|\uD835\uDC00	<div><span>\uD835\uDC00\uD835\uDC01 x</span></div>
hl|Stra\u00DFe STRASSE|stra\u00DFe	<div><span><strong>Stra\u00DFe</strong> STRASSE</span></div>
hl|\u00E4b \u00C4B|\u00C4b	<div><span>\u00E4b <strong>\u00C4B</strong></span></div>
hl|\u212A k K|k	<div><span>\u212A <strong>k</strong> <strong>K</strong></span></div>
hl|\u017F s S|s	<div><span>\u017F <strong>s</strong> <strong>S</strong></span></div>
hl|\u0130 i I \u0131|i	<div><span>\u0130 <strong>i</strong> <strong>I</strong> \u0131</span></div>
hl|aaa|aa	<div><span>aaa</span></div>
hl|aa aa|a*	<div><span><strong>aa</strong> <strong>aa</strong></span></div>
hl|roof of off|of*	<div><span>roof <strong>of</strong> <strong>off</strong></span></div>
hl|hello world foo|"hello world" foo	<div><span><strong>hello world</strong> <strong>foo</strong></span></div>
hl|hello world foo|'hello world	<div><span><strong>hello world</strong> foo</span></div>
hl|a\u0009b a|a\u0009b	<div><span><strong>a\u0009b</strong> a</span></div>
hl|x*y x|x*y	<div><span><strong>x*y</strong> x</span></div>
hl|a**b a*|a**	<div><span><strong>a*</strong>*b <strong>a*</strong></span></div>
hl|*a a|*a	<div><span><strong>*a</strong> a</span></div>
hl|a\Eb a|a\Eb	<div><span><strong>a\u005CEb</strong> a</span></div>
hl|a\E\Q.b a|a\E\Q.b	<div><span><strong>a\u005CE\u005CQ.b</strong> a</span></div>
hl|a.b axb|a.b	<div><span><strong>a.b</strong> axb</span></div>
hl||x	<div><span></span></div>
hl|abc|	<div><span>abc</span></div>
hl|abc|abc|b	<div><span><strong>abc</strong></span></div>
hl|abc abc|abc|abc*	<div><span><strong>abc</strong> <strong>abc</strong></span></div>
hl|caf\u00E9 cafe|caf	<div><span>caf\u00E9 cafe</span></div>
hl|caf\u00E9s cafe|caf*	<div><span><strong>caf\u00E9s</strong> <strong>cafe</strong></span></div>
hl|x\u0301 x|x	<div><span><strong>x</strong>\u0301 <strong>x</strong></span></div>
hl|\u0661\u0662 12|12	<div><span>\u0661\u0662 <strong>12</strong></span></div>
hl|a1 a|a	<div><span>a1 <strong>a</strong></span></div>
hl|a_b a|a	<div><span><strong>a</strong>_b <strong>a</strong></span></div>
hl|a""b|""	<div><span>a&quot;&quot;b</span></div>
hl|a b|" "	<div><span>a b</span></div>
hl|a  b|a  b	<div><span><strong>a</strong>  <strong>b</strong></span></div>
hl|ab|ab*	<div><span><strong>ab</strong></span></div>
hl|ab|*	<div><span>ab</span></div>
hl|ab |b*	<div><span>ab </span></div>
hl|\uD801\uDC00 \uD801\uDC28|\uD801\uDC28	<div><span>\uD801\uDC00 <strong>\uD801\uDC28</strong></span></div>
prop|rep:excerpt	threw java.lang.StringIndexOutOfBoundsException: Range [0, -1) out of bounds for length 11
prop|rep:excerpt(.)	null
prop|REP:EXCERPT(.)	null
prop|rep:excerpt(text)	text
prop|rep:excerpt()	<empty>
prop|rep:excerpt(	threw java.lang.StringIndexOutOfBoundsException: Range [12, -1) out of bounds for length 12
prop|rep:excerpt)(	threw java.lang.StringIndexOutOfBoundsException: Range [13, 11) out of bounds for length 13
prop|rep:excerpt)x(a	threw java.lang.StringIndexOutOfBoundsException: Range [14, 11) out of bounds for length 15
prop|rep:excerptX(a)b)	a
prop|rep:excerpt(a(b))	a(b
prop|rep:excerpt(a/b)	a/b
prop|rep:excerpt( . )	\u0020.\u0020
idx|one,two,three	<div><span>onetwothree</span></div>
idx|  one  ,  two  ,  three	<div><span>onetwothree</span></div>
idx| , ,	<div><span></span></div>
idx|	<div><span></span></div>
idx|a\u00A0,b	<div><span>a\u00A0b</span></div>
idx|<b>x</b>	<div><span><b>x</b></span></div>
eic|\uD801\uDC00|\uD801\uDC28	true
eic|html|HTML	true
eic|\u212A|k	true
eic|\u0130|i	true
eic|\u017F|S	true
hl|@ `|@	<div><span><strong>@</strong> `</span></div>
hl|` @|`	<div><span><strong>`</strong> @</span></div>
hl|[ {|[	<div><span><strong>[</strong> {</span></div>
hl|{ [|{	<div><span><strong>{</strong> [</span></div>
hl|^ ~|^	<div><span><strong>^</strong> ~</span></div>
hl|\u00B5 \u039C \u03BC|\u00B5	<div><span><strong>\u00B5</strong> \u039C \u03BC</span></div>
hl|\u00FF \u0178|\u00FF	<div><span><strong>\u00FF</strong> \u0178</span></div>
hl|\u00DF ss SS|\u00DF	<div><span><strong>\u00DF</strong> ss SS</span></div>
hl|ss \u00DF|ss	<div><span><strong>ss</strong> \u00DF</span></div>"#;
