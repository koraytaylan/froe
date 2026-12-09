//! The conversions Oak's index definition applies to its settings, and the
//! exceptions it throws when one fails.
//!
//! `oak-search` `ConfigUtil.getOptionalValue` reads every scalar setting of
//! a full-text definition through `PropertyState.getValue`, and the
//! segment store's `SegmentPropertyState.getValue` converts the stored text
//! with `oak-store-spi` `Conversions.convert(value, baseType)`:
//!
//! - a multi-valued property fails `Validate.checkState(type.isArray())`
//!   with a bare `IllegalStateException`, which `ConfigUtil` rethrows as
//!   `IllegalStateException("Multiple values provided for property <name>
//!   in index definition . Single value was expected")`;
//! - `Type.LONG` is `Long.parseLong` of the text (`NumberFormatException`),
//!   the `(long)` cast of a `DOUBLE`, `BigDecimal.longValue` of a `DECIMAL`
//!   and the epoch milliseconds of a `DATE`;
//! - `Type.DOUBLE` is `Double.parseDouble` of the text
//!   (`NumberFormatException`), and the same widenings;
//! - the `int` overload adds `Math.toIntExact`, which throws
//!   `ArithmeticException("integer overflow")`;
//! - `Type.BOOLEAN` is `Boolean.parseBoolean` and `Type.STRING` the stored
//!   text, neither of which throws on a single value.
//!
//! `IndexDefinition`'s constructor wraps its whole body in
//! `catch (IllegalStateException e) { throw new IllegalStateException(e); }`,
//! so an `IllegalStateException` raised inside it carries the cause's
//! `toString()` as its message ([`Site::Constructor`]); the reads
//! `determineIndexFormatVersion` and `LuceneIndexDefinition`'s own
//! constructor make happen outside that block ([`Site::Outside`]).
//!
//! A binary-valued setting is read by `SegmentPropertyState.getValue` as a
//! string record. An **external** binary's record is a blob identifier,
//! whose header `SegmentData.readString` decodes as a length past
//! `Integer.MAX_VALUE`: it throws `IllegalStateException("String is too
//! long: …; possibly trying to read a BLOB using getString; …")`, which
//! `getValue` rethrows as `IllegalStateException("Attempting to read binary
//! property '<name>' as <TYPE>. …")` — and `ConfigUtil`, catching every
//! `IllegalStateException`, rewords as its multiple-values message. froe
//! reproduces that. An **inline** binary's record has a string's layout,
//! so Oak decodes its bytes as UTF-8 and converts the text; reading them
//! needs the segment store, which these readers are not given, so froe
//! refuses that one by name.

use crate::content::BinaryValue;
use crate::content::node::{NodeState, PropertyState, PropertyValues};
use crate::content::property::PropertyValue;
use crate::content::provider::SegmentProvider;
use crate::index::{IndexError, IndexResult, converting_strings};

/// Where a read happens relative to `IndexDefinition`'s constructor's
/// `catch (IllegalStateException e)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Site {
    /// Inside it: an `IllegalStateException` is rethrown wrapped.
    Constructor,
    /// Outside it: what is thrown propagates as is.
    Outside,
}

/// The reads of one definition at one [`Site`].
#[derive(Clone, Copy, Debug)]
pub struct Reader<'path> {
    /// The definition, for the refusal.
    pub definition_path: &'path str,
    /// Whether the constructor's wrapping applies.
    pub site: Site,
}

/// A Java exception: its simple name and its message (`None` for Java's
/// `null`).
type Thrown = (&'static str, Option<String>);

const ILLEGAL_STATE: &str = "IllegalStateException";

/// How a value is read: through `ConfigUtil.getOptionalValue`, whose
/// `catch (IllegalStateException e)` rewords every such failure, or by a
/// direct `PropertyState.getValue`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route {
    ConfigUtil,
    Direct,
}
const NUMBER_FORMAT: &str = "NumberFormatException";

impl<'path> Reader<'path> {
    /// Reads made inside `IndexDefinition`'s constructor.
    #[must_use]
    pub fn constructor(definition_path: &'path str) -> Self {
        Self {
            definition_path,
            site: Site::Constructor,
        }
    }

