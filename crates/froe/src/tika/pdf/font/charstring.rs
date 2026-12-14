//! `FontBox`'s charstrings (`org.apache.fontbox.cff`) as the text path
//! reads them: the Type 1 sequence `Type1CharStringParser` and
//! `Type2CharString` produce, and `Type1CharString.render`, which runs it
//! through `CharStringHandler` and sets the glyph's advance width.
//!
//! The text path reads a glyph's width, never its outline: `render`'s
//! coordinates, flex points and the accent's offset are not computed. The
//! path is kept only as its segment count and last segment kind
//! ([`Shape`], `docs/clean-room/spec-java-awt-geom.md` §2.2), because
//! `seac` appends the base glyph's `GeneralPath` to the glyph's own, and
//! when the base is the glyph itself that append decides the outcome: the
//! glyph fails unless its path has at most one segment.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::Hash;
use std::rc::Rc;

use super::geom::Shape;
use super::java::int_to_float;
use crate::tika::Undecidable;
use crate::tika::pdf::cos::{PdfError, PdfResult};
use crate::tika::pdf::font_data::encoding::standard_encoding;

/// How deep `seac` may nest renders before the port refuses: `FontBox`
/// recurses on the Java stack, which overflows (a `StackOverflowError`, at a
/// depth that depends on the thread) far deeper than any real font goes.
const SEAC_DEPTH_LIMIT: usize = 200;

/// Maximum cumulative parsed charstring items cached for a single font
/// before the port refuses with [`Undecidable::Heap`].
const MAX_FONT_CHARSTRING_ITEMS: usize = 1 << 24;

/// A `java.lang.Number` in a sequence: the parsers push `Integer`s (and the
/// Type 2 parser `Double`s), `div` and the Type 2 conversion `Float`s.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Number {
    /// An `Integer`.
    Integer(i32),
    /// A `Float`.
    Float(f32),
    /// A `Double`.
    Double(f64),
}

impl Number {
    /// `floatValue()`.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "Java's Double.floatValue rounds the same way"
    )]
    pub(crate) fn float_value(self) -> f32 {
        match self {
            Self::Integer(value) => int_to_float(value),
            Self::Float(value) => value,
            Self::Double(value) => value as f32,
        }
    }

    /// `intValue()`: Java's narrowing (saturating, NaN to 0).
    #[expect(
        clippy::cast_possible_truncation,
        reason = "Java's (int) cast saturates and maps NaN to 0, as Rust's does"
    )]
    pub(crate) fn int_value(self) -> i32 {
        match self {
            Self::Integer(value) => value,
            Self::Float(value) => value as i32,
            Self::Double(value) => value as i32,
        }
    }
}

/// A `CharStringCommand`: its key's values (one byte, an escaped pair, or
/// a Type 2 mask command with its mask bytes).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Command(Box<[i32]>);

impl Command {
    /// `new CharStringCommand(b0)`.
    pub(crate) fn single(first: i32) -> Self {
        Self(Box::new([first]))
    }

    /// `new CharStringCommand(b0, b1)`.
    pub(crate) fn escaped(first: i32, second: i32) -> Self {
        Self(Box::new([first, second]))
    }

    /// `new CharStringCommand(int[] values)`.
    pub(crate) fn from_values(values: Vec<i32>) -> Self {
        Self(values.into_boxed_slice())
    }

    /// `getKey().getValue()`.
    pub(crate) fn values(&self) -> &[i32] {
        &self.0
    }

    /// `TYPE1_VOCABULARY.get(getKey())`.
    pub(crate) fn type1_name(&self) -> Option<&'static str> {
        Some(match *self.values() {
            [1] => "hstem",
            [3] => "vstem",
            [4] => "vmoveto",
            [5] => "rlineto",
            [6] => "hlineto",
            [7] => "vlineto",
            [8] => "rrcurveto",
            [9] => "closepath",
            [10] => "callsubr",
            [11] => "return",
            [12] => "escape",
            [12, 0] => "dotsection",
            [12, 1] => "vstem3",
            [12, 2] => "hstem3",
            [12, 6] => "seac",
            [12, 7] => "sbw",
            [12, 12] => "div",
            [12, 16] => "callothersubr",
            [12, 17] => "pop",
            [12, 33] => "setcurrentpoint",
            [13] => "hsbw",
            [14] => "endchar",
            [21] => "rmoveto",
            [22] => "hmoveto",
            [30] => "vhcurveto",
            [31] => "hvcurveto",
            _ => return None,
        })
    }
}

