//! `XrefTrailerResolver`: the xref sections and trailers read along the
//! `/Prev` chain, merged into the table and trailer the document uses.

use std::collections::HashMap;

use super::java_map::JavaHashMap;
use crate::tika::pdf::cos::{Dictionary, Object, ObjectKey, Objects, PdfResult};

/// `XrefTrailerObj`: one section.
#[derive(Debug)]
struct Section {
    /// Its trailer (a stream's dictionary for an xref stream).
    trailer: Option<Dictionary>,
    /// Its entries: offset, or the negated object stream number.
    table: JavaHashMap<ObjectKey, i64>,
}

/// The merged result of `setStartxref`.
#[derive(Debug)]
pub(crate) struct Resolved {
    /// The merged trailer.
    pub(crate) trailer: Dictionary,
    /// The merged table.
    pub(crate) table: JavaHashMap<ObjectKey, i64>,
}

/// `XrefTrailerResolver`.
#[derive(Debug, Default)]
pub(crate) struct XrefTrailerResolver {
    /// `bytePosToXrefMap`.
    sections: HashMap<i64, Section>,
    /// The byte position of `curXrefTrailerObj`.
    current: Option<i64>,
    /// `resolvedXrefTrailer`.
    pub(crate) resolved: Option<Resolved>,
}

/// `COSDictionary.getLong(key, default)`: a number's `longValue`.
pub(crate) fn dictionary_long(
    objects: &Objects,
    dictionary: &Dictionary,
    key: &str,
    default: i64,
) -> PdfResult<i64> {
    match objects.lookup(dictionary, key)? {
        Some(number @ (Object::Integer(_) | Object::Real(_))) => {
            Ok(number.as_i64().unwrap_or(default))
        }
        _ => Ok(default),
    }
}

/// `COSDictionary.getInt(key, default)`.
pub(crate) fn dictionary_int(
    objects: &Objects,
    dictionary: &Dictionary,
    key: &str,
    default: i32,
) -> PdfResult<i32> {
    match objects.lookup(dictionary, key)? {
        Some(number @ (Object::Integer(_) | Object::Real(_))) => {
            Ok(number.as_i32().unwrap_or(default))
        }
        _ => Ok(default),
    }
}

impl XrefTrailerResolver {
    /// `nextXrefObj(startBytePos, type)` (the type is never read).
    pub(crate) fn next_xref_object(&mut self, position: i64) {
        self.sections.insert(
            position,
            Section {
                trailer: None,
                table: JavaHashMap::new(),
            },
        );
        self.current = Some(position);
    }

    /// The current section.
    fn current_section(&mut self) -> Option<&mut Section> {
        let position = self.current?;
        self.sections.get_mut(&position)
    }

    /// `setXRef(key, offset)`: the first entry for a key wins.
    pub(crate) fn set_xref(&mut self, key: ObjectKey, offset: i64) {
        if let Some(section) = self.current_section()
            && !section.table.contains_key(&key)
        {
            section.table.put(key, offset);
        }
    }

    /// `setTrailer(trailer)`.
    pub(crate) fn set_trailer(&mut self, trailer: Dictionary) {
        if let Some(section) = self.current_section() {
            section.trailer = Some(trailer);
        }
    }

    /// `getCurrentTrailer()`, to read or change.
    pub(crate) fn current_trailer(&mut self) -> Option<&mut Dictionary> {
        self.current_section()?.trailer.as_mut()
    }

    /// `setStartxref(position)`: merge the chain from `position` (or every
    /// section in offset order when none starts there).
    pub(crate) fn set_startxref(&mut self, position: i64, objects: &Objects) -> PdfResult<()> {
        if self.resolved.is_some() {
            return Ok(());
        }
        let mut sequence = Vec::new();
        if let Some(start) = self.sections.get(&position) {
            sequence.push(position);
            let mut current = start;
            while let Some(trailer) = &current.trailer {
                let previous = dictionary_long(objects, trailer, "Prev", -1)?;
                if previous == -1 {
                    break;
                }
                let Some(next) = self.sections.get(&previous) else {
                    break;
                };
                current = next;
                sequence.push(previous);
                if sequence.len() >= self.sections.len() {
                    break;
                }
            }
            sequence.reverse();
        } else {
            sequence.extend(self.sections.keys().copied());
            sequence.sort_unstable();
        }
        let mut resolved = Resolved {
            trailer: Dictionary::new(),
            table: JavaHashMap::new(),
        };
        for position in sequence {
            let section = &self.sections[&position];
            if let Some(trailer) = &section.trailer {
                for (name, value) in trailer.entries() {
                    resolved.trailer.set(name, value.clone());
                }
            }
            resolved.table.put_all(&section.table);
        }
        self.resolved = Some(resolved);
        Ok(())
    }

    /// `getXrefTable()` of the resolved trailer.
    pub(crate) fn table(&mut self) -> Option<&mut JavaHashMap<ObjectKey, i64>> {
        self.resolved.as_mut().map(|resolved| &mut resolved.table)
    }

    /// `reset()`: every section's table cleared, no current or resolved
    /// section (trailers stay).
    pub(crate) fn reset(&mut self) {
        for section in self.sections.values_mut() {
            section.table.clear();
        }
        self.current = None;
        self.resolved = None;
    }
}
