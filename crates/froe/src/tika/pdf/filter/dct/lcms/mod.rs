//! `LittleCMS` 2.17 (upstream lcms2, MIT; see `LICENSES/lcms2-2.17.txt`)
//! as the image's JDK drives it for embedded JPEG ICC profiles, and the
//! glue around it.
//!
//! The engine modules are ports of upstream lcms2 2.17. This module and
//! [`transform`] are the boundary the JPEG reader needs, written
//! clean-room from `docs/clean-room/spec-java-imageio-jpeg.md` §2.5–§2.8,
//! the lcms2 2.17 API documentation and source, the `java.awt.color` and
//! `java.awt.image.ColorConvertOp` Javadoc, and black-box probes of the
//! pinned image (`tests/fixtures/clean-room/wp15-imageio-jpeg/`). Written
//! clean-room; no JDK or prior-port source consulted.
//!
//! - **Errors.** lcms2 reports through `cmsSignalError`. The JDK keeps the
//!   first error of each native call, formatted `LCMS error <code>: <text>`
//!   in a 256-byte C buffer, and throws it as `CMMException` when the call
//!   returns, even when the call itself succeeded. [`native`] runs one such
//!   call and hands back that message.
//! - **Calls.** [`open`] (`ICC_Profile.getInstance`'s profile load),
//!   [`serialise`] (`getData`), [`from_rgb`] (the `ICC_ColorSpace`
//!   transform from sRGB) and [`to_srgb`] (`ColorConvertOp` to sRGB).
//! - **Outcomes the image cannot fix.** C reads whatever memory lies past
//!   a table a corrupt profile indexes beyond ([`out_of_bounds`]), and
//!   glibc's maths differs in its last bit between CPU builds
//!   ([`libm`]); [`evaluate`] reports both for a run.

// The engine is a numeric port of C, whose integer-to-float conversions
// it keeps as written.
#![allow(clippy::cast_precision_loss)]

mod curve;
mod interpolate;
pub(super) mod libm;
mod link;
mod lut;
mod mpe;
mod number;
mod optimize;
mod pcs;
mod pipeline;
mod profile;
mod tags;
mod transform;
mod types;

use std::cell::{Cell, RefCell};

use link::Link;
pub(crate) use profile::Profile;
pub(super) use transform::Transform;
use transform::{Format, Purpose};

/// The JDK's built-in sRGB profile (`ICC_Profile.getInstance(CS_sRGB)
/// .getData()`, dumped from the image).
const SRGB: &[u8] = include_bytes!("sRGB.pf");

/// The size of the JDK's message buffer, terminator included.
const MESSAGE_BUFFER: usize = 256;

/// `INTENT_PERCEPTUAL`.
const PERCEPTUAL: u32 = 0;
/// `INTENT_RELATIVE_COLORIMETRIC`.
const RELATIVE_COLORIMETRIC: u32 = 1;

thread_local! {
    /// The first error of the native call in progress, as C bytes.
    static FIRST_ERROR: RefCell<Option<Vec<u8>>> = const { RefCell::new(None) };
    /// Whether anything read past a table since [`evaluate`] began.
    static BEYOND: Cell<bool> = const { Cell::new(false) };
}

/// `cmsSignalError` into the JDK's handler: only the first error of a
/// call is kept.
pub(super) fn signal(code: u32, text: &str) {
    FIRST_ERROR.with(|first| {
        let mut first = first.borrow_mut();
        if first.is_none() {
            let mut bytes: Vec<u8> = format!("LCMS error {code}: ")
                .bytes()
                .chain(text.chars().map(|character| character as u32 as u8))
                .collect();
            bytes.truncate(MESSAGE_BUFFER - 1);
            *first = Some(bytes);
        }
    });
}

/// `_cmsTagSignature2String`: the four bytes of a signature as a C
/// string (up to the first zero byte). Bytes above 0x7f are carried as
/// the `char` of the same value and resolved by [`message_text`].
pub(super) fn signature_text(signature: u32) -> String {
    signature
        .to_be_bytes()
        .iter()
        .take_while(|&&byte| byte != 0)
        .map(|&byte| char::from(byte))
        .collect()
}

/// The Java string the JDK makes of the C message: a byte above 0x7f
/// does not survive (probed: `'p\xcbrf'` reads `'prf'`).
fn message_text(bytes: &[u8]) -> String {
    bytes
        .iter()
        .filter(|byte| byte.is_ascii())
        .map(|&byte| char::from(byte))
        .collect()
}

/// Marks a read beyond a table (C would read neighbouring memory).
pub(super) fn out_of_bounds() {
    BEYOND.with(|beyond| beyond.set(true));
}

