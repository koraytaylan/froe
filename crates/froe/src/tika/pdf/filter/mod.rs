//! `PDFBox` 2.0.35's stream filters (`org.apache.pdfbox.filter`) and the
//! chaining `COSStream.createInputStream` does through `COSInputStream`.
//!
//! - [`decode_stream`]: `COSStream.createInputStream()` — the `/Filter`
//!   name or array resolved by `FilterFactory`, duplicates dropped (the
//!   factory hands out one instance per filter, so `/Fl` and
//!   `/FlateDecode` are the same filter), then each filter in turn with its
//!   index into `/DecodeParms`.
//! - `decode` (tests only): one filter, as `Filter.decode(in, out,
//!   dictionary, 0)`.
//!
//! Ported: `FlateDecode` (over [`crate::zlib::Inflater`]), `LZWDecode`,
//! `ASCIIHexDecode`, `ASCII85Decode`, `RunLengthDecode`, the predictors,
//! `Crypt` (only the identity filter, as in `PDFBox`), `CCITTFaxDecode`.
//!
//! The text path never decodes an image (`DrawObject` returns early for an
//! image `XObject`, inline images are only tokenised, Tika's
//! `extractInlineImages` is off), but any other stream — page contents, a
//! form, a font, a `CMap`, XMP — may name an image filter, and then
//! `createInputStream` runs it:
//! - `JPXDecode` and `JBIG2Decode` throw `MissingImageReaderException`
//!   before reading: the image has no JPEG 2000 or JBIG2 `ImageIO` reader.
//! - `DCTDecode` hands the bytes to the JDK's libjpeg reader; the port
//!   answers its "Not a JPEG file" failure and refuses
//!   ([`PdfError::Unsupported`]) what libjpeg would parse (see [`dct`]).
//!
//! Outputs beyond [`MAXIMUM_DECODED`] (the JVM's heap would decide:
//! [`Undecidable::Heap`]) and a TIFF predictor over empty rows (`PDFBox`
//! loops forever: [`Undecidable::Hang`]) are decided refusals.
//! That loop is reachable: a 721-byte PDF whose page content is
//! `/FlateDecode` with `/Predictor 2 /Columns 0` never finishes
//! `PDFTextStripper`. Oak extracts a binary of at most 16384 bytes
//! (`oak.search.smallBinary`) in the committing thread without a timeout,
//! so the commit hangs; a larger one runs on the extraction pool and gets
//! `TextExtractionError` after `oak.extraction.timeoutSeconds` (60).

mod ascii;
mod ccitt;
mod flate;
mod lzw;
mod predictor;
#[cfg(test)]
mod tests;

use crate::tika::Undecidable;
use crate::tika::pdf::cos::{Dictionary, Object, Objects, PdfError, PdfResult, Stream};
use predictor::Sink;

/// The largest decoded stream (and predictor row) the port produces;
/// beyond it the JVM's heap, not `PDFBox`, decides the outcome.
pub(crate) const MAXIMUM_DECODED: usize = 256 << 20;

/// A decided refusal ([`Undecidable::Heap`]) when `length` is beyond
/// [`MAXIMUM_DECODED`].
fn check_size(length: usize) -> PdfResult<()> {
    if length > MAXIMUM_DECODED {
        return Err(heap(&format!(
            "a decoded stream beyond {MAXIMUM_DECODED} bytes"
        )));
    }
    Ok(())
}

/// The decided refusal for an allocation only the JVM's heap decides.
fn heap(what: &str) -> PdfError {
    PdfError::Undecidable(Undecidable::Heap, format!("{what}: the JVM heap decides"))
}

/// The filter instances `FilterFactory` holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Filter {
    /// `FlateFilter` (`/FlateDecode`, `/Fl`).
    Flate,
    /// `DCTFilter` (`/DCTDecode`, `/DCT`).
    Dct,
    /// `CCITTFaxFilter` (`/CCITTFaxDecode`, `/CCF`).
    CcittFax,
    /// `LZWFilter` (`/LZWDecode`, `/LZW`).
    Lzw,
    /// `ASCIIHexFilter` (`/ASCIIHexDecode`, `/AHx`).
    AsciiHex,
    /// `ASCII85Filter` (`/ASCII85Decode`, `/A85`).
    Ascii85,
    /// `RunLengthDecodeFilter` (`/RunLengthDecode`, `/RL`).
    RunLength,
    /// `CryptFilter` (`/Crypt`).
    Crypt,
    /// `JPXFilter` (`/JPXDecode`).
    Jpx,
    /// `JBIG2Filter` (`/JBIG2Decode`).
    Jbig2,
}

/// `FilterFactory.getFilter(COSName)`.
fn filter_named(name: &str) -> PdfResult<Filter> {
    Ok(match name {
        "FlateDecode" | "Fl" => Filter::Flate,
        "DCTDecode" | "DCT" => Filter::Dct,
        "CCITTFaxDecode" | "CCF" => Filter::CcittFax,
        "LZWDecode" | "LZW" => Filter::Lzw,
        "ASCIIHexDecode" | "AHx" => Filter::AsciiHex,
        "ASCII85Decode" | "A85" => Filter::Ascii85,
        "RunLengthDecode" | "RL" => Filter::RunLength,
        "Crypt" => Filter::Crypt,
        "JPXDecode" => Filter::Jpx,
        "JBIG2Decode" => Filter::Jbig2,
        _ => return Err(PdfError::Io(format!("Invalid filter: COSName{{{name}}}"))),
    })
}

