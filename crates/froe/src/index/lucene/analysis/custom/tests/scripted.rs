//! A scripted analyzer, for what no real factory reaches: the twin of the
//! `TestAnalyzer` of
//! `tests/fixtures/lucene-query-analyzer-failures/Oracle.java`. Its
//! tokenizer emits `t0`, `t1`, … at the given position increments and
//! throws at one stage of the consuming workflow.
//!
//! No stream of the port raises a checked exception: every `IOException`
//! (and `CharacterCodingException`) it knows comes from building a factory
//! — reading a resource, a dictionary, a synonym or hyphenation file —
//! never from `reset`, `incrementToken`, `end` or `close`, whose failures
//! are all unchecked (`IllegalArgumentException`, `IllegalStateException`,
//! `NullPointerException`, the index-out-of-bounds exceptions,
//! `NumberFormatException`, `UnsupportedOperationException`) or a `JFlex`
//! `java.lang.Error`. And no real chain starts with a token at position
//! increment 0: every Lucene 4.7.2 class that drops a token carries its
//! increment (`FilteringTokenFilter`, the `CodepointCountFilter` under
//! `NGramTokenFilter`, `EdgeNGramTokenFilter`'s saved increment) or turns a
//! leading 0 into 1 (`FilteringTokenFilter` without increments,
//! `CommonGramsQueryFilter`, `WikipediaTokenizer`), and every other 0 is
//! set on a token after the first of its position.

use super::super::chain::{AnalyzerComponents, AnalyzerKind, CustomAnalyzer, StreamStage};
use super::super::error::{AnalysisError, AnalysisResult, JavaException};
use super::super::reader::CharStream;
use super::super::stream::{Attributes, TokenStream};

/// What the scripted analyzer does.
#[derive(Clone, Debug)]
struct Script {
    /// Where it throws, if anywhere.
    stage: Option<StreamStage>,
    /// What it throws there.
    failure: AnalysisError,
    /// The tokens' position increments.
    increments: Vec<i32>,
}

impl Script {
    fn fail_at(&self, stage: StreamStage) -> AnalysisResult<()> {
        if self.stage != Some(stage) {
            return Ok(());
        }
        Err(self.failure.clone())
    }
}

impl AnalyzerComponents for Script {
    fn init_reader(&self, reader: Box<dyn CharStream>) -> AnalysisResult<Box<dyn CharStream>> {
        self.fail_at(StreamStage::Open)?;
        Ok(reader)
    }

    fn create_components(&self) -> AnalysisResult<Box<dyn TokenStream>> {
        Ok(Box::new(Scripted {
            script: self.clone(),
            next: 0,
        }))
    }
}

/// The scripted tokenizer.
struct Scripted {
    script: Script,
    next: usize,
}

impl TokenStream for Scripted {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        attributes.clear();
        let Some(&increment) = self.script.increments.get(self.next) else {
            self.script.fail_at(StreamStage::IncrementToken)?;
            return Ok(false);
        };
        attributes.term.clear();
        attributes
            .term
            .extend(format!("t{}", self.next).encode_utf16());
        attributes.set_position_increment(increment)?;
        self.next += 1;
        Ok(true)
    }

    fn reset(&mut self) -> AnalysisResult<()> {
        self.next = 0;
        self.script.fail_at(StreamStage::Reset)
    }

    fn end(&mut self, attributes: &mut Attributes) -> AnalysisResult<()> {
        super::super::stream::default_end(attributes);
        self.script.fail_at(StreamStage::End)
    }

    fn close(&mut self) -> AnalysisResult<()> {
        self.script.fail_at(StreamStage::Close)
    }

    fn set_reader(&mut self, _reader: Box<dyn CharStream>) -> AnalysisResult<()> {
        Ok(())
    }
}

/// The oracle's `fail:STAGE:KIND:N` and `incs:I,J,…` analyzers: `stage`
/// `None` never throws.
pub(crate) fn scripted_analyzer(
    stage: Option<StreamStage>,
    checked: bool,
    increments: Vec<i32>,
) -> CustomAnalyzer {
    let failure = if checked {
        JavaException::io("boom")
    } else {
        JavaException::illegal_state("boom")
    };
    scripted_failure(stage, failure.into(), increments)
}

/// [`scripted_analyzer`] throwing `failure` at `stage`: a
/// `java.lang.Error`, or what froe refuses to decide.
pub(crate) fn scripted_failure(
    stage: Option<StreamStage>,
    failure: AnalysisError,
    increments: Vec<i32>,
) -> CustomAnalyzer {
    CustomAnalyzer {
        kind: AnalyzerKind::Class(Box::new(Script {
            stage,
            failure,
            increments,
        })),
    }
}
