//! `HunspellStemFilterFactory` of Lucene 4.7.2 — the pre-4.8 Hunspell
//! stemmer, before Lucene rewrote it over an FST.
//!
//! `docs/analysis/lucene-language-hunspell.md` is the specification.
//!
//! # The factory
//!
//! `dictionary` (required; comma-separated resource names, split as
//! `String.split(",")` splits — no trimming), `affix` (one resource),
//! `ignoreCase` (default false), `strictAffixParsing` (default true) and
//! `recursionCap` (default 2). It needs `luceneMatchVersion`, which also
//! decides how an ignore-case dictionary folds case. There is no `dedup`
//! parameter in 4.7.2: the factory always de-duplicates. The dictionaries
//! are opened first, then the affix file, through the definition's
//! resource loader.
//!
//! # The filter
//!
//! A keyword passes untouched. Any other term the stemmer has no stem for
//! passes unchanged; otherwise the term becomes its first stem and each
//! further stem follows as its own token at position increment 0, with
//! the first token's offsets, type, flags and payload. The extra tokens
//! are emitted without pulling the source, so they share the first
//! token's `stop`.
//!
//! The filter keeps one piece of state across streams, as the reused
//! Java filter does: the capacity of the term attribute's buffer (see
//! [`stemmer::unique_stems`]). It starts at Lucene's 16 and grows with
//! every term this filter sees or writes, by `ArrayUtil.oversize`.

mod charset;
mod dictionary;
mod stemmer;
mod text;

use std::sync::{Arc, Mutex};

use self::dictionary::Dictionary;
use super::{BuildError, FactoryArguments, LanguageFilter, ResourceLoader, TermStream};
use crate::index::lucene::analysis::custom::JavaException;

/// The SPI names this group answers to.
pub(super) const NAMES: &[&str] = &["hunspellstem"];

/// The factory class, as `assureMatchVersion` names it.
const FACTORY_CLASS: &str = "org.apache.lucene.analysis.hunspell.HunspellStemFilterFactory";

/// Upper bound on `recursionCap` to prevent stack overflow.
const MAX_RECURSION_CAP: i32 = 64;

/// Builds one of this group's factories.
pub(super) fn build(
    name: &str,
    arguments: FactoryArguments,
    loader: &dyn ResourceLoader,
) -> Option<Result<Box<dyn LanguageFilter>, BuildError>> {
    (name == "hunspellstem").then(|| build_hunspell(arguments, loader))
}

fn build_hunspell(
    mut arguments: FactoryArguments,
    loader: &dyn ResourceLoader,
) -> Result<Box<dyn LanguageFilter>, BuildError> {
    let version = arguments.assure_match_version(FACTORY_CLASS)?;
    let dictionary_names = arguments.require("dictionary")?;
    let affix_name = arguments.get("affix");
    let ignore_case = arguments.get_boolean("ignoreCase", false);
    let strict = arguments.get_boolean("strictAffixParsing", true);
    let recursion_cap = arguments.get_int("recursionCap", 2)?.min(MAX_RECURSION_CAP);
    arguments.finish()?;
    let open = |name: &str| {
        loader
            .open(name)
            .ok_or_else(|| BuildError::MissingResource {
                name: name.to_owned(),
            })
    };
    let dictionaries = split_dictionary_names(&dictionary_names)
        .iter()
        .map(|name| open(name))
        .collect::<Result<Vec<_>, _>>()?;
    // `loader.openResource(affixFile)` with no `affix` argument: Oak's
    // loader asks `hasChildNode(null)` and then the bundle's class loader
    // for `getResourceAsStream(null)`, and both reject the null name with
    // a `NullPointerException` without a message (the image answers so).
    let affix_name = affix_name.ok_or_else(|| {
        BuildError::Java(JavaException::without_message(
            "java.lang.NullPointerException",
        ))
    })?;
    let affix = open(&affix_name)?;
    let dictionary = Dictionary::read(&affix, &dictionaries, version, ignore_case, strict)
        .map_err(|error| match error {
            // `catch (ParseException e)`: rethrown as an `IOException`
            // naming the arguments, which Oak's `init` wraps in turn.
            BuildError::Java(exception) if exception.class_name == dictionary::PARSE_EXCEPTION => {
                BuildError::Java(
                    JavaException::io(format!(
                        "Unable to load hunspell data! [dictionary={dictionary_names},affix={affix_name}]"
                    ))
                    .caused_by(exception),
                )
            }
            other => other,
        })?;
    Ok(hunspell_stem_filter(Arc::new(dictionary), recursion_cap))
}

