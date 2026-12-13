//! `Type2CharStringParser` (with its subroutine calls) and the conversion
//! `Type2CharString`'s constructor makes into a Type 1 sequence, which the
//! shared renderer then runs for the width (`hsbw`, from the first stack
//! clearing command's optional width). Hints only count stems (for the
//! mask lengths); the outline numbers are carried over, never evaluated.

use super::input::Input;
use crate::tika::pdf::cos::{PdfError, PdfResult};
use crate::tika::pdf::font::charstring::{Command, Item, Number};
use crate::tika::pdf::font::java::int_to_float;

/// How deep subroutine calls may nest before the port refuses: `FontBox`
/// recurses on the Java stack (a `StackOverflowError` far deeper, at a
/// depth that depends on the thread).
const SUBR_DEPTH_LIMIT: usize = 200;
/// Maximum items in a parsed Type 2 charstring sequence.
const SEQUENCE_LIMIT: usize = 1 << 20;
/// Maximum total subroutine calls in a single Type 2 charstring parse.
const MAX_SUBR_CALLS: usize = 100_000;

/// `TYPE2_VOCABULARY.get(key)`: keys compare by their first value (and
/// the second for an escaped command), so a mask command keeps its name.
pub(super) fn type2_name(values: &[i32]) -> Option<&'static str> {
    let first = *values.first()?;
    if first == 12 {
        return match values.get(1) {
            None => Some("escape"),
            Some(&second) => escaped_name(second),
        };
    }
    Some(match first {
        1 => "hstem",
        3 => "vstem",
        4 => "vmoveto",
        5 => "rlineto",
        6 => "hlineto",
        7 => "vlineto",
        8 => "rrcurveto",
        10 => "callsubr",
        11 => "return",
        14 => "endchar",
        18 => "hstemhm",
        19 => "hintmask",
        20 => "cntrmask",
        21 => "rmoveto",
        22 => "hmoveto",
        23 => "vstemhm",
        24 => "rcurveline",
        25 => "rlinecurve",
        26 => "vvcurveto",
        27 => "hhcurveto",
        28 => "shortint",
        29 => "callgsubr",
        30 => "vhcurveto",
        31 => "hvcurveto",
        _ => return None,
    })
}

/// The Type 2 name of an escaped (`12 x`) command.
fn escaped_name(second: i32) -> Option<&'static str> {
    Some(match second {
        3 => "and",
        4 => "or",
        5 => "not",
        9 => "abs",
        10 => "add",
        11 => "sub",
        12 => "div",
        14 => "neg",
        15 => "eq",
        18 => "drop",
        20 => "put",
        21 => "get",
        22 => "ifelse",
        23 => "random",
        24 => "mul",
        26 => "sqrt",
        27 => "dup",
        28 => "exch",
        29 => "index",
        30 => "roll",
        34 => "hflex",
        35 => "flex",
        36 => "hflex1",
        37 => "flex1",
        _ => return None,
    })
}

/// An `IndexOutOfBoundsException` (or `ArrayIndexOutOfBoundsException`).
fn out_of_bounds(what: &str) -> PdfError {
    PdfError::Runtime(format!("IndexOutOfBoundsException: {what}"))
}

/// `Type2CharStringParser`'s state.
struct Parser<'a> {
    /// `hstemCount`.
    horizontal_stems: i32,
    /// `vstemCount`.
    vertical_stems: i32,
    /// `sequence`.
    sequence: Vec<Item>,
    /// `globalSubrIndex`.
    global_subrs: Option<&'a [Vec<u8>]>,
    /// `localSubrIndex`.
    local_subrs: Option<&'a [Vec<u8>]>,
    /// Total `callsubr`/`callgsubr` invocations so far.
    subr_calls: usize,
}

/// `new Type2CharStringParser(…).parse(bytes, globalSubrIndex,
/// localSubrIndex)`.
pub(super) fn parse(
    bytes: &[u8],
    global_subrs: Option<&[Vec<u8>]>,
    local_subrs: Option<&[Vec<u8>]>,
) -> PdfResult<Vec<Item>> {
    let mut parser = Parser {
        horizontal_stems: 0,
        vertical_stems: 0,
        sequence: Vec::new(),
        global_subrs,
        local_subrs,
        subr_calls: 0,
    };
    parser.parse(bytes, 0)?;
    Ok(parser.sequence)
}

