//! CND import (`write-registration-and-blobs.md` §3.7): Jackrabbit's
//! `CompactNodeTypeDefReader` grammar over the [`StreamTokenizer`] port,
//! `TemplateBuilderFactory`'s templates, and `CndImporter`'s selection and
//! `nt:base` completion.
//!
//! The reader compares tokens as text, whatever their kind: a quoted `'['`
//! is the `[` delimiter, and a word `eof` ends the input, because the
//! `Lexer` hands the reader strings and spells the end of input `eof`.
//! Keywords compare with Java's `equalsIgnoreCase`. Namespace declarations
//! are collected for the caller, which registers each through its own
//! commit and ignores a refused one, as `TemplateBuilderFactory.setNamespace`
//! does; names and default values are resolved after those commits.

use crate::content::property::{PropertyType, double_to_text};
use crate::writer::content_edit::model::{
    ChildDefinitionTemplate, NodeTypeTemplate, OnParentVersion, PropertyDefinitionTemplate,
    TypedValue, canonical_decimal,
};
use crate::writer::content_edit::problem::{EditError, EditResult};

use super::memory::multiple;
use super::names::NamespaceMappings;
use super::stream_tokenizer::{StreamTokenizer, Token};
use super::templates::{invalid_name, resolve};

/// `Lexer.EOF`.
const END: &str = "eof";

/// A parsed CND: its namespace declarations and its types, names still in
/// JCR form and default values still text.
#[derive(Debug, Default)]
pub(crate) struct ParsedCnd {
    pub(crate) namespaces: Vec<(String, String)>,
    types: Vec<CndType>,
}

#[derive(Debug)]
struct CndType {
    template: NodeTypeTemplate,
    /// Each property definition's default values, as written.
    defaults: Vec<Vec<String>>,
}

fn parse_error(message: impl std::fmt::Display) -> EditError {
    EditError::rule(
        "CndImporter",
        "/jcr:system/jcr:nodeTypes",
        format!("ParseException: {message}"),
    )
}

/// `String.equalsIgnoreCase` against an ASCII keyword, unit by unit with
/// Java's simple case mappings.
fn equals_ignore_case(token: &str, keyword: &str) -> bool {
    let simple = |character: char, upper: bool| {
        let mut mapped = if upper {
            character.to_uppercase().collect::<Vec<_>>()
        } else {
            character.to_lowercase().collect::<Vec<_>>()
        };
        if mapped.len() == 1 {
            mapped.remove(0)
        } else {
            character
        }
    };
    token.encode_utf16().count() == keyword.len()
        && token.chars().zip(keyword.chars()).all(|(left, right)| {
            let (left_upper, right_upper) = (simple(left, true), simple(right, true));
            left == right
                || left_upper == right_upper
                || simple(left_upper, false) == simple(right_upper, false)
        })
}

/// The reader: the current token and the tokenizer.
struct Reader {
    tokenizer: StreamTokenizer,
    current: String,
}

impl Reader {
    /// `Lexer.getNextToken`.
    fn next(&mut self) {
        self.current = match self.tokenizer.next_token() {
            Token::End => END.to_owned(),
            Token::Word(text) | Token::Quoted(text) => text,
            Token::Number(value) => double_to_text(value),
            Token::Ordinary(unit) => String::from_utf16_lossy(&[unit]),
        };
    }

    fn is_char(&self, character: char) -> bool {
        let mut units = self.current.encode_utf16();
        units.next() == Some(character as u16) && units.next().is_none()
    }

    fn is_any(&self, keywords: &[&str]) -> bool {
        keywords
            .iter()
            .any(|keyword| equals_ignore_case(&self.current, keyword))
    }

    fn is_end(&self) -> bool {
        self.current == END
    }
}

