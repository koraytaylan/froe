//! The image's `JPEGImageReader` as `DCTFilter` drives it: image 0 located
//! behind a possible tables-only datastream, `getImageMetadata(0)`,
//! `read(0)` and `readRaster(0)`, the profile it holds from one header to
//! the next, and the destination it decodes into.
//!
//! Written clean-room from `docs/clean-room/spec-java-imageio-jpeg.md`
//! §2.1–§2.6, the `javax.imageio.ImageReader`, `ImageReadParam`,
//! `java.awt.image.Raster` and `java.awt.color` Javadoc, and black-box
//! probes of the pinned image (`tests/fixtures/clean-room/
//! wp15-imageio-jpeg/`); no JDK or prior-port source consulted.
//!
//! - **Locating image 0.** Until it succeeds once, every call first reads
//!   a header from where the stream stands. An image there is image 0; a
//!   tables-only datastream is re-read as stream metadata and image 0
//!   starts after it, if an `FF D8` follows anywhere.
//! - **Failures.** A failure inside `read` or `readRaster` puts the
//!   decompressor back to its start state (its tables stay); one inside
//!   `getImageMetadata` leaves it mid-header, so the next call resumes.
//! - **Profiles.** After each header the reader accepts the embedded
//!   profile ([`Reader::set_image_data`]); `read` converts an RGB image
//!   through it to sRGB.

use super::metadata::{self, Metadata};
use super::native::{ColorSpace, Decompress, Header, ImageHeader};
use super::stream::ImageStream;
use super::{Thrown, icc, lcms, scan};
use crate::tika::Undecidable;
use crate::tika::pdf::filter::MAXIMUM_DECODED;

/// Where image 0 is, once located.
#[derive(Clone, Copy, Debug)]
enum Located {
    /// Image 0 starts at this stream position.
    Image(u64),
    /// The datastream has tables only.
    Nothing,
}

/// A decoded image or raster: its bands, pixel-interleaved.
#[derive(Debug)]
pub(super) struct Decoded {
    /// The number of bands.
    pub(super) bands: usize,
    /// The colour model's colour components (4 for a CMYK image).
    pub(super) color_components: usize,
    /// The samples as the raster's data buffer holds them (BGR for an
    /// image of three bands).
    pub(super) samples: Vec<u8>,
}

/// One `JPEGImageReader` over one stream.
pub(super) struct Reader<'a> {
    /// The decompression object, which owns the stream.
    native: Decompress<'a>,
    /// Image 0, once located.
    located: Option<Located>,
    /// Image 0's metadata, once parsed.
    metadata: Option<Metadata>,
    /// The profile accepted at the last header.
    held: Option<lcms::Profile>,
    /// The last header read.
    image: Option<ImageHeader>,
    /// The band-count mismatch a `read` failed with: every later read
    /// of either kind fails with it again (probe `steps/rR/15`).
    mismatch: Option<String>,
}

/// `java.lang.IllegalArgumentException: …`.
fn illegal_argument(message: &str) -> Thrown {
    Thrown::Runtime(format!("java.lang.IllegalArgumentException: {message}"))
}

impl<'a> Reader<'a> {
    /// `setInput(stream)`.
    pub(super) fn new(stream: ImageStream<'a>) -> Self {
        Self {
            native: Decompress::new(stream),
            located: None,
            metadata: None,
            held: None,
            image: None,
            mismatch: None,
        }
    }

