//! The SQL-2 operands and constraint functions (QL §4.6–§4.9):
//! `parseConditionFunctionIf`, `parseDynamicOperand`,
//! `parseExpressionFunction`, `parsePropertyValue`, `parseStaticOperand`,
//! `parseCastAs` and `getPropertyTypeFromName` of `oak-core`
//! `query/SQL2Parser.java`, with `AstElementFactory.fullTextSearch`
//! (Apache Jackrabbit Oak 1.90.0, read at the tag).

use crate::java::unicode::character;
use crate::query::QueryError;
use crate::query::model::ast::{
    Column, Constraint, DynamicOperand, Operator, StaticOperand, Traversal,
};
use crate::query::model::values::conversion::{NO_STORE, Origin, ValueError, cast};
use crate::query::model::values::{JavaText, PropertyType, PropertyValue, Value, decimal};

use super::Dialect;
use super::lexer::{TokenType, text};
use super::parser::{ColumnOrWildcard, FUNCTION, Node, Parser};

impl Parser<'_> {
    /// `parseConditionFunctionIf(functionName)`, after the `(`: the
    /// constraint, or `None` when `name` is not a constraint function.
    pub(super) fn parse_condition_function_if(
        &mut self,
        name: &str,
    ) -> Result<Option<Constraint>, QueryError> {
        let constraint = if is_function(name, "CONTAINS") {
            if self.read_if("*")? {
                self.read_expected(",")?;
                let selector = self.only_selector_name()?;
                full_text_search(selector, None, self.parse_static_operand()?)
            } else if self.read_if(".")? {
                if self.dialect != Dialect::Sql1 {
                    return Err(self.syntax_error("selector name, property name, or *"));
                }
                self.read_expected(",")?;
                let selector = self.only_selector_name()?;
                full_text_search(selector, None, self.parse_static_operand()?)
            } else {
                self.full_text_target()?
            }
        } else if is_function(name, "ISSAMENODE") {
            let (selector_name, path) = self.selector_and_path()?;
            Constraint::SameNode {
                selector_name,
                path,
            }
        } else if is_function(name, "ISCHILDNODE") {
            let (selector_name, path) = self.selector_and_path()?;
            Constraint::ChildNode {
                selector_name,
                path,
            }
        } else if is_function(name, "ISDESCENDANTNODE") {
            let (selector_name, path) = self.selector_and_path()?;
            Constraint::DescendantNode {
                selector_name,
                path,
            }
        } else if is_function(name, "SIMILAR") {
            if self.read_if(".")? || self.read_if("*")? {
                self.read_expected(",")?;
                let selector_name = self.only_selector_name()?;
                Constraint::Similar {
                    selector_name,
                    property_name: None,
                    path_expression: self.parse_static_operand()?,
                }
            } else {
                // A named `SIMILAR` builds a full-text search (QL §4.7).
                self.full_text_target()?
            }
        } else if is_function(name, "NATIVE") {
            let selector_name = self.function_selector()?;
            let language = value_text(&self.read_string()?)?.into_lossy();
            self.read_expected(",")?;
            Constraint::Native {
                selector_name,
                language,
                expression: self.parse_static_operand()?,
            }
        } else if is_function(name, "SPELLCHECK") {
            let selector_name = self.function_selector()?;
            Constraint::Spellcheck {
                selector_name,
                expression: self.parse_static_operand()?,
            }
        } else if is_function(name, "SUGGEST") {
            let selector_name = self.function_selector()?;
            Constraint::Suggest {
                selector_name,
                expression: self.parse_static_operand()?,
            }
        } else {
            return Ok(None);
        };
        self.read_expected(")")?;
        Ok(Some(constraint))
    }

    /// The `name`, `name.*` and `selector.property` targets of `CONTAINS`
    /// and a named `SIMILAR`, with the `,` and the expression.
    fn full_text_target(&mut self) -> Result<Constraint, QueryError> {
        let name = self.read_java_name()?;
        if self.read_if(".")? {
            let selector = name.into_lossy();
            if self.read_if("*")? {
                self.read_expected(",")?;
                return Ok(full_text_search(
                    selector,
                    None,
                    self.parse_static_operand()?,
                ));
            }
            let property = self.read_java_name()?;
            self.read_expected(",")?;
            return Ok(full_text_search(
                selector,
                Some(property),
                self.parse_static_operand()?,
            ));
        }
        self.read_expected(",")?;
        let selector = self.only_selector_name()?;
        Ok(full_text_search(
            selector,
            Some(name),
            self.parse_static_operand()?,
        ))
    }

    /// `ISSAMENODE`/`ISCHILDNODE`/`ISDESCENDANTNODE`: `selector, path` (the
    /// path absolute) or a lone path of the only selector (unchecked).
    fn selector_and_path(&mut self) -> Result<(String, JavaText), QueryError> {
        let name = self.read_java_name()?;
        if self.read_if(",")? {
            let path = self.read_java_name()?;
            if !path.lossy().starts_with('/') {
                return Err(self.syntax_error("absolute path"));
            }
            return Ok((name.into_lossy(), path));
        }
        Ok((self.only_selector_name()?, name))
    }

    /// The optional `selector,` of `NATIVE`, `SPELLCHECK` and `SUGGEST`.
    fn function_selector(&mut self) -> Result<String, QueryError> {
        if self.lexer.token_type == TokenType::Identifier {
            let name = self.read_name()?;
            self.read_expected(",")?;
            return Ok(name);
        }
        self.only_selector_name()
    }

    /// `parseDynamicOperand()`.
    pub(super) fn parse_dynamic_operand(&mut self) -> Result<DynamicOperand, QueryError> {
        let identifier = self.lexer.token_type == TokenType::Identifier;
        let name = self.read_java_name()?;
        if identifier && self.read_if("(")? {
            // A function name is ASCII: a lone surrogate matches none.
            return self.parse_expression_function(name.lossy());
        }
        self.parse_property_value(name)
    }

    /// `parseExpressionFunction(functionName)`, after the `(`; one nesting
    /// level.
    pub(super) fn parse_expression_function(
        &mut self,
        name: &str,
    ) -> Result<DynamicOperand, QueryError> {
        self.enter(FUNCTION)?;
        let operand = self.expression_function(name)?;
        self.leave(FUNCTION);
        Ok(operand)
    }

    /// The body of `parseExpressionFunction`.
    fn expression_function(&mut self, name: &str) -> Result<DynamicOperand, QueryError> {
        let operand = if is_function(name, "LENGTH") {
            DynamicOperand::Length(Box::new(self.parse_dynamic_operand()?))
        } else if is_function(name, "NAME") {
            DynamicOperand::NodeName(self.function_selector_name()?)
        } else if is_function(name, "LOCALNAME") {
            DynamicOperand::NodeLocalName(self.function_selector_name()?)
        } else if is_function(name, "PATH") {
            DynamicOperand::Path(self.function_selector_name()?)
        } else if is_function(name, "SCORE") {
            DynamicOperand::Score(self.function_selector_name()?)
        } else if is_function(name, "COALESCE") {
            let first = self.parse_dynamic_operand()?;
            self.read_expected(",")?;
            let second = self.parse_dynamic_operand()?;
            DynamicOperand::Coalesce(Box::new(first), Box::new(second))
        } else if is_function(name, "FIRST") {
            DynamicOperand::First(Box::new(self.parse_dynamic_operand()?))
        } else if is_function(name, "LOWER") {
            DynamicOperand::LowerCase(Box::new(self.parse_dynamic_operand()?))
        } else if is_function(name, "UPPER") {
            DynamicOperand::UpperCase(Box::new(self.parse_dynamic_operand()?))
        } else if is_function(name, "PROPERTY") {
            let name = self.read_java_name()?;
            let DynamicOperand::PropertyValue {
                selector_name,
                property_name,
                ..
            } = self.parse_property_value(name)?
            else {
                unreachable!("parsePropertyValue builds a property value");
            };
            self.read_expected(",")?;
            let type_name = value_text(&self.read_string()?)?.into_lossy();
            DynamicOperand::PropertyValue {
                selector_name,
                property_name,
                property_type: property_type_from_name(&type_name),
            }
        } else {
            return Err(self.syntax_error(
                "LENGTH, FIRST, NAME, LOCALNAME, PATH, SCORE, COALESCE, LOWER, UPPER, or PROPERTY",
            ));
        };
        self.read_expected(")")?;
        Ok(operand)
    }

    /// The selector of `NAME()`, `LOCALNAME()`, `PATH()` and `SCORE()`:
    /// the only one when the next token is `)`.
    fn function_selector_name(&mut self) -> Result<String, QueryError> {
        if self.lexer.is_token(")") {
            self.only_selector_name()
        } else {
            self.read_name()
        }
    }

    /// `parsePropertyValue(name)`.
    fn parse_property_value(&mut self, name: JavaText) -> Result<DynamicOperand, QueryError> {
        let (selector_name, property_name) = if self.read_if(".")? {
            (name.into_lossy(), self.read_java_name()?)
        } else {
            (self.only_selector_name()?, name)
        };
        Ok(DynamicOperand::PropertyValue {
            selector_name,
            property_name,
            property_type: None,
        })
    }

    /// `parseStaticOperand()` (QL §4.9).
    pub(super) fn parse_static_operand(&mut self) -> Result<StaticOperand, QueryError> {
        let sign = self.lexer.token_type;
        if matches!(sign, TokenType::Plus | TokenType::Minus) {
            self.lexer.read()?;
            if self.lexer.token_type != TokenType::Value {
                return Err(self.syntax_error("number"));
            }
            let value = self.current_value();
            let signed = match (&value.values[..], sign) {
                ([Value::Long(number)], TokenType::Plus) => Value::Long(*number),
                // `-Long.MIN_VALUE` is unreachable: a LONG token is at most
                // `Integer.MAX_VALUE`.
                ([Value::Long(number)], _) => Value::Long(number.wrapping_neg()),
                // Oak negates a DECIMAL after `+` too.
                ([Value::Decimal(number)], _) => Value::Decimal(decimal::negate(number)),
                _ => {
                    let operator = if sign == TokenType::Plus { "+ " } else { "-" };
                    return Err(self.syntax_error(&format!(
                        "Illegal operation: {operator}{}",
                        value_text(&value)?.lossy()
                    )));
                }
            };
            self.lexer.value = Some(PropertyValue::single(value.property_type, signed));
        }
        match self.lexer.token_type {
            TokenType::Value => {
                let value = self.current_value();
                self.lexer.read()?;
                return Ok(StaticOperand::Literal(value));
            }
            TokenType::Parameter => {
                self.lexer.read()?;
                let mut name = self.read_name()?;
                if self.read_if(":")? {
                    name = format!("{name}:{}", self.read_name()?);
                }
                return Ok(StaticOperand::BindVariable(name));
            }
            _ => {}
        }
        if self.read_if("TRUE")? {
            return Ok(boolean(true));
        }
        if self.read_if("FALSE")? {
            return Ok(boolean(false));
        }
        if self.read_if("CAST")? {
            self.enter(FUNCTION)?;
            self.read_expected("(")?;
            let StaticOperand::Literal(value) = self.parse_static_operand()? else {
                return Err(self.syntax_error("literal"));
            };
            self.read_expected("AS")?;
            let value = self.parse_cast_as(&value)?;
            self.read_expected(")")?;
            self.leave(FUNCTION);
            return Ok(StaticOperand::Literal(value));
        }
        if self.dialect == Dialect::Sql1 && self.read_if("TIMESTAMP")? {
            self.enter(FUNCTION)?;
            let StaticOperand::Literal(value) = self.parse_static_operand()? else {
                return Err(self.syntax_error("literal"));
            };
            self.leave(FUNCTION);
            let date = value
                .value_as(PropertyType::Date, Origin::Memory, NO_STORE)
                .map_err(ValueError::into_query_error)?;
            return Ok(StaticOperand::Literal(PropertyValue::single(
                PropertyType::Date,
                date,
            )));
        }
        Err(self.syntax_error("static operand"))
    }

    /// `parseCastAs(value)`: the type name (never quoted), then
    /// `ValueConverter.convert` at once (QL §4.9 step 5).
    fn parse_cast_as(&mut self, value: &PropertyValue) -> Result<PropertyValue, QueryError> {
        if self.lexer.quoted {
            return Err(self.syntax_error("data type (STRING|BINARY|...)"));
        }
        let target = property_type_from_name(&text(&self.lexer.token));
        self.lexer.read()?;
        cast(value, target).map_err(ValueError::into_query_error)
    }

    /// `currentValue`, which a value token always carries.
    fn current_value(&self) -> PropertyValue {
        self.lexer
            .value
            .clone()
            .unwrap_or_else(|| unreachable!("a value token carries its value"))
    }
}