const ORDERABLE: &[&str] = &["orderable", "ord", "o"];
const MIXIN: &[&str] = &["mixin", "mix", "m"];
const ABSTRACT: &[&str] = &["abstract", "abs", "a"];
const NOQUERY: &[&str] = &["noquery", "nq"];
const QUERY: &[&str] = &["query", "q"];
const PRIMARYITEM: &[&str] = &["primaryitem", "!"];
const PRIMARY: &[&str] = &["primary", "pri", "!"];
const AUTOCREATED: &[&str] = &["autocreated", "aut", "a"];
const MANDATORY: &[&str] = &["mandatory", "man", "m"];
const PROTECTED: &[&str] = &["protected", "pro", "p"];
const MULTIPLE: &[&str] = &["multiple", "mul", "*"];
const SNS: &[&str] = &["sns", "*", "multiple"];
const QUERYOPS: &[&str] = &["queryops", "qop"];
const NOFULLTEXT: &[&str] = &["nofulltext", "nof"];
const NOQUERYORDER: &[&str] = &["noqueryorder", "nqord"];
const ACTIONS: &[&str] = &[
    "COPY",
    "VERSION",
    "INITIALIZE",
    "COMPUTE",
    "IGNORE",
    "ABORT",
];

/// The property types and their keywords (`Lexer.STRING` …
/// `Lexer.UNDEFINED`); `None` is `UNDEFINED`.
const TYPES: [(&str, Option<PropertyType>); 14] = [
    ("string", Some(PropertyType::String)),
    ("binary", Some(PropertyType::Binary)),
    ("long", Some(PropertyType::Long)),
    ("decimal", Some(PropertyType::Decimal)),
    ("double", Some(PropertyType::Double)),
    ("boolean", Some(PropertyType::Boolean)),
    ("date", Some(PropertyType::Date)),
    ("name", Some(PropertyType::Name)),
    ("path", Some(PropertyType::Path)),
    ("uri", Some(PropertyType::Uri)),
    ("reference", Some(PropertyType::Reference)),
    ("weakreference", Some(PropertyType::WeakReference)),
    ("undefined", None),
    ("*", None),
];

/// Parses `text` (`CompactNodeTypeDefReader.parse`).
pub(crate) fn parse(text: &str) -> EditResult<ParsedCnd> {
    let mut reader = Reader {
        tokenizer: StreamTokenizer::new(text),
        current: String::new(),
    };
    reader.next();
    let mut parsed = ParsedCnd::default();
    while !reader.is_end() {
        if !namespace(&mut reader, &mut parsed.namespaces)? {
            break;
        }
    }
    while !reader.is_end() {
        let mut node_type = CndType {
            template: NodeTypeTemplate::new(""),
            defaults: Vec::new(),
        };
        type_name(&mut reader, &mut node_type.template)?;
        supertypes(&mut reader, &mut node_type.template);
        options(&mut reader, &mut node_type.template);
        item_definitions(&mut reader, &mut node_type)?;
        parsed.types.push(node_type);
    }
    Ok(parsed)
}

fn namespace(reader: &mut Reader, namespaces: &mut Vec<(String, String)>) -> EditResult<bool> {
    if !reader.is_char('<') {
        return Ok(false);
    }
    reader.next();
    let prefix = reader.current.clone();
    reader.next();
    if !reader.is_char('=') {
        return Err(parse_error("Missing = in namespace decl."));
    }
    reader.next();
    let uri = reader.current.clone();
    reader.next();
    if !reader.is_char('>') {
        return Err(parse_error("Missing > in namespace decl."));
    }
    namespaces.push((prefix, uri));
    reader.next();
    Ok(true)
}

fn type_name(reader: &mut Reader, template: &mut NodeTypeTemplate) -> EditResult<()> {
    if !reader.is_char('[') {
        return Err(parse_error(
            "Missing '[' delimiter for beginning of node type name",
        ));
    }
    reader.next();
    template.name.clone_from(&reader.current);
    reader.next();
    if !reader.is_char(']') {
        return Err(parse_error(format!(
            "Missing ']' delimiter for end of node type name, found {}",
            reader.current
        )));
    }
    reader.next();
    Ok(())
}

fn supertypes(reader: &mut Reader, template: &mut NodeTypeTemplate) {
    if !reader.is_char('>') {
        return;
    }
    loop {
        reader.next();
        template.supertypes.push(reader.current.clone());
        reader.next();
        if !reader.is_char(',') {
            return;
        }
    }
}

