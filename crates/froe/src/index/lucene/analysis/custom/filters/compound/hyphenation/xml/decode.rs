//! The byte-to-character readers of the image's Xerces: its own
//! `UTF8Reader`, `UTF16Reader`, `UCSReader` and `ASCIIReader` (with their
//! error messages), and the JDK's `InputStreamReader` for every other
//! encoding, through [`JavaCharsets`].
//!
//! An entity is decoded whole, up to its reader's first error; where the
//! error surfaces — the `UTF8Reader` hands out the characters before a
//! malformed sequence and fails on the next read; the eager errors
//! (`ASCIIReader`'s, the `UTF16Reader`'s odd last byte, the `UTF8Reader`'s
//! surrogate bits) fail the read that meets them, losing what it decoded —
//! follows the reads Xerces' entity buffer asks for (`super::reads`).
//! The JDK's readers raise nothing (malformed input becomes U+FFFD), but
//! their reads are followed too (`super::jdk_reader`): where they cut the
//! stream shows in the name limit's length, and `x-JISAutoDetect` decodes
//! as the read meeting its first non-ASCII byte decides.

use super::super::super::super::super::charsets::{CharsetLookup, JavaCharsets, JavaDecoder};
use crate::java_charset::Charset;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;

/// `Entity.ScannedEntity.DEFAULT_XMLDECL_BUFFER_SIZE`: the first unbuffered
/// read before the declaration is read.
const DECLARATION_CHUNK: usize = 28;

/// A byte order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ByteOrder {
    /// Big-endian.
    Big,
    /// Little-endian.
    Little,
}

/// The reader an entity is read with.
pub(crate) enum Reader {
    /// Xerces' `UTF8Reader`.
    Utf8,
    /// Xerces' `UTF16Reader`.
    Utf16(ByteOrder),
    /// Xerces' `UCSReader`: two or four bytes a character, cut to 16 bits.
    Ucs {
        /// Four bytes a character rather than two.
        four: bool,
        /// The byte order.
        order: ByteOrder,
    },
    /// Xerces' `ASCIIReader`.
    Ascii,
    /// `InputStreamReader` in a JDK charset: its whole-stream decoder, and
    /// the image's charset, whose reads `super::reads` follows (`None` for
    /// a stand-in set of charsets).
    Java(Box<dyn JavaDecoder>, Option<Charset>),
}

/// A reader error and where it is.
#[derive(Clone, Debug)]
pub(super) struct ReaderError {
    /// `MalformedByteSequenceException`'s message.
    pub(super) message: String,
    /// The offset of the offending byte sequence.
    pub(super) byte: usize,
    /// Whether the read meeting it fails at once.
    pub(super) eager: bool,
}

/// What a reader decoded: the characters, the byte offset each starts at,
/// and the error ending them.
pub(super) struct Decoded {
    /// The decoded UTF-16 units; a UCS-2 stream's odd last byte makes a
    /// last unit that its last read completes (`super::reads`).
    pub(super) units: Vec<u16>,
    /// The offset of the first byte of each unit's sequence (the two units
    /// of a pair share it), then the offset after the last.
    pub(super) starts: Vec<usize>,
    /// The error after [`Decoded::units`].
    pub(super) error: Option<ReaderError>,
}

/// How Xerces reads the entity's bytes before chunks may be read.
#[derive(Clone, Copy, Debug)]
pub(super) struct ReadPlan {
    /// The bytes the `RewindableInputStream` holds from the encoding
    /// sniffing, after any byte order mark: the first read returns them.
    pub(super) buffered: usize,
    /// Whether this is an entity's first reader, whose reads stay small
    /// until the declaration is read: 28 bytes, then byte by byte.
    pub(super) opening: bool,
    /// Whether the input source named the encoding: the entity then reads
    /// in chunks from the start (`ScannedEntity.mayReadChunks`), the
    /// stream's first read still 28 bytes. Only the JDK's reader, which
    /// asks the stream what is `available()`, reads differently for it.
    pub(super) chunked: bool,
}

/// The byte where the read that meets an eager error at `byte` starts,
/// among the reads before chunks may be read; `None` past them.
fn failing_read(byte: usize, plan: ReadPlan, declaration_end: Option<usize>) -> Option<usize> {
    if byte < plan.buffered {
        return Some(0);
    }
    let mut start = plan.buffered;
    if plan.opening {
        if byte < start + DECLARATION_CHUNK {
            return Some(start);
        }
        start += DECLARATION_CHUNK;
        if declaration_end.is_some_and(|end| end > start && byte < end) {
            return Some(byte);
        }
    }
    None
}

