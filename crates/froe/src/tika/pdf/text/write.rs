//! `PDFTextStripper.writePage`: lines, words and paragraphs from the
//! collected glyphs, in content order (`sortByPosition` is off).

use crate::tika::pdf::cos::PdfResult;
use crate::tika::pdf::page::{java_max, java_min, same_object};

use super::TextOutput;
use super::bidi::visually_ordered_unicode;
use super::normalize::{list_item_pattern, normalize_word};
use super::position::TextPosition;
use super::strings::to_text;

/// `PDFTextStripper.defaultIndentThreshold`.
const INDENT_THRESHOLD: f32 = 2.0;
/// `dropThreshold`, as Tika sets it.
const DROP_THRESHOLD: f32 = 2.5;
/// `spacingTolerance`, as Tika sets it.
const SPACING_TOLERANCE: f32 = 0.5;
/// `averageCharTolerance`, as Tika sets it.
const AVERAGE_CHAR_TOLERANCE: f32 = 0.3;
/// `END_OF_LAST_TEXT_X_RESET_VALUE`.
const END_OF_LAST_TEXT_X_RESET: f32 = -1.0;
/// `MAX_Y_FOR_LINE_RESET_VALUE`.
const MAX_Y_FOR_LINE_RESET: f32 = -f32::MAX;
/// `EXPECTED_START_OF_NEXT_WORD_X_RESET_VALUE`.
const EXPECTED_START_RESET: f32 = -f32::MAX;
/// `MAX_HEIGHT_FOR_LINE_RESET_VALUE`.
const MAX_HEIGHT_FOR_LINE_RESET: f32 = -1.0;

/// `PositionWrapper`: a glyph and the flags `writePage` sets on it.
#[derive(Clone, Copy)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "PositionWrapper's four flags"
)]
struct Wrapper {
    /// The article list holding the glyph.
    article: usize,
    /// The glyph's index in it.
    index: usize,
    /// `isLineStart`.
    line_start: bool,
    /// `isParagraphStart`.
    paragraph_start: bool,
    /// `isHangingIndent`.
    hanging_indent: bool,
    /// `isArticleStart`.
    article_start: bool,
}

/// `writePage`'s locals, shared by its helpers.
struct PageWriter<'a> {
    /// `charactersByArticle`.
    articles: &'a [Vec<TextPosition>],
    /// The hooks.
    output: &'a mut dyn TextOutput,
    /// Every wrapper made, so flags set through one alias show in all.
    wrappers: Vec<Wrapper>,
    /// `maxYForLine`.
    max_y_for_line: f32,
    /// `endOfLastTextX`.
    end_of_last_text_x: f32,
    /// `lastWordSpacing`.
    last_word_spacing: f32,
    /// `maxHeightForLine`.
    max_height_for_line: f32,
    /// `lastPosition`.
    last_position: Option<usize>,
    /// `lastLineStartPosition`.
    last_line_start: Option<usize>,
    /// `startOfPage`.
    start_of_page: bool,
}

/// `writePage` over the collected article lists.
pub(crate) fn write_page(
    articles: &[Vec<TextPosition>],
    output: &mut dyn TextOutput,
) -> PdfResult<()> {
    let mut writer = PageWriter {
        articles,
        output,
        wrappers: Vec::new(),
        max_y_for_line: MAX_Y_FOR_LINE_RESET,
        end_of_last_text_x: END_OF_LAST_TEXT_X_RESET,
        last_word_spacing: -1.0,
        max_height_for_line: MAX_HEIGHT_FOR_LINE_RESET,
        last_position: None,
        last_line_start: None,
        start_of_page: true,
    };
    if !articles.is_empty() {
        writer.output.write_page_start()?;
    }
    for article in 0..articles.len() {
        writer.write_article(article)?;
    }
    writer.output.write_page_end()
}

/// The per-article state of `writePage`'s loop.
struct ArticleState {
    /// `startOfArticle`.
    start_of_article: bool,
    /// `line`: glyph wrappers, `None` for a word separator.
    line: Vec<Option<usize>>,
    /// `previousAveCharWidth`.
    previous_average_width: f32,
}