fn options(reader: &mut Reader, template: &mut NodeTypeTemplate) {
    loop {
        if reader.is_any(ORDERABLE) {
            template.orderable = true;
        } else if reader.is_any(MIXIN) {
            template.mixin = true;
        } else if reader.is_any(ABSTRACT) {
            template.is_abstract = true;
        } else if reader.is_any(NOQUERY) {
            template.queryable = false;
        } else if reader.is_any(QUERY) {
            template.queryable = true;
        } else if reader.is_any(PRIMARYITEM) {
            reader.next();
            template.primary_item = Some(reader.current.clone());
        } else {
            return;
        }
        reader.next();
    }
}

fn item_definitions(reader: &mut Reader, node_type: &mut CndType) -> EditResult<()> {
    loop {
        if reader.is_char('-') {
            reader.next();
            let mut definition = PropertyDefinitionTemplate::new("");
            definition.value_constraints = Some(Vec::new());
            let defaults = property_definition(reader, &mut node_type.template, &mut definition)?;
            node_type.template.properties.push(definition);
            node_type.defaults.push(defaults);
        } else if reader.is_char('+') {
            reader.next();
            let mut definition = ChildDefinitionTemplate {
                required_primary_types: Some(Vec::new()),
                ..ChildDefinitionTemplate::default()
            };
            child_definition(reader, &mut node_type.template, &mut definition)?;
            node_type.template.children.push(definition);
        } else {
            return Ok(());
        }
    }
}

/// One property definition after its `-`; returns its default values.
fn property_definition(
    reader: &mut Reader,
    template: &mut NodeTypeTemplate,
    definition: &mut PropertyDefinitionTemplate,
) -> EditResult<Vec<String>> {
    definition.name.clone_from(&reader.current);
    reader.next();
    if reader.is_char('(') {
        reader.next();
        let Some((_, required_type)) = TYPES
            .iter()
            .find(|(keyword, _)| equals_ignore_case(&reader.current, keyword))
        else {
            return Err(parse_error(format!(
                "Unkown property type '{}' specified",
                reader.current
            )));
        };
        definition.required_type = *required_type;
        reader.next();
        if !reader.is_char(')') {
            return Err(parse_error(
                "Missing ')' delimiter for end of property type",
            ));
        }
        reader.next();
    }
    let defaults = token_list(reader, '=');
    property_attributes(reader, template, definition)?;
    if let Some(constraints) = token_list_if(reader, '<') {
        definition.value_constraints = Some(constraints);
    }
    Ok(defaults)
}

/// `= a, b, …` (or `< a, b, …`): the tokens after `marker`, empty when the
/// current token is not `marker`.
fn token_list(reader: &mut Reader, marker: char) -> Vec<String> {
    token_list_if(reader, marker).unwrap_or_default()
}

fn token_list_if(reader: &mut Reader, marker: char) -> Option<Vec<String>> {
    if !reader.is_char(marker) {
        return None;
    }
    let mut tokens = Vec::new();
    loop {
        reader.next();
        tokens.push(reader.current.clone());
        reader.next();
        if !reader.is_char(',') {
            return Some(tokens);
        }
    }
}

fn property_attributes(
    reader: &mut Reader,
    template: &mut NodeTypeTemplate,
    definition: &mut PropertyDefinitionTemplate,
) -> EditResult<()> {
    loop {
        if reader.is_any(PRIMARY) {
            set_primary_item(template, &definition.name)?;
        } else if reader.is_any(AUTOCREATED) {
            definition.auto_created = true;
        } else if reader.is_any(MANDATORY) {
            definition.mandatory = true;
        } else if reader.is_any(PROTECTED) {
            definition.protected = true;
        } else if reader.is_any(MULTIPLE) {
            definition.multiple = true;
        } else if reader.is_any(QUERYOPS) {
            reader.next();
            definition.query_operators = query_operators(&reader.current)?;
        } else if reader.is_any(NOFULLTEXT) {
            definition.full_text_searchable = false;
        } else if reader.is_any(NOQUERYORDER) {
            definition.query_orderable = false;
        } else if let Some(action) = action(reader) {
            definition.on_parent_version = action;
        } else {
            return Ok(());
        }
        reader.next();
    }
}

fn action(reader: &Reader) -> Option<OnParentVersion> {
    ACTIONS
        .iter()
        .position(|keyword| equals_ignore_case(&reader.current, keyword))
        .map(|position| OnParentVersion::ALL[position])
}