    /// Reads made outside it.
    #[must_use]
    pub fn outside(definition_path: &'path str) -> Self {
        Self {
            definition_path,
            site: Site::Outside,
        }
    }

    /// `ConfigUtil.getOptionalValue(node, name, boolean)`.
    ///
    /// # Errors
    ///
    /// [`IndexError::DefinitionRejected`] where Oak throws.
    pub fn boolean(&self, node: &NodeState<'_>, name: &str, default: bool) -> IndexResult<bool> {
        match node.property(name)? {
            None => Ok(default),
            Some(property) => {
                let value = self.configured_single(&property, name)?;
                Ok(self
                    .text(node.provider(), value, name, (Route::ConfigUtil, "BOOLEAN"))?
                    .eq_ignore_ascii_case("true"))
            }
        }
    }

    /// `ConfigUtil.getOptionalValue(node, name, int)`: `Math.toIntExact`
    /// of the `long`.
    ///
    /// # Errors
    ///
    /// [`IndexError::DefinitionRejected`] where Oak throws.
    pub fn int(&self, node: &NodeState<'_>, name: &str, default: i32) -> IndexResult<i32> {
        match node.property(name)? {
            None => Ok(default),
            Some(property) => {
                let value = self.configured_single(&property, name)?;
                self.int_exact(self.long_value(node.provider(), value, name, Route::ConfigUtil)?)
            }
        }
    }

    /// `ConfigUtil.getOptionalValue(node, name, long)`.
    ///
    /// # Errors
    ///
    /// [`IndexError::DefinitionRejected`] where Oak throws.
    pub fn long(&self, node: &NodeState<'_>, name: &str, default: i64) -> IndexResult<i64> {
        match node.property(name)? {
            None => Ok(default),
            Some(property) => {
                let value = self.configured_single(&property, name)?;
                self.long_value(node.provider(), value, name, Route::ConfigUtil)
            }
        }
    }