/// `getUncastLiteral(PropertyValues.newBoolean(b))`.
fn boolean(value: bool) -> StaticOperand {
    StaticOperand::Literal(PropertyValue::single(
        PropertyType::Boolean,
        Value::Boolean(value),
    ))
}

/// `AstElementFactory.fullTextSearch(selector, property, expression)`: a
/// property path splits at its last `/`, and `*` is no property.
fn full_text_search(
    selector_name: String,
    property: Option<JavaText>,
    expression: StaticOperand,
) -> Constraint {
    let (relative_path, property_name) = match property {
        Some(property) => {
            let units = property.units();
            match units.iter().rposition(|&unit| unit == u16::from(b'/')) {
                Some(slash) => (
                    Some(JavaText::from_units(&units[..slash])),
                    JavaText::from_units(&units[slash + 1..]),
                ),
                None => (None, property.clone()),
            }
        }
        None => {
            return Constraint::FullTextSearch {
                selector_name,
                relative_path: None,
                property_name: None,
                expression,
                negated: false,
            };
        }
    };
    Constraint::FullTextSearch {
        selector_name,
        relative_path,
        property_name: (property_name != "*").then_some(property_name),
        expression,
        negated: false,
    }
}

/// `getPropertyTypeFromName(name)`: the JCR type whose name equals `name`
/// ignoring case; `None` is `UNDEFINED`.
pub(super) fn property_type_from_name(name: &str) -> Option<PropertyType> {
    use PropertyType::{
        Binary, Boolean, Date, Decimal, Double, Long, Name, Path, Reference, String, Uri,
        WeakReference,
    };
    [
        String,
        Binary,
        Date,
        Long,
        Double,
        Decimal,
        Boolean,
        Name,
        Path,
        Reference,
        WeakReference,
        Uri,
    ]
    .into_iter()
    .find(|property_type| crate::java::equals_ignore_case(property_type.jcr_name(), name))
}

