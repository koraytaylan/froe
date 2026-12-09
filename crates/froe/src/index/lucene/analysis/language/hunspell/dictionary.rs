//! `HunspellDictionary` of Lucene 4.7.2: the affix file and the word
//! lists, read exactly as Java reads them.
//!
//! The order of reading is Java's, and so is every refusal:
//!
//! 1. The affix file's **raw bytes** are scanned for the first line that
//!    is neither empty, nor a `#` comment, nor blank; it must start with
//!    `SET ` (a shorter line is Java's `StringIndexOutOfBoundsException`)
//!    and names the charset of everything after it — the rest of the affix
//!    file and every dictionary.
//! 2. The rest of the affix file: `AF` lines (the first gives the alias
//!    count, each later one an alias), `PFX`/`SFX` headers followed by
//!    their rule lines, and `FLAG` lines switching how later flags parse.
//!    Anything else is ignored. A line *starting* with one of the keys
//!    counts, so `AFFIX` is an alias line.
//! 3. Each dictionary: a first line that must be an integer, then one
//!    word per line, `word/flags` with anything after a tab ignored; a
//!    later duplicate replaces an earlier one.
//!
//! Affix conditions become `Pattern.compile("<condition>.*")` for
//! prefixes and `".*<condition>"` for suffixes, compiled by froe's port of
//! `java.util.regex`.

use std::collections::HashMap;

use super::charset::{self, CharsetError};
use super::text::{
    equals, fold, read_lines, split_commas, split_whitespace, starts_with, to_lower_case_root, trim,
};
use crate::index::lucene::analysis::language::args::parse_int;
use crate::index::lucene::analysis::language::{BuildError, MatchVersion};
use crate::regex::Pattern;

/// One affix rule.
#[derive(Debug)]
pub(super) struct Affix {
    /// The flag a word must carry for the rule to apply.
    pub(super) flag: u16,
    /// What the rule strips from the stem (`0` in the file is empty).
    pub(super) strip: Vec<u16>,
    /// What it appends (a literal `0` stays `0`).
    pub(super) append: Vec<u16>,
    /// The continuation flags, sorted; `None` when the rule has none,
    /// which lets every affix continue it.
    pub(super) continuation: Option<Vec<u16>>,
    /// The compiled condition.
    pub(super) condition: Pattern,
    /// Whether the rule combines with further affixes.
    pub(super) cross_product: bool,
}

/// A parsed dictionary.
#[derive(Debug)]
pub(super) struct Dictionary {
    /// Folded word → its sorted flags (empty for a word without any).
    words: HashMap<Vec<u16>, Vec<u16>>,
    /// Folded append → its prefixes, in file order.
    prefixes: HashMap<Vec<u16>, Vec<Affix>>,
    /// Folded append → its suffixes, in file order.
    suffixes: HashMap<Vec<u16>, Vec<Affix>>,
    pub(super) ignore_case: bool,
    pub(super) version: MatchVersion,
}

/// How flags are written: `FLAG` switches it for the lines after it.
#[derive(Clone, Copy, Debug)]
enum FlagFormat {
    /// One UTF-16 unit a flag (the default, and `FLAG UTF-8`).
    Single,
    /// `FLAG long`: two characters a flag, their codes added.
    Long,
    /// `FLAG num`: comma-separated decimal numbers.
    Numeric,
}

fn refuse(message: impl Into<String>) -> BuildError {
    BuildError::Configuration {
        message: message.into(),
    }
}

/// `Integer.parseInt` over units.
fn integer(text: &[u16]) -> Result<i32, BuildError> {
    parse_int(&String::from_utf16_lossy(text))
}

impl FlagFormat {
    /// `parseFlags`.
    fn parse_flags(self, raw: &[u16]) -> Result<Vec<u16>, BuildError> {
        match self {
            Self::Single => Ok(raw.to_vec()),
            Self::Long => {
                if raw.len() % 2 == 1 {
                    return Err(refuse("String index out of range: odd long flag"));
                }
                Ok(raw
                    .chunks(2)
                    .map(|pair| pair[0].wrapping_add(pair[1]))
                    .collect())
            }
            Self::Numeric => split_commas(trim(raw))
                .into_iter()
                .map(|part| {
                    let digits: Vec<u16> = part
                        .iter()
                        .copied()
                        .filter(|unit| (u16::from(b'0')..=u16::from(b'9')).contains(unit))
                        .collect();
                    // `(char) Integer.parseInt(…)`: the low sixteen bits.
                    integer(&digits).map(|value| value as u16)
                })
                .collect(),
        }
    }

