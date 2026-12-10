//! The parts of `LittleCMS` 2.17 (as the JDK 21 bundles it, behind
//! `sun.java2d.cmm.lcms.LCMS`) that a JPEG's embedded ICC profile reaches:
//! loading the profile, serialising it (`getData`), the `sRGB` → profile
//! transform `ICC_ColorSpace.fromRGB` builds, and the profile → `sRGB`
//! transform `ColorConvertOp` applies to 8-bit pixels.
//!
//! `LittleCMS` reports errors through the JDK's handler, which raises a
//! `CMMException` ("LCMS error N: message") for the first error of a
//! native call and lets the call finish; the call's caller sees that
//! exception even when the call succeeded. [`signal`] keeps that first
//! message until the boundary takes it.

#![expect(
    clippy::cast_precision_loss,
    reason = "C converts table sizes and indices to `double` and `float`; every one is far below 2^24"
)]

mod curve;
mod interpolate;
mod libm;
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

pub(super) use profile::Profile;
pub(super) use transform::Transform;

/// `ERR_MSG_SIZE` - 1: the handler's `snprintf` truncation.
const MESSAGE_LIMIT: usize = 255;

thread_local! {
    /// The message of the first error since the native call began.
    static PENDING: RefCell<Option<String>> = const { RefCell::new(None) };
    /// Whether a read went beyond a table since [`evaluate`] began.
    static BEYOND: Cell<bool> = const { Cell::new(false) };
}

/// What a run of [`evaluate`] met besides its value.
#[derive(Clone, Copy, Debug)]
pub(super) struct Run {
    /// It called glibc's `exp`, `log`, `pow` or `log10`.
    pub(super) libm: bool,
    /// C would have read memory beyond a table.
    pub(super) beyond: bool,
}

/// Runs `body` with glibc's FMA builds (`fused`) or its SSE2 ones, and
/// tells what it met.
pub(super) fn evaluate<T>(fused: bool, body: impl FnOnce() -> T) -> (T, Run) {
    let previous = BEYOND.with(|beyond| beyond.replace(false));
    let (value, libm) = libm::with_variant(fused, body);
    let beyond = BEYOND.with(|cell| cell.replace(previous || cell.get()));
    (value, Run { libm, beyond })
}

/// `cmsSignalError(ContextID, code, text)` through the JDK's
/// `errorHandler`: only the first error of a native call is kept.
fn signal(code: u32, text: &str) {
    PENDING.with(|pending| {
        let mut pending = pending.borrow_mut();
        if pending.is_none() {
            let mut message = format!("LCMS error {code}: {text}");
            if message.len() > MESSAGE_LIMIT {
                let mut end = MESSAGE_LIMIT;
                while !message.is_char_boundary(end) {
                    end -= 1;
                }
                message.truncate(end);
            }
            *pending = Some(message);
        }
    });
}

/// The start of a native call: no error pending.
fn begin() {
    PENDING.with(|pending| pending.borrow_mut().take());
}

/// The end of a native call: the error its handler raised, if any.
fn finish() -> Option<String> {
    PENDING.with(|pending| pending.borrow_mut().take())
}

/// A read C makes beyond a table, which only a profile `LittleCMS` itself
/// let through could drive: C reads whatever is there, the port reads 0
/// and [`evaluate`] reports it.
fn out_of_bounds() {
    BEYOND.with(|beyond| beyond.set(true));
}

/// `_cmsTagSignature2String`: the four bytes as C characters, up to a NUL.
fn signature_text(signature: u32) -> String {
    signature
        .to_be_bytes()
        .iter()
        .take_while(|&&byte| byte != 0)
        .map(|&byte| char::from(byte))
        .collect()
}