    /// `ConfigUtil.getOptionalValue(node, name, float)`: the `double`,
    /// narrowed by `floatValue()`.
    ///
    /// # Errors
    ///
    /// [`IndexError::DefinitionRejected`] where Oak throws.
    pub fn float(&self, node: &NodeState<'_>, name: &str, default: f32) -> IndexResult<f32> {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "Double.floatValue rounds to nearest exactly as `as` does"
        )]
        let narrowed = self.double(node, name, f64::from(default))? as f32;
        Ok(narrowed)
    }

    /// `ConfigUtil.getOptionalValue(node, name, double)`.
    ///
    /// # Errors
    ///
    /// [`IndexError::DefinitionRejected`] where Oak throws.
    pub fn double(&self, node: &NodeState<'_>, name: &str, default: f64) -> IndexResult<f64> {
        match node.property(name)? {
            None => Ok(default),
            Some(property) => {
                let value = self.configured_single(&property, name)?;
                self.double_value(node.provider(), value, name, Route::ConfigUtil)
            }
        }
    }

    /// `ConfigUtil.getOptionalValue(node, name, (String) null)`.
    ///
    /// # Errors
    ///
    /// [`IndexError::DefinitionRejected`] where Oak throws.
    pub fn string(&self, node: &NodeState<'_>, name: &str) -> IndexResult<Option<String>> {
        match node.property(name)? {
            None => Ok(None),
            Some(property) => {
                let value = self.configured_single(&property, name)?;
                self.text(node.provider(), value, name, (Route::ConfigUtil, "STRING"))
                    .map(Some)
            }
        }
    }

    /// `property.getValue(Type.STRING)` read directly, without
    /// `ConfigUtil`'s rewording of the multi-valued failure.
    ///
    /// # Errors
    ///
    /// [`IndexError::DefinitionRejected`] where Oak throws.
    pub fn direct_string(
        &self,
        node: &NodeState<'_>,
        property: &PropertyState,
    ) -> IndexResult<String> {
        let value = self.direct_single(property)?;
        self.text(
            node.provider(),
            value,
            &property.name,
            (Route::Direct, "STRING"),
        )
    }

    /// `property.getValue(Type.BOOLEAN)` read directly.
    ///
    /// # Errors
    ///
    /// [`IndexError::DefinitionRejected`] where Oak throws.
    pub fn direct_boolean(
        &self,
        node: &NodeState<'_>,
        property: &PropertyState,
    ) -> IndexResult<bool> {
        let value = self.direct_single(property)?;
        Ok(self
            .text(
                node.provider(),
                value,
                &property.name,
                (Route::Direct, "BOOLEAN"),
            )?
            .eq_ignore_ascii_case("true"))
    }

    /// `Math.toIntExact(property.getValue(Type.LONG))` read directly —
    /// `IndexDefinition.versionFrom`.
    ///
    /// # Errors
    ///
    /// [`IndexError::DefinitionRejected`] where Oak throws.
    pub fn direct_int(&self, node: &NodeState<'_>, property: &PropertyState) -> IndexResult<i32> {
        let value = self.direct_single(property)?;
        self.int_exact(self.long_value(node.provider(), value, &property.name, Route::Direct)?)
    }

    /// The exception, as `IndexDefinition` lets it out.
    #[must_use]
    pub fn reject(&self, (exception, message): Thrown) -> IndexError {
        let (exception, message) = if self.site == Site::Constructor && exception == ILLEGAL_STATE {
            // `new IllegalStateException(cause)`: the message is
            // `cause.toString()`.
            let cause = match message {
                Some(message) => format!("java.lang.{ILLEGAL_STATE}: {message}"),
                None => format!("java.lang.{ILLEGAL_STATE}"),
            };
            (ILLEGAL_STATE, Some(cause))
        } else {
            (exception, message)
        };
        IndexError::DefinitionRejected {
            definition_path: self.definition_path.to_owned(),
            exception: exception.to_owned(),
            details: message.unwrap_or_else(|| "(no message)".to_owned()),
        }
    }

    /// The single value `ConfigUtil` reads, or its rethrow.
    fn configured_single<'value>(
        &self,
        property: &'value PropertyState,
        name: &str,
    ) -> IndexResult<&'value PropertyValue> {
        match &property.values {
            PropertyValues::Single(value) => Ok(value),
            PropertyValues::Multiple(_) => {
                Err(self.reject((ILLEGAL_STATE, Some(multiple_values(name)))))
            }
        }
    }

    /// The single value a direct `getValue` reads, or the bare
    /// `IllegalStateException` of `Validate.checkState`.
    fn direct_single<'value>(
        &self,
        property: &'value PropertyState,
    ) -> IndexResult<&'value PropertyValue> {
        match &property.values {
            PropertyValues::Single(value) => Ok(value),
            PropertyValues::Multiple(_) => Err(self.reject((ILLEGAL_STATE, None))),
        }
    }

    /// The stored text `SegmentPropertyState.getValue` reads for the
    /// requested type (`STRING`, `BOOLEAN`, …): an external binary throws
    /// as Oak's does, an inline one is its content as UTF-8 text.
    fn text(
        &self,
        provider: &dyn SegmentProvider,
        value: &PropertyValue,
        name: &str,
        (route, requested): (Route, &str),
    ) -> IndexResult<String> {
        match value {
            PropertyValue::Binary(BinaryValue::External { .. }) => Err(self.reject(match route {
                Route::ConfigUtil => (ILLEGAL_STATE, Some(multiple_values(name))),
                Route::Direct => (
                    ILLEGAL_STATE,
                    Some(format!(
                        "Attempting to read binary property '{name}' as {requested}. This \
                             can fail if the binary is stored externally. Binary properties \
                             should be checked before getValue() is called."
                    )),
                ),
            })),
            // `SegmentPropertyState` decodes the record as UTF-8 text.
            PropertyValue::Binary(BinaryValue::Inline {
                record_identifier, ..
            }) => Ok(
                String::from_utf8_lossy(&crate::content::value::read_binary_content(
                    provider,
                    *record_identifier,
                )?)
                .into_owned(),
            ),
            other => Ok(other.as_text().unwrap_or_default()),
        }
    }

    /// `getValue(Type.LONG)` of one value.
    fn long_value(
        &self,
        provider: &dyn SegmentProvider,
        value: &PropertyValue,
        name: &str,
        route: Route,
    ) -> IndexResult<i64> {
        match value {
            PropertyValue::Long(number) => Ok(*number),
            // `(long) value`: saturating, NaN to zero.
            #[expect(
                clippy::cast_possible_truncation,
                reason = "Java's (long) cast of a double saturates exactly as `as` does"
            )]
            PropertyValue::Double(number) => Ok(*number as i64),
            PropertyValue::Decimal(text) => crate::java::big_decimal_long_value(text)
                .ok_or_else(|| self.reject(number_format(text))),
            PropertyValue::Date(text) => crate::java::parse_epoch_milliseconds(text)
                .ok_or_else(|| self.reject(("NullPointerException", None))),
            other => {
                let text = self.text(provider, other, name, (route, "LONG"))?;
                crate::java::parse_java_signed_decimal(
                    &text,
                    i128::from(i64::MIN),
                    i128::from(i64::MAX),
                )
                .and_then(|number| i64::try_from(number).ok())
                .ok_or_else(|| self.reject(number_format(&text)))
            }
        }
    }

    /// `getValue(Type.DOUBLE)` of one value.
    fn double_value(
        &self,
        provider: &dyn SegmentProvider,
        value: &PropertyValue,
        name: &str,
        route: Route,
    ) -> IndexResult<f64> {
        match value {
            PropertyValue::Double(number) => Ok(*number),
            #[expect(
                clippy::cast_precision_loss,
                reason = "Java's widening of a long to double rounds the same way"
            )]
            PropertyValue::Long(number) => Ok(*number as f64),
            #[expect(
                clippy::cast_precision_loss,
                reason = "Java's widening of a long to double rounds the same way"
            )]
            PropertyValue::Date(text) => crate::java::parse_epoch_milliseconds(text)
                .map(|milliseconds| milliseconds as f64)
                .ok_or_else(|| self.reject(("NullPointerException", None))),
            other => {
                let text = self.text(provider, other, name, (route, "DOUBLE"))?;
                crate::java::parse_java_double(&text).ok_or_else(|| {
                    // `FloatingDecimal.readJavaFormatString` trims first and
                    // names the trimmed text.
                    let trimmed = text.trim_matches(|character: char| character <= ' ');
                    self.reject(if trimmed.is_empty() {
                        (NUMBER_FORMAT, Some("empty String".to_owned()))
                    } else {
                        (
                            NUMBER_FORMAT,
                            Some(format!("For input string: \"{trimmed}\"")),
                        )
                    })
                })
            }
        }
    }

    /// `Math.toIntExact`.
    fn int_exact(&self, value: i64) -> IndexResult<i32> {
        i32::try_from(value)
            .map_err(|_| self.reject(("ArithmeticException", Some("integer overflow".to_owned()))))
    }
}