    /// `parseFlag`: the first flag, refused when there is none.
    fn parse_flag(self, raw: &[u16]) -> Result<u16, BuildError> {
        self.parse_flags(raw)?
            .first()
            .copied()
            .ok_or_else(|| refuse("Index 0 out of bounds for length 0"))
    }
}

/// What reading the affix file accumulates.
struct AffixReader {
    format: FlagFormat,
    aliases: Option<Vec<Option<Vec<u16>>>>,
    alias_count: usize,
    strict: bool,
}

impl Dictionary {
    /// `new HunspellDictionary(affix, dictionaries, version, ignoreCase,
    /// strictAffixParsing)`.
    pub(super) fn read(
        affix: &[u8],
        dictionaries: &[Vec<u8>],
        version: MatchVersion,
        ignore_case: bool,
        strict: bool,
    ) -> Result<Self, BuildError> {
        let (encoding, rest) = encoding_line(affix)?;
        let charset = charset::for_name(&encoding).map_err(|error| match error {
            CharsetError::Unknown => refuse(format!("Unsupported charset: {encoding}")),
        })?;
        let decode = |bytes: &[u8]| {
            charset
                .decode(bytes)
                .ok_or_else(|| refuse("Input length = 1 (the charset decoder reported)"))
        };
        let mut dictionary = Self {
            words: HashMap::new(),
            prefixes: HashMap::new(),
            suffixes: HashMap::new(),
            ignore_case,
            version,
        };
        let mut reader = AffixReader {
            format: FlagFormat::Single,
            aliases: None,
            alias_count: 0,
            strict,
        };
        dictionary.read_affixes(&decode(rest)?, &mut reader)?;
        for bytes in dictionaries {
            dictionary.read_words(&decode(bytes)?, &reader)?;
        }
        Ok(dictionary)
    }

    /// The flags of a word, if the dictionary holds it.
    pub(super) fn lookup_word(&self, word: &[u16]) -> Option<&[u16]> {
        self.words.get(&*self.key(word)).map(Vec::as_slice)
    }

    /// The prefixes appending exactly these units.
    pub(super) fn lookup_prefix(&self, append: &[u16]) -> Option<&[Affix]> {
        self.prefixes.get(&*self.key(append)).map(Vec::as_slice)
    }

    /// The suffixes appending exactly these units.
    pub(super) fn lookup_suffix(&self, append: &[u16]) -> Option<&[Affix]> {
        self.suffixes.get(&*self.key(append)).map(Vec::as_slice)
    }

    fn key<'a>(&self, text: &'a [u16]) -> std::borrow::Cow<'a, [u16]> {
        if self.ignore_case {
            std::borrow::Cow::Owned(fold(text, self.version))
        } else {
            std::borrow::Cow::Borrowed(text)
        }
    }

    fn read_affixes(&mut self, text: &[u16], reader: &mut AffixReader) -> Result<(), BuildError> {
        let mut lines = read_lines(text).into_iter();
        while let Some(line) = lines.next() {
            if starts_with(line, "AF") {
                reader.parse_alias(line)?;
            } else if starts_with(line, "PFX") {
                let affixes = reader.parse_affixes(line, &mut lines, true)?;
                self.add_affixes(affixes, true);
            } else if starts_with(line, "SFX") {
                let affixes = reader.parse_affixes(line, &mut lines, false)?;
                self.add_affixes(affixes, false);
            } else if starts_with(line, "FLAG") {
                reader.format = flag_format(line)?;
            }
        }
        Ok(())
    }

    fn add_affixes(&mut self, affixes: Vec<Affix>, prefix: bool) {
        for affix in affixes {
            let key = self.key(&affix.append).into_owned();
            let map = if prefix {
                &mut self.prefixes
            } else {
                &mut self.suffixes
            };
            map.entry(key).or_default().push(affix);
        }
    }

    fn read_words(&mut self, text: &[u16], reader: &AffixReader) -> Result<(), BuildError> {
        let mut lines = read_lines(text).into_iter();
        let count = lines
            .next()
            .ok_or_else(|| refuse("Cannot parse null string: null"))?;
        integer(count)?;
        for line in lines {
            let (entry, flags) = match line.iter().rposition(|&unit| unit == u16::from(b'/')) {
                None => (line, Vec::new()),
                Some(separator) => {
                    let end = line[separator..]
                        .iter()
                        .position(|&unit| unit == u16::from(b'\t'))
                        .map_or(line.len(), |tab| separator + tab);
                    let mut flags = reader.flags_of(&line[separator + 1..end])?;
                    flags.sort_unstable();
                    (&line[..separator], flags)
                }
            };
            let entry = if self.ignore_case {
                to_lower_case_root(entry)
            } else {
                entry.to_vec()
            };
            let key = self.key(&entry).into_owned();
            self.words.insert(key, flags);
        }
        Ok(())
    }
}

