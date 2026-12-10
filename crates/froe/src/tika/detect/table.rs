//! `magic.txt`, which `GenDetectTables.java` (tests/fixtures/tika/generator)
//! writes from the image's tika-core 1.28.5: the default `MimeTypes` after
//! `init` — its sorted `magics`, its sorted `xmls` and its registry — read
//! once into [`Table`].

use std::collections::HashMap;
use std::sync::OnceLock;

use super::regex::Regex;

/// The generated table.
const SOURCE: &str = include_str!("magic.txt");

/// One `MagicMatch`, as the `MagicDetector` it builds holds it.
#[derive(Debug)]
pub(super) struct Match {
    /// `offsetRangeBegin`.
    pub(super) begin: usize,
    /// `offsetRangeEnd`.
    pub(super) end: usize,
    /// `pattern`, already masked.
    pub(super) pattern: Vec<u8>,
    /// `mask`; `None` when every byte is `0xff`.
    pub(super) mask: Option<Vec<u8>>,
    /// `isStringIgnoreCase`.
    pub(super) ignore_case: bool,
    /// What `pattern` is.
    pub(super) kind: Kind,
}

/// How a match compares: bytes, or (`isRegex`) a regular expression.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    /// The masked bytes of `pattern`.
    Bytes,
    /// A regular expression froe matches.
    Regex(Regex),
}

/// A `Clause` of a magic.
#[derive(Debug)]
pub(super) enum Clause {
    /// `MagicMatch`.
    Match(Match),
    /// `AndClause`.
    And(Vec<Clause>),
    /// `OrClause`.
    Or(Vec<Clause>),
    /// `MinShouldMatchClause`: the minimum, then the clauses.
    MinShouldMatch(usize, Vec<Clause>),
}

/// A `Magic`: the type it detects and its clause.
#[derive(Debug)]
pub(super) struct Magic {
    /// The `MimeType`'s name.
    pub(super) media_type: String,
    /// The clause.
    pub(super) clause: Clause,
}

/// One root-XML entry of a type in `xmls`.
#[derive(Debug)]
pub(super) struct RootXml {
    /// The type.
    pub(super) media_type: String,
    /// `namespaceURI`, empty for none.
    pub(super) namespace: String,
    /// `localName`, empty for none.
    pub(super) local_name: String,
}

/// The whole table.
#[derive(Debug, Default)]
pub(super) struct Table {
    /// `magics`, in their sorted order.
    pub(super) magics: Vec<Magic>,
    /// The root-XML entries of `xmls`, in its sorted order.
    pub(super) roots: Vec<RootXml>,
    /// `MediaTypeRegistry.getSupertype` of every registered type, which
    /// the tests hold against `tika::mime`'s.
    #[cfg(test)]
    pub(super) supertypes: HashMap<String, String>,
    /// `MimeType.getExtension` of every type that has one.
    pub(super) extensions: HashMap<String, String>,
}

/// The table, read on first use.
pub(super) fn table() -> &'static Table {
    static TABLE: OnceLock<Table> = OnceLock::new();
    TABLE.get_or_init(|| read(SOURCE))
}

/// Reads the table's lines; a line froe cannot read is skipped, which the
/// unit tests rule out for the checked-in table.
fn read(source: &str) -> Table {
    let mut table = Table::default();
    for line in source.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        match fields.as_slice() {
            ["m", _priority, media_type, clause] => {
                let tokens: Vec<&str> = clause.split(' ').collect();
                if let Some((clause, _)) = read_clause(&tokens, 0) {
                    table.magics.push(Magic {
                        media_type: (*media_type).to_owned(),
                        clause,
                    });
                }
            }
            ["x", media_type, namespace, local_name] => table.roots.push(RootXml {
                media_type: (*media_type).to_owned(),
                namespace: undash(namespace),
                local_name: undash(local_name),
            }),
            #[cfg(test)]
            ["s", media_type, supertype] if *supertype != "-" => {
                table
                    .supertypes
                    .insert((*media_type).to_owned(), (*supertype).to_owned());
            }
            ["e", media_type, extension] => {
                table
                    .extensions
                    .insert((*media_type).to_owned(), (*extension).to_owned());
            }
            _ => {}
        }
    }
    table
}