/// `String.toUpperCase(Locale.ENGLISH)` over UTF-16, code point by code
/// point: the special full mappings of the casing table (all BMP), else
/// `Character.toUpperCase(int)`; an unpaired surrogate stays.
pub(super) fn to_upper_case_english(units: &[u16]) -> Vec<u16> {
    const CASING: &str = include_str!("../../../regex/data/casing.txt");
    let mut out = Vec::with_capacity(units.len());
    for decoded in char::decode_utf16(units.iter().copied()) {
        let point = match decoded {
            Ok(character) => u32::from(character),
            Err(error) => {
                out.push(error.unpaired_surrogate());
                continue;
            }
        };
        let special = CASING.lines().find_map(|line| {
            let mut fields = line
                .split(' ')
                .map(|field| u32::from_str_radix(field, 16).unwrap_or(0));
            (fields.next() == Some(point)).then(|| fields.collect::<Vec<_>>())
        });
        let mapped = special.unwrap_or_else(|| vec![character::to_upper_case(point)]);
        for point in mapped {
            let mut buffer = [0_u16; 2];
            if let Some(character) = char::from_u32(point) {
                out.extend_from_slice(character.encode_utf16(&mut buffer));
            }
        }
    }
    out
}

/// `ComparisonImpl(left, operator, right)`.
pub(super) fn comparison(
    operand1: DynamicOperand,
    operator: Operator,
    operand2: StaticOperand,
) -> Node {
    Node::leaf(Constraint::Comparison {
        operand1,
        operator,
        operand2,
    })
}