fn set_primary_item(template: &mut NodeTypeTemplate, name: &str) -> EditResult<()> {
    if template.primary_item.is_some() {
        return Err(parse_error(format!(
            "More than one primary item specified in node type '{}'",
            template.name
        )));
    }
    template.primary_item = Some(name.to_owned());
    Ok(())
}

/// `doPropertyQueryOperators`: the list token split at commas as Java's
/// `String.split` does (trailing empty fields dropped), each field trimmed.
fn query_operators(list: &str) -> EditResult<Vec<String>> {
    let mut fields: Vec<&str> = list.split(',').collect();
    if fields.len() > 1 {
        while fields.last() == Some(&"") {
            fields.pop();
        }
    }
    fields
        .into_iter()
        .map(|field| {
            let operator = field.trim_matches(|character: char| character <= ' ');
            Ok(match operator {
                "=" => "jcr.operator.equal.to",
                "<>" => "jcr.operator.not.equal.to",
                "<" => "jcr.operator.less.than",
                "<=" => "jcr.operator.less.than.or.equal.to",
                ">" => "jcr.operator.greater.than",
                ">=" => "jcr.operator.greater.than.or.equal.to",
                "LIKE" => "jcr.operator.like",
                _ => {
                    return Err(parse_error(format!(
                        "'{operator}' is not a valid query operator"
                    )));
                }
            }
            .to_owned())
        })
        .collect()
}

fn child_definition(
    reader: &mut Reader,
    template: &mut NodeTypeTemplate,
    definition: &mut ChildDefinitionTemplate,
) -> EditResult<()> {
    definition.name.clone_from(&reader.current);
    reader.next();
    if reader.is_char('(') {
        let mut required = Vec::new();
        loop {
            reader.next();
            required.push(reader.current.clone());
            reader.next();
            if !reader.is_char(',') {
                break;
            }
        }
        // `doChildNodeRequiredTypes` steps over whatever closes the list.
        reader.next();
        definition.required_primary_types = Some(required);
    }
    if reader.is_char('=') {
        reader.next();
        definition.default_primary_type = Some(reader.current.clone());
        reader.next();
    }
    loop {
        if reader.is_any(PRIMARY) {
            set_primary_item(template, &definition.name)?;
        } else if reader.is_any(AUTOCREATED) {
            definition.auto_created = true;
        } else if reader.is_any(MANDATORY) {
            definition.mandatory = true;
        } else if reader.is_any(PROTECTED) {
            definition.protected = true;
        } else if reader.is_any(SNS) {
            definition.same_name_siblings = true;
        } else if let Some(action) = action(reader) {
            definition.on_parent_version = action;
        } else {
            return Ok(());
        }
        reader.next();
    }
}

/// Converts a default value's text as `PartialValueFactory.createValue(text,
/// type)` does for the definition's required type.
fn default_value(
    text: &str,
    required_type: Option<PropertyType>,
    namespaces: &NamespaceMappings,
) -> EditResult<TypedValue> {
    let invalid = |type_name: &str| {
        parse_error(format!(
            "ValueFormatException: Invalid value {text} for type {type_name}"
        ))
    };
    let Some(property_type) = required_type else {
        return Err(parse_error("ValueFormatException: Invalid type: 0"));
    };
    Ok(match property_type {
        PropertyType::String => TypedValue::String(text.to_owned()),
        PropertyType::Binary => TypedValue::Binary(
            crate::writer::content_edit::model::BinarySource::Inline(text.as_bytes().to_vec()),
        ),
        PropertyType::Long => TypedValue::Long(
            crate::java::parse_java_signed_decimal(
                text,
                i128::from(i64::MIN),
                i128::from(i64::MAX),
            )
            .and_then(|value| i64::try_from(value).ok())
            .ok_or_else(|| invalid("Long"))?,
        ),
        PropertyType::Double => TypedValue::Double(
            crate::java::parse_java_double(text).ok_or_else(|| invalid("Double"))?,
        ),
        PropertyType::Boolean => TypedValue::Boolean(equals_ignore_case(text, "true")),
        PropertyType::Date => TypedValue::from_text(PropertyType::Date, text)
            .map_err(|_| parse_error(format!("ValueFormatException: Invalid date {text}")))?,
        PropertyType::Decimal => {
            TypedValue::Decimal(canonical_decimal(text).ok_or_else(|| invalid("Decimal"))?)
        }
        PropertyType::Name => {
            TypedValue::Name(namespaces.oak_name(text).ok_or_else(|| {
                parse_error(format!("ValueFormatException: Invalid name: {text}"))
            })?)
        }
        PropertyType::Path => TypedValue::Path(oak_path(text, namespaces)?),
        PropertyType::Reference | PropertyType::WeakReference => {
            if !crate::writer::content_edit::hooks::is_valid_uuid(text) {
                return Err(parse_error(format!(
                    "ValueFormatException: Invalid reference value {text}"
                )));
            }
            if property_type == PropertyType::Reference {
                TypedValue::Reference(text.to_owned())
            } else {
                TypedValue::WeakReference(text.to_owned())
            }
        }
        PropertyType::Uri => {
            return Err(EditError::rule(
                "R-uri-default",
                "/jcr:system/jcr:nodeTypes",
                format!(
                    "a URI default value ({text:?}) is checked by java.net.URI, which froe does \
                     not reproduce"
                ),
            ));
        }
    })
}