/// An element of a sequence: a number or a command.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Item {
    /// A `Number`.
    Number(Number),
    /// A `CharStringCommand`.
    Command(Command),
}

/// A `Type1CharString` (or `Type2CharString`) in a font's cache: its Type 1
/// sequence and what `render` left.
#[derive(Debug)]
struct Glyph {
    /// `type1Sequence`, released once `render` starts.
    sequence: Option<Rc<[Item]>>,
    /// `path != null`: `render` has started (it sets the path first, so a
    /// render that threw is not repeated).
    rendered: bool,
    /// `width`.
    width: i32,
    /// The path's shape.
    shape: Shape,
}

/// Inner state of [`Glyphs`].
#[derive(Debug)]
struct GlyphsInner<K> {
    /// The cached charstrings.
    entries: HashMap<K, Glyph>,
    /// Cumulative parsed items inserted into this font's cache.
    total_items: usize,
}

/// A font's `charStringCache`, keyed as the font keys it (by name for a
/// Type 1 font and a CFF Type 1 font's names, by GID or CID for CFF).
#[derive(Debug)]
pub(crate) struct Glyphs<K> {
    /// The cached charstrings and cumulative item count.
    inner: RefCell<GlyphsInner<K>>,
}

impl<K: Clone + Eq + Hash> Glyphs<K> {
    /// An empty cache.
    pub(crate) fn new() -> Self {
        Self {
            inner: RefCell::new(GlyphsInner {
                entries: HashMap::new(),
                total_items: 0,
            }),
        }
    }

    /// Whether the cache holds the key.
    pub(crate) fn contains(&self, key: &K) -> bool {
        self.inner.borrow().entries.contains_key(key)
    }

    /// `charStringCache.put(key, new Type1CharString(…, sequence))`.
    pub(crate) fn insert(&self, key: K, sequence: Vec<Item>) -> PdfResult<()> {
        let mut inner = self.inner.borrow_mut();
        let next = inner.total_items.saturating_add(sequence.len());
        if next > MAX_FONT_CHARSTRING_ITEMS {
            return Err(PdfError::Undecidable(
                Undecidable::Heap,
                "font charstring item budget exceeded".to_owned(),
            ));
        }
        inner.total_items = next;
        inner.entries.insert(
            key,
            Glyph {
                sequence: Some(sequence.into()),
                rendered: false,
                width: 0,
                shape: Shape::default(),
            },
        );
        Ok(())
    }

    /// Runs `change` on a cached glyph.
    fn with<T>(&self, key: &K, change: impl FnOnce(&mut Glyph) -> T) -> PdfResult<T> {
        let mut inner = self.inner.borrow_mut();
        let glyph = inner
            .entries
            .get_mut(key)
            .ok_or_else(|| PdfError::Runtime("charstring not cached".to_owned()))?;
        Ok(change(glyph))
    }
}

/// A `Type1CharStringReader`: the font a charstring's `seac` asks for its
/// base and accent glyphs.
pub(crate) trait Reader {
    /// The cache key.
    type Key: Clone + Eq + Hash;

    /// The font's charstring cache.
    fn glyphs(&self) -> &Glyphs<Self::Key>;

    /// `getType1CharString(name)`: makes sure the glyph is cached and
    /// answers its key; an `IOException` (which `seac` catches) is
    /// [`PdfError::Io`].
    fn char_string(&self, name: &str) -> PdfResult<Self::Key>;
}

/// `getWidth()` of a cached charstring: renders it first if no render has
/// started.
pub(crate) fn width<R: Reader>(reader: &R, key: &R::Key) -> PdfResult<i32> {
    path(reader, key, 0)?;
    reader.glyphs().with(key, |glyph| glyph.width)
}

/// `getPath()`: the shape after rendering (or the current shape when a
/// render has started).
fn path<R: Reader>(reader: &R, key: &R::Key, depth: usize) -> PdfResult<Shape> {
    let started = reader.glyphs().with(key, |glyph| glyph.rendered)?;
    if !started {
        if depth > SEAC_DEPTH_LIMIT {
            return Err(PdfError::Undecidable(
                crate::tika::Undecidable::StackDepth,
                "seac nested deeper than the port follows".to_owned(),
            ));
        }
        render(reader, key, depth)?;
    }
    reader.glyphs().with(key, |glyph| glyph.shape)
}