/// `dictionaryArg.split(",")`: unlike the factories' `splitFileNames`,
/// no escaping — so the split is the plain `String.split`.
fn split_dictionary_names(names: &str) -> Vec<String> {
    let units: Vec<u16> = names.encode_utf16().collect();
    text::split_commas(&units)
        .into_iter()
        .map(String::from_utf16_lossy)
        .collect()
}

/// `new HunspellStemFilter(input, dictionary, recursionCap)`, which
/// de-duplicates.
fn hunspell_stem_filter(
    dictionary: Arc<Dictionary>,
    recursion_cap: i32,
) -> Box<dyn LanguageFilter> {
    Box::new(HunspellStemFilter {
        dictionary,
        recursion_cap: recursion_cap.min(MAX_RECURSION_CAP),
        capacity: Mutex::new(INITIAL_CAPACITY),
    })
}

/// `ArrayUtil.oversize(10, 2)`: the term attribute's first buffer.
const INITIAL_CAPACITY: usize = 16;

/// `ArrayUtil.oversize(minimum, 2)` on a 64-bit JVM: an eighth more (at
/// least three), rounded up to a multiple of four.
fn oversize(minimum: usize) -> usize {
    if minimum == 0 {
        return 0;
    }
    (minimum + (minimum >> 3).max(3) + 3) & !3
}

/// The buffer capacity after the term attribute holds `length` units.
fn grown(capacity: usize, length: usize) -> usize {
    if capacity < length {
        oversize(length)
    } else {
        capacity
    }
}

/// The filter: a shared dictionary and the term buffer's capacity.
#[derive(Debug)]
struct HunspellStemFilter {
    dictionary: Arc<Dictionary>,
    recursion_cap: i32,
    capacity: Mutex<usize>,
}