/// `ConfigUtil`'s rewording of every `IllegalStateException` a read raises.
fn multiple_values(name: &str) -> String {
    format!(
        "Multiple values provided for property {name} in index definition . Single value was expected"
    )
}

/// `NumberFormatException.forInputString(text, 10)`, what `Long.parseLong`
/// throws.
fn number_format(text: &str) -> Thrown {
    (NUMBER_FORMAT, Some(format!("For input string: \"{text}\"")))
}

/// `IndexDefinition.getSupportedTypes` over a type list whose default is
/// `TYPES_ALLOW_ALL`, in the form the document maker's
/// `includes_property_type` asks: empty for every type.
///
/// ```java
/// for (String inc : pst.getValue(Type.STRINGS)) {
///     if (TYPES_ALLOW_ALL_NAME.equals(inc)) return TYPES_ALLOW_ALL;   // "all"
///     try { types |= 1 << PropertyType.valueFromName(inc); }
///     catch (IllegalArgumentException e) { log.warn(...); }
/// }
/// return types;
/// ```
///
/// An absent list and one naming `all` are every type. A present list
/// that names none — no values at all — is the bit set `0`, which no
/// property passes; it is kept as the one name `undefined`, which no type
/// a stored property carries matches either.
pub(crate) fn supported_types(property: Option<&PropertyState>) -> Vec<String> {
    let Some(property) = property else {
        return Vec::new();
    };
    let names = converting_strings(Some(property));
    if names.iter().any(|name| name == "all") {
        return Vec::new();
    }
    if names.is_empty() {
        return vec!["undefined".to_owned()];
    }
    names
}

