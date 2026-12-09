//! Tika 1.28.5's `org.apache.tika.metadata.Metadata`, as far as the text
//! depends on it.
//!
//! `XHTMLContentHandler` writes one `meta` element — and so one newline —
//! for every value of every name but `title` present when the body starts,
//! and the `dc:title` value as the document title. So the text depends on
//! how many values each `set` and `add` leaves, and on the title; the names
//! matter only where two properties share one.

use std::collections::BTreeMap;

/// A Tika `Metadata`: names to their values.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Metadata {
    values: BTreeMap<String, Vec<String>>,
}

/// A Tika `Property`: a simple one, or a composite that writes its primary
/// and every secondary.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Property {
    /// The primary property's name.
    pub(crate) name: &'static str,
    /// Whether the primary property is a bag, sequence or alternative.
    pub(crate) multi_valued: bool,
    /// A composite's secondary properties, with their own multiplicity.
    pub(crate) secondaries: &'static [Property],
}

impl Property {
    /// A simple single-valued property.
    pub(crate) const fn text(name: &'static str) -> Self {
        Self {
            name,
            multi_valued: false,
            secondaries: &[],
        }
    }

    /// A simple multi-valued property.
    pub(crate) const fn bag(name: &'static str) -> Self {
        Self {
            name,
            multi_valued: true,
            secondaries: &[],
        }
    }

    /// A composite of `primary` and `secondaries`.
    pub(crate) const fn composite(primary: Self, secondaries: &'static [Self]) -> Self {
        Self {
            name: primary.name,
            multi_valued: primary.multi_valued,
            secondaries,
        }
    }
}

/// `Metadata.add(Property, String)` on a single-valued property that
/// already has a value: Tika's `PropertyTypeException`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PropertyTypeError {
    /// The property's name.
    pub(crate) name: &'static str,
}

impl Metadata {
    /// An empty `Metadata`, as Oak creates one per binary property.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// `set(String, String)`: replaces every value of `name`.
    pub fn set_name(&mut self, name: &str, value: &str) {
        self.values.insert(name.to_owned(), vec![value.to_owned()]);
    }

    /// `add(String, String)`: appends a value to `name`.
    pub fn add_name(&mut self, name: &str, value: &str) {
        self.values
            .entry(name.to_owned())
            .or_default()
            .push(value.to_owned());
    }

    /// `get(String)`: the first value of `name`.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&str> {
        self.values
            .get(name)
            .and_then(|values| values.first())
            .map(String::as_str)
    }

    /// Every value of `name`.
    #[must_use]
    pub fn values(&self, name: &str) -> &[String] {
        self.values.get(name).map_or(&[], Vec::as_slice)
    }

    /// `remove(String)`.
    pub fn remove(&mut self, name: &str) {
        self.values.remove(name);
    }

    /// `set(Property, String)`.
    pub(crate) fn set(&mut self, property: &Property, value: &str) {
        self.set_all(property, &[value.to_owned()]);
    }

    /// `set(Property, String[])`, which a composite writes to its primary
    /// and every secondary alike.
    fn set_all(&mut self, property: &Property, values: &[String]) {
        self.values
            .insert(property.name.to_owned(), values.to_vec());
        for secondary in property.secondaries {
            self.set_all(secondary, values);
        }
    }

    /// `add(Property, String)`: the primary's values plus `value`, written
    /// to every name of the property.
    pub(crate) fn add(
        &mut self,
        property: &Property,
        value: &str,
    ) -> Result<(), PropertyTypeError> {
        let Some(existing) = self.values.get(property.name) else {
            self.set(property, value);
            return Ok(());
        };
        if !property.multi_valued {
            return Err(PropertyTypeError {
                name: property.name,
            });
        }
        let mut appended = existing.clone();
        appended.push(value.to_owned());
        self.set_all(property, &appended);
        Ok(())
    }

    /// How many `meta` elements `XHTMLContentHandler` writes: every value
    /// of every name but `title`.
    pub(crate) fn head_value_count(&self) -> usize {
        self.values
            .iter()
            .filter(|(name, _)| name.as_str() != "title")
            .map(|(_, values)| values.len())
            .sum()
    }
}

/// A Java `String` stored as a metadata value, each unpaired surrogate
/// replaced by U+FFFD.
///
/// Exact for every value only the head reads: the head counts values, not
/// their content, and writes the title through `SafeContentHandler`, which
/// replaces each unpaired surrogate — a unit at a time, as this does — with
/// U+FFFD. A value a later step decides by (a `Content-Type`, a name) must
/// not be stored this way.
pub(crate) fn head_value(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

/// `TikaCoreProperties.TITLE`: `dc:title`, also written as `title`.
pub(crate) const TITLE: Property =
    Property::composite(Property::text("dc:title"), &[Property::text("title")]);
