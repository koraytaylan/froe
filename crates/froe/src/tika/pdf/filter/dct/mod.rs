//! `PDFBox` 2.0.35's `DCTFilter` over the JDK 21 `JPEGImageReader` (its
//! Java state machine, `JPEGMetadata`, and the bundled libjpeg 6b).
//!
//! `DCTFilter.decode`:
//! 1. One leading `0x0A` is skipped (`iis.read() != 0x0A` seeks back to 0).
//! 2. `getNumChannels`: the image metadata's `NumChannels` — `""` when
//!    reading it throws an `IOException` or a `NegativeArraySizeException`.
//! 3. For `"3"` or `""`, `reader.read(0)` (a `CMYK` result or any
//!    `IIOException` falls back), else `reader.readRaster(0)`.
//! 4. Four bands: the Adobe transform from the native metadata tree (by
//!    brute force over the bytes if that throws an `IIOException` or a
//!    `NegativeArraySizeException`); transforms 1 and 2 convert YCCK to
//!    CMYK in `float`. Three bands: bands 0 and 2 swapped.
//!
//! One reader serves all three reads, and its state carries over: libjpeg
//! keeps its tables, a failed header leaves the marker reader mid-stream
//! with its buffer, and every attempt after a failed one starts wherever
//! the stream was left (`checkTablesOnly` records that position as the
//! image's). The port keeps the same state.
//!
//! An embedded ICC profile that passes the JDK's own checks reaches
//! `LittleCMS` ([`lcms`]): `setImageData` loads it with every header,
//! serialises the previous one (`getData`) and checks a new one with
//! `fromRGB`; `read` converts 8-bit RGB through it to sRGB
//! (`ColorConvertOp`, built at the first scan line); the 4-band path's
//! native tree loads the Java parser's copy.
//!
//! Not reproduced: a raster beyond [`MAXIMUM_DECODED`] is the JVM heap's
//! decision ([`Undecidable::Heap`]).

mod entropy;
mod icc;
mod lcms;
mod markers;
mod metadata;
mod native;
mod output;
mod scan;
mod stream;
#[cfg(test)]
mod tests;

use super::{MAXIMUM_DECODED, heap};
use crate::tika::Undecidable;
use crate::tika::pdf::cos::{PdfError, PdfResult};
use metadata::{Kind, Metadata};
use native::{
    COLOR_CMYK, COLOR_GRAYSCALE, COLOR_RGB, COLOR_YCBCR, COLOR_YCCK, Decompress, Header, ImageData,
};
use stream::Stream;

/// `Integer.MAX_VALUE`.
const MAXIMUM_INTEGER: i64 = i32::MAX as i64;

/// `DCTFilter.decode`: the decoded samples, or what `PDFBox` throws (a
/// `CMMException` wrapped in an `IOException`, PDFBOX-5732).
///
/// `LittleCMS` calls glibc's `exp`, `log`, `pow` and `log10`, whose ifuncs
/// pick an FMA or an SSE2 build by the CPU; a decode that reaches them runs
/// with both ([`lcms::evaluate`]), and when the two disagree the
/// deployment's CPU decides ([`Undecidable::Deployment`]). A corrupt
/// profile that drives C's reads beyond a table reads whatever earlier
/// allocations left in the native heap ([`Undecidable::JvmHistory`]).
pub(super) fn decode(encoded: &[u8]) -> PdfResult<Vec<u8>> {
    let (result, run) = lcms::evaluate(true, || decode_raster(encoded));
    let mut beyond = run.beyond;
    if run.libm && !beyond {
        let (rounded, rounded_run) = lcms::evaluate(false, || decode_raster(encoded));
        beyond = rounded_run.beyond;
        if !beyond && rounded != result {
            return Err(PdfError::Undecidable(
                Undecidable::Deployment,
                "an ICC transform whose glibc exp/log/pow results differ between the FMA and \
                 SSE2 builds the CPU selects"
                    .to_owned(),
            ));
        }
    }
    if beyond {
        return Err(PdfError::Undecidable(
            Undecidable::JvmHistory,
            "an ICC profile that makes LittleCMS read native memory beyond a table".to_owned(),
        ));
    }
    result.map_err(|error| match error {
        PdfError::Runtime(message) if message.starts_with(CMM_EXCEPTION) => PdfError::Io(message),
        error => error,
    })
}