/// `render()`.
fn render<R: Reader>(reader: &R, key: &R::Key, depth: usize) -> PdfResult<()> {
    let sequence = reader.glyphs().with(key, |glyph| {
        glyph.rendered = true;
        glyph.shape = Shape::default();
        glyph.width = 0;
        glyph.sequence.take()
    })?;
    let Some(sequence) = sequence else {
        return Ok(());
    };
    let mut renderer = Renderer {
        reader,
        key,
        depth,
        flex: false,
        flex_points: 0,
    };
    let mut numbers = Vec::new();
    for item in sequence.iter() {
        match item {
            Item::Number(number) => numbers.push(*number),
            Item::Command(command) => renderer.handle(&mut numbers, command)?,
        }
    }
    Ok(())
}

/// `Type1CharString`'s render state (outline coordinates left out).
struct Renderer<'a, R: Reader> {
    /// `font`.
    reader: &'a R,
    /// The glyph being rendered.
    key: &'a R::Key,
    /// How many renders enclose this one.
    depth: usize,
    /// `isFlex`.
    flex: bool,
    /// `flexPoints.size()`.
    flex_points: usize,
}

impl<R: Reader> Renderer<'_, R> {
    /// Changes the glyph's path.
    fn shape(&self, change: impl FnOnce(&mut Shape)) -> PdfResult<()> {
        self.reader
            .glyphs()
            .with(self.key, |glyph| change(&mut glyph.shape))
    }

    /// Changes the glyph's path, propagating any error from `change`.
    fn try_shape(&self, change: impl FnOnce(&mut Shape) -> PdfResult<()>) -> PdfResult<()> {
        self.reader
            .glyphs()
            .with(self.key, |glyph| change(&mut glyph.shape))?
    }

    /// Sets the glyph's width.
    fn set_width(&self, width: i32) -> PdfResult<()> {
        self.reader
            .glyphs()
            .with(self.key, |glyph| glyph.width = width)
    }

    /// A move: a flex point while flexing, else `rmoveTo`.
    fn move_to(&mut self) -> PdfResult<()> {
        if self.flex {
            self.flex_points += 1;
            return Ok(());
        }
        self.shape(Shape::move_to)
    }

    /// `handleCommand(numbers, command)`: mutates `numbers` in place, clearing
    /// it for every command except `div` (which replaces the top two operands
    /// with their quotient).
    fn handle(&mut self, numbers: &mut Vec<Number>, command: &Command) -> PdfResult<()> {
        let size = numbers.len();
        match command.type1_name() {
            Some("rmoveto") if size >= 2 => self.move_to()?,
            Some("vmoveto" | "hmoveto") if size >= 1 => self.move_to()?,
            Some("rlineto") if size >= 2 => self.shape(Shape::draw_or_move)?,
            Some("hlineto" | "vlineto") if size >= 1 => self.shape(Shape::draw_or_move)?,
            Some("rrcurveto") if size >= 6 => self.shape(Shape::draw_or_move)?,
            Some("vhcurveto" | "hvcurveto") if size >= 4 => self.shape(Shape::draw_or_move)?,
            Some("closepath") => self.shape(|shape| {
                if shape.has_current_point() {
                    shape.close();
                }
                shape.move_to();
            })?,
            Some("sbw") if size >= 3 => self.set_width(numbers[2].int_value())?,
            Some("hsbw") if size >= 2 => self.set_width(numbers[1].int_value())?,
            Some("seac") if size >= 5 => self.seac(numbers[3], numbers[4])?,
            Some("callothersubr") if size >= 1 => self.call_other_subr(numbers[0].int_value())?,
            Some("div") if size >= 2 => {
                if let (Some(divisor), Some(dividend)) = (numbers.pop(), numbers.pop()) {
                    numbers.push(Number::Float(
                        dividend.float_value() / divisor.float_value(),
                    ));
                }
                return Ok(());
            }
            Some(name @ ("escape" | "pop")) => {
                return Err(PdfError::Runtime(format!(
                    "IllegalArgumentException: Unhandled command: {name}"
                )));
            }
            // The hints, `dotsection`, `endchar`, `setcurrentpoint` (which
            // only moves the current point), `return` and `callsubr` (a
            // warning), unknown commands (a warning) and the commands above
            // with too few numbers change nothing the text path reads.
            _ => {}
        }
        numbers.clear();
        Ok(())
    }

    /// `callothersubr(num)`: 1 starts a flex, 0 ends it with two curves
    /// (or a warning when fewer than seven points were collected).
    fn call_other_subr(&mut self, number: i32) -> PdfResult<()> {
        match number {
            0 => {
                self.flex = false;
                if self.flex_points < 7 {
                    return Ok(());
                }
                self.shape(|shape| {
                    shape.draw_or_move();
                    shape.draw_or_move();
                })?;
                self.flex_points = 0;
            }
            1 => self.flex = true,
            _ => {}
        }
        Ok(())
    }

    /// `seac(asb, adx, ady, bchar, achar)`: appends the base glyph's path,
    /// then the accent's (unless it is this very path). An `IOException`
    /// getting either glyph is a warning.
    fn seac(&mut self, base_code: Number, accent_code: Number) -> PdfResult<()> {
        let base_name = standard_encoding().name(base_code.int_value());
        match self.reader.char_string(base_name) {
            Ok(base) => {
                let shape = path(self.reader, &base, self.depth + 1)?;
                if base == *self.key {
                    shape.append_itself()?;
                } else {
                    self.try_shape(|own| own.append(shape))?;
                }
            }
            Err(PdfError::Io(_)) => {}
            Err(error) => return Err(error),
        }
        let accent_name = standard_encoding().name(accent_code.int_value());
        match self.reader.char_string(accent_name) {
            Ok(accent) => {
                let shape = path(self.reader, &accent, self.depth + 1)?;
                if accent == *self.key {
                    return Ok(());
                }
                self.try_shape(|own| own.append(shape))?;
            }
            Err(PdfError::Io(_)) => {}
            Err(error) => return Err(error),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Command, Glyphs, Item, Number, Reader, Shape, width};
    use crate::tika::pdf::cos::{PdfError, PdfResult};

    /// A font of named sequences.
    struct Font {
        /// The cache.
        glyphs: Glyphs<String>,
        /// The sequences by name.
        sequences: Vec<(&'static str, Vec<Item>)>,
    }

    impl Reader for Font {
        type Key = String;

        fn glyphs(&self) -> &Glyphs<String> {
            &self.glyphs
        }

        fn char_string(&self, name: &str) -> PdfResult<String> {
            if !self.glyphs.contains(&name.to_owned()) {
                let sequence = self
                    .sequences
                    .iter()
                    .find(|(key, _)| *key == name)
                    .ok_or_else(|| PdfError::Io(".notdef is not defined".to_owned()))?;
                self.glyphs.insert(name.to_owned(), sequence.1.clone())?;
            }
            Ok(name.to_owned())
        }
    }

    fn number(value: i32) -> Item {
        Item::Number(Number::Integer(value))
    }

    fn command(first: i32) -> Item {
        Item::Command(Command::single(first))
    }

    fn escaped(second: i32) -> Item {
        Item::Command(Command::escaped(12, second))
    }

    #[test]
    fn width_comes_from_hsbw_sbw_and_div() {
        let font = Font {
            glyphs: Glyphs::new(),
            sequences: vec![
                ("A", vec![number(10), number(500), command(13), command(14)]),
                (
                    "B",
                    vec![
                        number(1),
                        number(2),
                        number(701),
                        number(2),
                        escaped(12),
                        escaped(7),
                    ],
                ),
                ("C", vec![number(5), escaped(17)]),
            ],
        };
        let a = font.char_string("A").unwrap();
        assert_eq!(width(&font, &a).unwrap(), 500);
        let b = font.char_string("B").unwrap();
        assert_eq!(width(&font, &b).unwrap(), 350);
        let c = font.char_string("C").unwrap();
        assert!(matches!(width(&font, &c), Err(PdfError::Runtime(_))));
        assert_eq!(width(&font, &c).unwrap(), 0);
    }

    #[test]
    fn seac_of_itself() {
        let seac = |base: i32| {
            vec![
                number(0),
                number(600),
                command(13),
                number(0),
                number(0),
                command(21),
                number(5),
                number(5),
                command(5),
                number(0),
                number(0),
                number(0),
                number(base),
                number(0),
                escaped(6),
            ]
        };
        let font = Font {
            glyphs: Glyphs::new(),
            sequences: vec![("A", seac(65))],
        };
        let a = font.char_string("A").unwrap();
        assert!(matches!(width(&font, &a), Err(PdfError::Runtime(_))));
        assert_eq!(width(&font, &a).unwrap(), 600);
        let mut shape = Shape::default();
        shape.move_to();
        assert!(shape.append_itself().is_ok());
        shape.draw();
        assert!(shape.append_itself().is_err());
    }

    #[test]
    fn exponential_seac_dag_depth_64_returns_undecidable_heap() {
        use crate::tika::Undecidable;
        use crate::tika::pdf::font_data::encoding::standard_encoding;

        let encoding = standard_encoding();
        let mut codes: Vec<(i32, &'static str)> = encoding
            .code_to_name_map()
            .keys()
            .map(|&code| (code, encoding.name(code)))
            .collect();
        codes.sort_by_key(|(code, _)| *code);
        assert!(codes.len() >= 65);

        let mut sequences = Vec::with_capacity(65);
        sequences.push((
            codes[0].1,
            vec![
                number(0),
                number(500),
                command(13),
                number(0),
                number(0),
                command(21),
                number(10),
                number(0),
                command(5),
                command(14),
            ],
        ));
        for level in 1..=64 {
            let child_code = codes[level - 1].0;
            sequences.push((
                codes[level].1,
                vec![
                    number(0),
                    number(500),
                    command(13),
                    number(0),
                    number(0),
                    number(0),
                    number(child_code),
                    number(child_code),
                    escaped(6),
                ],
            ));
        }

        let font = Font {
            glyphs: Glyphs::new(),
            sequences,
        };
        let root = font.char_string(codes[64].1).unwrap();
        let err = width(&font, &root).unwrap_err();
        assert!(
            matches!(err, PdfError::Undecidable(Undecidable::Heap, _)),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn many_div_commands_mutate_stack_in_place() {
        use super::Renderer;

        let font = Font {
            glyphs: Glyphs::new(),
            sequences: vec![],
        };
        let key = "div_test".to_owned();
        let div = Command::escaped(12, 12);

        let mut numbers = Vec::with_capacity(100_000);
        numbers.resize(49_999, Number::Integer(0));
        numbers.push(Number::Integer(1000));
        numbers.push(Number::Integer(2));
        numbers.resize(100_000, Number::Integer(1));

        let mut renderer = Renderer {
            reader: &font,
            key: &key,
            depth: 0,
            flex: false,
            flex_points: 0,
        };
        for _ in 0..50_000 {
            renderer.handle(&mut numbers, &div).unwrap();
        }
        assert_eq!(numbers.len(), 50_000);
        assert_eq!(numbers[49_999], Number::Float(500.0));

        // Also verify full render() via width() with 100,000 numbers and 99,998 divs + hsbw.
        let mut sequence = Vec::with_capacity(199_999);
        sequence.push(number(0));
        sequence.push(number(1000));
        sequence.push(number(2));
        sequence.resize(100_000, number(1));
        sequence.resize(199_998, escaped(12));
        sequence.push(command(13));
        let font = Font {
            glyphs: Glyphs::new(),
            sequences: vec![("A", sequence)],
        };
        let a = font.char_string("A").unwrap();
        assert_eq!(width(&font, &a).unwrap(), 500);
    }

    #[test]
    fn sequence_is_cleared_after_render() {
        let font = Font {
            glyphs: Glyphs::new(),
            sequences: vec![("A", vec![number(10), number(500), command(13), command(14)])],
        };
        let a = font.char_string("A").unwrap();
        assert!(font.glyphs.with(&a, |g| g.sequence.is_some()).unwrap());
        assert_eq!(width(&font, &a).unwrap(), 500);
        assert!(font.glyphs.with(&a, |g| g.sequence.is_none()).unwrap());
        // Cached width persists without sequence.
        assert_eq!(width(&font, &a).unwrap(), 500);
    }

    #[test]
    fn font_wide_item_budget_returns_undecidable_heap() {
        use super::MAX_FONT_CHARSTRING_ITEMS;
        use crate::tika::Undecidable;

        let glyphs = Glyphs::new();
        let font = Font {
            glyphs,
            sequences: vec![],
        };
        let chunk = 1 << 20;
        let chunks = MAX_FONT_CHARSTRING_ITEMS / chunk;
        for index in 0..chunks {
            let key = format!("g{index}");
            let mut sequence = vec![number(0); chunk];
            sequence[1] = number(500);
            sequence[chunk - 1] = command(13);
            font.glyphs.insert(key.clone(), sequence).unwrap();
            // Render each glyph to prove released sequences still count toward the budget.
            assert_eq!(width(&font, &key).unwrap(), 500);
        }
        let err = font
            .glyphs
            .insert("overflow".to_owned(), vec![number(0)])
            .unwrap_err();
        assert!(
            matches!(err, PdfError::Undecidable(Undecidable::Heap, _)),
            "unexpected error: {err:?}"
        );
    }
}