/// `NamePathMapper.getOakPath` for the paths froe can map without
/// normalizing: an identifier path `[…]` as it is, or `/`-separated
/// names, absolute or relative. A path with `.`, `..`, an index, an empty
/// step or a trailing `/` is refused rather than normalized.
pub(super) fn oak_path(path: &str, namespaces: &NamespaceMappings) -> EditResult<String> {
    if path.starts_with('[') && path.ends_with(']') {
        return Ok(path.to_owned());
    }
    if path == "/" {
        return Ok(path.to_owned());
    }
    let (absolute, relative) = match path.strip_prefix('/') {
        Some(rest) => (true, rest),
        None => (false, path),
    };
    let mut mapped = Vec::new();
    for step in relative.split('/') {
        if step.is_empty() || step == "." || step == ".." || step.contains('[') {
            return Err(EditError::rule(
                "R-path-default",
                "/jcr:system/jcr:nodeTypes",
                format!("the path {path:?} needs JcrPathParser's normalization"),
            ));
        }
        mapped.push(
            namespaces
                .oak_name(step)
                .ok_or_else(|| invalid_name(path))?,
        );
    }
    let joined = mapped.join("/");
    Ok(if absolute {
        format!("/{joined}")
    } else {
        joined
    })
}

/// How the importer asks the registry about a type: `None` when it is not
/// registered, else whether it is a mixin.
pub(crate) type RegisteredMixin<'lookup> = dyn Fn(&str) -> EditResult<Option<bool>> + 'lookup;

/// `CndImporter.registerNodeTypes` after parsing: the templates resolved
/// to Oak names with their default values converted, a later definition
/// of a name replacing an earlier one, registered types skipped unless
/// `reregister_existing`, and `nt:base` completed for primary types.
pub(crate) fn templates_to_register(
    parsed: &ParsedCnd,
    namespaces: &NamespaceMappings,
    registered: &RegisteredMixin<'_>,
    reregister_existing: bool,
) -> EditResult<Vec<NodeTypeTemplate>> {
    let mut templates: Vec<NodeTypeTemplate> = Vec::new();
    for node_type in &parsed.types {
        let mut template = node_type.template.clone();
        for (property, texts) in template.properties.iter_mut().zip(&node_type.defaults) {
            let values = texts
                .iter()
                .map(|text| default_value(text, property.required_type, namespaces))
                .collect::<EditResult<Vec<_>>>()?;
            let property_type = values
                .first()
                .map_or(PropertyType::String, TypedValue::property_type);
            property.default_values = Some(multiple(property_type, values));
        }
        let template = resolve(&template, namespaces)?;
        match templates
            .iter_mut()
            .find(|existing| existing.name == template.name)
        {
            Some(existing) => *existing = template,
            None => templates.push(template),
        }
    }
    let mut kept = Vec::new();
    for template in &templates {
        if !reregister_existing && registered(&template.name)?.is_some() {
            continue;
        }
        let mut template = template.clone();
        ensure_nt_base(&mut template, &templates, registered)?;
        kept.push(template);
    }
    Ok(kept)
}