#[cfg(test)]
mod tests {
    use super::Reader;
    use crate::content::node::NodeState;
    use crate::content::property::PropertyType;
    use crate::index::IndexError;
    use crate::writer::content_edit::fixture;
    use crate::writer::record_writer::{ChildNodesToWrite, PropertyToWrite, PropertyValuesToWrite};

    /// A node whose one property, `flag`, is a binary — external, or
    /// inline holding `true`.
    fn read_binary_setting<Read>(
        external: bool,
        read: impl FnOnce(&NodeState<'_>) -> Read,
    ) -> Read {
        let mut writer = fixture::writer();
        let value = if external {
            writer
                .write_external_binary_identifier("0123456789abcdef#4")
                .unwrap()
        } else {
            writer.write_binary_content(b"true").unwrap()
        };
        let node = writer
            .write_node(
                None,
                &[],
                &ChildNodesToWrite::Zero,
                &[PropertyToWrite {
                    name: "flag".to_owned(),
                    property_type: PropertyType::Binary,
                    values: PropertyValuesToWrite::Single(value),
                }],
            )
            .unwrap();
        let store = writer.finish().unwrap();
        read(&NodeState::new(&store, node))
    }

    fn rejected(error: &IndexError) -> (&str, &str) {
        match error {
            IndexError::DefinitionRejected {
                exception, details, ..
            } => (exception, details),
            other => panic!("{other}"),
        }
    }

    #[test]
    fn an_external_binary_setting_throws_as_the_segment_store_does() {
        // `SegmentData.readString` decodes the blob identifier's header as
        // a length past `Integer.MAX_VALUE`; `getValue` rethrows, and
        // `ConfigUtil` rewords whatever `IllegalStateException` it catches.
        let error = read_binary_setting(true, |node| {
            Reader::constructor("/oak:index/x")
                .boolean(node, "flag", false)
                .unwrap_err()
        });
        assert_eq!(
            rejected(&error),
            (
                "IllegalStateException",
                "java.lang.IllegalStateException: Multiple values provided for property flag in \
                 index definition . Single value was expected"
            )
        );
        // A direct `getValue(BOOLEAN)` outside the constructor lets
        // `SegmentPropertyState`'s own message out.
        let error = read_binary_setting(true, |node| {
            let property = node.property("flag").unwrap().unwrap();
            Reader::outside("/oak:index/x")
                .direct_boolean(node, &property)
                .unwrap_err()
        });
        assert_eq!(
            rejected(&error),
            (
                "IllegalStateException",
                "Attempting to read binary property 'flag' as BOOLEAN. This can fail if the \
                 binary is stored externally. Binary properties should be checked before \
                 getValue() is called."
            )
        );
    }

    #[test]
    fn an_inline_binary_setting_is_read_as_its_text() {
        // `SegmentPropertyState` decodes the record as UTF-8, then converts.
        assert!(read_binary_setting(false, |node| {
            Reader::constructor("/oak:index/x")
                .boolean(node, "flag", false)
                .unwrap()
        }));
        let error = read_binary_setting(false, |node| {
            Reader::constructor("/oak:index/x")
                .long(node, "flag", 0)
                .unwrap_err()
        });
        assert!(
            matches!(&error, IndexError::DefinitionRejected { .. }),
            "{error}"
        );
        assert!(error.to_string().contains("For input string"), "{error}");
    }
}