    /// The stream, as `DCTFilter` also uses it.
    pub(super) fn stream(&mut self) -> &mut ImageStream<'a> {
        &mut self.native.stream
    }

    /// `gotoImage(0)`: image 0's position, or `No image data present to
    /// read`.
    fn locate(&mut self) -> Result<u64, Thrown> {
        if self.located.is_none() {
            self.check_tables_only()?;
        }
        match self.located {
            Some(Located::Image(position)) => Ok(position),
            _ => Err(Thrown::Iio("No image data present to read".to_owned())),
        }
    }

    /// `checkTablesOnly`: a header read (and reset) from where the stream
    /// stands.
    fn check_tables_only(&mut self) -> Result<(), Thrown> {
        let start = self.native.stream.position();
        match self.native.read_header(true)? {
            Header::Image(header) => {
                self.set_image_data(header)?;
                self.located = Some(Located::Image(start));
            }
            Header::TablesOnly => {
                self.native.stream.set_position(start);
                metadata::parse_stream(&mut self.native.stream)?;
                let after = self.native.stream.position();
                self.located = Some(if self.image_follows() {
                    Located::Image(after)
                } else {
                    Located::Nothing
                });
            }
        }
        Ok(())
    }

    /// Whether an `FF D8` lies anywhere ahead (the stream does not move).
    fn image_follows(&mut self) -> bool {
        let stream = &mut self.native.stream;
        stream.mark();
        let mut previous = -1;
        let found = loop {
            let byte = stream.read_byte();
            if byte < 0 {
                break false;
            }
            if previous == 0xff && byte == 0xd8 {
                break true;
            }
            previous = byte;
        };
        stream.reset();
        found
    }

    /// `setImageData`: the profile of a header just read is accepted
    /// (or the one held kept, once it has serialised).
    fn set_image_data(&mut self, header: ImageHeader) -> Result<(), Thrown> {
        let profile = header.profile.clone();
        self.image = Some(header);
        let Some(data) = profile else {
            self.held = None;
            return Ok(());
        };
        let Ok(mut candidate) = icc::get_instance(&data) else {
            self.held = None;
            return Ok(());
        };
        if let Some(held) = &self.held {
            return lcms::serialise(held).map_err(Thrown::Cmm);
        }
        let components = icc::component_count(&candidate);
        if lcms::from_rgb(&mut candidate, components).is_ok() {
            self.held = Some(candidate);
        }
        Ok(())
    }

    /// `getImageMetadata(0)`.
    pub(super) fn image_metadata(&mut self) -> Result<&Metadata, Thrown> {
        if self.metadata.is_none() {
            let position = self.locate()?;
            self.native.stream.set_position(position);
            let parsed = metadata::parse_image(&mut self.native.stream)?;
            self.metadata = Some(parsed);
        }
        Ok(self.metadata.as_ref().expect("parsed above"))
    }

    /// `read(0)` into the first image type.
    pub(super) fn read(&mut self) -> Result<Decoded, Thrown> {
        if let Some(message) = self.mismatch.clone() {
            self.image_header()?;
            self.native.abort();
            return Err(Thrown::Runtime(message));
        }
        let result = self.read_image();
        if let Err(thrown) = &result {
            if let Thrown::Runtime(message) = thrown
                && message.contains("Numbers of source Raster bands")
            {
                self.mismatch = Some(message.clone());
            }
            self.native.abort();
        }
        result
    }

    /// `readRaster(0)`.
    pub(super) fn read_raster(&mut self) -> Result<Decoded, Thrown> {
        if let Some(message) = self.mismatch.clone() {
            self.image_header()?;
            self.native.abort();
            return Err(Thrown::Runtime(message));
        }
        let result = self.read_raster_image();
        if result.is_err() {
            self.native.abort();
        }
        result
    }

    /// Image 0's header, read again from its start.
    fn image_header(&mut self) -> Result<ImageHeader, Thrown> {
        let position = self.locate()?;
        self.native.stream.set_position(position);
        match self.native.read_header(false)? {
            Header::Image(header) => {
                self.set_image_data(header.clone())?;
                Ok(header)
            }
            // A tables-only datastream where image 0 should be: the reader
            // goes on with what it last learnt about an image (nothing, on
            // a fresh reader: no components).
            Header::TablesOnly => Ok(self.image.clone().unwrap_or_default()),
        }
    }

    /// `read(0)`'s body.
    fn read_image(&mut self) -> Result<Decoded, Thrown> {
        let header = self.image_header()?;
        let (bands, out) = match header.color_space {
            ColorSpace::Grayscale => (1, ColorSpace::Grayscale),
            ColorSpace::Rgb | ColorSpace::YCbCr => (3, ColorSpace::Rgb),
            ColorSpace::Cmyk | ColorSpace::Ycck => {
                if self
                    .held
                    .as_ref()
                    .is_some_and(|held| icc::component_count(held) != 4)
                {
                    return Err(Thrown::Iio("Unsupported Image Type".to_owned()));
                }
                (4, ColorSpace::Cmyk)
            }
            ColorSpace::Unknown => {
                return Err(Thrown::Iio("Unsupported Image Type".to_owned()));
            }
        };
        let (width, height) = (u64::from(header.width), u64::from(header.height));
        if width * height > (i32::MAX - 2) as u64 {
            return Err(Thrown::Iio(format!(
                "Can not read image of the size {width} by {height}"
            )));
        }
        check_stride(bands, width, height)?;
        check_heap(width * height * bands as u64)?;
        let mut held = self.held.take();
        let mut transform = None;
        let result = scan::decode(&mut self.native, out, || {
            if out == ColorSpace::Rgb
                && let Some(profile) = held.as_mut()
            {
                if icc::component_count(profile) != 3 {
                    return Err(illegal_argument(
                        "Numbers of source Raster bands and source color space components do \
                         not match",
                    ));
                }
                transform = Some(lcms::to_srgb(profile).map_err(Thrown::Cmm)?);
            }
            Ok::<(), Thrown>(())
        });
        self.held = held;
        let mut samples = result?;
        self.native.push_back();
        self.native.abort();
        if let Some(transform) = transform {
            lcms::convert(&transform, &mut samples).map_err(Thrown::Cmm)?;
        }
        if bands == 4 && self.held.is_none() {
            // Without a profile, four-channel samples come back inverted
            // (probe `steps/r/7`).
            for sample in &mut samples {
                *sample = !*sample;
            }
        }
        if bands == 3 {
            // `TYPE_3BYTE_BGR`: red at byte offset 2.
            for pixel in samples.as_chunks_mut::<3>().0 {
                pixel.swap(0, 2);
            }
        }
        Ok(Decoded {
            bands,
            color_components: bands,
            samples,
        })
    }

    /// `readRaster(0)`'s body: the JPEG colour space, unconverted.
    fn read_raster_image(&mut self) -> Result<Decoded, Thrown> {
        let header = self.image_header()?;
        let count = header.components;
        if !(1..=4).contains(&count) {
            return Err(Thrown::Runtime(format!(
                "java.lang.ArrayIndexOutOfBoundsException: Index {} out of bounds for length 4",
                count - 1
            )));
        }
        let bands = count as usize;
        let (width, height) = (u64::from(header.width), u64::from(header.height));
        if width * height > i32::MAX as u64 {
            return Err(illegal_argument(&format!(
                "Dimensions (width={width} height={height}) are too large"
            )));
        }
        let row = (width as i32).wrapping_mul(bands as i32);
        let size = row
            .wrapping_mul(height as i32 - 1)
            .wrapping_add((bands as i32).wrapping_mul(width as i32));
        if size < 0 {
            return Err(Thrown::Runtime(format!(
                "java.lang.NegativeArraySizeException: {size}"
            )));
        }
        check_heap(size as u64)?;
        check_stride(bands, width, height)?;
        let samples = scan::decode(
            &mut self.native,
            header.color_space,
            || Ok::<(), Thrown>(()),
        )?;
        self.native.push_back();
        self.native.abort();
        Ok(Decoded {
            bands,
            color_components: bands,
            samples,
        })
    }
}

/// `Raster.createInterleavedRaster`'s scanline stride check.
fn check_stride(bands: usize, width: u64, height: u64) -> Result<(), Thrown> {
    if bands as u64 * width > i32::MAX as u64 / height {
        return Err(illegal_argument("Invalid scanline stride"));
    }
    Ok(())
}

/// A raster beyond [`MAXIMUM_DECODED`]: the JVM's heap decides.
fn check_heap(bytes: u64) -> Result<(), Thrown> {
    if bytes > MAXIMUM_DECODED as u64 {
        return Err(Thrown::Refused(
            Undecidable::Heap,
            format!("a JPEG raster of {bytes} bytes: the JVM heap decides"),
        ));
    }
    Ok(())
}