/// `AstElementFactory.column`: a `FacetColumnImpl` for a `rep:facet…`
/// property.
pub(super) fn make_column(
    selector_name: String,
    property_name: JavaText,
    column_name: JavaText,
) -> Column {
    Column {
        facet: property_name.lossy().starts_with("rep:facet"),
        selector_name,
        property_name,
        column_name,
    }
}

/// `addColumnIfNecessary(list, name, name)` (SQL-1, QL §6).
pub(super) fn add_column_if_necessary(list: &mut Vec<ColumnOrWildcard>, name: &str) {
    if list.iter().any(|column| {
        column
            .column_name
            .as_ref()
            .is_some_and(|column| column == name)
    }) {
        return;
    }
    list.push(ColumnOrWildcard {
        selector_name: None,
        property_name: Some(name.into()),
        column_name: Some(name.into()),
    });
}

/// `namePathMapper.getJcrName(oakName)` without session remappings: the
/// name itself, after `checkArgument` refuses a hidden (`:…`) or expanded
/// (`{ns}…`) name with an `IllegalArgumentException` whose message is the
/// name.
pub(super) fn jcr_name(name: String) -> Result<String, QueryError> {
    let expanded = name.strip_prefix('{').is_some_and(|rest| {
        rest.find('}').is_some_and(|brace| {
            let namespace = &rest[..brace];
            namespace.is_empty() || namespace == "internal" || namespace.contains(':')
        })
    });
    if name.starts_with(':') || expanded {
        return Err(QueryError::new("java.lang.IllegalArgumentException", name));
    }
    Ok(name)
}