/// The Java class of a COS object, for `PDFBox` messages.
fn class_name(object: &Object) -> &'static str {
    match object {
        Object::Null => "org.apache.pdfbox.cos.COSNull",
        Object::Boolean(_) => "org.apache.pdfbox.cos.COSBoolean",
        Object::Integer(_) => "org.apache.pdfbox.cos.COSInteger",
        Object::Real(_) => "org.apache.pdfbox.cos.COSFloat",
        Object::Name(_) => "org.apache.pdfbox.cos.COSName",
        Object::String(_) => "org.apache.pdfbox.cos.COSString",
        Object::Array(_) => "org.apache.pdfbox.cos.COSArray",
        Object::Dictionary(_) => "org.apache.pdfbox.cos.COSDictionary",
        Object::Stream(_) => "org.apache.pdfbox.cos.COSStream",
        Object::Reference(_) => "org.apache.pdfbox.cos.COSObject",
    }
}

/// `COSStream.getFilterList()`: `/Filter` resolved; a name, an array of
/// direct names (an element that is anything else, a reference included,
/// is "Forbidden"), or no filters at all.
fn filter_list(dictionary: &Dictionary, objects: &Objects) -> PdfResult<Vec<Filter>> {
    match objects.lookup(dictionary, "Filter")? {
        Some(Object::Name(name)) => Ok(vec![filter_named(&name)?]),
        Some(Object::Array(array)) => array
            .iter()
            .map(|element| match element {
                Object::Name(name) => filter_named(name),
                other => Err(PdfError::Io(format!(
                    "Forbidden type in filter array: {}",
                    class_name(other)
                ))),
            })
            .collect(),
        _ => Ok(Vec::new()),
    }
}

/// A filter's decode parameters, references resolved on access.
pub(crate) struct DecodeParameters<'a> {
    /// The dictionary `getDecodeParams` returned (`None`: a new, empty one).
    dictionary: Option<Dictionary>,
    /// The document's objects.
    objects: &'a Objects,
}

impl DecodeParameters<'_> {
    /// `COSDictionary.getInt(key, default)`: a number's `intValue`, else
    /// the default.
    fn int(&self, key: &str, default: i32) -> PdfResult<i32> {
        let Some(dictionary) = &self.dictionary else {
            return Ok(default);
        };
        Ok(self
            .objects
            .lookup(dictionary, key)?
            .and_then(|value| value.as_i32())
            .unwrap_or(default))
    }
}

/// `COSDictionary.getDictionaryObject(first, second)`.
fn lookup_either(
    dictionary: &Dictionary,
    first: &str,
    second: &str,
    objects: &Objects,
) -> PdfResult<Option<Object>> {
    match objects.lookup(dictionary, first)? {
        Some(value) => Ok(Some(value)),
        None => objects.lookup(dictionary, second),
    }
}

/// `Filter.getDecodeParams(dictionary, index)`: `/DP` or `/DecodeParms`
/// when `/F` or `/Filter` is a name and it is a dictionary (a stream
/// counts), or the array element at `index` when both are arrays; an
/// empty dictionary otherwise.
fn decode_parameters<'a>(
    dictionary: &Dictionary,
    index: usize,
    objects: &'a Objects,
) -> PdfResult<DecodeParameters<'a>> {
    let filter = lookup_either(dictionary, "F", "Filter", objects)?;
    let parameters = lookup_either(dictionary, "DP", "DecodeParms", objects)?;
    let found = match (&filter, &parameters) {
        (Some(Object::Name(_)), Some(value)) => value.as_dictionary().cloned(),
        (Some(Object::Array(_)), Some(Object::Array(array))) => match array.get(index) {
            Some(element) => objects.resolve(element)?.as_dictionary().cloned(),
            None => None,
        },
        _ => None,
    };
    Ok(DecodeParameters {
        dictionary: found,
        objects,
    })
}