/// `getFlagParsingStrategy`: the text from the sixth unit on.
fn flag_format(line: &[u16]) -> Result<FlagFormat, BuildError> {
    let kind = line
        .get(5..)
        .ok_or_else(|| refuse("begin 5, end 4, length 4"))?;
    if equals(kind, "num") {
        Ok(FlagFormat::Numeric)
    } else if equals(kind, "UTF-8") {
        Ok(FlagFormat::Single)
    } else if equals(kind, "long") {
        Ok(FlagFormat::Long)
    } else {
        Err(refuse(format!(
            "Unknown flag type: {}",
            String::from_utf16_lossy(kind)
        )))
    }
}

/// `getDictionaryEncoding`: the charset name, and the bytes after its line.
fn encoding_line(affix: &[u8]) -> Result<(String, &[u8]), BuildError> {
    let mut at = 0;
    loop {
        let start = at;
        while at < affix.len() && affix[at] != b'\n' {
            at += 1;
        }
        let end_of_file = at >= affix.len();
        let line: Vec<u16> = affix[start..at]
            .iter()
            .filter(|&&byte| byte != b'\r')
            .map(|&byte| u16::from(byte))
            .collect();
        if !end_of_file {
            at += 1;
        }
        if line.is_empty() || line[0] == u16::from(b'#') || trim(&line).is_empty() {
            if end_of_file {
                return Err(refuse(
                    "Unable to load hunspell data! (Unexpected end of affix file.)",
                ));
            }
            continue;
        }
        if line.len() < 4 {
            return Err(refuse(format!("begin 0, end 4, length {}", line.len())));
        }
        if equals(&line[..4], "SET ") {
            return Ok((String::from_utf16_lossy(trim(&line[4..])), &affix[at..]));
        }
        return Err(refuse(format!(
            "Unable to load hunspell data! (The first non-comment line in the affix file must be a 'SET charset', was: '{}')",
            String::from_utf16_lossy(&line)
        )));
    }
}

impl AffixReader {
    /// `parseAlias`.
    fn parse_alias(&mut self, line: &[u16]) -> Result<(), BuildError> {
        let arguments = split_whitespace(line);
        let value = arguments
            .get(1)
            .ok_or_else(|| refuse("Index 1 out of bounds"))?;
        match &mut self.aliases {
            None => {
                let count = usize::try_from(integer(value)?)
                    .map_err(|_| refuse("NegativeArraySizeException"))?;
                self.aliases = Some(vec![None; count]);
            }
            Some(aliases) => {
                let slot = aliases
                    .get_mut(self.alias_count)
                    .ok_or_else(|| refuse("Index out of bounds: more AF lines than declared"))?;
                *slot = Some(value.to_vec());
                self.alias_count += 1;
            }
        }
        Ok(())
    }

