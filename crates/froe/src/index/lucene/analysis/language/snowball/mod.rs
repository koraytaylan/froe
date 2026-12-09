//! `SnowballPorterFilterFactory` and the 23 Snowball stemmers of Lucene
//! 4.7.2.
//!
//! `docs/analysis/lucene-language-snowball.md` is the specification.
//!
//! # The stemmers are their Java source
//!
//! `programs/` holds the 23 generated classes of
//! `org.tartarus.snowball.ext` **verbatim**, from
//! `lucene-analyzers-common-4.7.2-sources.jar` — the sources of the
//! classes the image's `oak-lucene` bundle embeds. Each is lexed and
//! parsed once, on first use, into a small tree ([`ast`]) and run by an
//! interpreter ([`interpreter`]) over `SnowballProgram`'s own primitives
//! ([`machine`]). The generator emits a narrow, regular subset of Java;
//! the parser knows exactly that subset and refuses anything else, and a
//! unit test parses all 23 programs, so an embedded program can never
//! fail to parse at run time.
//!
//! # What the filter does
//!
//! `SnowballFilter`: every term whose keyword attribute is unset is set as
//! the program's current buffer, `stem()` runs, and the term becomes the
//! buffer up to `limit`. Nothing else changes — not the offsets, the
//! increment or the type. With `protected` word files the factory puts a
//! `SetKeywordMarkerFilter` in front, which sets (never clears) the
//! keyword attribute of a term the case-sensitive set contains.
//!
//! One program instance serves every term the filter sees, as Lucene's
//! does across a reused token stream, so a field a stem leaves behind is
//! there for the next term — exactly as in Java.
//!
//! # For the analyzers
//!
//! [`snowball_filter`] builds the filter `new SnowballFilter(in, name)`
//! builds, for the language analyzers' chains.

mod ast;
mod expressions;
mod interpreter;
mod lexer;
mod machine;
mod parser;
mod statements;

use std::sync::{Mutex, OnceLock, PoisonError};

use self::ast::Program;
use self::interpreter::Run;
use self::machine::{Fault, Machine};
use super::words::{WordSetFormat, load_word_set};
use super::{
    BuildError, FactoryArguments, JavaException, LanguageFilter, ResourceLoader, TermSet,
    TermStream,
};

/// The SPI names this group answers to.
pub(super) const NAMES: &[&str] = &["snowballporter"];

/// Every stemmer, by the class-name prefix `SnowballFilter` and the
/// factory resolve, with its source.
const LANGUAGES: [(&str, &str); 23] = [
    ("Armenian", include_str!("programs/ArmenianStemmer.java")),
    ("Basque", include_str!("programs/BasqueStemmer.java")),
    ("Catalan", include_str!("programs/CatalanStemmer.java")),
    ("Danish", include_str!("programs/DanishStemmer.java")),
    ("Dutch", include_str!("programs/DutchStemmer.java")),
    ("English", include_str!("programs/EnglishStemmer.java")),
    ("Finnish", include_str!("programs/FinnishStemmer.java")),
    ("French", include_str!("programs/FrenchStemmer.java")),
    ("German2", include_str!("programs/German2Stemmer.java")),
    ("German", include_str!("programs/GermanStemmer.java")),
    ("Hungarian", include_str!("programs/HungarianStemmer.java")),
    ("Irish", include_str!("programs/IrishStemmer.java")),
    ("Italian", include_str!("programs/ItalianStemmer.java")),
    ("Kp", include_str!("programs/KpStemmer.java")),
    ("Lovins", include_str!("programs/LovinsStemmer.java")),
    ("Norwegian", include_str!("programs/NorwegianStemmer.java")),
    ("Porter", include_str!("programs/PorterStemmer.java")),
    (
        "Portuguese",
        include_str!("programs/PortugueseStemmer.java"),
    ),
    ("Romanian", include_str!("programs/RomanianStemmer.java")),
    ("Russian", include_str!("programs/RussianStemmer.java")),
    ("Spanish", include_str!("programs/SpanishStemmer.java")),
    ("Swedish", include_str!("programs/SwedishStemmer.java")),
    ("Turkish", include_str!("programs/TurkishStemmer.java")),
];

/// The parsed programs, each on first use.
static PROGRAMS: [OnceLock<Program>; 23] = [const { OnceLock::new() }; 23];

/// The factory's class name, as Lucene's messages give it.
const FACTORY_CLASS: &str = "org.apache.lucene.analysis.snowball.SnowballPorterFilterFactory";

/// The parsed program of a language, or `None` when no class
/// `org.tartarus.snowball.ext.<language>Stemmer` exists. The name is
/// case-sensitive, as `Class.forName` is.
fn program(language: &str) -> Option<(&'static str, &'static Program)> {
    let index = LANGUAGES.iter().position(|(name, _)| *name == language)?;
    let (name, source) = LANGUAGES[index];
    let program = PROGRAMS[index].get_or_init(|| {
        parser::parse(source)
            .unwrap_or_else(|error| panic!("embedded {name} stemmer parses: {error}"))
    });
    Some((name, program))
}

/// `new SnowballFilter(in, name)`: `None` for a name with no stemmer
/// class, where Lucene throws `IllegalArgumentException`.
pub(crate) fn snowball_filter(language: &str) -> Option<Box<dyn LanguageFilter>> {
    SnowballFilter::new(language, None).map(|filter| Box::new(filter) as Box<dyn LanguageFilter>)
}