/// The class name a `CMMException`'s `toString()` starts with.
const CMM_EXCEPTION: &str = "java.awt.color.CMMException";

/// `DCTFilter.decode` inside its `catch (CMMException)`.
fn decode_raster(encoded: &[u8]) -> PdfResult<Vec<u8>> {
    let mut stream = Stream::new(encoded);
    if stream.read() != 0x0a {
        stream.seek(0)?;
    }
    let mut reader = Reader::new(stream);
    let mut raster = reader.read_image_raster()?;
    if raster.bands == 4 {
        let transform = match reader.adobe_transform() {
            Ok(transform) => transform,
            Err(error) if is_caught(&error) => {
                brute_force_transform(&mut reader.decompress.stream)?
            }
            Err(error) => return Err(error),
        };
        match transform {
            0 => {}
            1 | 2 => ycck_to_cmyk(&mut raster.samples),
            _ => {
                return Err(PdfError::Runtime(
                    "java.lang.IllegalArgumentException: Unknown colorTransform".to_owned(),
                ));
            }
        }
    } else if raster.bands == 3 {
        for pixel in raster.samples.chunks_exact_mut(3) {
            pixel.swap(0, 2);
        }
    }
    Ok(raster.samples)
}

/// `catch (IIOException | NegativeArraySizeException e)`.
fn is_caught(error: &PdfError) -> bool {
    match error {
        PdfError::Io(_) => true,
        PdfError::Runtime(message) => message.starts_with("java.lang.NegativeArraySizeException"),
        _ => false,
    }
}

/// A raster's bytes, as `getDataBuffer().getData()` hands them out.
#[derive(Debug)]
struct Raster {
    /// The bytes, pixel-interleaved.
    samples: Vec<u8>,
    /// `getNumBands()`.
    bands: usize,
}

/// `getAdobeTransformByBruteForce`: the byte after `Adobe` in an `FF EE`
/// segment of at least 12 bytes, as a signed byte; 0 when none is found.
fn brute_force_transform(stream: &mut Stream<'_>) -> PdfResult<i32> {
    const ADOBE: &[u8; 5] = b"Adobe";
    let mut matched = 0;
    stream.seek(0)?;
    loop {
        let byte = stream.read();
        if byte == -1 {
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
        let after = stream.position();
        stream.seek(after - 9)?;
        if stream.read_unsigned_short()? != 0xffee {
            stream.seek(after)?;
            continue;
        }
        let length = stream.read_unsigned_short()?;
        if length >= 12 {
            let mut segment = vec![0u8; length as usize];
            if stream.read_into(&mut segment, 0, length)? >= 12 {
                return Ok(i32::from(segment[11] as i8));
            }
        }
    }
}

/// `fromYCCKtoCMYK`, in Java's `float` arithmetic.
fn ycck_to_cmyk(samples: &mut [u8]) {
    let clamp = |value: f32| {
        if value < 0.0 {
            0
        } else if value > 255.0 {
            255
        } else {
            value as i32
        }
    };
    for pixel in samples.chunks_exact_mut(4) {
        let (y, cb, cr) = (
            f32::from(pixel[0]),
            f32::from(pixel[1]),
            f32::from(pixel[2]),
        );
        let red = clamp(y + 1.402f32 * cr - 179.456f32);
        let green = clamp(y - 0.34414f32 * cb - 0.71414f32 * cr + 135.45984f32);
        let blue = clamp(y + 1.772f32 * cb - 226.816f32);
        pixel[0] = (255 - red) as u8;
        pixel[1] = (255 - green) as u8;
        pixel[2] = (255 - blue) as u8;
    }
}

/// The fields `setImageData` sets (Java's `int` defaults until then).
#[derive(Clone, Copy, Debug, Default)]
struct Fields {
    /// `width`.
    width: i64,
    /// `height`.
    height: i64,
    /// `colorSpaceCode`.
    color_space: i32,
    /// `outColorSpaceCode`.
    out_color_space: i32,
    /// `numComponents`.
    components: i32,
}

/// `JPEGImageReader` after `setInput`.
struct Reader<'a> {
    /// The native decompressor and the stream it reads.
    decompress: Decompress<'a>,
    /// `tablesOnlyChecked`.
    tables_only_checked: bool,
    /// `imagePositions`.
    image_positions: Vec<i64>,
    /// `haveSeeked`.
    have_seeked: bool,
    /// `imageMetadata` (index 0).
    metadata: Option<Metadata>,
    /// `setImageData`'s fields.
    fields: Fields,
    /// `iccCS`.
    icc: IccSpace,
}