impl PageWriter<'_> {
    /// The glyph a wrapper stands for.
    fn position(&self, wrapper: usize) -> &TextPosition {
        let wrapper = &self.wrappers[wrapper];
        &self.articles[wrapper.article][wrapper.index]
    }

    /// One article list: `startArticle`, its glyphs, the last line and
    /// `endArticle`.
    fn write_article(&mut self, article: usize) -> PdfResult<()> {
        self.output.start_article(true)?;
        let mut state = ArticleState {
            start_of_article: true,
            line: Vec::new(),
            previous_average_width: -1.0,
        };
        for index in 0..self.articles[article].len() {
            self.wrappers.push(Wrapper {
                article,
                index,
                line_start: false,
                paragraph_start: false,
                hanging_indent: false,
                article_start: false,
            });
            self.write_position(self.wrappers.len() - 1, &mut state)?;
        }
        if !state.line.is_empty() {
            self.write_line(&state.line)?;
            self.output.write_paragraph_end()?;
        }
        self.output.end_article()
    }

    /// The loop body for one glyph.
    fn write_position(&mut self, current: usize, state: &mut ArticleState) -> PdfResult<()> {
        let position = self.position(current);
        if let Some(last) = self.last_position
            && font_or_size_changed(position, self.position(last))
        {
            state.previous_average_width = -1.0;
        }
        let (position_x, position_y) = (position.x, position.y);
        let position_width = position.width();
        let position_height = position.max_height;
        #[expect(
            clippy::cast_precision_loss,
            reason = "Java divides a float by the int width count"
        )]
        let character_count = position.widths.len() as f32;
        let word_spacing = position.width_of_space;
        #[expect(
            clippy::manual_midpoint,
            reason = "Java's float arithmetic, overflow included"
        )]
        let delta_space = if word_spacing == 0.0 || word_spacing.is_nan() {
            f32::MAX
        } else if self.last_word_spacing < 0.0 {
            word_spacing * SPACING_TOLERANCE
        } else {
            (word_spacing + self.last_word_spacing) / 2.0 * SPACING_TOLERANCE
        };
        #[expect(
            clippy::manual_midpoint,
            reason = "Java's float arithmetic, overflow included"
        )]
        let average_width = if state.previous_average_width < 0.0 {
            position_width / character_count
        } else {
            (state.previous_average_width + position_width / character_count) / 2.0
        };
        let delta_character_width = average_width * AVERAGE_CHAR_TOLERANCE;
        let mut expected_start = EXPECTED_START_RESET;
        if self.end_of_last_text_x != END_OF_LAST_TEXT_X_RESET {
            expected_start = self.end_of_last_text_x + java_min(delta_space, delta_character_width);
        }
        if let Some(last) = self.last_position {
            self.continue_line(current, last, state, expected_start, delta_space)?;
        }
        if position_y >= self.max_y_for_line {
            self.max_y_for_line = position_y;
        }
        self.end_of_last_text_x = position_x + position_width;
        if self.start_of_page && self.last_position.is_none() {
            self.output.write_paragraph_start()?;
        }
        state.line.push(Some(current));
        self.max_height_for_line = java_max(self.max_height_for_line, position_height);
        self.last_position = Some(current);
        if self.start_of_page {
            let wrapper = &mut self.wrappers[current];
            wrapper.paragraph_start = true;
            wrapper.line_start = true;
            self.last_line_start = Some(current);
            self.start_of_page = false;
        }
        self.last_word_spacing = word_spacing;
        state.previous_average_width = average_width;
        Ok(())
    }

    /// The part of the loop body that runs once a previous glyph exists:
    /// article start, line break, word separator, line reset.
    fn continue_line(
        &mut self,
        current: usize,
        last: usize,
        state: &mut ArticleState,
        mut expected_start: f32,
        delta_space: f32,
    ) -> PdfResult<()> {
        if state.start_of_article {
            self.wrappers[last].article_start = true;
            state.start_of_article = false;
        }
        let position = self.position(current);
        let (position_x, position_y) = (position.x, position.y);
        let position_height = position.max_height;
        let word_spacing = position.width_of_space;
        if !overlap(
            position_y,
            position_height,
            self.max_y_for_line,
            self.max_height_for_line,
        ) {
            self.write_line(&state.line)?;
            state.line.clear();
            self.last_line_start = Some(self.handle_line_separation(current, last)?);
            expected_start = EXPECTED_START_RESET;
            self.max_y_for_line = MAX_Y_FOR_LINE_RESET;
            self.max_height_for_line = MAX_HEIGHT_FOR_LINE_RESET;
        }
        if expected_start != EXPECTED_START_RESET
            && expected_start < position_x
            && self.position(last).unicode.last() != Some(&u16::from(b' '))
        {
            state.line.push(None);
        }
        let last_x = self.position(last).x;
        if (self.position(current).x - last_x).abs() > word_spacing + delta_space {
            self.max_y_for_line = MAX_Y_FOR_LINE_RESET;
            self.max_height_for_line = MAX_HEIGHT_FOR_LINE_RESET;
        }
        Ok(())
    }

    /// `handleLineSeparation`: the new line's separators and paragraph
    /// marks; the new line start returned.
    fn handle_line_separation(&mut self, current: usize, last: usize) -> PdfResult<usize> {
        self.wrappers[current].line_start = true;
        self.paragraph_separation(current, last);
        if self.wrappers[current].paragraph_start {
            if self.wrappers[last].article_start {
                if self.wrappers[last].line_start {
                    self.output.write_line_separator()?;
                }
                self.output.write_paragraph_start()?;
            } else {
                self.output.write_line_separator()?;
                self.output.write_paragraph_end()?;
                self.output.write_paragraph_start()?;
            }
        } else {
            self.output.write_line_separator()?;
        }
        Ok(current)
    }

    /// `isParagraphSeparation`: marks the glyph as a paragraph start or a
    /// hanging indent.
    fn paragraph_separation(&mut self, current: usize, last: usize) {
        let Some(line_start) = self.last_line_start else {
            self.wrappers[current].paragraph_start = true;
            return;
        };
        let position = self.position(current);
        let line_start_wrapper = self.wrappers[line_start];
        let line_start_position = self.position(line_start);
        let y_gap =
            (position.y_direction_adjusted() - self.position(last).y_direction_adjusted()).abs();
        let new_y = multiply_float(DROP_THRESHOLD, self.max_height_for_line);
        let x_gap = position.x_direction_adjusted() - line_start_position.x_direction_adjusted();
        let new_x = multiply_float(INDENT_THRESHOLD, position.width_of_space);
        let position_width = multiply_float(0.25, position.width());
        let mut result = false;
        let mut hanging = false;
        if y_gap > new_y {
            result = true;
        } else if x_gap > new_x {
            if line_start_wrapper.paragraph_start {
                hanging = true;
            } else {
                result = true;
            }
        } else if x_gap < -position.width_of_space {
            result = !line_start_wrapper.paragraph_start;
        } else if x_gap.abs() < position_width {
            if line_start_wrapper.hanging_indent {
                hanging = true;
            } else if line_start_wrapper.paragraph_start
                && let Some(pattern) = list_item_pattern(&line_start_position.unicode)
            {
                result = list_item_pattern(&position.unicode) == Some(pattern);
            }
        }
        let wrapper = &mut self.wrappers[current];
        wrapper.hanging_indent |= hanging;
        wrapper.paragraph_start |= result;
    }

    /// `writeLine(normalize(line))`: words split at separators, each
    /// normalised and written, separated by `writeWordSeparator`.
    fn write_line(&mut self, line: &[Option<usize>]) -> PdfResult<()> {
        let mut words: Vec<Vec<u16>> = Vec::new();
        let mut builder: Vec<u16> = Vec::new();
        for item in line {
            match item {
                None => words.push(normalize_word(&std::mem::take(&mut builder))?),
                Some(wrapper) => {
                    builder.extend(visually_ordered_unicode(&self.position(*wrapper).unicode));
                }
            }
        }
        if !builder.is_empty() {
            words.push(normalize_word(&builder)?);
        }
        let count = words.len();
        for (index, word) in words.iter().enumerate() {
            self.output.write_string(&to_text(word)?)?;
            if index + 1 < count {
                self.output.write_word_separator()?;
            }
        }
        Ok(())
    }
}

