//! A factory's arguments, consumed as `AbstractAnalysisFactory` consumes
//! them.
//!
//! Every getter *removes* the argument it reads, and a factory's
//! constructor ends by refusing whatever is left with `Unknown parameters:
//! {…}` — [`FactoryArguments::finish`]. The constructor of the base class
//! has already taken `luceneMatchVersion` (parsed leniently) and `class`.
//!
//! Java's message prints the leftover `HashMap` in its own iteration
//! order; this one prints them sorted by name. The refusal is the same,
//! its text may order the entries differently.

use std::collections::BTreeMap;

use super::{BuildError, MatchVersion};

/// The arguments a factory has not consumed yet.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FactoryArguments {
    remaining: BTreeMap<String, String>,
    match_version: Option<MatchVersion>,
}

impl FactoryArguments {
    /// The arguments as Oak hands them over, with `luceneMatchVersion` and
    /// `class` consumed as the base constructor consumes them.
    pub fn new(mut arguments: BTreeMap<String, String>) -> Result<Self, BuildError> {
        let match_version = match arguments.remove("luceneMatchVersion") {
            None => None,
            Some(text) => Some(MatchVersion::parse_leniently(&text).ok_or_else(|| {
                BuildError::Configuration {
                    message: format!(
                        "No enum constant org.apache.lucene.util.Version.{}",
                        text.to_ascii_uppercase()
                    ),
                }
            })?),
        };
        arguments.remove("class");
        Ok(Self {
            remaining: arguments,
            match_version,
        })
    }

    /// Arguments from `(name, value)` pairs, for tests and callers that
    /// hold them as such.
    pub fn from_pairs(pairs: &[(&str, &str)]) -> Result<Self, BuildError> {
        Self::new(
            pairs
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                .collect(),
        )
    }

    /// `getLuceneMatchVersion()`.
    #[must_use]
    pub fn match_version(&self) -> Option<MatchVersion> {
        self.match_version
    }

    /// `assureMatchVersion()`, naming the factory class as Lucene does.
    pub fn assure_match_version(&self, factory_class: &str) -> Result<MatchVersion, BuildError> {
        self.match_version.ok_or_else(|| BuildError::Configuration {
            message: format!(
                "Configuration Error: Factory '{factory_class}' needs a 'luceneMatchVersion' parameter"
            ),
        })
    }

    /// `get(args, name)`.
    pub fn get(&mut self, name: &str) -> Option<String> {
        self.remaining.remove(name)
    }

    /// `get(args, name, defaultVal)`.
    pub fn get_or(&mut self, name: &str, default: &str) -> String {
        self.get(name).unwrap_or_else(|| default.to_owned())
    }

    /// `require(args, name)`.
    pub fn require(&mut self, name: &str) -> Result<String, BuildError> {
        self.get(name).ok_or_else(|| BuildError::Configuration {
            message: format!("Configuration Error: missing parameter '{name}'"),
        })
    }

    /// `getBoolean(args, name, defaultVal)`: `Boolean.parseBoolean`, so
    /// anything but a case-insensitive `true` is false.
    pub fn get_boolean(&mut self, name: &str, default: bool) -> bool {
        self.get(name)
            .map_or(default, |text| text.eq_ignore_ascii_case("true"))
    }

    /// `getInt(args, name, defaultVal)`: `Integer.parseInt`, refusing as
    /// its `NumberFormatException` would.
    pub fn get_int(&mut self, name: &str, default: i32) -> Result<i32, BuildError> {
        match self.get(name) {
            None => Ok(default),
            Some(text) => parse_int(&text),
        }
    }

    /// `getSet(args, name)`: the items `[^,\s]+` finds, or `None` when the
    /// argument is absent **or** has no item at all.
    pub fn get_set(&mut self, name: &str) -> Option<Vec<String>> {
        let text = self.get(name)?;
        let items: Vec<String> = text
            .split(|character: char| character == ',' || is_java_whitespace(character))
            .filter(|item| !item.is_empty())
            .map(str::to_owned)
            .collect();
        if items.is_empty() { None } else { Some(items) }
    }

    /// The constructor's last word: anything not consumed is refused.
    pub fn finish(self) -> Result<(), BuildError> {
        if self.remaining.is_empty() {
            return Ok(());
        }
        let listed: Vec<String> = self
            .remaining
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        Err(BuildError::Configuration {
            message: format!("Unknown parameters: {{{}}}", listed.join(", ")),
        })
    }
}

/// `Integer.parseInt` over ASCII digits, with its optional sign and its
/// 32-bit range.
pub fn parse_int(text: &str) -> Result<i32, BuildError> {
    let refused = || BuildError::Configuration {
        message: format!("For input string: \"{text}\""),
    };
    let digits = text
        .strip_prefix('-')
        .or_else(|| text.strip_prefix('+'))
        .unwrap_or(text);
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(refused());
    }
    text.parse::<i32>().map_err(|_| refused())
}

/// `\s` in a `java.util.regex.Pattern` without flags: ASCII whitespace
/// only, including the vertical tab.
fn is_java_whitespace(character: char) -> bool {
    matches!(character, ' ' | '\t' | '\n' | '\u{b}' | '\u{c}' | '\r')
}

/// `splitFileNames`: commas separate names unless escaped with a
/// backslash, and the escaping backslash is dropped.
#[must_use]
pub fn split_file_names(names: &str) -> Vec<String> {
    let mut files = Vec::new();
    let mut current = String::new();
    let mut previous_backslash = false;
    let mut split = false;
    for character in names.chars() {
        if character == ',' && !previous_backslash {
            files.push(std::mem::take(&mut current));
            split = true;
        } else if character == ',' {
            current.pop();
            current.push(',');
        } else {
            current.push(character);
        }
        previous_backslash = character == '\\';
    }
    files.push(current);
    // `String.split` returns the whole input when nothing matched, and
    // otherwise drops every trailing empty string — all of them, so `","`
    // names no file at all.
    if split {
        while files.last().is_some_and(String::is_empty) {
            files.pop();
        }
    }
    files
}

#[cfg(test)]
mod tests {
    use super::{FactoryArguments, parse_int, split_file_names};

    #[test]
    fn leftover_arguments_are_refused() {
        let mut arguments =
            FactoryArguments::from_pairs(&[("luceneMatchVersion", "4.7"), ("bogus", "1")])
                .expect("parsed");
        assert_eq!(arguments.get("language"), None);
        assert!(arguments.finish().is_err());
    }

    #[test]
    fn booleans_follow_parse_boolean() {
        let mut arguments =
            FactoryArguments::from_pairs(&[("a", "TRUE"), ("b", "yes")]).expect("parsed");
        assert!(arguments.get_boolean("a", false));
        assert!(!arguments.get_boolean("b", true));
        assert!(arguments.get_boolean("c", true));
    }

    #[test]
    fn integers_follow_parse_int() {
        assert_eq!(parse_int("+12").ok(), Some(12));
        assert_eq!(parse_int("-2147483648").ok(), Some(i32::MIN));
        assert!(parse_int("2147483648").is_err());
        assert!(parse_int("").is_err());
        assert!(parse_int(" 1").is_err());
    }

    #[test]
    fn file_names_split_on_unescaped_commas() {
        assert_eq!(split_file_names("a.txt, b.txt"), ["a.txt", " b.txt"]);
        assert_eq!(split_file_names("a\\,b.txt"), ["a,b.txt"]);
        assert_eq!(split_file_names("a,,"), ["a"]);
        assert_eq!(split_file_names(","), Vec::<String>::new());
        assert_eq!(split_file_names(""), [""]);
    }
}