/// How many units the version detector, which reads ahead of the scanner
/// in the first reads, sees: those before an eager error's read there.
pub(super) fn detector_view(
    decoded: &Decoded,
    plan: ReadPlan,
    declaration_end: Option<usize>,
) -> usize {
    let Some(error) = decoded.error.as_ref().filter(|error| error.eager) else {
        return decoded.units.len();
    };
    failing_read(error.byte, plan, declaration_end).map_or(decoded.units.len(), |read| {
        decoded
            .starts
            .iter()
            .take_while(|&&start| start < read)
            .count()
    })
}

/// Decodes all of `bytes` with `reader`, up to its first error.
pub(super) fn decode(bytes: &[u8], reader: &Reader) -> Decoded {
    match reader {
        Reader::Utf8 => decode_utf8(bytes),
        Reader::Utf16(order) => decode_utf16(bytes, *order),
        Reader::Ucs { four, order } => decode_ucs(bytes, *four, *order),
        Reader::Ascii => decode_ascii(bytes),
        Reader::Java(decoder, charset) => decode_java(bytes, decoder.as_ref(), *charset),
    }
}

/// What decoding the carried first bytes of a larger file gives: the
/// characters before the cut (a sequence the cut splits is not an error),
/// and the file's first eager `UTF8Reader` failure past the cut, at
/// `eager` with its message, if nothing fails before.
///
/// # Panics
///
/// If `reader` is not `UTF8Reader`, which cannot be: `ImageFiles` carries
/// a file whose first bytes select another reader whole up to 64 KiB, and
/// none is larger; no partly carried file holds markup before its stop,
/// so none begins with a text declaration naming another encoding
/// (`super::sweep::partly_carried_resources_hold_no_markup_before_their_stop`).
pub(super) fn decode_carried(
    bytes: &[u8],
    reader: &Reader,
    eager: Option<(usize, String)>,
) -> Decoded {
    assert!(
        matches!(reader, Reader::Utf8),
        "a partly carried file is read with UTF8Reader"
    );
    let mut decoded = decode_utf8(bytes);
    if decoded
        .error
        .as_ref()
        .is_some_and(|error| !error.eager && error.byte + 4 > bytes.len())
    {
        decoded.error = None;
    }
    if decoded.error.is_none()
        && let Some((byte, message)) = eager
    {
        decoded.error = Some(ReaderError {
            message,
            byte,
            eager: true,
        });
    }
    decoded
}
/// `InputStreamReader`: no error, and no offsets but for single-byte
/// charsets, where they are the units'.
fn decode_java(bytes: &[u8], decoder: &dyn JavaDecoder, charset: Option<Charset>) -> Decoded {
    let units = charset
        .and_then(|charset| redecoded(charset, bytes))
        .unwrap_or_else(|| decoder.decode(bytes));
    let starts = (0..=units.len()).map(|at| at.min(bytes.len())).collect();
    Decoded {
        units,
        starts,
        error: None,
    }
}

fn decode_ascii(bytes: &[u8]) -> Decoded {
    let good = bytes.iter().take_while(|byte| byte.is_ascii()).count();
    Decoded {
        units: bytes[..good].iter().map(|&byte| u16::from(byte)).collect(),
        starts: (0..=good).collect(),
        error: bytes.get(good).map(|&byte| ReaderError {
            message: format!("Byte \"{byte}\" is not a member of the (7-bit) ASCII character set."),
            byte: good,
            eager: true,
        }),
    }
}

fn unit_of(pair: [u8; 2], order: ByteOrder) -> u16 {
    match order {
        ByteOrder::Big => u16::from_be_bytes(pair),
        ByteOrder::Little => u16::from_le_bytes(pair),
    }
}

/// `UTF16Reader`: units as they are, an odd last byte failing its read.
fn decode_utf16(bytes: &[u8], order: ByteOrder) -> Decoded {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| unit_of(*pair, order))
        .collect();
    let starts = (0..=units.len()).map(|unit| unit * 2).collect();
    let error = (!bytes.len().is_multiple_of(2)).then(|| ReaderError {
        message: "Expected byte 2 of 2-byte UTF-8 sequence.".to_owned(),
        byte: bytes.len() - 1,
        eager: true,
    });
    Decoded {
        units,
        starts,
        error,
    }
}

/// `UCSReader`: each character cut to its low 16 bits, a short UCS-4 one
/// padded with zero bytes; UCS-2's odd last byte makes a placeholder unit,
/// which the byte its buffer holds after it completes once read.
fn decode_ucs(bytes: &[u8], four: bool, order: ByteOrder) -> Decoded {
    let width = if four { 4 } else { 2 };
    let mut padded = bytes.to_vec();
    while !padded.len().is_multiple_of(width) {
        padded.push(0);
    }
    let units: Vec<u16> = padded
        .chunks_exact(width)
        .map(|chunk| {
            let low_pair = match (four, order) {
                (true, ByteOrder::Big) => [chunk[2], chunk[3]],
                (true, ByteOrder::Little) | (false, _) => [chunk[0], chunk[1]],
            };
            unit_of(low_pair, order)
        })
        .collect();
    let starts = (0..=units.len())
        .map(|unit| (unit * width).min(bytes.len()))
        .collect();
    Decoded {
        units,
        starts,
        error: None,
    }
}