/// `iccCS`: none, the embedded profile's `ICC_ColorSpace`, or the
/// `SimpleCMYKColorSpace` a CMYK `getImageTypes` falls back to.
enum IccSpace {
    /// `null`.
    None,
    /// An `ICC_ColorSpace` over the profile `LittleCMS` holds, and its
    /// `getNumComponents()`.
    Profile(Box<lcms::Profile>, usize),
    /// `SimpleCMYKColorSpace.getInstance()`.
    SimpleCmyk,
}

impl<'a> Reader<'a> {
    /// `setInput(iis)` on a fresh reader.
    fn new(stream: Stream<'a>) -> Self {
        Self {
            decompress: Decompress::new(stream),
            tables_only_checked: false,
            image_positions: Vec::new(),
            have_seeked: false,
            metadata: None,
            fields: Fields::default(),
            icc: IccSpace::None,
        }
    }

    /// `readNativeHeader(reset)`: whether the stream held only tables.
    fn read_native_header(&mut self, reset: bool) -> PdfResult<bool> {
        let header = self.decompress.read_image_header(self.have_seeked, reset)?;
        self.have_seeked = false;
        match header {
            Header::TablesOnly => Ok(true),
            Header::Image(data) => {
                self.set_image_data(&data)?;
                Ok(false)
            }
        }
    }

    /// `setImageData`: a profile `getInstance` refuses is ignored; the
    /// previous `ICC_ColorSpace`'s `getData` may throw its `CMMException`;
    /// a profile replacing none is kept only when `fromRGB` succeeds.
    ///
    /// The header is reread from the same bytes, so a profile is only ever
    /// replaced by one from the same data. Java keeps the previous one when
    /// the serialisations match and otherwise checks a fresh copy with
    /// `fromRGB`, which succeeded on the same data before: either way the
    /// profile reads its tags with the same outcomes, so the port keeps the
    /// previous one.
    fn set_image_data(&mut self, data: &ImageData) -> PdfResult<()> {
        self.fields = Fields {
            width: i64::from(data.width),
            height: i64::from(data.height),
            color_space: data.color_space,
            out_color_space: data.out_color_space,
            components: data.component_count,
        };
        let Some(bytes) = &data.icc_profile else {
            self.icc = IccSpace::None;
            return Ok(());
        };
        let mut profile = match icc::get_instance(bytes) {
            Ok(profile) => profile,
            Err(PdfError::Runtime(_)) => {
                self.icc = IccSpace::None;
                return Ok(());
            }
            Err(error) => return Err(error),
        };
        if let IccSpace::Profile(old, _) = &self.icc {
            if let Some(message) = old.data_error() {
                return Err(cmm_exception(&message));
            }
            return Ok(());
        }
        let components = icc::components(bytes);
        self.icc = if profile.builds_from_rgb(components) {
            IccSpace::Profile(Box::new(profile), components)
        } else {
            IccSpace::None
        };
        Ok(())
    }

    /// `checkTablesOnly()`.
    fn check_tables_only(&mut self) -> PdfResult<()> {
        let saved = self.decompress.stream.position();
        if self.read_native_header(true)? {
            self.decompress.stream.seek(saved)?;
            self.have_seeked = true;
            metadata::parse(&mut self.decompress.stream, Kind::Stream)?;
            if self.has_next_image() {
                self.image_positions.push(self.decompress.stream.position());
            }
        } else {
            self.image_positions.push(saved);
        }
        self.tables_only_checked = true;
        Ok(())
    }

    /// `hasNextImage()`: an `FF D8` ahead (the stream is left in place).
    fn has_next_image(&mut self) -> bool {
        let stream = &mut self.decompress.stream;
        stream.mark();
        let mut after_ff = false;
        loop {
            let byte = stream.read();
            if byte == -1 {
                break;
            }
            if after_ff && byte == 0xd8 {
                stream.reset();
                return true;
            }
            after_ff = byte == 0xff;
        }
        stream.reset();
        false
    }