/// One JDK native call: the value and the first error it signalled.
pub(super) fn native<T>(body: impl FnOnce() -> T) -> (T, Option<String>) {
    let outer = FIRST_ERROR.with(|first| first.borrow_mut().take());
    let value = body();
    let error = FIRST_ERROR.with(|first| {
        let mut first = first.borrow_mut();
        let error = first.take();
        *first = outer;
        error
    });
    (value, error.map(|bytes| message_text(&bytes)))
}

/// What a run of [`evaluate`] touched that the image cannot pin down.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Run {
    /// It called glibc's `exp`, `log`, `pow` or `log10`.
    pub(crate) libm: bool,
    /// It read beyond a table.
    pub(crate) beyond: bool,
}

/// Runs `body` with the fused (`true`) or rounded build of glibc's maths
/// and reports what it touched.
pub(crate) fn evaluate<T>(fused: bool, body: impl FnOnce() -> T) -> (T, Run) {
    let outer = BEYOND.with(|beyond| beyond.replace(false));
    let (value, libm) = libm::with_variant(fused, body);
    let beyond = BEYOND.with(|cell| {
        let beyond = cell.get();
        cell.set(outer || beyond);
        beyond
    });
    (value, Run { libm, beyond })
}

/// A `CMMException`: its message, `None` for none.
pub(super) type CmmError = Option<String>;

/// The profile class of an ICC profile header (`prtr`).
pub(super) const OUTPUT_CLASS: u32 = profile::OUTPUT_CLASS;

/// `LCMS.loadProfileNative`: the profile, if lcms2 opens it. Errors
/// signalled while it opens are dropped, as the JDK drops them when the
/// open succeeds.
pub(super) fn open(data: &[u8]) -> Option<Profile> {
    native(|| Profile::open(data)).0
}

/// `ICC_Profile.getData` of a loaded profile (`cmsSaveProfileToMem`):
/// the `CMMException` it throws, if any.
pub(super) fn serialise(profile: &Profile) -> Result<(), CmmError> {
    let (saved, error) = native(|| profile.save());
    match (saved, error) {
        (_, Some(message)) => Err(Some(message)),
        (true, None) => Ok(()),
        (false, None) => Err(Some("Can not access specified profile.".to_owned())),
    }
}

/// A 16-bit `PT_ANY` format of `channels` channels.
fn words(channels: usize) -> Format {
    Format {
        channels,
        bytes: 2,
        pixel_type: 0,
    }
}

/// An 8-bit `PT_ANY` format of `channels` channels.
fn bytes(channels: usize) -> Format {
    Format {
        channels,
        bytes: 1,
        pixel_type: 0,
    }
}

/// The JDK's transform construction: the first error of the call wins,
/// and a construction that fails silently is `Cannot get color
/// transform`.
fn construct(build: impl FnOnce() -> Option<Transform>) -> Result<Transform, CmmError> {
    match native(build) {
        (_, Some(message)) => Err(Some(message)),
        (Some(transform), None) => Ok(transform),
        (None, None) => Err(Some("Cannot get color transform".to_owned())),
    }
}

/// The `ICC_ColorSpace` transform from sRGB to the profile (perceptual,
/// 16-bit samples, three channels in and the profile's count out).
pub(super) fn from_rgb(profile: &mut Profile, components: usize) -> Result<Transform, CmmError> {
    construct(|| {
        let mut srgb = Profile::open(SRGB)?;
        let mut chain = [Link::Profile(&mut srgb), Link::Profile(profile)];
        transform::create(
            &mut chain,
            PERCEPTUAL,
            words(3),
            words(components),
            Purpose::Convert,
        )
    })
}

/// The `ColorConvertOp` transform from the profile to sRGB over 8-bit
/// three-channel rasters: relative colorimetric for an output (`prtr`)
/// profile, perceptual otherwise.
pub(super) fn to_srgb(profile: &mut Profile) -> Result<Transform, CmmError> {
    let intent = if profile.class == OUTPUT_CLASS {
        RELATIVE_COLORIMETRIC
    } else {
        PERCEPTUAL
    };
    construct(|| {
        let mut srgb = Profile::open(SRGB)?;
        let mut chain = [Link::Profile(profile), Link::Profile(&mut srgb)];
        transform::create(&mut chain, intent, bytes(3), bytes(3), Purpose::Convert)
    })
}

/// `cmsDoTransform` of 8-bit pixels in place, as one native call whose
/// first error becomes a `CMMException`.
pub(super) fn convert(transform: &Transform, pixels: &mut [u8]) -> Result<(), CmmError> {
    match native(|| transform.apply8(pixels)) {
        ((), Some(message)) => Err(Some(message)),
        ((), None) => Ok(()),
    }
}

/// The colour space signature of a loaded profile.
pub(super) fn color_space_of(profile: &Profile) -> u32 {
    profile.color_space
}
