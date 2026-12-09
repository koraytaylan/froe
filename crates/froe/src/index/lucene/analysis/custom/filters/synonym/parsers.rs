//! `SolrSynonymParser` and `WordnetSynonymParser`.
//!
//! Both read their file a line at a time (`LineNumberReader`) and turn an
//! `IllegalArgumentException` from a rule into a
//! `ParseException("Invalid synonym rule at line N")`; anything else they
//! let through.

use super::super::super::error::{AnalysisError, AnalysisResult, JavaException};
use super::super::super::java::trim;
use super::super::super::resources::read_lines;
use super::map::{RuleAnalyzer, SynonymMapBuilder, is_illegal_argument};

/// A `SynonymMap.Parser` the factory's `format` names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Format {
    /// `SolrSynonymParser`.
    Solr,
    /// `WordnetSynonymParser`.
    Wordnet,
}

/// A parser: the builder, the rule analyzer and `expand`.
pub(crate) struct Parser {
    pub(crate) builder: SynonymMapBuilder,
    pub(crate) analyzer: RuleAnalyzer,
    pub(crate) expand: bool,
}

impl Parser {
    /// `parse(reader)` over one decoded file.
    pub(crate) fn parse(&mut self, format: Format, text: &[u16]) -> AnalysisResult<()> {
        let lines = read_lines(text);
        let mut line_number = 0;
        let outcome = match format {
            Format::Solr => self.parse_solr(&lines, &mut line_number),
            Format::Wordnet => self.parse_wordnet(&lines, &mut line_number),
        };
        outcome.map_err(|error| {
            if !is_illegal_argument(&error) {
                return error;
            }
            let AnalysisError::Java(cause) = error else {
                return error;
            };
            JavaException::new(
                "java.text.ParseException",
                format!("Invalid synonym rule at line {line_number}"),
            )
            .caused_by(cause)
            .into()
        })
    }

    /// `parse`'s analysis of one side's text.
    fn analyze(&mut self, text: &[u16]) -> AnalysisResult<Vec<u16>> {
        self.analyzer.analyze(text)
    }

    /// `SolrSynonymParser.addInternal`.
    fn parse_solr(&mut self, lines: &[Vec<u16>], line_number: &mut usize) -> AnalysisResult<()> {
        for line in lines {
            *line_number += 1;
            if line.is_empty() || line[0] == u16::from(b'#') {
                continue;
            }
            let sides = split(line, &[u16::from(b'='), u16::from(b'>')]);
            let (inputs, outputs) = if sides.len() > 1 {
                if sides.len() != 2 {
                    return Err(JavaException::illegal_argument(
                        "more than one explicit mapping specified on the same line",
                    )
                    .into());
                }
                let inputs = self.analyze_all(&sides[0])?;
                let outputs = self.analyze_all(&sides[1])?;
                (inputs, outputs)
            } else {
                let inputs = self.analyze_all(line)?;
                let outputs = if self.expand {
                    inputs.clone()
                } else {
                    inputs.first().cloned().into_iter().collect()
                };
                (inputs, outputs)
            };
            for input in &inputs {
                for output in &outputs {
                    self.builder.add(input, output, false)?;
                }
            }
        }
        Ok(())
    }

    /// The comma-separated synonyms of one side, unescaped, trimmed and
    /// analyzed in order.
    fn analyze_all(&mut self, side: &[u16]) -> AnalysisResult<Vec<Vec<u16>>> {
        let mut analyzed = Vec::new();
        for item in split(side, &[u16::from(b',')]) {
            let unescaped = unescape(&item);
            analyzed.push(self.analyze(trim(&unescaped))?);
        }
        Ok(analyzed)
    }

    /// `WordnetSynonymParser.parse`'s loop: `s(…)` lines grouped by the
    /// synset id at columns 2 to 11.
    fn parse_wordnet(&mut self, lines: &[Vec<u16>], line_number: &mut usize) -> AnalysisResult<()> {
        let mut last_synset_id: Vec<u16> = Vec::new();
        let mut synset: Vec<Vec<u16>> = Vec::new();
        for line in lines {
            *line_number += 1;
            let synset_id = substring(line, 2, 11)?;
            if synset_id != last_synset_id.as_slice() {
                self.add_synset(&synset)?;
                synset.clear();
            }
            let start = line
                .iter()
                .position(|&unit| unit == u16::from(b'\''))
                .map_or(0, |at| at + 1);
            let end = line
                .iter()
                .rposition(|&unit| unit == u16::from(b'\''))
                .map_or(-1, |at| at as i64);
            let text = substring(line, start as i64, end)?;
            synset.push(self.analyze(&replace_doubled_quotes(text))?);
            last_synset_id = synset_id.to_vec();
        }
        self.add_synset(&synset)
    }

    /// `WordnetSynonymParser.addInternal`.
    fn add_synset(&mut self, synset: &[Vec<u16>]) -> AnalysisResult<()> {
        if synset.len() <= 1 {
            return Ok(());
        }
        for input in synset {
            if self.expand {
                for output in synset {
                    self.builder.add(input, output, false)?;
                }
            } else {
                self.builder.add(input, &synset[0], false)?;
            }
        }
        Ok(())
    }
}

/// `String.substring(begin, end)`, with its exception.
fn substring(units: &[u16], begin: i64, end: i64) -> Result<&[u16], JavaException> {
    let length = units.len() as i64;
    if begin < 0 || begin > end || end > length {
        return Err(JavaException::string_index_out_of_bounds(format!(
            "Range [{begin}, {end}) out of bounds for length {length}"
        )));
    }
    Ok(&units[begin as usize..end as usize])
}

/// `replace("''", "'")`.
fn replace_doubled_quotes(text: &[u16]) -> Vec<u16> {
    let quote = u16::from(b'\'');
    let mut result = Vec::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        result.push(text[at]);
        at += if text[at] == quote && text.get(at + 1) == Some(&quote) {
            2
        } else {
            1
        };
    }
    result
}

/// `SolrSynonymParser.split`: pieces between separators, empty ones
/// dropped, a backslash keeping itself and the unit after it.
fn split(text: &[u16], separator: &[u16]) -> Vec<Vec<u16>> {
    let mut pieces = Vec::new();
    let mut current = Vec::new();
    let mut at = 0;
    while at < text.len() {
        if text[at..].starts_with(separator) {
            if !current.is_empty() {
                pieces.push(std::mem::take(&mut current));
            }
            at += separator.len();
            continue;
        }
        let unit = text[at];
        at += 1;
        if unit == u16::from(b'\\') {
            current.push(unit);
            if at >= text.len() {
                break;
            }
            current.push(text[at]);
            at += 1;
        } else {
            current.push(unit);
        }
    }
    if !current.is_empty() {
        pieces.push(current);
    }
    pieces
}

/// `SolrSynonymParser.unescape`: a backslash before any unit is dropped.
fn unescape(text: &[u16]) -> Vec<u16> {
    let backslash = u16::from(b'\\');
    let mut result = Vec::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        if text[at] == backslash && at + 1 < text.len() {
            at += 1;
        }
        result.push(text[at]);
        at += 1;
    }
    result
}