/// The subroutine bias for an `INDEX` of `count` items.
fn bias(count: usize) -> i32 {
    if count < 1240 {
        107
    } else if count < 33900 {
        1131
    } else {
        32768
    }
}

impl Parser<'_> {
    /// One level of `parse`.
    fn parse(&mut self, bytes: &[u8], depth: usize) -> PdfResult<()> {
        if depth > SUBR_DEPTH_LIMIT {
            return Err(PdfError::Undecidable(
                crate::tika::Undecidable::StackDepth,
                "Type 2 subroutines nested deeper than the port follows".to_owned(),
            ));
        }
        let local = self.local_subrs.filter(|subrs| !subrs.is_empty());
        let global = self.global_subrs.filter(|subrs| !subrs.is_empty());
        let mut input = Input::new(bytes);
        while input.has_remaining() {
            let first = input.read_unsigned_byte()?;
            match (first, local, global) {
                (10, Some(subrs), _) | (29, _, Some(subrs)) => self.call(subrs, depth)?,
                (0..=27 | 29..=31, _, _) => {
                    let command = self.read_command(first, &mut input)?;
                    self.push_item(Item::Command(command))?;
                }
                _ => {
                    let number = read_number(first, &mut input)?;
                    self.push_item(Item::Number(number))?;
                }
            }
        }
        Ok(())
    }

    /// Appends `item` to `sequence`, refusing past [`SEQUENCE_LIMIT`].
    fn push_item(&mut self, item: Item) -> PdfResult<()> {
        if self.sequence.len() >= SEQUENCE_LIMIT {
            return Err(PdfError::Undecidable(
                crate::tika::Undecidable::Heap,
                "Type 2 charstring sequence length exceeds limit".to_owned(),
            ));
        }
        self.sequence.push(item);
        Ok(())
    }

    /// `callsubr` / `callgsubr`: pops the (`Integer`) operand, parses the
    /// biased subroutine if it exists and drops a trailing `return`.
    fn call(&mut self, subrs: &[Vec<u8>], depth: usize) -> PdfResult<()> {
        if self.subr_calls >= MAX_SUBR_CALLS {
            return Err(PdfError::Undecidable(
                crate::tika::Undecidable::Hang,
                "Type 2 charstring subroutine calls exceed limit".to_owned(),
            ));
        }
        self.subr_calls += 1;
        let operand = match self.sequence.pop() {
            Some(Item::Number(Number::Integer(operand))) => operand,
            Some(_) => {
                return Err(PdfError::Runtime(
                    "ClassCastException: not an Integer".to_owned(),
                ));
            }
            None => return Err(out_of_bounds("Index -1 out of bounds for length 0")),
        };
        let number = bias(subrs.len()).wrapping_add(operand);
        let count = i32::try_from(subrs.len()).unwrap_or(i32::MAX);
        if number >= count {
            return Ok(());
        }
        let bytes = usize::try_from(number)
            .ok()
            .and_then(|index| subrs.get(index))
            .ok_or_else(|| out_of_bounds(&format!("Index {number} out of bounds")))?;
        self.parse(bytes, depth + 1)?;
        match self.sequence.last() {
            Some(Item::Command(command)) if command.values()[0] == 11 => {
                self.sequence.pop();
            }
            Some(_) => {}
            None => return Err(out_of_bounds("Index -1 out of bounds for length 0")),
        }
        Ok(())
    }

    /// `peekNumbers().size()`: the numbers at the end of the sequence.
    fn trailing_numbers(&self) -> i32 {
        let count = self
            .sequence
            .iter()
            .rev()
            .take_while(|item| matches!(item, Item::Number(_)))
            .count();
        i32::try_from(count).unwrap_or(i32::MAX)
    }

    /// `readCommand(b0, input)`: counts stems, reads an escape's second
    /// byte and a mask's bytes.
    fn read_command(&mut self, first: i32, input: &mut Input<'_>) -> PdfResult<Command> {
        if first == 1 || first == 18 {
            self.horizontal_stems += self.trailing_numbers() / 2;
        } else if matches!(first, 3 | 19 | 20 | 23) {
            self.vertical_stems += self.trailing_numbers() / 2;
        }
        if first == 12 {
            return Ok(Command::escaped(first, input.read_unsigned_byte()?));
        }
        if first == 19 || first == 20 {
            let hints = self.horizontal_stems + self.vertical_stems;
            let length = hints / 8 + i32::from(hints % 8 > 0);
            let mut values = vec![first];
            for _ in 0..length {
                values.push(input.read_unsigned_byte()?);
            }
            return Ok(Command::from_values(values));
        }
        Ok(Command::single(first))
    }
}

