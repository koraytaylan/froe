//! Charset names and aliases (spec §2.1), from `data/names.tsv`: the
//! `names` run of `CharsetTablesProbe.java`, which lists
//! `Charset.availableCharsets()` with each charset's sorted `aliases()`.
//!
//! Written clean-room; no JDK or prior-port source consulted.

use std::collections::HashMap;
use std::sync::LazyLock;

use super::decoder::Kind;

/// The probe's output: rows `charset/<name>` whose result is the aliases,
/// space-separated.
const NAMES: &str = include_str!("data/names.tsv");

/// One charset: its names and how it decodes.
pub(crate) struct Entry {
    /// The canonical name.
    pub(crate) name: &'static str,
    /// The aliases, sorted.
    pub(crate) aliases: Vec<&'static str>,
    /// The decoder family.
    pub(crate) kind: Kind,
}

impl PartialEq for Entry {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

impl Eq for Entry {}

struct Registry {
    /// In `availableCharsets()` order (canonical names, case ignored).
    entries: Vec<Entry>,
    /// Every canonical name and alias, ASCII-lower-cased, to its entry.
    by_name: HashMap<String, usize>,
}

static REGISTRY: LazyLock<Registry> = LazyLock::new(|| {
    let mut entries = Vec::new();
    for line in NAMES.lines() {
        let mut fields = line.split('\t');
        let (Some(id), Some(_), Some(aliases)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let Some(name) = id.strip_prefix("charset/") else {
            continue;
        };
        assert!(
            !name.contains('\\') && !aliases.contains('\\'),
            "charset names are printable ASCII: {line}"
        );
        let aliases = aliases
            .split(' ')
            .filter(|alias| !alias.is_empty())
            .collect();
        entries.push(Entry {
            name,
            aliases,
            kind: Kind::of(name),
        });
    }
    let mut by_name = HashMap::new();
    for (index, entry) in entries.iter().enumerate() {
        for name in std::iter::once(&entry.name).chain(&entry.aliases) {
            by_name.insert(name.to_ascii_lowercase(), index);
        }
    }
    Registry { entries, by_name }
});

/// The entry `name` names, ignoring ASCII case.
pub(super) fn lookup(name: &str) -> Option<&'static Entry> {
    let registry = &*REGISTRY;
    registry
        .by_name
        .get(&name.to_ascii_lowercase())
        .map(|&index| &registry.entries[index])
}

/// Every entry, in `availableCharsets()` order.
pub(super) fn all() -> &'static [Entry] {
    &REGISTRY.entries
}

/// What `Charset.forName` throws for a name no charset answers to.
#[cfg(test)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum NameError {
    /// `IllegalCharsetNameException`: the name is empty, starts with
    /// something other than an ASCII letter or digit, or has a later
    /// character other than those and `-+:_.`.
    Illegal(String),
    /// `UnsupportedCharsetException`: a legal name no charset has.
    Unsupported(String),
}

#[cfg(test)]
impl NameError {
    /// The exception for `name`, which no charset has.
    pub(crate) fn of(name: &str) -> Self {
        let mut characters = name.chars();
        let legal = characters
            .next()
            .is_some_and(|first| first.is_ascii_alphanumeric())
            && characters.all(|later| later.is_ascii_alphanumeric() || "-+:_.".contains(later));
        if legal {
            Self::Unsupported(name.to_owned())
        } else {
            Self::Illegal(name.to_owned())
        }
    }

    /// The exception's class.
    pub(crate) fn class(&self) -> &'static str {
        match self {
            Self::Illegal(_) => "java.nio.charset.IllegalCharsetNameException",
            Self::Unsupported(_) => "java.nio.charset.UnsupportedCharsetException",
        }
    }

    /// The exception's message: the name.
    pub(crate) fn message(&self) -> &str {
        match self {
            Self::Illegal(name) | Self::Unsupported(name) => name,
        }
    }
}