    /// The flags a `/` part names: through the aliases once any alias
    /// line has been read.
    fn flags_of(&self, part: &[u16]) -> Result<Vec<u16>, BuildError> {
        if self.alias_count == 0 {
            return self.format.parse_flags(part);
        }
        let id = integer(part)?;
        let alias = usize::try_from(i64::from(id) - 1)
            .ok()
            .and_then(|index| self.aliases.as_ref()?.get(index))
            .ok_or_else(|| refuse(format!("Bad flag alias number:{id}")))?
            .as_ref()
            .ok_or_else(|| refuse("NullPointerException: an alias declared but never given"))?;
        self.format.parse_flags(alias)
    }

    /// `parseAffix`: the header, then its rule lines.
    fn parse_affixes<'a>(
        &self,
        header: &[u16],
        lines: &mut impl Iterator<Item = &'a [u16]>,
        prefix: bool,
    ) -> Result<Vec<Affix>, BuildError> {
        let arguments = split_whitespace(header);
        let cross_product = equals(
            arguments
                .get(2)
                .ok_or_else(|| refuse("Index 2 out of bounds"))?,
            "Y",
        );
        let count = integer(
            arguments
                .get(3)
                .ok_or_else(|| refuse("Index 3 out of bounds"))?,
        )?;
        let mut affixes = Vec::new();
        for _ in 0..count.max(0) {
            let line = lines
                .next()
                .ok_or_else(|| refuse("NullPointerException: the affix file ends inside a rule"))?;
            let rule = split_whitespace(line);
            if rule.len() < 5 {
                if self.strict {
                    return Err(refuse(
                        "Unable to load hunspell data! (The affix file contains a rule with less than five elements)",
                    ));
                }
                continue;
            }
            affixes.push(self.parse_rule(&rule, prefix, cross_product)?);
        }
        Ok(affixes)
    }

    fn parse_rule(
        &self,
        rule: &[&[u16]],
        prefix: bool,
        cross_product: bool,
    ) -> Result<Affix, BuildError> {
        let flag = self.format.parse_flag(rule[1])?;
        let strip = if equals(rule[2], "0") {
            Vec::new()
        } else {
            rule[2].to_vec()
        };
        let argument = rule[3];
        let (append, continuation) =
            match argument.iter().rposition(|&unit| unit == u16::from(b'/')) {
                None => (argument.to_vec(), None),
                Some(separator) => {
                    let mut flags = self.flags_of(&argument[separator + 1..])?;
                    flags.sort_unstable();
                    (argument[..separator].to_vec(), Some(flags))
                }
            };
        let condition = String::from_utf16_lossy(rule[4]);
        let source = if prefix {
            format!("{condition}.*")
        } else {
            format!(".*{condition}")
        };
        let condition = Pattern::compile(&source)
            .map_err(|error| refuse(format!("affix condition {source:?}: {error}")))?;
        Ok(Affix {
            flag,
            strip,
            append,
            continuation,
            condition,
            cross_product,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Dictionary, MatchVersion};

    fn read(affix: &str, dictionary: &str) -> Result<Dictionary, String> {
        Dictionary::read(
            affix.as_bytes(),
            &[dictionary.as_bytes().to_vec()],
            MatchVersion::Lucene47,
            false,
            true,
        )
        .map_err(|error| error.to_string())
    }

    #[test]
    fn the_set_line_must_come_first() {
        assert!(read("# c\n\nSET UTF-8\n", "0\n").is_ok());
        assert!(read("TRY abc\nSET UTF-8\n", "0\n").is_err());
        assert!(read("SET\n", "0\n").is_err());
        assert!(read("\n#\n", "0\n").is_err());
    }

    #[test]
    fn strict_parsing_refuses_short_rules() {
        let affix = "SET UTF-8\nSFX A Y 1\nSFX A 0 s\n";
        assert!(read(affix, "0\n").is_err());
        let lenient = Dictionary::read(
            affix.as_bytes(),
            &[b"0\n".to_vec()],
            MatchVersion::Lucene47,
            false,
            false,
        );
        assert!(lenient.is_ok());
    }

    #[test]
    fn the_dictionary_count_line_must_be_an_integer() {
        assert!(read("SET UTF-8\n", "x\n").is_err());
        assert!(read("SET UTF-8\n", "").is_err());
    }
}