fn invalid_byte(position: usize, count: usize) -> String {
    format!("Invalid byte {position} of {count}-byte UTF-8 sequence.")
}

fn expected_byte(position: usize, count: usize) -> String {
    format!("Expected byte {position} of {count}-byte UTF-8 sequence.")
}

/// `UTF8Reader`: errors surface on the read after the good characters,
/// the surrogate bits' at once.
fn decode_utf8(bytes: &[u8]) -> Decoded {
    let mut units = Vec::with_capacity(bytes.len());
    let mut starts = Vec::with_capacity(bytes.len() + 1);
    let mut at = 0;
    while at < bytes.len() {
        match utf8_sequence(&bytes[at..]) {
            Ok((point, length)) => {
                let before = units.len();
                super::super::super::super::super::jdk_character::push_code_point(
                    &mut units, point,
                );
                starts.extend(std::iter::repeat_n(at, units.len() - before));
                at += length;
            }
            Err((message, eager)) => {
                starts.push(at);
                return Decoded {
                    units,
                    starts,
                    error: Some(ReaderError {
                        message,
                        byte: at,
                        eager,
                    }),
                };
            }
        }
    }
    starts.push(at);
    Decoded {
        units,
        starts,
        error: None,
    }
}

fn continuation(
    bytes: &[u8],
    index: usize,
    count: usize,
    extra: impl Fn(u8) -> bool,
) -> Result<u32, (String, bool)> {
    let Some(&byte) = bytes.get(index) else {
        return Err((expected_byte(index + 1, count), false));
    };
    if byte & 0xC0 != 0x80 || extra(byte) {
        return Err((invalid_byte(index + 1, count), false));
    }
    Ok(u32::from(byte & 0x3F))
}

/// One sequence at the start of `bytes`: its code point and length, or
/// the error and whether it is eager.
fn utf8_sequence(bytes: &[u8]) -> Result<(u32, usize), (String, bool)> {
    let lead = bytes[0];
    if lead < 0x80 {
        return Ok((u32::from(lead), 1));
    }
    if lead & 0xE0 == 0xC0 && lead & 0x1E != 0 {
        let second = continuation(bytes, 1, 2, |_| false)?;
        return Ok(((u32::from(lead & 0x1F) << 6) | second, 2));
    }
    if lead & 0xF0 == 0xE0 {
        let second = continuation(bytes, 1, 3, |byte| {
            (lead == 0xED && byte >= 0xA0) || (lead.trailing_zeros() >= 4 && byte & 0x20 == 0)
        })?;
        let third = continuation(bytes, 2, 3, |_| false)?;
        return Ok(((u32::from(lead & 0x0F) << 12) | (second << 6) | third, 3));
    }
    if lead & 0xF8 == 0xF0 {
        let second = continuation(bytes, 1, 4, |byte| {
            byte & 0x30 == 0 && lead.trailing_zeros() >= 3
        })?;
        let third = continuation(bytes, 2, 4, |_| false)?;
        let fourth = continuation(bytes, 3, 4, |_| false)?;
        let planes = ((u32::from(lead) << 2) & 0x1C) | ((second >> 4) & 0x03);
        if planes > 0x10 {
            return Err((
                format!(
                    "High surrogate bits in UTF-8 sequence must not exceed 0x10 but found 0x{planes:x}."
                ),
                true,
            ));
        }
        let point = (u32::from(lead & 0x07) << 18) | (second << 12) | (third << 6) | fourth;
        return Ok((point, 4));
    }
    Err((invalid_byte(1, 1), false))
}

/// The reader for a name `InputStreamReader` takes, or the exception.
/// `x-JISAutoDetect`, which the set of charsets leaves undecided because
/// its decoder depends on where the reads cut the stream, is read here:
/// `super::reads` follows Xerces' reads, and a parse whose reads chose
/// another decoder than the one this run used is run again with what they
/// chose ([`redecoded`], [`remember`]).
pub(super) fn java_reader(
    charsets: &dyn JavaCharsets,
    name: &str,
) -> Result<Reader, JavaReaderError> {
    let charset = Charset::for_name(name);
    match charsets.lookup(name) {
        CharsetLookup::Decoder(decoder) => Ok(Reader::Java(decoder, charset)),
        CharsetLookup::Undecidable(_)
            if charset.is_some_and(|charset| charset.name() == CUT_DEPENDENT) =>
        {
            let charset = charset.unwrap_or_else(|| unreachable!("checked above"));
            Ok(Reader::Java(Box::new(charset), Some(charset)))
        }
        CharsetLookup::Missing => Err(JavaReaderError::Missing),
        CharsetLookup::Undecidable(reason) => Err(JavaReaderError::Undecidable(reason)),
    }
}

