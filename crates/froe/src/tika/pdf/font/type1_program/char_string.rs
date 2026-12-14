//! `FontBox`'s `Type1CharStringParser`: a decrypted Type 1 charstring as a
//! Type 1 sequence, with `callsubr` expanded in place and the
//! `callothersubr`/`pop` pairs folded the way `FontBox` folds them.

use std::collections::{HashMap, VecDeque};

use crate::tika::pdf::cos::{PdfError, PdfResult};
use crate::tika::pdf::font::charstring::{Command, Item, Number};

/// `CALLSUBR`.
const CALL_SUBR: i32 = 10;
/// `RETURN`.
const RETURN: i32 = 11;
/// `TWO_BYTE`.
const TWO_BYTE: i32 = 12;
/// `CALLOTHERSUBR`.
const CALL_OTHER_SUBR: i32 = 16;
/// `POP`.
const POP: i32 = 17;

/// How deep `callsubr` may nest before the port refuses: `FontBox`
/// recurses on the Java stack, and a subroutine that calls itself ends in
/// a `StackOverflowError` (an `Error`, which no catch on the text path
/// takes, at a depth that depends on the thread).
const SUBR_DEPTH_LIMIT: usize = 500;

/// How long a sequence may grow before the port refuses: subroutines that
/// call each other twice over grow it exponentially, which in Java ends
/// in an `OutOfMemoryError` at a size the heap decides.
const SEQUENCE_LIMIT: usize = 1 << 22;

/// Maximum total subroutine calls in a single Type 1 charstring parse.
const MAX_SUBR_CALLS: usize = 100_000;

/// The `Subrs` array: its declared size, and the entries `dup … put`
/// filled (the rest are `null`).
#[derive(Debug, Default)]
pub(crate) struct Subrs {
    /// `subrs.size()`.
    pub(crate) size: usize,
    /// The filled entries.
    pub(crate) entries: HashMap<usize, Vec<u8>>,
}

/// `DataInput` over a charstring: reads past the end fail with an
/// `EOFException`.
struct Input<'a> {
    /// `inputBuffer`.
    bytes: &'a [u8],
    /// `bufferPosition`.
    position: usize,
}

impl Input<'_> {
    /// `hasRemaining()`.
    fn has_remaining(&self) -> bool {
        self.position < self.bytes.len()
    }

    /// `readUnsignedByte()`.
    fn read_unsigned_byte(&mut self) -> PdfResult<i32> {
        let byte = self.peek_unsigned_byte(0)?;
        self.position += 1;
        Ok(byte)
    }

    /// `peekUnsignedByte(offset)`.
    fn peek_unsigned_byte(&self, offset: usize) -> PdfResult<i32> {
        self.bytes
            .get(self.position + offset)
            .map(|&byte| i32::from(byte))
            .ok_or_else(|| PdfError::Io("EOFException".to_owned()))
    }

    /// `readByte()`: never fails (and does not move at the end).
    fn skip_byte(&mut self) {
        if self.has_remaining() {
            self.position += 1;
        }
    }

    /// `readInt()`.
    fn read_int(&mut self) -> PdfResult<i32> {
        let mut value: u32 = 0;
        for _ in 0..4 {
            let byte = self.read_unsigned_byte()?;
            value = value << 8 | u32::try_from(byte).unwrap_or(0);
        }
        Ok(i32::from_be_bytes(value.to_be_bytes()))
    }
}

/// An `IndexOutOfBoundsException` of `ArrayList.remove`/`get`.
fn out_of_bounds<T>() -> PdfResult<T> {
    Err(PdfError::Runtime(
        "IndexOutOfBoundsException: Index -1 out of bounds for length 0".to_owned(),
    ))
}

/// A `ClassCastException` of an `(Integer)` cast.
fn class_cast<T>() -> PdfResult<T> {
    Err(PdfError::Runtime(
        "ClassCastException: not an Integer".to_owned(),
    ))
}

/// `sequence.remove(sequence.size() - 1)`.
fn remove_last(sequence: &mut Vec<Item>) -> PdfResult<Item> {
    match sequence.pop() {
        Some(item) => Ok(item),
        None => out_of_bounds(),
    }
}

/// `(Integer) sequence.remove(sequence.size() - 1)`.
fn remove_cast_integer(sequence: &mut Vec<Item>) -> PdfResult<i32> {
    match remove_last(sequence)? {
        Item::Number(Number::Integer(value)) => Ok(value),
        _ => class_cast(),
    }
}

