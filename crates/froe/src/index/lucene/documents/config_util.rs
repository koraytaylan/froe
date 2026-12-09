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
//! A binary-valued setting is refused by froe rather than converted: the
//! segment store would read the binary's record as a string, which froe
//! does not reproduce.

use crate::content::node::{NodeState, PropertyState, PropertyValues};
use crate::content::property::PropertyValue;
use crate::index::{IndexError, IndexResult};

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
                Ok(self.text(value, name)?.eq_ignore_ascii_case("true"))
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
                self.int_exact(self.long_value(value, name)?)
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
                self.long_value(value, name)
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
                self.double_value(value, name)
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
                self.text(value, name).map(Some)
            }
        }
    }

    /// `property.getValue(Type.STRING)` read directly, without
    /// `ConfigUtil`'s rewording of the multi-valued failure.
    ///
    /// # Errors
    ///
    /// [`IndexError::DefinitionRejected`] where Oak throws.
    pub fn direct_string(&self, property: &PropertyState) -> IndexResult<String> {
        let value = self.direct_single(property)?;
        self.text(value, &property.name)
    }

    /// `property.getValue(Type.BOOLEAN)` read directly.
    ///
    /// # Errors
    ///
    /// [`IndexError::DefinitionRejected`] where Oak throws.
    pub fn direct_boolean(&self, property: &PropertyState) -> IndexResult<bool> {
        Ok(self.direct_string(property)?.eq_ignore_ascii_case("true"))
    }

    /// `Math.toIntExact(property.getValue(Type.LONG))` read directly —
    /// `IndexDefinition.versionFrom`.
    ///
    /// # Errors
    ///
    /// [`IndexError::DefinitionRejected`] where Oak throws.
    pub fn direct_int(&self, property: &PropertyState) -> IndexResult<i32> {
        let value = self.direct_single(property)?;
        self.int_exact(self.long_value(value, &property.name)?)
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
            PropertyValues::Multiple(_) => Err(self.reject((
                ILLEGAL_STATE,
                Some(format!(
                    "Multiple values provided for property {name} in index definition . Single \
                     value was expected"
                )),
            ))),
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

    /// The stored text; a binary is froe's refusal.
    fn text(&self, value: &PropertyValue, name: &str) -> IndexResult<String> {
        value
            .as_text()
            .ok_or_else(|| IndexError::UnsupportedDefinition {
                definition_path: self.definition_path.to_owned(),
                feature: format!(
                    "its setting {name} is a binary, which Oak's segment store reads as a string \
                     and froe does not"
                ),
            })
    }

    /// `getValue(Type.LONG)` of one value.
    fn long_value(&self, value: &PropertyValue, name: &str) -> IndexResult<i64> {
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
                let text = self.text(other, name)?;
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
    fn double_value(&self, value: &PropertyValue, name: &str) -> IndexResult<f64> {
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
                let text = self.text(other, name)?;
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

/// `NumberFormatException.forInputString(text, 10)`, what `Long.parseLong`
/// throws.
fn number_format(text: &str) -> Thrown {
    (NUMBER_FORMAT, Some(format!("For input string: \"{text}\"")))
}