impl LanguageFilter for HunspellStemFilter {
    fn filter(&self, input: TermStream) -> TermStream {
        let mut capacity = self
            .capacity
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut terms = Vec::with_capacity(input.terms.len());
        for term in input.terms {
            *capacity = grown(*capacity, term.term.len());
            if term.keyword {
                terms.push(term);
                continue;
            }
            let found =
                stemmer::unique_stems(&self.dictionary, &term.term, *capacity, self.recursion_cap);
            let mut stems = found.stems.into_iter();
            let Some(first) = stems.next() else {
                terms.push(term);
                continue;
            };
            *capacity = grown(*capacity, first.len());
            let mut stemmed = term;
            stemmed.term = first;
            let template = stemmed.clone();
            terms.push(stemmed);
            for stem in stems {
                *capacity = grown(*capacity, stem.len());
                let mut extra = template.clone();
                extra.term = stem;
                extra.position_increment = 0;
                terms.push(extra);
            }
        }
        TermStream {
            terms,
            end: input.end,
            failure: input.failure,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{
        BuildError, FactoryArguments, ResourceLoader, build_hunspell, grown, oversize,
        split_dictionary_names,
    };

    #[test]
    fn oversize_matches_array_util_on_64_bit() {
        assert_eq!(oversize(10), 16);
        assert_eq!(oversize(17), 20);
        assert_eq!(oversize(100), 112);
        assert_eq!(grown(16, 16), 16);
        assert_eq!(grown(16, 17), 20);
    }

    #[test]
    fn dictionary_names_split_without_trimming_or_escapes() {
        assert_eq!(split_dictionary_names("a.dic, b.dic"), ["a.dic", " b.dic"]);
        assert_eq!(split_dictionary_names(","), Vec::<String>::new());
    }

    /// The factory over an affix file (none when `None`) and a dictionary,
    /// with extra arguments: what `inform` throws, as
    /// `Throwable.toString()` prints the chain.
    fn thrown(affix: Option<&[u8]>, dictionary: &[u8], extra: &[(&str, &str)]) -> String {
        struct Files(BTreeMap<String, Vec<u8>>);
        impl ResourceLoader for Files {
            fn open(&self, name: &str) -> Option<Vec<u8>> {
                self.0.get(name).cloned()
            }
        }
        let mut files = BTreeMap::from([("d.dic".to_owned(), dictionary.to_vec())]);
        let mut arguments = BTreeMap::from([
            ("luceneMatchVersion".to_owned(), "LUCENE_47".to_owned()),
            ("dictionary".to_owned(), "d.dic".to_owned()),
        ]);
        if let Some(affix) = affix {
            files.insert("a.aff".to_owned(), affix.to_vec());
            arguments.insert("affix".to_owned(), "a.aff".to_owned());
        }
        for (key, value) in extra {
            arguments.insert((*key).to_owned(), (*value).to_owned());
        }
        let arguments = FactoryArguments::new(arguments).expect("arguments");
        match build_hunspell(arguments, &Files(files)) {
            Ok(_) => "ok".to_owned(),
            Err(BuildError::Java(exception)) => exception.to_string(),
            Err(other) => format!("froe: {other}"),
        }
    }

    /// `thrown`, with a `NullPointerException`'s helpful message (which
    /// the port marks rather than reproduces) reduced to its class.
    fn check(affix: Option<&[u8]>, dictionary: &[u8], extra: &[(&str, &str)], expected: &str) {
        let answer = thrown(affix, dictionary, extra);
        let answer = match answer.split_once(": ") {
            Some((class, _)) if class == NULL => class.to_owned(),
            _ => answer,
        };
        assert_eq!(
            answer, expected,
            "affix {affix:?}, dictionary {dictionary:?}"
        );
    }

    const NULL: &str = "java.lang.NullPointerException";

    fn wrapped(cause: &str) -> String {
        format!(
            "java.io.IOException: Unable to load hunspell data! \
             [dictionary=d.dic,affix=a.aff] | java.text.ParseException: {cause}"
        )
    }

    fn array(index: i32, length: i32) -> String {
        format!(
            "java.lang.ArrayIndexOutOfBoundsException: Index {index} out of bounds for length {length}"
        )
    }

    fn number(text: &str) -> String {
        format!("java.lang.NumberFormatException: For input string: \"{text}\"")
    }

    fn utf8(rest: &[u8]) -> Vec<u8> {
        [b"SET UTF-8\n".as_slice(), rest].concat()
    }

    // The answers below are those of the image's
    // `HunspellStemFilterFactory.inform` (the `oak-lucene` 1.90.0 jar of
    // `/opt/sling/artifacts` on the image's Temurin 21.0.10) over the same
    // files. Its `ClasspathResourceLoader.openResource(null)` throws a
    // `NullPointerException` without a message.

    #[test]
    fn the_charset_line_throws_what_the_image_throws() {
        let end = wrapped("Unexpected end of affix file.");
        check(Some(b""), b"0\n", &[], &end);
        check(Some(b"# c\n\n"), b"0\n", &[], &end);
        check(
            Some(b"TRY abc\n"),
            b"0\n",
            &[],
            &wrapped(
                "The first non-comment line in the affix file must be a 'SET charset', was: 'TRY abc'",
            ),
        );
        check(
            Some(b"SET\n"),
            b"0\n",
            &[],
            "java.lang.StringIndexOutOfBoundsException: Range [0, 4) out of bounds for length 3",
        );
        check(
            Some(b"SET FOO-BAR\n"),
            b"0\n",
            &[],
            "java.nio.charset.UnsupportedCharsetException: FOO-BAR",
        );
        check(
            Some(b"SET a b\n"),
            b"0\n",
            &[],
            "java.nio.charset.IllegalCharsetNameException: a b",
        );
        check(None, b"0\n", &[], NULL);
    }

    #[test]
    fn flags_and_aliases_throw_what_the_image_throws() {
        let unknown = "java.lang.IllegalArgumentException: Unknown flag type: xyz";
        check(Some(&utf8(b"FLAG xyz\n")), b"0\n", &[], unknown);
        let short =
            "java.lang.StringIndexOutOfBoundsException: Range [5, 4) out of bounds for length 4";
        check(Some(&utf8(b"FLAG\n")), b"0\n", &[], short);
        check(Some(&utf8(b"AF\n")), b"0\n", &[], &array(1, 1));
        check(Some(&utf8(b"AF x\n")), b"0\n", &[], &number("x"));
        let negative = "java.lang.NegativeArraySizeException: -1";
        check(Some(&utf8(b"AF -1\n")), b"0\n", &[], negative);
        check(
            Some(&utf8(b"AF 1\nAF a\nAF b\n")),
            b"0\n",
            &[],
            &array(1, 1),
        );
        let bad_alias = format!(
            "java.lang.IllegalArgumentException: Bad flag alias number:2 | {}",
            array(1, 1)
        );
        let rule = utf8(b"AF 1\nAF B\nSFX A Y 1\nSFX A 0 s/2 .\n");
        check(Some(&rule), b"0\n", &[], &bad_alias);
        let rule = utf8(b"AF 1\nAF B\nSFX A Y 1\nSFX A 0 s/x .\n");
        check(Some(&rule), b"0\n", &[], &number("x"));
        check(Some(&utf8(b"AF 2\nAF B\n")), b"1\nw/2\n", &[], NULL);
        let odd = "java.lang.StringIndexOutOfBoundsException: Index 3 out of bounds for length 3";
        check(Some(&utf8(b"FLAG long\n")), b"1\nw/abc\n", &[], odd);
        let one = "java.lang.StringIndexOutOfBoundsException: Index 1 out of bounds for length 1";
        let rule = utf8(b"FLAG long\nSFX A Y 1\nSFX A 0 s .\n");
        check(Some(&rule), b"0\n", &[], one);
        check(Some(&utf8(b"FLAG num\n")), b"1\nw/a\n", &[], &number(""));
        let big = number("99999999999");
        check(Some(&utf8(b"FLAG num\n")), b"1\nw/99999999999\n", &[], &big);
    }

    #[test]
    fn affix_rules_throw_what_the_image_throws() {
        check(Some(&utf8(b"SFX A Y 1\n")), b"0\n", &[], NULL);
        check(Some(&utf8(b"SFX A Y\n")), b"0\n", &[], &array(3, 3));
        check(Some(&utf8(b"SFX A Y x\n")), b"0\n", &[], &number("x"));
        let short = utf8(b"SFX A Y 1\nSFX A 0 s\n");
        let five = wrapped("The affix file contains a rule with less than five elements");
        check(Some(&short), b"0\n", &[], &five);
        check(
            Some(&short),
            b"0\n",
            &[("strictAffixParsing", "false")],
            "ok",
        );
        let syntax = "java.util.regex.PatternSyntaxException: Unclosed character class near \
                      index 2\n.*[\n  ^";
        check(
            Some(&utf8(b"SFX A Y 1\nSFX A 0 s [\n")),
            b"0\n",
            &[],
            syntax,
        );
        let rule = utf8(b"SFX A Y 1\nSFX A 0 s .\n");
        check(Some(&rule), b"1\nw/A\n", &[], "ok");
    }

    #[test]
    fn dictionaries_and_decoding_throw_what_the_image_throws() {
        check(Some(&utf8(b"")), b"x\n", &[], &number("x"));
        let null = "java.lang.NumberFormatException: Cannot parse null string";
        check(Some(&utf8(b"")), b"", &[], null);
        let malformed = "java.nio.charset.MalformedInputException: Input length = 1";
        check(Some(&utf8(b"")), b"1\nw\xff\n", &[], malformed);
        let rule = utf8(b"SFX A Y 1\nSFX A 0 \xff .\n");
        check(Some(&rule), b"0\n", &[], malformed);
    }
}