/// `removeInteger(sequence)`: an integer, or the integer quotient of a
/// `div`.
fn remove_integer(sequence: &mut Vec<Item>) -> PdfResult<i32> {
    match remove_last(sequence)? {
        Item::Number(Number::Integer(value)) => Ok(value),
        Item::Number(_) => class_cast(),
        Item::Command(command) => {
            if command.values().first() == Some(&TWO_BYTE) {
                let Some(&second) = command.values().get(1) else {
                    return Err(PdfError::Runtime(
                        "ArrayIndexOutOfBoundsException: Index 1 out of bounds for length 1"
                            .to_owned(),
                    ));
                };
                if second == TWO_BYTE {
                    let divisor = remove_cast_integer(sequence)?;
                    let dividend = remove_cast_integer(sequence)?;
                    if divisor == 0 {
                        return Err(PdfError::Runtime(
                            "ArithmeticException: / by zero".to_owned(),
                        ));
                    }
                    return Ok(dividend.wrapping_div(divisor));
                }
            }
            Err(PdfError::Io(format!(
                "Unexpected char string command: {:?}",
                command.values()
            )))
        }
    }
}

/// `new Type1CharStringParser(…).parse(bytes, subrs)`.
pub(crate) fn parse(bytes: &[u8], subrs: &Subrs) -> PdfResult<Vec<Item>> {
    let mut sequence = Vec::new();
    let mut subr_calls = 0;
    parse_into(bytes, subrs, &mut sequence, 0, &mut subr_calls)?;
    Ok(sequence)
}

/// `parse(bytes, subrs, sequence)`.
fn parse_into(
    bytes: &[u8],
    subrs: &Subrs,
    sequence: &mut Vec<Item>,
    depth: usize,
    subr_calls: &mut usize,
) -> PdfResult<()> {
    let mut input = Input { bytes, position: 0 };
    while input.has_remaining() {
        if sequence.len() > SEQUENCE_LIMIT {
            return Err(PdfError::Undecidable(
                crate::tika::Undecidable::Heap,
                "a Type 1 charstring whose subroutines expand beyond what the port follows"
                    .to_owned(),
            ));
        }
        let first = input.read_unsigned_byte()?;
        if first == CALL_SUBR {
            call_subr(subrs, sequence, depth, subr_calls)?;
        } else if first == TWO_BYTE && input.peek_unsigned_byte(0)? == CALL_OTHER_SUBR {
            input.skip_byte();
            call_other_subr(&mut input, sequence)?;
        } else if first <= 31 {
            sequence.push(Item::Command(read_command(&mut input, first)?));
        } else {
            sequence.push(Item::Number(Number::Integer(read_number(
                &mut input, first,
            )?)));
        }
    }
    Ok(())
}

/// `callsubr`: expands the subroutine in place (dropping its `return`),
/// or drops the integers before an operand out of range.
fn call_subr(
    subrs: &Subrs,
    sequence: &mut Vec<Item>,
    depth: usize,
    subr_calls: &mut usize,
) -> PdfResult<()> {
    if *subr_calls >= MAX_SUBR_CALLS {
        return Err(PdfError::Undecidable(
            crate::tika::Undecidable::Hang,
            "Type 1 charstring subroutine calls exceed limit".to_owned(),
        ));
    }
    *subr_calls += 1;
    let Item::Number(Number::Integer(operand)) = remove_last(sequence)? else {
        return Ok(());
    };
    match usize::try_from(operand) {
        Ok(index) if index < subrs.size => {
            let Some(subr) = subrs.entries.get(&index) else {
                return Err(PdfError::Runtime(
                    "NullPointerException: undefined subroutine".to_owned(),
                ));
            };
            if depth >= SUBR_DEPTH_LIMIT {
                return Err(PdfError::Undecidable(
                    crate::tika::Undecidable::StackDepth,
                    "Type 1 subroutines nested deeper than the port follows".to_owned(),
                ));
            }
            parse_into(subr, subrs, sequence, depth + 1, subr_calls)?;
            match sequence.last() {
                Some(Item::Command(command)) if command.values().first() == Some(&RETURN) => {
                    sequence.pop();
                }
                Some(_) => {}
                None => return out_of_bounds(),
            }
        }
        _ => loop {
            match sequence.last() {
                Some(Item::Number(Number::Integer(_))) => {
                    sequence.pop();
                }
                Some(_) => break,
                None => return out_of_bounds(),
            }
        },
    }
    Ok(())
}