/// `readNumber(b0, input)`: `Integer`s, and a `Double` for the 16.16
/// form (its fraction divided by 65535, as `FontBox` does).
fn read_number(first: i32, input: &mut Input<'_>) -> PdfResult<Number> {
    Ok(match first {
        28 => Number::Integer(i32::from(input.read_short()?)),
        32..=246 => Number::Integer(first - 139),
        247..=250 => Number::Integer((first - 247) * 256 + input.read_unsigned_byte()? + 108),
        251..=254 => Number::Integer(-(first - 251) * 256 - input.read_unsigned_byte()? - 108),
        _ => {
            let value = input.read_short()?;
            let fraction = f64::from(input.read_unsigned_short()?) / 65535.0;
            Number::Double(f64::from(value) + fraction)
        }
    })
}

/// `Type2CharString.convertType1ToType2(sequence)`'s output: the Type 1
/// sequence.
pub(super) fn convert(
    sequence: &[Item],
    default_width: i32,
    nominal_width: i32,
) -> PdfResult<Vec<Item>> {
    let mut converter = Converter {
        output: Vec::new(),
        path_count: 0,
        default_width: int_to_float(default_width),
        nominal_width: int_to_float(nominal_width),
    };
    let mut numbers = Vec::new();
    for item in fold_divisions(sequence) {
        match item {
            Item::Number(number) => numbers.push(number),
            Item::Command(command) => {
                converter.handle(&numbers, &command)?;
                numbers.clear();
            }
        }
    }
    Ok(converter.output)
}

/// The `div` pre-pass: a `div` after two numbers (in the original
/// sequence) replaces the last two items with their `Float` quotient.
fn fold_divisions(sequence: &[Item]) -> Vec<Item> {
    let mut folded: Vec<Item> = Vec::with_capacity(sequence.len());
    for (index, item) in sequence.iter().enumerate() {
        if let Item::Command(command) = item
            && type2_name(command.values()) == Some("div")
            && index >= 2
            && let (Item::Number(dividend), Item::Number(divisor)) =
                (&sequence[index - 2], &sequence[index - 1])
        {
            folded.pop();
            folded.pop();
            folded.push(Item::Number(Number::Float(
                dividend.float_value() / divisor.float_value(),
            )));
            continue;
        }
        folded.push(item.clone());
    }
    folded
}

/// `Type2CharString`'s conversion state.
struct Converter {
    /// `type1Sequence`.
    output: Vec<Item>,
    /// `pathCount`.
    path_count: i32,
    /// `defWidthX`.
    default_width: f32,
    /// `nominalWidthX`.
    nominal_width: f32,
}

/// `numbers.get(index)` of a list `FontBox` indexes without checking.
fn at(numbers: &[Number], index: usize) -> PdfResult<Number> {
    numbers.get(index).copied().ok_or_else(|| {
        out_of_bounds(&format!(
            "Index {index} out of bounds for length {}",
            numbers.len()
        ))
    })
}

/// `Integer.valueOf(0)`.
const ZERO: Number = Number::Integer(0);

impl Converter {
    /// `addCommand(numbers, command)`.
    fn add(&mut self, numbers: &[Number], command: Command) {
        self.output
            .extend(numbers.iter().map(|number| Item::Number(*number)));
        self.output.push(Item::Command(command));
    }

    /// `addCommandList(split(numbers, size), command)`.
    fn add_split(&mut self, numbers: &[Number], size: usize, command: &Command) {
        for chunk in numbers.chunks_exact(size) {
            self.add(chunk, command.clone());
        }
    }

