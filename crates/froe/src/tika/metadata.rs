//! Tika 1.28.5's `org.apache.tika.metadata.Metadata`, as far as the text
//! depends on it.
//!
//! `XHTMLContentHandler` writes one `meta` element — and so one newline —
//! for every value of every name but `title` present when the body starts,
//! and the `dc:title` value as the document title. So the text depends on
//! how many values each `set` and `add` leaves, and on the title; the names
//! matter only where two properties share one.

use std::collections::{BTreeMap, HashMap, HashSet};

/// Minimum value count for a key before [`Metadata::contains_value`]
/// materializes a per-key lookup `HashSet`.
const VALUE_SET_THRESHOLD: usize = 16;

/// A Tika `Metadata`: names to their values.
#[derive(Clone, Debug, Default)]
pub struct Metadata {
    values: BTreeMap<String, Vec<String>>,
    /// Composite properties whose primary and secondary entries currently
    /// store identical `Vec<String>` values.
    synced: Vec<(&'static str, &'static [Property])>,
    /// Lazy per-key value lookup sets populated by `contains_value` once
    /// a key's value list exceeds [`VALUE_SET_THRESHOLD`].
    value_sets: HashMap<String, HashSet<String>>,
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
        self.value_sets.remove(name);
        self.values.insert(name.to_owned(), vec![value.to_owned()]);
    }

    /// `add(String, String)`: appends a value to `name`.
    pub fn add_name(&mut self, name: &str, value: &str) {
        self.invalidate_synced_name(name);
        if !Self::push_existing(&mut self.values, &mut self.value_sets, name, value) {
            self.values.insert(name.to_owned(), vec![value.to_owned()]);
        }
    }

    /// Returns whether `name` currently contains `value`, using a lazy
    /// per-key `HashSet` once `name` holds more than `VALUE_SET_THRESHOLD`
    /// values.
    #[must_use]
    pub fn contains_value(&mut self, name: &str, value: &str) -> bool {
        let Some(values) = self.values.get(name) else {
            return false;
        };
        if values.len() <= VALUE_SET_THRESHOLD {
            return values.iter().any(|existing| existing == value);
        }
        if let Some(set) = self.value_sets.get(name) {
            return set.contains(value);
        }
        let set: HashSet<String> = values.iter().cloned().collect();
        let contained = set.contains(value);
        self.value_sets.insert(name.to_owned(), set);
        contained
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
        self.value_sets.remove(name);
        self.values.remove(name);
    }

    /// Appends `", "` and `value` in place to the first value of `name`
    /// when non-empty, or sets `name` to `[value]` otherwise.
    pub(crate) fn append_joined_name(&mut self, name: &str, value: &str) {
        self.invalidate_synced_name(name);
        self.value_sets.remove(name);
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
            self.value_sets.remove(property.name);
            if let Some(values) = self.values.get_mut(property.name) {
                Self::append_joined_in_place(values, value);
            }
            return;
        }
        if self.is_synced(property) {
            self.invalidate_value_sets_property(property);
            if let Some(values) = self.values.get_mut(property.name) {
                Self::append_joined_in_place(values, value);
            }
            self.append_joined_secondaries(property.secondaries, value);
            return;
        }
        self.invalidate_synced_property(property);
        self.value_sets.remove(property.name);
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

    fn invalidate_value_sets_property(&mut self, property: &Property) {
        if self.value_sets.is_empty() {
            return;
        }
        self.value_sets.remove(property.name);
        for secondary in property.secondaries {
            self.invalidate_value_sets_property(secondary);
        }
    }

    fn set_all_raw(&mut self, property: &Property, values: &[String]) {
        self.value_sets.remove(property.name);
        self.values
            .insert(property.name.to_owned(), values.to_vec());
        for secondary in property.secondaries {
            self.set_all_raw(secondary, values);
        }
    }

    fn push_existing(
        values: &mut BTreeMap<String, Vec<String>>,
        value_sets: &mut HashMap<String, HashSet<String>>,
        name: &str,
        value: &str,
    ) -> bool {
        let Some(list) = values.get_mut(name) else {
            return false;
        };
        list.push(value.to_owned());
        if let Some(set) = value_sets.get_mut(name) {
            set.insert(value.to_owned());
        }
        true
    }

    fn push_secondaries(&mut self, secondaries: &[Property], value: &str) {
        for secondary in secondaries {
            Self::push_existing(
                &mut self.values,
                &mut self.value_sets,
                secondary.name,
                value,
            );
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
            Self::push_existing(&mut self.values, &mut self.value_sets, property.name, value);
            return Ok(());
        }
        if self.is_synced(property) {
            Self::push_existing(&mut self.values, &mut self.value_sets, property.name, value);
            self.push_secondaries(property.secondaries, value);
            return Ok(());
        }
        self.invalidate_synced_property(property);
        if !Self::push_existing(&mut self.values, &mut self.value_sets, property.name, value) {
            return Ok(());
        }
        let appended = self.values[property.name].clone();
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

    #[test]
    fn deduplicate_many_values_with_contains_value_and_composite_sync() {
        let mut metadata = Metadata::new();
        let count = 55_000_usize;
        for i in 0..count {
            let value = format!("author-{i}");
            if !metadata.contains_value(CREATOR.name, &value) {
                metadata
                    .add(&CREATOR, &value)
                    .expect("bag property allows unique additions");
            }
        }
        for i in 0..count {
            let value = format!("author-{i}");
            assert!(metadata.contains_value(CREATOR.name, &value));
            assert!(metadata.contains_value("Author", &value));
            if !metadata.contains_value(CREATOR.name, &value) {
                metadata
                    .add(&CREATOR, &value)
                    .expect("duplicate check prevents re-add");
            }
        }
        assert!(!metadata.contains_value(CREATOR.name, "author-missing"));

        let primary = metadata.values("dc:creator");
        assert_eq!(primary.len(), count);
        for secondary in ["meta:author", "creator", "Author"] {
            assert_eq!(metadata.values(secondary), primary, "{secondary}");
        }
    }

    #[test]
    fn contains_value_stays_synchronized_across_name_mutations() {
        let mut metadata = Metadata::new();
        for i in 0..25 {
            metadata.add_name("custom:k", &format!("v-{i}"));
        }
        assert!(metadata.contains_value("custom:k", "v-10"));
        assert!(!metadata.contains_value("custom:k", "v-25"));

        metadata.add_name("custom:k", "v-25");
        assert!(metadata.contains_value("custom:k", "v-25"));

        metadata.append_joined_name("custom:k", "tail");
        assert!(!metadata.contains_value("custom:k", "v-10"));
        assert!(metadata.contains_value("custom:k", "v-0, tail"));

        for i in 0..20 {
            metadata.add_name("custom:k", &format!("n-{i}"));
        }
        assert!(metadata.contains_value("custom:k", "n-19"));
        metadata.set_name("custom:k", "only");
        assert!(metadata.contains_value("custom:k", "only"));
        assert!(!metadata.contains_value("custom:k", "n-19"));
        metadata.remove("custom:k");
        assert!(!metadata.contains_value("custom:k", "only"));
    }

    #[test]
    fn contains_value_stays_synchronized_across_composite_append_and_set() {
        let mut metadata = Metadata::new();
        for i in 0..25 {
            metadata
                .add(&CREATOR, &format!("c-{i}"))
                .expect("bag property");
        }
        assert!(metadata.contains_value("dc:creator", "c-24"));
        assert!(metadata.contains_value("Author", "c-24"));

        metadata.append_joined(&CREATOR, "joined");
        assert!(!metadata.contains_value("dc:creator", "c-24"));
        assert!(!metadata.contains_value("Author", "c-24"));
        assert!(metadata.contains_value("dc:creator", "c-0, joined"));
        assert!(metadata.contains_value("Author", "c-0, joined"));

        for i in 0..25 {
            metadata
                .add(&CREATOR, &format!("r-{i}"))
                .expect("bag property");
        }
        assert!(metadata.contains_value("dc:creator", "r-24"));
        assert!(metadata.contains_value("Author", "r-24"));

        metadata.set(&CREATOR, "reset");
        assert!(!metadata.contains_value("dc:creator", "r-24"));
        assert!(!metadata.contains_value("Author", "r-24"));
        assert!(metadata.contains_value("dc:creator", "reset"));
        assert!(metadata.contains_value("Author", "reset"));
    }

    #[test]
    fn contains_value_stays_synchronized_after_unsynced_secondary_mutation() {
        let mut metadata = Metadata::new();
        for i in 0..20 {
            metadata
                .add(&CREATOR, &format!("u-{i}"))
                .expect("bag property");
        }
        assert!(metadata.contains_value("dc:creator", "u-19"));
        assert!(metadata.contains_value("Author", "u-19"));
        metadata.set_name("Author", "stale");
        assert!(!metadata.contains_value("Author", "u-19"));
        metadata
            .add(&CREATOR, "u-20")
            .expect("bag property resyncs");
        assert!(metadata.contains_value("dc:creator", "u-20"));
        assert!(metadata.contains_value("Author", "u-19"));
        assert!(metadata.contains_value("Author", "u-20"));
        assert!(!metadata.contains_value("Author", "stale"));
    }
}