/// `CndImporter.ensureNtBase`.
fn ensure_nt_base(
    template: &mut NodeTypeTemplate,
    templates: &[NodeTypeTemplate],
    registered: &RegisteredMixin<'_>,
) -> EditResult<()> {
    if template.mixin || template.name == "nt:base" {
        return Ok(());
    }
    if template.supertypes.is_empty() {
        template.supertypes = vec!["nt:base".to_owned()];
        return Ok(());
    }
    let mut needs_nt_base = true;
    for supertype in &template.supertypes {
        let is_mixin = match templates.iter().find(|other| other.name == *supertype) {
            Some(other) => other.mixin,
            None => registered(supertype)?.ok_or_else(|| {
                EditError::rule(
                    "NodeTypeManager",
                    "/jcr:system/jcr:nodeTypes",
                    format!("NoSuchNodeTypeException: {supertype}"),
                )
            })?,
        };
        if !is_mixin {
            needs_nt_base = false;
        }
    }
    if needs_nt_base {
        template.supertypes.insert(0, "nt:base".to_owned());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{END, parse};
    use crate::writer::content_edit::model::OnParentVersion;

    #[test]
    fn attributes_take_every_spelling_and_any_case() {
        let parsed = parse(
            "<ex = 'http://example.com/1.0'>\n\
             [ex:a] > ex:b, ex:c ORD Mix A NQ !ex:p\n\
             - ex:p (long) = '1', \"2\" aut M pro * qop '=, <>,LIKE' nof nqord version < '[0,)'\n\
             + ex:c (ex:t, ex:u) = ex:t a man p sns abort",
        )
        .unwrap();
        assert_eq!(
            parsed.namespaces,
            [("ex".to_owned(), "http://example.com/1.0".to_owned())]
        );
        let node_type = &parsed.types[0];
        let template = &node_type.template;
        assert_eq!(template.name, "ex:a");
        assert_eq!(template.supertypes, ["ex:b", "ex:c"]);
        assert!(template.orderable && template.mixin && template.is_abstract);
        assert!(!template.queryable);
        assert_eq!(template.primary_item.as_deref(), Some("ex:p"));
        let property = &template.properties[0];
        assert_eq!(node_type.defaults[0], ["1", "2"]);
        assert!(property.auto_created && property.mandatory && property.protected);
        assert!(property.multiple && !property.full_text_searchable && !property.query_orderable);
        assert_eq!(
            property.query_operators,
            [
                "jcr.operator.equal.to",
                "jcr.operator.not.equal.to",
                "jcr.operator.like"
            ]
        );
        assert_eq!(property.on_parent_version, OnParentVersion::ALL[1]);
        assert_eq!(
            property.value_constraints.as_deref(),
            Some(&["[0,)".to_owned()][..])
        );
        let child = &template.children[0];
        assert_eq!(
            child.required_primary_types.as_deref(),
            Some(&["ex:t".to_owned(), "ex:u".to_owned()][..])
        );
        assert_eq!(child.default_primary_type.as_deref(), Some("ex:t"));
        assert!(
            child.auto_created && child.mandatory && child.protected && child.same_name_siblings
        );
    }

    #[test]
    fn the_reader_keeps_jackrabbits_quirks() {
        // A word `eof` is the end of input.
        let parsed = parse("[ex:a] eof [ex:b]").unwrap();
        assert_eq!(parsed.types.len(), 1);
        // Whatever token closes a required-type list is stepped over.
        let parsed = parse("[ex:a] + c (ex:t] = ex:t").unwrap();
        assert_eq!(
            parsed.types[0].template.children[0]
                .default_primary_type
                .as_deref(),
            Some("ex:t")
        );
        // Numbers come back as Java renders a double.
        let parsed = parse("[ex:a] - p (double) = 1").unwrap();
        assert_eq!(parsed.types[0].defaults[0], ["1.0"]);
        assert_eq!(END, "eof");
    }

    #[test]
    fn malformed_definitions_fail_as_parse_exceptions() {
        for text in [
            "[ex:a",
            "<ex 'uri'>",
            "[ex:a] - p (nosuch)",
            "[ex:a] !p - p primary",
            "[ex:a] - p qop 'BETWEEN'",
        ] {
            let error = parse(text).unwrap_err();
            assert!(
                error.to_string().contains("ParseException"),
                "{text}: {error}"
            );
        }
    }
}
