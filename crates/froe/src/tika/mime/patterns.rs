//! Name detection: `Patterns` (tika-core 1.28.5).

use std::collections::HashMap;

use crate::regex::Pattern;
use crate::tika::ExtractionError;

/// `Patterns`: what the `glob` elements register, by type index.
pub(super) struct Patterns {
    /// Whole names.
    names: HashMap<String, usize>,
    /// `*.ext` globs, by extension.
    extensions: HashMap<String, usize>,
    /// `minExtensionLength`, in UTF-16 units.
    min_extension: usize,
    /// `maxExtensionLength`, in UTF-16 units.
    max_extension: usize,
    /// Every other glob as a regex, longest first, then by text.
    globs: Vec<(String, Pattern, usize)>,
}

/// A conflicting pattern: `MimeTypeException` (the registry has none).
pub(super) struct Conflict;

impl Patterns {
    /// No patterns: `minExtensionLength` starts at `Integer.MAX_VALUE`.
    pub(super) fn new() -> Self {
        Self {
            names: HashMap::new(),
            extensions: HashMap::new(),
            min_extension: usize::MAX,
            max_extension: 0,
            globs: Vec::new(),
        }
    }

    /// `Patterns.add(pattern, isJavaRegex, type)`. `specializes(a, b)` is
    /// the registry's `isSpecializationOf` as it stands while reading.
    pub(super) fn add(
        &mut self,
        pattern: &str,
        is_regex: bool,
        kind: usize,
        specializes: &dyn Fn(usize, usize) -> bool,
    ) -> Result<Option<String>, Conflict> {
        let wild = |c| pattern.contains(c);
        if is_regex {
            self.add_glob(pattern.to_owned(), kind, specializes)?;
        } else if !wild('*') && !wild('?') && !wild('[') {
            add_to(&mut self.names, pattern, kind, specializes)?;
        } else if pattern.starts_with('*')
            && !pattern[1..].contains('*')
            && !wild('?')
            && !wild('[')
        {
            let extension = &pattern[1..];
            if add_to(&mut self.extensions, extension, kind, specializes)? {
                let length = extension.encode_utf16().count();
                self.min_extension = self.min_extension.min(length);
                self.max_extension = self.max_extension.max(length);
            }
            return Ok(Some(extension.to_owned()));
        } else {
            self.add_glob(compile(pattern), kind, specializes)?;
        }
        Ok(None)
    }

    fn add_glob(
        &mut self,
        glob: String,
        kind: usize,
        specializes: &dyn Fn(usize, usize) -> bool,
    ) -> Result<(), Conflict> {
        // `LengthComparator`: longer first, then `String.compareTo`.
        let key = |text: &str| {
            (
                std::cmp::Reverse(text.encode_utf16().count()),
                text.encode_utf16().collect::<Vec<_>>(),
            )
        };
        let position = self
            .globs
            .binary_search_by(|(existing, _, _)| key(existing).cmp(&key(&glob)));
        match position {
            Ok(index) => {
                let previous = self.globs[index].2;
                if specializes(previous, kind) {
                    self.globs[index].2 = kind;
                } else if previous != kind && !specializes(kind, previous) {
                    return Err(Conflict);
                }
            }
            Err(index) => {
                let regex = Pattern::compile(&glob).map_err(|_| Conflict)?;
                self.globs.insert(index, (glob, regex, kind));
            }
        }
        Ok(())
    }

    /// `Patterns.matches(name)`.
    pub(super) fn matches(&self, name: &str) -> Result<Option<usize>, ExtractionError> {
        if let Some(&kind) = self.names.get(name) {
            return Ok(Some(kind));
        }
        let units: Vec<u16> = name.encode_utf16().collect();
        let longest = self.max_extension.min(units.len());
        if self.min_extension <= longest {
            for n in (self.min_extension..=longest).rev() {
                // A suffix that splits a surrogate pair matches no extension.
                if let Ok(extension) = String::from_utf16(&units[units.len() - n..])
                    && let Some(&kind) = self.extensions.get(&extension)
                {
                    return Ok(Some(kind));
                }
            }
        }
        for (_, regex, kind) in &self.globs {
            if super::regex_verdict(regex.matches_to_completion(name))? {
                return Ok(Some(*kind));
            }
        }
        Ok(None)
    }
}

/// `addName` / `addExtension`: whether the map changed.
fn add_to(
    map: &mut HashMap<String, usize>,
    key: &str,
    kind: usize,
    specializes: &dyn Fn(usize, usize) -> bool,
) -> Result<bool, Conflict> {
    match map.get(key).copied() {
        None => {
            map.insert(key.to_owned(), kind);
            Ok(true)
        }
        Some(previous) if specializes(previous, kind) => {
            map.insert(key.to_owned(), kind);
            Ok(true)
        }
        Some(previous) if previous == kind || specializes(kind, previous) => Ok(false),
        Some(_) => Err(Conflict),
    }
}

/// `Patterns.compile(glob)`: `\A…\z`, `?` as `.`, `*` as `.*`, the
/// regex specials escaped.
fn compile(glob: &str) -> String {
    let mut pattern = String::from("\\A");
    for c in glob.chars() {
        match c {
            '?' => pattern.push('.'),
            '*' => pattern.push_str(".*"),
            '\\' | '[' | ']' | '^' | '.' | '-' | '$' | '+' | '(' | ')' | '{' | '}' | '|' => {
                pattern.push('\\');
                pattern.push(c);
            }
            _ => pattern.push(c),
        }
    }
    pattern.push_str("\\z");
    pattern
}
