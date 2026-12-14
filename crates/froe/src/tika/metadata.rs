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
#[derive(Clone, Debug, Default)]
pub struct Metadata {
    values: BTreeMap<String, Vec<String>>,
    /// Composite properties whose primary and secondary entries currently
    /// store identical `Vec<String>` values.
    synced: Vec<(&'static str, &'static [Property])>,
}

impl PartialEq for Metadata {
    fn eq(&self, other: &Self) -> bool {
        self.values == other.values
    }
}

impl Eq for Metadata {}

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
        self.invalidate_synced_name(name);
        self.values.insert(name.to_owned(), vec![value.to_owned()]);
    }

    /// `add(String, String)`: appends a value to `name`.
    pub fn add_name(&mut self, name: &str, value: &str) {
        self.invalidate_synced_name(name);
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
        self.invalidate_synced_name(name);
        self.values.remove(name);
    }

    /// Appends `", "` and `value` in place to the first value of `name`
    /// when non-empty, or sets `name` to `[value]` otherwise.
    pub(crate) fn append_joined_name(&mut self, name: &str, value: &str) {
        self.invalidate_synced_name(name);
        if let Some(values) = self.values.get_mut(name)
            && let Some(first) = values.first_mut()
            && !first.is_empty()
        {
            Self::append_joined_in_place(values, value);
            return;
        }
        self.values.insert(name.to_owned(), vec![value.to_owned()]);
    }

    /// Appends `", "` and `value` in place to `property`'s primary and
    /// every secondary when the primary's first value is non-empty, or
    /// sets `property` to `value` otherwise.
    pub(crate) fn append_joined(&mut self, property: &Property, value: &str) {
        let has_non_empty = self
            .values
            .get(property.name)
            .and_then(|values| values.first())
            .is_some_and(|first| !first.is_empty());
        if !has_non_empty {
            self.set(property, value);
            return;
        }
        if property.secondaries.is_empty() {
            self.invalidate_synced_name(property.name);
            if let Some(values) = self.values.get_mut(property.name) {
                Self::append_joined_in_place(values, value);
            }
            return;
        }
        if self.is_synced(property) {
            if let Some(values) = self.values.get_mut(property.name) {
                Self::append_joined_in_place(values, value);
            }
            self.append_joined_secondaries(property.secondaries, value);
            return;
        }
        self.invalidate_synced_property(property);
        let joined = {
            let Some(values) = self.values.get_mut(property.name) else {
                return;
            };
            Self::append_joined_in_place(values, value);
            values.clone()
        };
        for secondary in property.secondaries {
            self.set_all(secondary, &joined);
        }
        self.mark_synced(property);
    }

    fn append_joined_in_place(values: &mut Vec<String>, value: &str) {
        if let Some(first) = values.first_mut() {
            first.reserve(2 + value.len());
            first.push_str(", ");
            first.push_str(value);
        }
        values.truncate(1);
    }

    fn append_joined_secondaries(&mut self, secondaries: &[Property], value: &str) {
        for secondary in secondaries {
            if let Some(values) = self.values.get_mut(secondary.name) {
                Self::append_joined_in_place(values, value);
            }
            self.append_joined_secondaries(secondary.secondaries, value);
        }
    }

    fn property_contains_name(property: &Property, name: &str) -> bool {
        property.name == name
            || property
                .secondaries
                .iter()
                .any(|secondary| Self::property_contains_name(secondary, name))
    }

    fn property_tree_overlaps(a: &Property, b: &Property) -> bool {
        Self::property_contains_name(a, b.name)
            || b.secondaries
                .iter()
                .any(|secondary| Self::property_tree_overlaps(a, secondary))
    }

    fn collect_unique_names(property: &Property, seen: &mut Vec<&'static str>) -> bool {
        if seen.contains(&property.name) {
            return false;
        }
        seen.push(property.name);
        property
            .secondaries
            .iter()
            .all(|secondary| Self::collect_unique_names(secondary, seen))
    }

    fn invalidate_synced_name(&mut self, name: &str) {
        if self.synced.is_empty() {
            return;
        }
        self.synced.retain(|&(primary, secondaries)| {
            primary != name
                && !secondaries
                    .iter()
                    .any(|secondary| Self::property_contains_name(secondary, name))
        });
    }

    fn invalidate_synced_property(&mut self, property: &Property) {
        if self.synced.is_empty() {
            return;
        }
        self.synced.retain(|&(primary, secondaries)| {
            let existing = Property::composite(Property::text(primary), secondaries);
            !Self::property_tree_overlaps(&existing, property)
        });
    }

    fn is_synced(&self, property: &Property) -> bool {
        self.synced.iter().any(|&(primary, secondaries)| {
            primary == property.name
                && std::ptr::eq(secondaries.as_ptr(), property.secondaries.as_ptr())
                && secondaries.len() == property.secondaries.len()
        })
    }

    fn mark_synced(&mut self, property: &Property) {
        if property.secondaries.is_empty() {
            return;
        }
        let mut seen = Vec::new();
        if Self::collect_unique_names(property, &mut seen) && !self.is_synced(property) {
            self.synced.push((property.name, property.secondaries));
        }
    }

    /// `set(Property, String)`.
    pub(crate) fn set(&mut self, property: &Property, value: &str) {
        self.invalidate_synced_property(property);
        self.set_all(property, &[value.to_owned()]);
        self.mark_synced(property);
    }

    /// `set(Property, String[])`, which a composite writes to its primary
    /// and every secondary alike.
    fn set_all(&mut self, property: &Property, values: &[String]) {
        self.invalidate_synced_property(property);
        self.set_all_raw(property, values);
    }

    fn set_all_raw(&mut self, property: &Property, values: &[String]) {
        self.values
            .insert(property.name.to_owned(), values.to_vec());
        for secondary in property.secondaries {
            self.set_all_raw(secondary, values);
        }
    }

    fn push_secondaries(&mut self, secondaries: &[Property], value: &str) {
        for secondary in secondaries {
            if let Some(values) = self.values.get_mut(secondary.name) {
                values.push(value.to_owned());
            }
            self.push_secondaries(secondary.secondaries, value);
        }
    }

    /// `add(Property, String)`: the primary's values plus `value`, written
    /// to every name of the property.
    pub(crate) fn add(
        &mut self,
        property: &Property,
        value: &str,
    ) -> Result<(), PropertyTypeError> {
        if !self.values.contains_key(property.name) {
            self.set(property, value);
            return Ok(());
        }
        if !property.multi_valued {
            return Err(PropertyTypeError {
                name: property.name,
            });
        }
        if property.secondaries.is_empty() {
            self.invalidate_synced_name(property.name);
            if let Some(values) = self.values.get_mut(property.name) {
                values.push(value.to_owned());
            }
            return Ok(());
        }
        if self.is_synced(property) {
            if let Some(values) = self.values.get_mut(property.name) {
                values.push(value.to_owned());
            }
            self.push_secondaries(property.secondaries, value);
            return Ok(());
        }
        self.invalidate_synced_property(property);
        let appended = {
            let Some(values) = self.values.get_mut(property.name) else {
                return Ok(());
            };
            values.push(value.to_owned());
            values.clone()
        };
        for secondary in property.secondaries {
            self.set_all_raw(secondary, &appended);
        }
        self.mark_synced(property);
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

#[cfg(test)]
mod tests {
    use super::*;

    const CREATOR: Property = Property::composite(
        Property::bag("dc:creator"),
        &[
            Property::bag("meta:author"),
            Property::bag("creator"),
            Property::bag("Author"),
        ],
    );

    #[test]
    fn add_many_values_to_composite_bag_appends_in_place_and_agrees() {
        let mut metadata = Metadata::new();
        for i in 0..50_000 {
            metadata
                .add(&CREATOR, &format!("author-{i}"))
                .expect("bag property allows multiple values");
        }
        let primary = metadata.values("dc:creator");
        assert_eq!(primary.len(), 50_000);
        assert_eq!(primary.first().map(String::as_str), Some("author-0"));
        assert_eq!(primary.last().map(String::as_str), Some("author-49999"));
        for secondary in ["meta:author", "creator", "Author"] {
            assert_eq!(metadata.values(secondary), primary, "{secondary}");
        }
    }

    #[test]
    fn add_preserves_set_all_semantics_after_direct_secondary_mutation() {
        let mut metadata = Metadata::new();
        metadata.set_name("dc:creator", "first");
        metadata.set_name("Author", "stale");
        metadata
            .add(&CREATOR, "second")
            .expect("bag property allows add");
        metadata
            .add(&CREATOR, "third")
            .expect("bag property allows add");

        let expected = ["first", "second", "third"];
        for name in ["dc:creator", "meta:author", "creator", "Author"] {
            assert_eq!(metadata.values(name), expected, "{name}");
        }
    }
}