/// `-` stands for an empty string.
fn undash(value: &str) -> String {
    if value == "-" {
        String::new()
    } else {
        value.to_owned()
    }
}

/// The clause starting at `tokens[index]`, and the index after it.
fn read_clause(tokens: &[&str], index: usize) -> Option<(Clause, usize)> {
    match *tokens.get(index)? {
        "and" | "or" => {
            let count: usize = tokens.get(index + 1)?.parse().ok()?;
            let (clauses, next) = read_clauses(tokens, index + 2, count)?;
            let clause = if tokens[index] == "and" {
                Clause::And(clauses)
            } else {
                Clause::Or(clauses)
            };
            Some((clause, next))
        }
        "min" => {
            let minimum: usize = tokens.get(index + 1)?.parse().ok()?;
            let count: usize = tokens.get(index + 2)?.parse().ok()?;
            let (clauses, next) = read_clauses(tokens, index + 3, count)?;
            Some((Clause::MinShouldMatch(minimum, clauses), next))
        }
        "m" => {
            let [begin, end, flags, pattern, mask] = tokens.get(index + 1..index + 6)? else {
                return None;
            };
            let pattern = if *pattern == "~" {
                Vec::new()
            } else {
                hex(pattern)?
            };
            let mask = if *mask == "-" { None } else { Some(hex(mask)?) };
            // The bundled table holds no regular expression froe does not
            // match and none ignoring case (the tests count every line),
            // so a match that does fails to read.
            let kind = if flags.contains('r') {
                if flags.contains('i') {
                    return None;
                }
                Kind::Regex(Regex::recognise(&String::from_utf8_lossy(&pattern))?)
            } else {
                Kind::Bytes
            };
            let found = Match {
                begin: begin.parse().ok()?,
                end: end.parse().ok()?,
                pattern,
                mask,
                ignore_case: flags.contains('i'),
                kind,
            };
            Some((Clause::Match(found), index + 6))
        }
        _ => None,
    }
}

/// `count` clauses from `tokens[index]`.
fn read_clauses(tokens: &[&str], index: usize, count: usize) -> Option<(Vec<Clause>, usize)> {
    let mut clauses = Vec::with_capacity(count);
    let mut next = index;
    for _ in 0..count {
        let (clause, after) = read_clause(tokens, next)?;
        clauses.push(clause);
        next = after;
    }
    Some((clauses, next))
}

/// Hex digits as bytes.
fn hex(digits: &str) -> Option<Vec<u8>> {
    if !digits.len().is_multiple_of(2) {
        return None;
    }
    (0..digits.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(digits.get(index..index + 2)?, 16).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every line of the checked-in table is read.
    #[test]
    fn the_whole_table_is_read() {
        let lines = |kind: &str| {
            SOURCE
                .lines()
                .filter(|line| line.starts_with(&format!("{kind}\t")))
                .count()
        };
        let table = table();
        assert_eq!(table.magics.len(), lines("m"));
        assert_eq!(table.roots.len(), lines("x"));
        assert_eq!(table.supertypes.len() + 1, lines("s"));
        assert_eq!(table.extensions.len(), lines("e"));
    }

    /// froe recognises every regular expression in the table.
    #[test]
    fn every_regex_is_recognised() {
        fn check(clause: &Clause) {
            match clause {
                Clause::Match(found) => {
                    assert!(
                        !(matches!(found.kind, Kind::Regex(_)) && found.ignore_case),
                        "{found:?}"
                    );
                }
                Clause::And(clauses) | Clause::Or(clauses) | Clause::MinShouldMatch(_, clauses) => {
                    clauses.iter().for_each(check);
                }
            }
        }
        for magic in &table().magics {
            check(&magic.clause);
        }
    }
}
