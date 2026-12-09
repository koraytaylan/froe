//! `java.text.PatternEntry` (one rule and its parser) and
//! `java.text.MergeCollation` (the rules merged into one ordered list).

use super::super::super::error::JavaException;
use super::super::super::jdk_character::general_category;

/// `Collator.PRIMARY`.
pub(crate) const PRIMARY: i32 = 0;
/// `Collator.SECONDARY`.
pub(crate) const SECONDARY: i32 = 1;
/// `Collator.TERTIARY`.
pub(crate) const TERTIARY: i32 = 2;
/// `Collator.IDENTICAL`.
pub(crate) const IDENTICAL: i32 = 3;
/// `PatternEntry.RESET`.
const RESET: i32 = -2;
/// `PatternEntry.UNSET`.
const UNSET: i32 = -1;

/// A `java.text.ParseException` with `message`.
pub(crate) fn parse_exception(message: impl Into<String>) -> JavaException {
    JavaException::new("java.text.ParseException", message)
}

/// One rule: a strength, the characters it orders and an optional expansion.
#[derive(Clone, Debug)]
pub(crate) struct PatternEntry {
    /// `Collator.PRIMARY` to `IDENTICAL`, or `RESET`.
    pub(crate) strength: i32,
    /// The characters ordered.
    pub(crate) chars: Vec<u16>,
    /// The expansion after `/`, possibly empty.
    pub(crate) extension: Vec<u16>,
}

/// `Character.isSpaceChar(char)`.
fn is_space_char(unit: u16) -> bool {
    matches!(general_category(u32::from(unit)), 12..=14)
}

/// `PatternEntry.isSpecialChar(ch)`.
fn is_special_char(unit: u16) -> bool {
    matches!(unit, 0x20 | 0x22..=0x2f | 0x3a..=0x3f | 0x5b..=0x60 | 0x7b..=0x7e)
}

/// `PatternEntry.appendQuoted(chars, toAddTo)`.
fn append_quoted(chars: &[u16], target: &mut Vec<u16>) {
    let first = chars[0];
    let quoted = is_space_char(first)
        || is_special_char(first)
        || matches!(first, 0x10 | 0x0c | 0x0d | 0x09 | 0x0a | 0x40 | 0x27);
    if quoted {
        target.push(u16::from(b'\''));
    }
    target.extend_from_slice(chars);
    if quoted {
        target.push(u16::from(b'\''));
    }
}

impl PatternEntry {
    /// `toString()`: `addToBuilder(result, true, false, null)`.
    pub(crate) fn to_java_string(&self) -> String {
        let symbol = match self.strength {
            IDENTICAL => '=',
            TERTIARY => ',',
            SECONDARY => ';',
            PRIMARY => '<',
            RESET => '&',
            _ => '?',
        };
        let mut units = vec![symbol as u16];
        append_quoted(&self.chars, &mut units);
        if !self.extension.is_empty() {
            units.push(u16::from(b'/'));
            append_quoted(&self.extension, &mut units);
        }
        String::from_utf16_lossy(&units)
    }
}

/// `PatternEntry.Parser`.
pub(crate) struct Parser<'pattern> {
    /// The rules.
    pattern: &'pattern [u16],
    /// `i`: the next unit to read.
    index: usize,
}

/// The entry being read.
struct Reading {
    /// `newStrength`.
    strength: i32,
    /// `newChars`.
    chars: Vec<u16>,
    /// `newExtension`.
    extension: Vec<u16>,
    /// `inChars`: no `/` read yet.
    in_chars: bool,
}

impl Reading {
    /// The append every literal character makes.
    fn append(&mut self, unit: u16) {
        if self.chars.is_empty() || self.in_chars {
            self.chars.push(unit);
        } else {
            self.extension.push(unit);
        }
    }
}

impl<'pattern> Parser<'pattern> {
    /// `new Parser(pattern)`.
    pub(crate) fn new(pattern: &'pattern [u16]) -> Self {
        Self { pattern, index: 0 }
    }

    /// `pattern.substring(i, min(i + 10, length))`.
    fn context(&self) -> String {
        let end = (self.index + 10).min(self.pattern.len());
        String::from_utf16_lossy(&self.pattern[self.index..end])
    }

    /// `next()`: the next entry, `None` at the end.
    pub(crate) fn next_entry(&mut self) -> Result<Option<PatternEntry>, JavaException> {
        let mut reading = Reading {
            strength: UNSET,
            chars: Vec::new(),
            extension: Vec::new(),
            in_chars: true,
        };
        let mut in_quote = false;
        while self.index < self.pattern.len() {
            let unit = self.pattern[self.index];
            if in_quote {
                if unit == u16::from(b'\'') {
                    in_quote = false;
                } else {
                    reading.append(unit);
                }
            } else if !self.unquoted(unit, &mut reading, &mut in_quote)? {
                break;
            }
            self.index += 1;
        }
        if reading.strength == UNSET {
            return Ok(None);
        }
        if reading.chars.is_empty() {
            return Err(parse_exception(format!(
                "missing chars (=,;<&): {}",
                self.context()
            )));
        }
        Ok(Some(PatternEntry {
            strength: reading.strength,
            chars: reading.chars,
            extension: reading.extension,
        }))
    }