    /// `gotoImage(0)`.
    fn goto_image(&mut self) -> PdfResult<()> {
        if !self.tables_only_checked {
            self.check_tables_only()?;
        }
        let Some(&position) = self.image_positions.first() else {
            return Err(PdfError::Io("No image data present to read".to_owned()));
        };
        self.decompress.stream.seek(position)?;
        self.have_seeked = true;
        Ok(())
    }

    /// `getImageMetadata(0)` (cached once read).
    fn image_metadata(&mut self) -> PdfResult<&Metadata> {
        if self.metadata.is_none() {
            self.goto_image()?;
            let metadata = metadata::parse(&mut self.decompress.stream, Kind::Image)?;
            self.metadata = Some(metadata);
        }
        Ok(self.metadata.as_ref().expect("just read"))
    }

    /// `DCTFilter.getNumChannels(reader)`.
    fn channel_count(&mut self) -> PdfResult<Option<usize>> {
        match self.image_metadata() {
            Ok(metadata) => Ok(metadata.channel_count()),
            Err(error) if is_caught(&error) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// `getAdobeTransform(reader.getImageMetadata(0))`.
    fn adobe_transform(&mut self) -> PdfResult<i32> {
        self.image_metadata()?.adobe_transform()
    }

    /// `DCTFilter.readImageRaster`.
    fn read_image_raster(&mut self) -> PdfResult<Raster> {
        let channels = self.channel_count()?;
        if !matches!(channels, None | Some(3)) {
            return self.read(Mode::Raster);
        }
        match self.read(Mode::Image) {
            Ok(raster) if raster.bands != 4 => Ok(raster),
            Ok(_) | Err(PdfError::Io(_)) => self.read(Mode::Raster),
            Err(error) => Err(error),
        }
    }

    /// `read(0)` or `readRaster(0)`: any failure resets libjpeg
    /// (`resetLibraryState`) before it is thrown.
    fn read(&mut self, mode: Mode) -> PdfResult<Raster> {
        let result = self.read_internal(mode);
        if result.is_err() {
            self.decompress.abort();
        }
        result
    }

    /// `readInternal(0, param, wantRaster)`.
    fn read_internal(&mut self, mode: Mode) -> PdfResult<Raster> {
        self.goto_image()?;
        self.read_native_header(false)?;
        let fields = self.fields;
        let bands = match mode {
            Mode::Image => self.destination_bands()?,
            Mode::Raster => {
                self.decompress.frame.out_color_space = fields.color_space;
                0
            }
        };
        let band_offsets = [1, 2, 3, 4];
        let Some(&components) = usize::try_from(fields.components - 1)
            .ok()
            .and_then(|index| band_offsets.get(index))
        else {
            return Err(metadata::index_error(i64::from(fields.components - 1), 4));
        };
        let bands = if mode == Mode::Raster {
            components
        } else {
            bands
        };
        if mode == Mode::Raster {
            raster_buffer(fields, bands)?;
        }
        // `checkColorConversion`: RGB output with a profile in the file
        // converts through `ColorConvertOp(iccCS, sRGB)` at every scan line.
        let convert = mode == Mode::Image
            && bands == 3
            && fields.out_color_space == COLOR_RGB
            && fields.components == 3;
        let mut transform = None;
        let icc = &mut self.icc;
        let mut first_line = || -> PdfResult<()> {
            if let (true, IccSpace::Profile(profile, components)) = (convert, &mut *icc) {
                if *components != 3 {
                    return Err(PdfError::Runtime(
                        "java.lang.IllegalArgumentException: Numbers of source Raster bands and source color space components do not match"
                            .to_owned(),
                    ));
                }
                let built =
                    lcms::Transform::to_srgb(profile).map_err(|message| cmm_exception(&message))?;
                transform = Some(built);
            }
            Ok(())
        };
        let mut samples = scan::read_image(&mut self.decompress, bands, &mut first_line)?;
        if let Some(transform) = &transform {
            transform.apply(&mut samples);
        }
        if mode == Mode::Image && bands == 3 {
            // The `TYPE_3BYTE_BGR`-like destination stores band 0 (red) at
            // offset 2 (`JPEG.bOffsRGB`).
            for pixel in samples.chunks_exact_mut(3) {
                pixel.swap(0, 2);
            }
        }
        Ok(Raster { samples, bands })
    }
}

/// `read` or `readRaster`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// `read(0, param)`: a `BufferedImage` of the first image type.
    Image,
    /// `readRaster(0, param)`: the components as they are.
    Raster,
}

/// A `CMMException` with `LittleCMS`'s message.
fn cmm_exception(message: &str) -> PdfError {
    PdfError::Runtime(format!("{CMM_EXCEPTION}: {message}"))
}

impl Reader<'_> {
    /// `read`'s destination: the first of `getImageTypes`, its size checks
    /// and allocation, `checkColorConversion`; the image's band count.
    ///
    /// A CMYK image's only type is interleaved over `iccCS` (set to
    /// `SimpleCMYKColorSpace` when there is none), which a profile of other
    /// than four components cannot make.
    fn destination_bands(&mut self) -> PdfResult<usize> {
        let fields = self.fields;
        if matches!(fields.color_space, COLOR_CMYK | COLOR_YCCK) {
            match self.icc {
                IccSpace::None => self.icc = IccSpace::SimpleCmyk,
                IccSpace::Profile(_, components) if components != 4 => {
                    return Err(PdfError::Io("Unsupported Image Type".to_owned()));
                }
                _ => {}
            }
        }
        destination_bands(fields)
    }
}

