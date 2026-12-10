//! A factory's arguments: the `Map<String,String>` Oak builds from the
//! factory's node and `AbstractAnalysisFactory`'s accessors over it.
//!
//! Every accessor *removes* what it reads, and a factory that finds
//! anything left over throws `Unknown parameters: {…}` — with the map's
//! `toString()`, whose order is `java.util.HashMap`'s bucket order. Oak
//! fills a fresh `HashMap` property by property and then puts
//! `luceneMatchVersion`, so the order is reproduced from the insertion
//! order and `String.hashCode`, as the map itself would lay it out.

use std::collections::HashSet;

use super::error::JavaException;
use super::java;

/// The arguments one factory is constructed with.
#[derive(Clone, Debug, Default)]
pub(crate) struct Arguments {
    /// Every key ever put, in insertion order, with its current value.
    entries: Vec<(String, Option<String>)>,
}

impl Arguments {
    /// `put(key, value)`: a new key goes last, an existing one keeps its
    /// place.
    pub(crate) fn put(&mut self, key: &str, value: &str) {
        if let Some(entry) = self.entries.iter_mut().find(|(name, _)| name == key) {
            entry.1 = Some(value.to_owned());
        } else {
            self.entries.push((key.to_owned(), Some(value.to_owned())));
        }
    }

    /// `remove(key)`.
    pub(crate) fn remove(&mut self, key: &str) -> Option<String> {
        self.entries
            .iter_mut()
            .find(|(name, _)| name == key)
            .and_then(|entry| entry.1.take())
    }

    /// Whether nothing is left.
    pub(crate) fn is_empty(&self) -> bool {
        self.entries.iter().all(|(_, value)| value.is_none())
    }

    /// `if (!args.isEmpty()) throw new IllegalArgumentException("Unknown
    /// parameters: " + args)`.
    pub(crate) fn ensure_consumed(&self) -> Result<(), JavaException> {
        if self.is_empty() {
            Ok(())
        } else {
            Err(JavaException::illegal_argument(format!(
                "Unknown parameters: {}",
                self.to_java_string()
            )))
        }
    }

