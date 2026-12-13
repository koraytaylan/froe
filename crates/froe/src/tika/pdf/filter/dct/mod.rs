//! `DCTDecode`: `PDFBox` 2.0.35's `DCTFilter` over the image's JDK JPEG
//! reader (`javax.imageio`), libjpeg 6b and `LittleCMS` 2.17.
//!
//! - [`decode`]: `DCTFilter.decode`, ported from the `PDFBox` source
//!   (Apache-2.0): image 0's channel count from its metadata, `read(0)` or
//!   `readRaster(0)` with the fallback between them, the Adobe transform
//!   (from the metadata, or found by brute force) and its YCCK to CMYK
//!   conversion, the BGR to RGB swap, and `CMMException` as an
//!   `IOException`.
//! - [`reader`]: the `JPEGImageReader` it drives; [`metadata`] its Java
//!   metadata parser; [`stream`] the `ImageInputStream`; [`native`] and
//!   [`scan`] the decompressor the reader keeps; [`icc`] and [`lcms`] the
//!   embedded profile's acceptance and colour conversion.
//! - libjpeg 6b's core ([`markers`], [`entropy`], [`output`]) is ported
//!   from the Independent JPEG Group's release 6b; `LittleCMS`'s engine
//!   from lcms2 2.17 (see `THIRD-PARTY.md`).
//!
//! The reader, metadata parser, stream, native glue, ICC acceptance and
//! `LittleCMS` glue were written clean-room from
//! `docs/clean-room/spec-java-imageio-jpeg.md`, public documentation (the
//! Java SE 21 Javadoc and its JPEG metadata format notes, ITU T.81, JFIF
//! 1.02, Adobe TN 5116, ICC.1) and black-box probes of the pinned image
//! (`tests/fixtures/clean-room/wp15-imageio-jpeg/`); no JDK or prior-port
//! source consulted.
//!
//! A decode is pure. Outcomes the image cannot pin down are refused: a
//! raster beyond the heap froe allows ([`Undecidable::Heap`]), output that
//! differs between glibc's CPU builds ([`Undecidable::Deployment`]), and a
//! corrupt profile that makes `LittleCMS` read past a table
//! ([`Undecidable::JvmHistory`]).

mod entropy;
mod icc;
pub(super) mod lcms;
mod markers;
mod metadata;
mod native;
mod output;
#[cfg(test)]
mod probe_tests;
mod reader;
mod scan;
mod stream;
#[cfg(test)]
mod tests;

use crate::tika::Undecidable;
use crate::tika::pdf::cos::{PdfError, PdfResult};
use metadata::Metadata;
use reader::{Decoded, Reader};
use stream::ImageStream;

/// A Java throwable the decode can end with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Thrown {
    /// `javax.imageio.IIOException` with its message.
    Iio(String),
    /// Another `IOException` (`EOFException`), with its message if any.
    Io(Option<String>),
    /// `java.awt.color.CMMException`, with its message if any.
    Cmm(Option<String>),
    /// `NegativeArraySizeException` with its size as message.
    NegativeArraySize(i32),
    /// Any other throwable, as its `toString()`.
    Runtime(String),
    /// An outcome the image cannot pin down, refused.
    Refused(Undecidable, String),
}

impl From<PdfError> for Thrown {
    fn from(error: PdfError) -> Self {
        match error {
            PdfError::Io(message) => Self::Iio(message),
            PdfError::Runtime(message) => Self::Runtime(message),
            PdfError::Undecidable(cause, reason) => Self::Refused(cause, reason),
            PdfError::Handler(halt) => Self::Runtime(format!("{halt:?}")),
        }
    }
}

impl Thrown {
    /// What `PDFBox` makes of it.
    fn into_pdf(self) -> PdfError {
        match self {
            Self::Iio(message) => PdfError::Io(message),
            Self::Io(message) => PdfError::Io(message.unwrap_or_else(|| "null".to_owned())),
            Self::Cmm(message) => PdfError::Io(match message {
                Some(text) => format!("java.awt.color.CMMException: {text}"),
                None => "java.awt.color.CMMException".to_owned(),
            }),
            Self::NegativeArraySize(size) => {
                PdfError::Runtime(format!("java.lang.NegativeArraySizeException: {size}"))
            }
            Self::Runtime(text) => PdfError::Runtime(text),
            Self::Refused(cause, reason) => PdfError::Undecidable(cause, reason),
        }
    }
}

/// `DCTFilter.decode` of a whole stream, with glibc's two maths builds
/// compared when the decode reaches them.
pub(super) fn decode(encoded: &[u8]) -> PdfResult<Vec<u8>> {
    decode_thrown(encoded).map_err(Thrown::into_pdf)
}

/// [`decode`], with the throwable as Java has it.
fn decode_thrown(encoded: &[u8]) -> Result<Vec<u8>, Thrown> {
    let (first, run) = lcms::evaluate(true, || filter(encoded));
    if run.beyond {
        return Err(beyond());
    }
    if run.libm {
        let (second, run) = lcms::evaluate(false, || filter(encoded));
        if run.beyond {
            return Err(beyond());
        }
        if second != first {
            return Err(Thrown::Refused(
                Undecidable::Deployment,
                "an ICC transform whose output depends on glibc's CPU build".to_owned(),
            ));
        }
    }
    first
}