/// `callothersubr` and the `pop`s after it.
fn call_other_subr(input: &mut Input<'_>, sequence: &mut Vec<Item>) -> PdfResult<()> {
    let number = remove_cast_integer(sequence)?;
    let arguments = remove_cast_integer(sequence)?;
    let mut results: VecDeque<i32> = VecDeque::new();
    match number {
        0 => {
            results.push_front(remove_integer(sequence)?);
            results.push_front(remove_integer(sequence)?);
            remove_last(sequence)?;
            sequence.push(Item::Number(Number::Integer(0)));
            sequence.push(Item::Command(Command::escaped(TWO_BYTE, CALL_OTHER_SUBR)));
        }
        1 => {
            sequence.push(Item::Number(Number::Integer(1)));
            sequence.push(Item::Command(Command::escaped(TWO_BYTE, CALL_OTHER_SUBR)));
        }
        3 => results.push_front(remove_integer(sequence)?),
        _ => {
            for _ in 0..arguments {
                results.push_front(remove_integer(sequence)?);
            }
        }
    }
    while input.peek_unsigned_byte(0)? == TWO_BYTE && input.peek_unsigned_byte(1)? == POP {
        input.skip_byte();
        input.skip_byte();
        let Some(result) = results.pop_front() else {
            return Err(PdfError::Runtime("NoSuchElementException".to_owned()));
        };
        sequence.push(Item::Number(Number::Integer(result)));
    }
    Ok(())
}

/// `readCommand(input, b0)`.
fn read_command(input: &mut Input<'_>, first: i32) -> PdfResult<Command> {
    if first == TWO_BYTE {
        let second = input.read_unsigned_byte()?;
        return Ok(Command::escaped(first, second));
    }
    Ok(Command::single(first))
}

/// `readNumber(input, b0)`.
fn read_number(input: &mut Input<'_>, first: i32) -> PdfResult<i32> {
    Ok(match first {
        32..=246 => first - 139,
        247..=250 => (first - 247) * 256 + input.read_unsigned_byte()? + 108,
        251..=254 => -(first - 251) * 256 - input.read_unsigned_byte()? - 108,
        _ => input.read_int()?,
    })
}

#[cfg(test)]
mod tests {
    use super::{Subrs, parse};
    use crate::tika::pdf::cos::PdfError;
    use crate::tika::pdf::font::charstring::{Command, Item, Number};

    fn number(value: i32) -> Item {
        Item::Number(Number::Integer(value))
    }

    #[test]
    fn numbers_commands_and_subroutines() {
        let mut subrs = Subrs {
            size: 3,
            ..Subrs::default()
        };
        subrs.entries.insert(0, vec![139 + 7, 11]);
        let sequence = parse(
            &[139, 247, 0, 251, 0, 255, 0, 1, 0, 0, 139, 10, 13, 12, 7],
            &subrs,
        )
        .unwrap();
        assert_eq!(
            sequence,
            vec![
                number(0),
                number(108),
                number(-108),
                number(65536),
                number(7),
                Item::Command(Command::single(13)),
                Item::Command(Command::escaped(12, 7)),
            ]
        );
        assert!(matches!(
            parse(&[140, 10], &subrs),
            Err(PdfError::Runtime(_))
        ));
        assert!(matches!(
            parse(&[139, 140, 141, 10], &subrs),
            Err(PdfError::Runtime(_))
        ));
        assert!(matches!(parse(&[12], &subrs), Err(PdfError::Io(_))));
    }

    #[test]
    fn other_subroutines_fold_into_pops() {
        let subrs = Subrs::default();
        let sequence = parse(&[150, 151, 141, 144, 12, 16, 12, 17, 12, 17, 13], &subrs).unwrap();
        assert_eq!(
            sequence,
            vec![number(11), number(12), Item::Command(Command::single(13))]
        );
        assert!(matches!(
            parse(&[150, 151, 141, 142, 12, 16], &subrs),
            Err(PdfError::Io(_))
        ));
    }

    #[test]
    fn binary_subr_dag_hits_call_limit() {
        let mut subrs = Subrs {
            size: 40,
            ..Subrs::default()
        };
        for i in 0..39_u8 {
            let next = 139 + i + 1;
            subrs
                .entries
                .insert(usize::from(i), vec![next, 10, next, 10, 11]);
        }
        subrs.entries.insert(39, vec![11]);
        assert!(matches!(
            parse(&[139, 10], &subrs),
            Err(PdfError::Undecidable(crate::tika::Undecidable::Hang, _))
        ));
    }
}