    /// `AbstractMap.toString()` in `HashMap` iteration order.
    pub(crate) fn to_java_string(&self) -> String {
        let capacity = hash_map_capacity(self.entries.len());
        let mut ordered: Vec<(usize, usize, &str, &str)> = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(insertion, (key, value))| {
                value.as_deref().map(|value| {
                    let bucket = spread(java_string_hash(key)) as usize & (capacity - 1);
                    (bucket, insertion, key.as_str(), value)
                })
            })
            .collect();
        ordered.sort_unstable();
        let parts: Vec<String> = ordered
            .iter()
            .map(|(_, _, key, value)| format!("{key}={value}"))
            .collect();
        format!("{{{}}}", parts.join(", "))
    }

    /// Every entry left, removed, in `HashMap` iteration order: what
    /// iterating `args.keySet()` and removing each key yields.
    pub(crate) fn take_all(&mut self) -> Vec<(String, String)> {
        let capacity = hash_map_capacity(self.entries.len());
        let mut ordered: Vec<(usize, usize, String, String)> = self
            .entries
            .iter_mut()
            .enumerate()
            .filter_map(|(insertion, (key, value))| {
                value.take().map(|value| {
                    let bucket = spread(java_string_hash(key)) as usize & (capacity - 1);
                    (bucket, insertion, key.clone(), value)
                })
            })
            .collect();
        ordered.sort_unstable();
        ordered
            .into_iter()
            .map(|(_, _, key, value)| (key, value))
            .collect()
    }

    /// `get(args, name)`.
    pub(crate) fn get(&mut self, name: &str) -> Option<String> {
        self.remove(name)
    }

    /// `get(args, name, defaultVal)`.
    pub(crate) fn get_or(&mut self, name: &str, default: &str) -> String {
        self.remove(name).unwrap_or_else(|| default.to_owned())
    }

    /// `require(args, name)`.
    pub(crate) fn require(&mut self, name: &str) -> Result<String, JavaException> {
        self.remove(name).ok_or_else(|| {
            JavaException::illegal_argument(format!(
                "Configuration Error: missing parameter '{name}'"
            ))
        })
    }

    /// `get(args, name, allowedValues, defaultVal, caseSensitive)`.
    pub(crate) fn get_one_of(
        &mut self,
        name: &str,
        allowed: &[&str],
        default: Option<&str>,
        case_sensitive: bool,
    ) -> Result<Option<String>, JavaException> {
        let Some(value) = self.remove(name) else {
            return Ok(default.map(str::to_owned));
        };
        let matches = |candidate: &&str| {
            if case_sensitive {
                value == *candidate
            } else {
                equals_ignore_case(&value, candidate)
            }
        };
        if allowed.iter().any(matches) {
            Ok(Some(value))
        } else {
            Err(JavaException::illegal_argument(format!(
                "Configuration Error: '{name}' value must be one of [{}]",
                allowed.join(", ")
            )))
        }
    }

    /// `getInt(args, name, defaultVal)`.
    pub(crate) fn get_int(&mut self, name: &str, default: i32) -> Result<i32, JavaException> {
        self.remove(name)
            .map_or(Ok(default), |value| java::parse_int(&value))
    }

    /// `requireInt(args, name)`.
    pub(crate) fn require_int(&mut self, name: &str) -> Result<i32, JavaException> {
        java::parse_int(&self.require(name)?)
    }

    /// `getBoolean(args, name, defaultVal)`.
    pub(crate) fn get_boolean(&mut self, name: &str, default: bool) -> bool {
        self.remove(name)
            .map_or(default, |value| java::parse_boolean(&value))
    }

    /// `getChar(args, name, defaultValue)`.
    pub(crate) fn get_char(&mut self, name: &str, default: u16) -> Result<u16, JavaException> {
        let Some(value) = self.remove(name) else {
            return Ok(default);
        };
        let units: Vec<u16> = value.encode_utf16().collect();
        if units.len() == 1 {
            Ok(units[0])
        } else {
            Err(JavaException::illegal_argument(format!(
                "{name} should be a char. \"{value}\" is invalid"
            )))
        }
    }

    /// `getSet(args, name)`: the runs of `[^,\s]+`, or `None` when the
    /// argument is absent **or** has no such run.
    pub(crate) fn get_set(&mut self, name: &str) -> Option<HashSet<String>> {
        let value = self.remove(name)?;
        let items: HashSet<String> = value
            .split(|character: char| character == ',' || is_regex_space(character))
            .filter(|item| !item.is_empty())
            .map(str::to_owned)
            .collect();
        if items.is_empty() { None } else { Some(items) }
    }
}

/// `\s` of `java.util.regex` without `UNICODE_CHARACTER_CLASS`.
pub(crate) const fn is_regex_space(character: char) -> bool {
    matches!(character, ' ' | '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r')
}

/// `String.equalsIgnoreCase`: per UTF-16 unit, equal, or equal upper-cased,
/// or equal lower-cased.
pub(crate) fn equals_ignore_case(left: &str, right: &str) -> bool {
    use super::jdk_character::{to_lower_case, to_upper_case};
    let left: Vec<u16> = left.encode_utf16().collect();
    let right: Vec<u16> = right.encode_utf16().collect();
    left.len() == right.len()
        && left.iter().zip(&right).all(|(&first, &second)| {
            let (first, second) = (u32::from(first), u32::from(second));
            if first == second {
                return true;
            }
            let (upper_first, upper_second) = (to_upper_case(first), to_upper_case(second));
            upper_first == upper_second || to_lower_case(upper_first) == to_lower_case(upper_second)
        })
}

/// `String.hashCode()`.
pub(crate) fn java_string_hash(text: &str) -> i32 {
    text.encode_utf16().fold(0i32, |hash, unit| {
        hash.wrapping_mul(31).wrapping_add(i32::from(unit))
    })
}

/// A key's hash with the high half folded into the low, which decides
/// its `HashMap` bucket.
fn spread(hash: i32) -> u32 {
    let hash = hash as u32;
    hash ^ (hash >> 16)
}

/// The table size a `HashMap` grown from empty reaches after `count`
/// distinct puts: 16, doubled whenever the size passes three quarters.
fn hash_map_capacity(count: usize) -> usize {
    let mut capacity = 16;
    while count > capacity / 4 * 3 {
        capacity *= 2;
    }
    capacity
}