    /// One unquoted character; `false` ends the entry before it.
    fn unquoted(
        &mut self,
        unit: u16,
        reading: &mut Reading,
        in_quote: &mut bool,
    ) -> Result<bool, JavaException> {
        let strength = match unit {
            0x3d => IDENTICAL,
            0x2c => TERTIARY,
            0x3b => SECONDARY,
            0x3c => PRIMARY,
            0x26 => RESET,
            0x09 | 0x0a | 0x0c | 0x0d | 0x20 => return Ok(true),
            0x2f => {
                reading.in_chars = false;
                return Ok(true);
            }
            0x27 => {
                *in_quote = true;
                self.index += 1;
                let Some(&quoted) = self.pattern.get(self.index) else {
                    return Err(JavaException::string_index_out_of_bounds(format!(
                        "Index {} out of bounds for length {}",
                        self.index,
                        self.pattern.len()
                    )));
                };
                reading.append(quoted);
                return Ok(true);
            }
            _ => {
                if reading.strength == UNSET {
                    return Err(parse_exception(format!(
                        "missing char (=,;<&) : {}",
                        self.context()
                    )));
                }
                if is_special_char(unit) {
                    return Err(parse_exception(format!(
                        "Unquoted punctuation character : {unit:x}"
                    )));
                }
                if reading.in_chars {
                    reading.chars.push(unit);
                } else {
                    reading.extension.push(unit);
                }
                return Ok(true);
            }
        };
        if reading.strength != UNSET {
            return Ok(false);
        }
        reading.strength = strength;
        Ok(true)
    }
}

/// `MergeCollation`: the entries in order, with resets resolved.
pub(crate) struct MergeCollation {
    /// The merged entries, in order.
    pub(crate) patterns: Vec<PatternEntry>,
    /// `saveEntry`: the last entry appended at the end.
    save_entry: Option<PatternEntry>,
    /// `lastEntry`: the entry the next one follows.
    last_entry: Option<PatternEntry>,
    /// One bit per BMP unit: whether a single-character entry was added.
    status: Vec<u8>,
}

impl MergeCollation {
    /// `new MergeCollation(pattern)`.
    pub(crate) fn new(pattern: &[u16]) -> Result<Self, JavaException> {
        let mut merged = Self {
            patterns: Vec::new(),
            save_entry: None,
            last_entry: None,
            status: vec![0; 8192],
        };
        let mut parser = Parser::new(pattern);
        while let Some(entry) = parser.next_entry()? {
            merged.fix_entry(entry)?;
        }
        Ok(merged)
    }

    /// Whether the single unit's bit is set.
    fn is_marked(&self, unit: u16) -> bool {
        self.status[usize::from(unit >> 3)] & (1 << (unit & 7)) != 0
    }

    /// `patterns.lastIndexOf(entry)`: `PatternEntry.equals` compares the
    /// characters only.
    fn last_index_of(&self, chars: &[u16]) -> Option<usize> {
        self.patterns.iter().rposition(|entry| entry.chars == chars)
    }

    /// `fixEntry(newEntry)`.
    fn fix_entry(&mut self, mut entry: PatternEntry) -> Result<(), JavaException> {
        if let Some(last) = &self.last_entry
            && entry.chars == last.chars
            && entry.extension == last.extension
        {
            if entry.strength != IDENTICAL && entry.strength != RESET {
                return Err(parse_exception(format!(
                    "The entries {} and {} are adjacent in the rules, but have conflicting strengths: A character can't be unequal to itself.",
                    last.to_java_string(),
                    entry.to_java_string()
                )));
            }
            return Ok(());
        }
        let mut change_last_entry = true;
        if entry.strength != RESET {
            let old_index = if entry.chars.len() == 1 {
                let unit = entry.chars[0];
                if self.is_marked(unit) {
                    self.last_index_of(&entry.chars)
                } else {
                    self.status[usize::from(unit >> 3)] |= 1 << (unit & 7);
                    None
                }
            } else {
                self.last_index_of(&entry.chars)
            };
            if let Some(old_index) = old_index {
                self.patterns.remove(old_index);
            }
            let mut excess = Vec::new();
            let last_index = self.find_last_entry(&mut excess)?;
            if !excess.is_empty() {
                excess.extend_from_slice(&entry.extension);
                entry.extension = excess;
                if last_index != self.patterns.len() {
                    self.last_entry.clone_from(&self.save_entry);
                    change_last_entry = false;
                }
            }
            if last_index == self.patterns.len() {
                self.patterns.push(entry.clone());
                self.save_entry = Some(entry.clone());
            } else {
                self.patterns.insert(last_index, entry.clone());
            }
        }
        if change_last_entry {
            self.last_entry = Some(entry);
        }
        Ok(())
    }

    /// `findLastEntry(lastEntry, excessChars)`: where the next entry goes.
    fn find_last_entry(&self, excess: &mut Vec<u16>) -> Result<usize, JavaException> {
        let Some(entry) = &self.last_entry else {
            return Ok(0);
        };
        if entry.strength != RESET {
            let old_index = if entry.chars.len() == 1 && !self.is_marked(entry.chars[0]) {
                None
            } else {
                self.last_index_of(&entry.chars)
            };
            return old_index.map(|index| index + 1).ok_or_else(|| {
                parse_exception(format!(
                    "couldn't find last entry: {}",
                    entry.to_java_string()
                ))
            });
        }
        for index in (0..self.patterns.len()).rev() {
            let chars = &self.patterns[index].chars;
            if entry.chars.starts_with(chars) {
                excess.extend_from_slice(&entry.chars[chars.len()..]);
                return Ok(index + 1);
            }
        }
        Err(parse_exception(format!(
            "couldn't find: {}",
            entry.to_java_string()
        )))
    }
}