/// The charset whose decoding depends on the reads' cuts.
pub(super) const CUT_DEPENDENT: &str = "x-JISAutoDetect";

/// The bytes a cut-dependent reader read and the characters its reads
/// gave, by the reader's occurrence: the how-manieth such reader the parse
/// opened.
type Decodings = HashMap<usize, (Vec<u8>, Vec<u16>)>;

thread_local! {
    /// What Xerces' reads made of each cut-dependent reader's stream in an
    /// earlier run of the parse under way.
    static REDECODED: RefCell<Decodings> = RefCell::new(HashMap::new());
    /// How many cut-dependent readers this run opened.
    static OPENED: Cell<usize> = const { Cell::new(0) };
}

/// The characters an earlier run's reads gave for the cut-dependent reader
/// about to open over `bytes`: decoding comes before its model opens it
/// ([`open_occurrence`]), so it is the occurrence after those opened.
fn redecoded(charset: Charset, bytes: &[u8]) -> Option<Vec<u16>> {
    if charset.name() != CUT_DEPENDENT {
        return None;
    }
    let occurrence = OPENED.with(Cell::get);
    REDECODED.with(|map| {
        map.borrow()
            .get(&occurrence)
            .filter(|(read, _)| read == bytes)
            .map(|(_, units)| units.clone())
    })
}

/// Counts a cut-dependent reader the parse opens: its occurrence.
pub(super) fn open_occurrence() -> usize {
    OPENED.with(|opened| {
        let occurrence = opened.get();
        opened.set(occurrence + 1);
        occurrence
    })
}

/// Keeps what the reads of the cut-dependent reader `occurrence` gave over
/// `bytes`, for the next run.
///
/// # Panics
///
/// If this run already decoded that reader as its reads give, which cannot
/// be: a reader's reads diverge only from characters other than the ones
/// this run decoded it with ([`redecoded`]), so what they gave differs from
/// what was kept. The runs therefore settle: up to the first reader whose
/// reads diverge, a run is Java's parse (every earlier reader read as its
/// reads give, the same readers opened in the same order), so the next run
/// reads that reader as Java does and diverges, if at all, at a later one;
/// a parse opens finitely many readers.
pub(super) fn remember(occurrence: usize, bytes: &[u8], units: Vec<u16>) {
    REDECODED.with(|map| {
        let mut map = map.borrow_mut();
        let previous = map.insert(occurrence, (bytes.to_vec(), units));
        assert!(
            previous.as_ref() != map.get(&occurrence),
            "a cut-dependent reader's reads diverge only from the characters this run decoded it with"
        );
    });
}

/// Starts a run of the parse: no cut-dependent reader opened yet.
pub(super) fn start_run() {
    OPENED.with(|opened| opened.set(0));
}

/// Forgets what earlier parses' reads gave.
pub(super) fn forget() {
    REDECODED.with(|map| map.borrow_mut().clear());
    start_run();
}

/// Why `InputStreamReader` gave no reader.
pub(super) enum JavaReaderError {
    /// `UnsupportedEncodingException`.
    Missing,
    /// A charset whose decoding the port cannot decide: the reason.
    Undecidable(String),
}

#[cfg(test)]
mod tests {
    use super::{CUT_DEPENDENT, forget, open_occurrence, redecoded, remember, start_run};
    use crate::java_charset::Charset;

    /// Two readers over the same bytes whose reads decide differently keep
    /// their own characters: the runs settle where a key by bytes would
    /// make them alternate.
    #[test]
    fn each_cut_dependent_reader_keeps_what_its_reads_gave() {
        let charset = Charset::for_name(CUT_DEPENDENT).expect("the image's charset");
        forget();
        remember(0, b"same", vec![1]);
        remember(1, b"same", vec![2]);
        start_run();
        assert_eq!(redecoded(charset, b"same"), Some(vec![1]));
        assert_eq!(open_occurrence(), 0);
        assert_eq!(redecoded(charset, b"same"), Some(vec![2]));
        assert_eq!(open_occurrence(), 1);
        assert_eq!(redecoded(charset, b"same"), None);
        forget();
    }

    #[test]
    #[should_panic(expected = "diverge only from the characters this run decoded it with")]
    fn a_reader_whose_reads_gave_what_it_was_decoded_with_cannot_diverge() {
        forget();
        remember(0, b"same", vec![1]);
        remember(0, b"same", vec![1]);
    }
}