/// Builds `SnowballPorterFilterFactory`: the constructor's arguments, then
/// `inform`'s class lookup and protected words.
pub(super) fn build(
    name: &str,
    mut arguments: FactoryArguments,
    loader: &dyn ResourceLoader,
) -> Option<Result<Box<dyn LanguageFilter>, BuildError>> {
    if name != "snowballporter" {
        return None;
    }
    let language = arguments.get_or("language", "English");
    let word_files = arguments.get("protected");
    let match_version = arguments.match_version();
    if let Err(error) = arguments.finish() {
        return Some(Err(error));
    }
    Some(inform(
        &language,
        word_files.as_deref(),
        match_version,
        loader,
    ))
}

/// `inform(loader)`: the stemmer class first, then the protected words.
fn inform(
    language: &str,
    word_files: Option<&str>,
    match_version: Option<super::MatchVersion>,
    loader: &dyn ResourceLoader,
) -> Result<Box<dyn LanguageFilter>, BuildError> {
    let unknown = || BuildError::Configuration {
        message: format!("Cannot load class: org.tartarus.snowball.ext.{language}Stemmer"),
    };
    let Some(files) = word_files else {
        return snowball_filter(language).ok_or_else(unknown);
    };
    if program(language).is_none() {
        return Err(unknown());
    }
    let version = match_version.ok_or_else(|| BuildError::Configuration {
        message: format!(
            "Configuration Error: Factory '{FACTORY_CLASS}' needs a 'luceneMatchVersion' parameter"
        ),
    })?;
    let protected = load_word_set(loader, files, WordSetFormat::Lines, version, false)?;
    let filter = SnowballFilter::new(language, protected).ok_or_else(unknown)?;
    Ok(Box::new(filter))
}

/// `SnowballFilter`, behind an optional `SetKeywordMarkerFilter`.
struct SnowballFilter {
    language: &'static str,
    program: &'static Program,
    machine: Mutex<Machine>,
    protected: Option<TermSet>,
}

impl std::fmt::Debug for SnowballFilter {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SnowballFilter")
            .field("language", &self.language)
            .field("protected", &self.protected.as_ref().map(TermSet::len))
            .finish_non_exhaustive()
    }
}

impl SnowballFilter {
    fn new(language: &str, protected: Option<TermSet>) -> Option<Self> {
        let (language, program) = program(language)?;
        Some(Self {
            language,
            program,
            machine: Mutex::new(Machine::new(program.scalar_fields, program.text_fields)),
            protected,
        })
    }

    /// Stems one buffer, or answers what `stem()` throws. No generated
    /// program has been seen to throw (see `docs/analysis/lucene-language-snowball.md`).
    fn stem(&self, machine: &mut Machine, term: &mut Vec<u16>) -> Result<(), JavaException> {
        machine.set_current(term);
        match Run::new(self.program, machine).stem() {
            Ok(_) => {
                term.clone_from(&machine.current);
                Ok(())
            }
            Err(Fault::Slice { bra, ket, limit }) => Err(JavaException::new(
                "java.lang.IllegalArgumentException",
                format!("faulty slice operation: bra={bra},ket={ket},limit={limit}"),
            )),
            // Java would index past the logical term into the attribute
            // buffer, whose capacity (and so the message) froe does not track.
            Err(Fault::Bounds) => Err(JavaException::new(
                "java.lang.ArrayIndexOutOfBoundsException",
                "an index outside the term buffer",
            )),
        }
    }
}

impl LanguageFilter for SnowballFilter {
    fn filter(&self, mut input: TermStream) -> TermStream {
        let mut machine = self.machine.lock().unwrap_or_else(PoisonError::into_inner);
        for at in 0..input.terms.len() {
            let term = &mut input.terms[at];
            if self
                .protected
                .as_ref()
                .is_some_and(|set| set.contains(&term.term))
            {
                term.keyword = true;
            }
            if !term.keyword
                && let Err(exception) = self.stem(&mut machine, &mut term.term)
            {
                input.fail_at(at, exception);
                break;
            }
        }
        input
    }
}

#[cfg(test)]
mod tests {
    use super::{LANGUAGES, program, snowball_filter};
    use crate::index::lucene::analysis::language::{Term, TermStream};

    #[test]
    fn every_embedded_program_parses() {
        for (language, _) in LANGUAGES {
            let (_, parsed) = program(language).expect("embedded");
            assert!(!parsed.routines.is_empty(), "{language}");
        }
    }

    #[test]
    fn class_names_are_case_sensitive() {
        assert!(snowball_filter("english").is_none());
        assert!(snowball_filter("English").is_some());
    }

    #[test]
    fn english_stems_and_keywords_are_left_alone() {
        let filter = snowball_filter("English").expect("English");
        let mut keyword = Term::new("running", 8, 15);
        keyword.keyword = true;
        let stream = TermStream {
            terms: vec![Term::new("running", 0, 7), keyword],
            ..TermStream::default()
        };
        let stemmed = filter.filter(stream);
        assert_eq!(stemmed.terms[0].text(), "run");
        assert_eq!(stemmed.terms[1].text(), "running");
    }
}