/// `getValue(Type.STRING)` of a literal.
pub(super) fn value_text(value: &PropertyValue) -> Result<JavaText, QueryError> {
    let Some(first) = value.values.first() else {
        return Ok(JavaText::new());
    };
    crate::query::model::values::conversion::text(first, NO_STORE)
        .map_err(ValueError::into_query_error)
}

/// `name.equalsIgnoreCase(function)`.
pub(super) fn is_function(name: &str, function: &str) -> bool {
    crate::java::equals_ignore_case(name, function)
}

/// `Traversal.valueOf(name.toUpperCase(Locale.ENGLISH))`; any other name
/// is `IllegalArgumentException("No enum constant …")` (QL §4.10).
pub(super) fn traversal(name: &[u16]) -> Result<Traversal, QueryError> {
    let upper = super::lexer::text(&to_upper_case_english(name));
    match upper.as_str() {
        "OK" => Ok(Traversal::Ok),
        "WARN" => Ok(Traversal::Warn),
        "FAIL" => Ok(Traversal::Fail),
        "DEFAULT" => Ok(Traversal::Default),
        _ => Err(QueryError::new(
            "java.lang.IllegalArgumentException",
            format!(
                "No enum constant org.apache.jackrabbit.oak.query.QueryOptions.Traversal.{upper}"
            ),
        )),
    }
}

/// The class `left.getClass().getName()` names.
pub(super) fn class_name(operand: &DynamicOperand) -> &'static str {
    match operand {
        DynamicOperand::PropertyValue { .. } => {
            "org.apache.jackrabbit.oak.query.ast.PropertyValueImpl"
        }
        DynamicOperand::Length(_) => "org.apache.jackrabbit.oak.query.ast.LengthImpl",
        DynamicOperand::NodeName(_) => "org.apache.jackrabbit.oak.query.ast.NodeNameImpl",
        DynamicOperand::NodeLocalName(_) => "org.apache.jackrabbit.oak.query.ast.NodeLocalNameImpl",
        DynamicOperand::Path(_) => "org.apache.jackrabbit.oak.query.ast.PathImpl",
        DynamicOperand::Score(_) => "org.apache.jackrabbit.oak.query.ast.FullTextSearchScoreImpl",
        DynamicOperand::LowerCase(_) => "org.apache.jackrabbit.oak.query.ast.LowerCaseImpl",
        DynamicOperand::UpperCase(_) => "org.apache.jackrabbit.oak.query.ast.UpperCaseImpl",
        DynamicOperand::Coalesce(..) => "org.apache.jackrabbit.oak.query.ast.CoalesceImpl",
        DynamicOperand::First(_) => "org.apache.jackrabbit.oak.query.ast.FirstImpl",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query::language::sql2::lexer::units;

    #[test]
    fn type_names_match_ignoring_case() {
        assert_eq!(
            property_type_from_name("weakreference"),
            Some(PropertyType::WeakReference)
        );
        assert_eq!(property_type_from_name("uri"), Some(PropertyType::Uri));
        assert_eq!(property_type_from_name("undefined"), None);
        assert_eq!(property_type_from_name("x"), None);
    }

    #[test]
    fn upper_case_uses_the_full_mappings() {
        assert_eq!(
            text(&to_upper_case_english(&units("stra\u{df}e"))),
            "STRASSE"
        );
        assert_eq!(
            text(&to_upper_case_english(&units("\u{10428}"))),
            "\u{10400}"
        );
        assert_eq!(
            to_upper_case_english(&[0xD800, u16::from(b'a')]),
            [0xD800, u16::from(b'A')]
        );
    }
}