/// `filter.decode(in, out, dictionary, index)`.
fn apply(
    filter: Filter,
    encoded: &[u8],
    dictionary: &Dictionary,
    index: usize,
    objects: &Objects,
) -> PdfResult<Vec<u8>> {
    match filter {
        Filter::Flate => {
            let mut sink = Sink::new(&decode_parameters(dictionary, index, objects)?)?;
            flate::decompress(encoded, &mut sink)?;
            Ok(sink.into_output())
        }
        Filter::Lzw => {
            let parameters = decode_parameters(dictionary, index, objects)?;
            let early_change = parameters.int("EarlyChange", 1)? != 0;
            let mut sink = Sink::new(&parameters)?;
            lzw::decode(encoded, &mut sink, early_change)?;
            Ok(sink.into_output())
        }
        Filter::AsciiHex => Ok(ascii::ascii_hex(encoded)),
        Filter::Ascii85 => ascii::ascii_85(encoded),
        Filter::RunLength => ascii::run_length(encoded),
        Filter::Crypt => crypt(encoded, dictionary, objects),
        Filter::Dct => dct(encoded),
        Filter::CcittFax => ccitt::decode(encoded, dictionary, index, objects),
        // MissingImageReaderException, thrown before the input is read.
        Filter::Jpx => Err(PdfError::Io(
            "Cannot read JPEG2000 image: Java Advanced Imaging (JAI) Image I/O Tools are not \
             installed"
                .to_owned(),
        )),
        Filter::Jbig2 => Err(PdfError::Io(
            "Cannot read JBIG2 image: jbig2-imageio is not installed".to_owned(),
        )),
    }
}

/// The `ImageInputStream` buffer libjpeg's source manager fills: after a
/// failed header read the reader's next attempt starts this far on.
const JPEG_BUFFER: usize = 4096;

/// `DCTFilter.decode` as far as it is reproducible.
///
/// The filter skips one leading LF, then the reader parses the header
/// (for `getNumChannels`, failures swallowed) and reads the image without
/// rewinding: the first attempt starts at the stream's start, the next at
/// 4096 bytes on. Without a JPEG start-of-image marker (FF D8) at either
/// place, every attempt fails with libjpeg's "Not a JPEG file" for the
/// bytes the last one saw (an exhausted source reads as FF D9). With one,
/// libjpeg decodes or fails on the data itself: refused.
fn dct(encoded: &[u8]) -> PdfResult<Vec<u8>> {
    let start = usize::from(encoded.first() == Some(&0x0a));
    let starts_image = |at: usize| encoded.get(at..at + 2) == Some(&[0xff, 0xd8][..]);
    if starts_image(start) || starts_image(start + JPEG_BUFFER) {
        return Err(PdfError::Unsupported(
            "a DCTDecode stream with a JPEG header: libjpeg decides".to_owned(),
        ));
    }
    let seen = start + JPEG_BUFFER;
    let (first, second) = match (encoded.get(seen), encoded.get(seen + 1)) {
        (Some(&first), Some(&second)) => (first, second),
        (Some(&first), None) => (first, 0xff),
        _ => (0xff, 0xd9),
    };
    Err(PdfError::Io(format!(
        "Not a JPEG file: starts with 0x{first:02x} 0x{second:02x}"
    )))
}

/// `CryptFilter.decode`: `/Name` is read from the dictionary handed to
/// the filter (the stream's own, not its decode parameters); absent or
/// `/Identity` copies, any other name is refused.
fn crypt(encoded: &[u8], dictionary: &Dictionary, objects: &Objects) -> PdfResult<Vec<u8>> {
    match objects.lookup(dictionary, "Name")? {
        Some(Object::Name(name)) if &*name != "Identity" => {
            Err(PdfError::Io(format!("Unsupported crypt filter {name}")))
        }
        _ => Ok(encoded.to_vec()),
    }
}

/// `COSStream.createInputStream()`: the stream's bytes with `/Filter`
/// applied in order, as `COSInputStream.create` applies them.
pub(crate) fn decode_stream(stream: &Stream, objects: &Objects) -> PdfResult<Vec<u8>> {
    let mut filters = filter_list(&stream.dictionary, objects)?;
    // "Removed duplicated filter entries": first occurrences, in order.
    let mut unique: Vec<Filter> = Vec::with_capacity(filters.len());
    for filter in filters.drain(..) {
        if !unique.contains(&filter) {
            unique.push(filter);
        }
    }
    let mut data = stream.data.to_vec();
    for (index, filter) in unique.into_iter().enumerate() {
        data = apply(filter, &data, &stream.dictionary, index, objects)?;
    }
    Ok(data)
}

/// One filter by its (possibly abbreviated) name, as
/// `FilterFactory.getFilter(name).decode(in, out, parameters, 0)`.
///
/// `parameters` is the dictionary `PDFBox` hands the filter — a stream's
/// or an inline image's dictionary, not its decode parameters: the filter
/// takes those from its `/DecodeParms` (or `/DP`), and `Crypt` reads
/// `/Name` from it. `None` stands for an empty dictionary.
#[cfg(test)]
pub(crate) fn decode(
    name: &str,
    encoded: &[u8],
    parameters: Option<&Dictionary>,
    objects: &Objects,
) -> PdfResult<Vec<u8>> {
    decode_with_index(name, encoded, parameters, 0, objects)
}

/// [`decode`] for the filter at `index` of the dictionary's filter list
/// (`PDInlineImage` decodes its filters this way).
#[cfg(test)]
pub(crate) fn decode_with_index(
    name: &str,
    encoded: &[u8],
    parameters: Option<&Dictionary>,
    index: usize,
    objects: &Objects,
) -> PdfResult<Vec<u8>> {
    let empty = Dictionary::new();
    apply(
        filter_named(name)?,
        encoded,
        parameters.unwrap_or(&empty),
        index,
        objects,
    )
}