/// `hasFontOrSizeChanged`.
fn font_or_size_changed(current: &TextPosition, last: &TextPosition) -> bool {
    if !same_float(current.font_size, last.font_size) {
        return true;
    }
    if current.font.same_instance(&last.font) {
        return false;
    }
    let current_font = current.font.font.borrow();
    let last_font = last.font.font.borrow();
    match (current_font.name(), last_font.name()) {
        (Some(current_name), last_name) => Some(current_name) != last_name,
        (None, Some(_)) => true,
        // `hashCode` is the font dictionary's identity hash.
        (None, None) => !same_object(&current.font.dictionary, &last.font.dictionary),
    }
}

/// `Float.compare(first, second) == 0`.
fn same_float(first: f32, second: f32) -> bool {
    (first.is_nan() && second.is_nan()) || first.to_bits() == second.to_bits()
}

/// `overlap(y1, height1, y2, height2)`.
fn overlap(y1: f32, height1: f32, y2: f32, height2: f32) -> bool {
    within(y1, y2, 0.1) || y2 <= y1 && y2 >= y1 - height1 || y1 <= y2 && y1 >= y2 - height2
}

/// `within(first, second, variance)`.
fn within(first: f32, second: f32, variance: f32) -> bool {
    second < first + variance && second > first - variance
}

/// `multiplyFloat`: `Math.round(value1 * value2 * 1000) / 1000f`.
fn multiply_float(first: f32, second: f32) -> f32 {
    #[expect(
        clippy::cast_precision_loss,
        reason = "Java divides the int rounding by a float"
    )]
    let rounded = java_round(first * second * 1000.0) as f32;
    rounded / 1000.0
}

/// `Math.round(float)`: half up, NaN to 0, saturating to `int`.
fn java_round(value: f32) -> i32 {
    if value.is_nan() {
        return 0;
    }
    (f64::from(value) + 0.5).floor() as i32
}