/// The refusal for a profile that drives `LittleCMS` beyond a table.
fn beyond() -> Thrown {
    Thrown::Refused(
        Undecidable::JvmHistory,
        "an ICC profile that makes LittleCMS read beyond a table".to_owned(),
    )
}

/// `DCTFilter.decode`.
fn filter(encoded: &[u8]) -> Result<Vec<u8>, Thrown> {
    let mut stream = ImageStream::new(encoded);
    if stream.read_byte() != 0x0a {
        stream.seek(0)?;
    }
    let mut reader = Reader::new(stream);
    let raster = read_image_raster(&mut reader)?;
    match raster.bands {
        4 => {
            let transform = match reader.image_metadata().and_then(Metadata::adobe_transform) {
                Ok(transform) => transform,
                Err(Thrown::Iio(_) | Thrown::NegativeArraySize(_)) => {
                    brute_force_transform(reader.stream())?
                }
                Err(other) => return Err(other),
            };
            match transform {
                0 => Ok(raster.samples),
                1 | 2 => Ok(ycck_to_cmyk(&raster.samples)),
                _ => Err(Thrown::Runtime(
                    "java.lang.IllegalArgumentException: Unknown colorTransform".to_owned(),
                )),
            }
        }
        3 => Ok(swap_first_and_third(raster.samples)),
        _ => Ok(raster.samples),
    }
}

/// `getNumChannels`: the count, or `None` ("") when the metadata cannot
/// be had.
fn channels(reader: &mut Reader<'_>) -> Result<Option<usize>, Thrown> {
    match reader.image_metadata() {
        Ok(metadata) => Ok(metadata.channels()),
        Err(Thrown::Iio(_) | Thrown::Io(_) | Thrown::NegativeArraySize(_)) => Ok(None),
        Err(other) => Err(other),
    }
}

/// `readImageRaster`.
fn read_image_raster(reader: &mut Reader<'_>) -> Result<Decoded, Thrown> {
    let count = channels(reader)?;
    if count.is_none() || count == Some(3) {
        match reader.read() {
            Ok(image) if image.color_components != 4 => return Ok(image),
            Ok(_) | Err(Thrown::Iio(_)) => {}
            Err(other) => return Err(other),
        }
    }
    reader.read_raster()
}

/// `getAdobeTransformByBruteForce`.
fn brute_force_transform(stream: &mut ImageStream<'_>) -> Result<i32, Thrown> {
    const ADOBE: &[u8; 5] = b"Adobe";
    let mut matched = 0;
    stream.seek(0)?;
    loop {
        let byte = stream.read_byte();
        if byte < 0 {
            return Ok(0);
        }
        if i32::from(ADOBE[matched]) != byte {
            matched = 0;
            continue;
        }
        matched += 1;
        if matched != ADOBE.len() {
            continue;
        }
        matched = 0;
        let after = stream.position() as i64;
        stream.seek(after - 9)?;
        if stream.read_unsigned_short()? != 0xffee {
            stream.seek(after)?;
            continue;
        }
        let length = usize::from(stream.read_unsigned_short()?);
        if length < 12 {
            // `DCTFilter` goes on reading from just after the length: the
            // same "Adobe" again, then this segment again, for ever (probe
            // `hang` runs, questions/wp15.md).
            return Err(Thrown::Refused(
                Undecidable::Hang,
                format!("DCTFilter's Adobe search loops on an APP14 segment of length {length}"),
            ));
        }
        let mut segment = vec![0u8; length];
        if stream.read_into(&mut segment) >= 12 {
            return Ok(i32::from(segment[11] as i8));
        }
    }
}

/// `fromBGRtoRGB`: bytes 0 and 2 of every pixel swapped.
fn swap_first_and_third(mut samples: Vec<u8>) -> Vec<u8> {
    for pixel in samples.as_chunks_mut::<3>().0 {
        pixel.swap(0, 2);
    }
    samples
}

/// `fromYCCKtoCMYK`, in `float` as `PDFBox` computes it.
fn ycck_to_cmyk(samples: &[u8]) -> Vec<u8> {
    let clamp = |value: f32| -> u8 {
        if value < 0.0 {
            0
        } else if value > 255.0 {
            255
        } else {
            value as u8
        }
    };
    let mut output = Vec::with_capacity(samples.len());
    for pixel in samples.as_chunks::<4>().0 {
        let (y, cb, cr) = (
            f32::from(pixel[0]),
            f32::from(pixel[1]),
            f32::from(pixel[2]),
        );
        let red = clamp(y + 1.402f32 * cr - 179.456f32);
        let green = clamp(y - 0.34414f32 * cb - 0.71414f32 * cr + 135.459_84_f32);
        let blue = clamp(y + 1.772f32 * cb - 226.816f32);
        output.extend([255 - red, 255 - green, 255 - blue, pixel[3]]);
    }
    output
}