    /// `clearStack(numbers, flag)`: before anything else is written, an
    /// `hsbw` with the width (the first number plus `nominalWidthX` when
    /// the flag says it is there, else `defWidthX`); the numbers after the
    /// width.
    fn clear_stack<'a>(&mut self, numbers: &'a [Number], flag: bool) -> PdfResult<&'a [Number]> {
        if !self.output.is_empty() {
            return Ok(numbers);
        }
        let hsbw = Command::single(13);
        if flag {
            let width = at(numbers, 0)?.float_value() + self.nominal_width;
            self.add(&[Number::Float(0.0), Number::Float(width)], hsbw);
            return Ok(&numbers[1..]);
        }
        let width = self.default_width;
        self.add(&[Number::Float(0.0), Number::Float(width)], hsbw);
        Ok(numbers)
    }

    /// `markPath()`.
    fn mark_path(&mut self) {
        if self.path_count > 0 {
            self.close_path();
        }
        self.path_count += 1;
    }

    /// `closeCharString2Path()`: a `closepath` unless the last command
    /// is one.
    fn close_path(&mut self) {
        let last_is_close = match self.output.last() {
            Some(Item::Command(command)) => command.values()[0] == 9,
            _ => false,
        };
        if self.path_count > 0 && !last_is_close {
            self.add(&[], Command::single(9));
        }
    }

    /// `handleCommand(numbers, command)`.
    fn handle(&mut self, numbers: &[Number], command: &Command) -> PdfResult<()> {
        let size = numbers.len();
        match type2_name(command.values()) {
            Some("hstem" | "vstem" | "hstemhm" | "vstemhm" | "hintmask" | "cntrmask") => {
                self.clear_stack(numbers, !size.is_multiple_of(2))?;
            }
            Some(name @ ("vmoveto" | "rmoveto" | "hmoveto")) => {
                let limit = if name == "rmoveto" { 2 } else { 1 };
                let numbers = self.clear_stack(numbers, size > limit)?;
                self.mark_path();
                self.add(numbers, command.clone());
            }
            Some("rlineto") => self.add_split(numbers, 2, command),
            Some("hlineto") => self.alternating_line(numbers, true),
            Some("vlineto") => self.alternating_line(numbers, false),
            Some("rrcurveto") => self.add_split(numbers, 6, command),
            Some("endchar") => {
                let numbers = self.clear_stack(numbers, size == 5 || size == 1)?;
                self.close_path();
                if numbers.len() == 4 {
                    let mut seac = vec![ZERO];
                    seac.extend_from_slice(numbers);
                    self.add(&seac, Command::escaped(12, 6));
                } else {
                    self.add(numbers, command.clone());
                }
            }
            Some("vhcurveto") => self.alternating_curve(numbers, false),
            Some("hvcurveto") => self.alternating_curve(numbers, true),
            Some(name @ ("hflex" | "flex" | "hflex1" | "flex1")) => self.flex(name, numbers)?,
            Some("rcurveline") if size >= 2 => {
                self.add_split(&numbers[..size - 2], 6, &Command::single(8));
                self.add(&numbers[size - 2..], Command::single(5));
            }
            Some("rlinecurve") if size >= 6 => {
                self.add_split(&numbers[..size - 6], 2, &Command::single(5));
                self.add(&numbers[size - 6..], Command::single(8));
            }
            Some("rcurveline" | "rlinecurve") => {}
            Some("vvcurveto") => self.curves(numbers, false),
            Some("hhcurveto") => self.curves(numbers, true),
            _ => self.add(numbers, command.clone()),
        }
        Ok(())
    }

    /// `drawAlternatingLine`.
    fn alternating_line(&mut self, mut numbers: &[Number], mut horizontal: bool) {
        while let Some((first, rest)) = numbers.split_first() {
            self.add(&[*first], Command::single(if horizontal { 6 } else { 7 }));
            numbers = rest;
            horizontal = !horizontal;
        }
    }

    /// `drawAlternatingCurve`.
    fn alternating_curve(&mut self, mut numbers: &[Number], mut horizontal: bool) {
        while numbers.len() >= 4 {
            let last = numbers.len() == 5;
            let n = numbers;
            let tail = if last { n[4] } else { ZERO };
            let curve = if horizontal {
                [n[0], ZERO, n[1], n[2], tail, n[3]]
            } else {
                [ZERO, n[0], n[1], n[2], n[3], tail]
            };
            self.add(&curve, Command::single(8));
            numbers = &numbers[if last { 5 } else { 4 }..];
            horizontal = !horizontal;
        }
    }

    /// `drawCurve`.
    fn curves(&mut self, mut numbers: &[Number], horizontal: bool) {
        while numbers.len() >= 4 {
            let first = numbers.len() % 4 == 1;
            let n = numbers;
            let skip = usize::from(first);
            let lead = if first { n[0] } else { ZERO };
            let list = if horizontal {
                [n[skip], lead, n[skip + 1], n[skip + 2], n[skip + 3], ZERO]
            } else {
                [lead, n[skip], n[skip + 1], n[skip + 2], ZERO, n[skip + 3]]
            };
            self.add(&list, Command::single(8));
            numbers = &numbers[if first { 5 } else { 4 }..];
        }
    }

    /// `hflex`, `flex`, `hflex1` and `flex1`: two curves.
    fn flex(&mut self, name: &str, n: &[Number]) -> PdfResult<()> {
        let curve = Command::single(8);
        match name {
            "hflex" if n.len() >= 7 => {
                let back = Number::Float(-n[2].float_value());
                self.add(&[n[0], ZERO, n[1], n[2], n[3], ZERO], curve.clone());
                self.add(&[n[4], ZERO, n[5], back, n[6], ZERO], curve);
            }
            "flex" => {
                if n.len() < 12 {
                    return Err(out_of_bounds(&format!("toIndex = 12, size = {}", n.len())));
                }
                self.add(&n[0..6], curve.clone());
                self.add(&n[6..12], curve);
            }
            "hflex1" if n.len() >= 9 => {
                self.add(&[n[0], n[1], n[2], n[3], n[4], ZERO], curve.clone());
                self.add(&[n[5], ZERO, n[6], n[7], n[8], ZERO], curve);
            }
            "flex1" => self.flex1(n)?,
            _ => {}
        }
        Ok(())
    }

    /// `flex1`: the last point's other coordinate closes on the start.
    fn flex1(&mut self, n: &[Number]) -> PdfResult<()> {
        let (mut dx, mut dy) = (0_i32, 0_i32);
        for index in 0..5 {
            dx = dx.wrapping_add(at(n, index * 2)?.int_value());
            dy = dy.wrapping_add(at(n, index * 2 + 1)?.int_value());
        }
        let first = n[0..6].to_vec();
        let wider = dx.wrapping_abs() > dy.wrapping_abs();
        let last = at(n, 10)?;
        let (end_x, end_y) = if wider {
            (last, Number::Integer(dy.wrapping_neg()))
        } else {
            (Number::Integer(dx.wrapping_neg()), last)
        };
        let curve = Command::single(8);
        self.add(&first, curve.clone());
        self.add(&[n[6], n[7], n[8], n[9], end_x, end_y], curve);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{convert, parse, type2_name};
    use crate::tika::pdf::font::charstring::{Item, Number};

    #[test]
    fn width_and_mask_lengths() {
        // 100 (width) 10 20 hstem 5 hintmask(1 byte) 30 hmoveto endchar
        let bytes = [239, 149, 159, 1, 144, 19, 0xff, 169, 22, 14];
        let sequence = parse(&bytes, None, None).unwrap();
        assert_eq!(sequence.len(), 9);
        let converted = convert(&sequence, 500, 50).unwrap();
        assert_eq!(converted[1], Item::Number(Number::Float(150.0)));
        assert_eq!(type2_name(&[19, 255]), Some("hintmask"));
        assert_eq!(type2_name(&[12]), Some("escape"));
    }

    #[test]
    fn binary_tree_subroutine_chain_hits_call_limit() {
        let mut local_subrs = Vec::with_capacity(30);
        for i in 0..29_u8 {
            let next = 32 + i + 1;
            local_subrs.push(vec![next, 10, next, 10, 11]);
        }
        local_subrs.push(vec![11]);
        let charstring = [32, 10, 14];
        let err = parse(&charstring, None, Some(&local_subrs)).unwrap_err();
        assert!(
            matches!(
                err,
                crate::tika::pdf::cos::PdfError::Undecidable(crate::tika::Undecidable::Hang, _)
            ),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn subroutine_expansion_hits_sequence_limit() {
        let mut local_subrs = Vec::with_capacity(16);
        for i in 0..15_u8 {
            let next = 32 + i + 1;
            local_subrs.push(vec![next, 10, next, 10, 11]);
        }
        let mut leaf = vec![139; 100];
        leaf.push(11);
        local_subrs.push(leaf);
        let charstring = [32, 10, 14];
        let err = parse(&charstring, None, Some(&local_subrs)).unwrap_err();
        assert!(
            matches!(
                err,
                crate::tika::pdf::cos::PdfError::Undecidable(crate::tika::Undecidable::Heap, _)
            ),
            "unexpected error: {err:?}"
        );
    }
}