/// The rest of [`Reader::destination_bands`].
fn destination_bands(fields: Fields) -> PdfResult<usize> {
    let bands = match fields.color_space {
        COLOR_GRAYSCALE => 1,
        COLOR_RGB | COLOR_YCBCR => 3,
        COLOR_CMYK | COLOR_YCCK => 4,
        _ => return Err(PdfError::Io("Unsupported Image Type".to_owned())),
    };
    let (width, height) = (fields.width, fields.height);
    if width * height > MAXIMUM_INTEGER - 2 {
        return Err(PdfError::Io(format!(
            "Can not read image of the size {width} by {height}"
        )));
    }
    let stride = bands as i64 * width;
    if stride > MAXIMUM_INTEGER / height {
        return Err(PdfError::Runtime(
            "java.lang.IllegalArgumentException: Invalid scanline stride".to_owned(),
        ));
    }
    check_allocation(stride * height)?;
    let compatible = match fields.out_color_space {
        COLOR_CMYK => true,
        COLOR_GRAYSCALE => bands == 1,
        COLOR_RGB => bands == 3,
        _ => false,
    };
    if !compatible {
        return Err(PdfError::Io("Incompatible color conversion".to_owned()));
    }
    Ok(bands)
}

/// `readRaster`'s target: `Raster.createInterleavedRaster(TYPE_BYTE, w, h,
/// w * b, b, offsets)` — the buffer size wraps like Java's `int`, the
/// allocation comes before the sample model's checks.
fn raster_buffer(fields: Fields, bands: usize) -> PdfResult<()> {
    let (width, height) = (fields.width, fields.height);
    if width * height > MAXIMUM_INTEGER {
        return Err(PdfError::Runtime(format!(
            "java.lang.IllegalArgumentException: Dimensions (width={width} height={height}) are too large"
        )));
    }
    let bands = bands as i64;
    let stride = width * bands;
    let size = (stride * (height - 1) + bands * width) as i32;
    if size < 0 {
        return Err(metadata::negative_size(size));
    }
    check_allocation(i64::from(size))?;
    if stride > MAXIMUM_INTEGER / height {
        return Err(PdfError::Runtime(
            "java.lang.IllegalArgumentException: Invalid scanline stride".to_owned(),
        ));
    }
    Ok(())
}

/// A raster allocation of `size` bytes: beyond [`MAXIMUM_DECODED`] the JVM
/// heap decides.
fn check_allocation(size: i64) -> PdfResult<()> {
    if size > MAXIMUM_DECODED as i64 {
        return Err(heap(&format!("a JPEG raster of {size} bytes")));
    }
    Ok(())
}
