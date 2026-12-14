//! `PDFBox` 2.0.35's page model as the text engine and Tika read it:
//! `PDPageTree` iteration ([`pages`]), `PDPage` ([`Page`]: inherited
//! resources, boxes and rotation, the content streams, thread beads,
//! annotations), `PDRectangle` ([`Rectangle`]) and `PDResources` with the
//! document's `ResourceCache` ([`Resources`], [`ResourceCache`]).

mod rectangle;
mod resources;
mod tree;

#[cfg(test)]
mod tests;

use std::cell::OnceCell;
use std::rc::Rc;

use crate::tika::pdf::cos::{Dictionary, Object, Objects, PdfError, PdfResult};
use crate::tika::pdf::filter::{MAXIMUM_DECODED, decode_stream};

pub(crate) use rectangle::{Rectangle, java_max, java_min};
pub(crate) use resources::{FontHandle, FormKind, ResourceCache, Resources, XObject};
#[allow(
    unused_imports,
    reason = "the page list the Tika layer (in progress) iterates"
)]
pub(crate) use tree::pages;
pub(crate) use tree::{
    array_element, array_entry, as_dictionary, dictionary_entry, inheritable_attribute, same_object,
};

/// `PDPage`: one page dictionary from the tree, with its lazily read
/// `PDResources` (`getResources` caches them on the `PDPage` instance, so
/// direct fonts are shared for the page's life).
#[derive(Debug)]
pub(crate) struct Page {
    /// The page dictionary (a `Dictionary`, or a `Stream` used as one).
    node: Object,
    /// `pageResources`, once read: `None` inside when the page inherits no
    /// resources dictionary.
    resources: OnceCell<Option<Rc<Resources>>>,
}

impl Page {
    /// A page over its dictionary object.
    pub(crate) fn new(node: Object) -> Self {
        Self {
            node,
            resources: OnceCell::new(),
        }
    }

    /// `getCOSObject`: the page dictionary.
    pub(crate) fn dictionary(&self) -> &Dictionary {
        as_dictionary(&self.node)
    }

    /// `getResources`: the inherited `/Resources` dictionary over the
    /// document's cache, read once per page.
    pub(crate) fn resources(&self, objects: &Objects) -> PdfResult<Option<Rc<Resources>>> {
        if let Some(resources) = self.resources.get() {
            return Ok(resources.clone());
        }
        let resources = match inheritable_attribute(&self.node, "Resources", objects)? {
            Some(Object::Dictionary(dictionary)) => {
                Some(Rc::new(Resources::new((*dictionary).clone(), true)))
            }
            Some(Object::Stream(stream)) => {
                Some(Rc::new(Resources::new(stream.dictionary.clone(), true)))
            }
            _ => None,
        };
        Ok(self.resources.get_or_init(|| resources).clone())
    }

    /// `getMediaBox`: the inherited `/MediaBox` array, else U.S. Letter.
    pub(crate) fn media_box(&self, objects: &Objects) -> PdfResult<Rectangle> {
        match inheritable_attribute(&self.node, "MediaBox", objects)? {
            Some(Object::Array(array)) => Rectangle::from_array(&array, objects),
            _ => Ok(Rectangle::LETTER),
        }
    }

    /// `getCropBox`: the inherited `/CropBox` clipped to the media box,
    /// else the media box.
    pub(crate) fn crop_box(&self, objects: &Objects) -> PdfResult<Rectangle> {
        match inheritable_attribute(&self.node, "CropBox", objects)? {
            Some(Object::Array(array)) => {
                let crop = Rectangle::from_array(&array, objects)?;
                let media = self.media_box(objects)?;
                Ok(Rectangle {
                    lower_left_x: java_max(media.lower_left_x, crop.lower_left_x),
                    lower_left_y: java_max(media.lower_left_y, crop.lower_left_y),
                    upper_right_x: java_min(media.upper_right_x, crop.upper_right_x),
                    upper_right_y: java_min(media.upper_right_y, crop.upper_right_y),
                })
            }
            _ => self.media_box(objects),
        }
    }

    /// `getRotation`: the inherited `/Rotate` when a multiple of 90,
    /// normalised to 0, 90, 180 or 270; else 0.
    pub(crate) fn rotation(&self, objects: &Objects) -> PdfResult<i32> {
        let value = inheritable_attribute(&self.node, "Rotate", objects)?;
        let angle = match value {
            Some(number @ (Object::Integer(_) | Object::Real(_))) => number.as_i32(),
            _ => None,
        };
        Ok(match angle {
            Some(angle) if angle % 90 == 0 => (angle % 360 + 360) % 360,
            _ => 0,
        })
    }

    /// `hasContents`: a `/Contents` stream whose dictionary has entries
    /// (`COSStream.size()` counts them), or a non-empty array.
    pub(crate) fn has_contents(&self, objects: &Objects) -> PdfResult<bool> {
        Ok(match objects.lookup(self.dictionary(), "Contents")? {
            Some(Object::Stream(stream)) => !stream.dictionary.is_empty(),
            Some(Object::Array(array)) => !array.is_empty(),
            _ => false,
        })
    }

    /// `getContents`, as the segments of its input stream: a stream's
    /// decoded bytes, or every stream of a non-empty array decoded and
    /// followed by a `\n` segment (other elements skipped), or nothing.
    /// Every stream is decoded before any is parsed.
    pub(crate) fn contents(&self, objects: &Objects) -> PdfResult<Vec<Vec<u8>>> {
        match objects.lookup(self.dictionary(), "Contents")? {
            Some(Object::Stream(stream)) => Ok(vec![decode_stream(&stream, objects)?]),
            Some(Object::Array(array)) => {
                let mut segments = Vec::new();
                let mut total_bytes = 0_usize;
                for index in 0..array.len() {
                    if let Some(Object::Stream(stream)) = array_element(&array, index, objects)? {
                        let decoded = decode_stream(&stream, objects)?;
                        total_bytes = total_bytes
                            .checked_add(decoded.len())
                            .filter(|&total| total <= MAXIMUM_DECODED)
                            .ok_or_else(|| {
                                PdfError::Undecidable(
                                    crate::tika::Undecidable::Heap,
                                    format!("decoded page contents beyond {MAXIMUM_DECODED} bytes"),
                                )
                            })?;
                        segments.push(decoded);
                        segments.push(b"\n".to_vec());
                    }
                }
                Ok(segments)
            }
            _ => Ok(Vec::new()),
        }
    }

    /// `getThreadBeads`: each `/B` element resolved, `Some` when it is a
    /// dictionary (`PDThreadBead`), else `None`.
    pub(crate) fn thread_beads(&self, objects: &Objects) -> PdfResult<Vec<Option<Object>>> {
        let Some(beads) = array_entry(self.dictionary(), "B", objects)? else {
            return Ok(Vec::new());
        };
        let mut result = Vec::with_capacity(beads.len());
        for index in 0..beads.len() {
            let bead = array_element(&beads, index, objects)?;
            result.push(bead.filter(|bead| bead.as_dictionary().is_some()));
        }
        Ok(result)
    }
}
