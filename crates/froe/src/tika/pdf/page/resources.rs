//! `PDResources` and the document's `DefaultResourceCache`, for the
//! lookups the text engine makes.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::tika::pdf::cos::{Dictionary, Object, ObjectKey, Objects, PdfError, PdfResult, Stream};
use crate::tika::pdf::font::{Font, load_font};

use super::tree::{dictionary_entry, name_entry, object_identity};

/// A `PDFont` instance and its `COSDictionary`: `PDFStreamEngine` and
/// `PDFTextStripper` compare fonts by instance (`==`) and by dictionary
/// (`PDFont.hashCode`/`equals` use `getCOSObject`).
#[derive(Clone)]
pub(crate) struct FontHandle {
    /// The font instance, shared as `PDFBox` shares it.
    pub(crate) font: Rc<RefCell<Font>>,
    /// The font dictionary object, for identity.
    pub(crate) dictionary: Object,
}

impl std::fmt::Debug for FontHandle {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("FontHandle")
            .field("dictionary", &self.dictionary)
            .finish_non_exhaustive()
    }
}

impl FontHandle {
    /// `PDFontFactory.createFont(dictionary)`: a new instance.
    pub(crate) fn load(dictionary: &Object, objects: &Objects) -> PdfResult<Self> {
        let Some(entries) = dictionary.as_dictionary() else {
            return Err(PdfError::Runtime(
                "java.lang.ClassCastException: font is not a dictionary".into(),
            ));
        };
        Ok(Self {
            font: Rc::new(RefCell::new(load_font(entries, objects)?)),
            dictionary: dictionary.clone(),
        })
    }

    /// Whether both handles are the same `PDFont` instance.
    pub(crate) fn same_instance(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.font, &other.font)
    }
}

/// `DefaultResourceCache`: fonts by the indirect object or direct dictionary
/// identity they came from. Only fonts are cached here; the other resources
/// `PDFBox` caches are stateless for text extraction, so re-reading them is
/// equivalent.
#[derive(Debug, Default)]
pub(crate) struct ResourceCache {
    /// Fonts by indirect object key.
    fonts: RefCell<HashMap<ObjectKey, FontHandle>>,
    /// Direct font dictionaries cached by [`object_identity`] and pinned so
    /// their `Rc` allocations stay live for the cache's lifetime.
    direct_fonts: RefCell<HashMap<(u8, usize), (Object, FontHandle)>>,
}

impl ResourceCache {
    /// An empty cache (`PDDocument`'s, one per document).
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Resolves `entry` (such as an `ExtGState` `/Font` setting element) and
    /// caches the loaded [`FontHandle`] by [`ObjectKey`] for indirect
    /// references or by dictionary `Rc::as_ptr` identity (pinning the `Object`)
    /// for direct dictionaries.
    pub(crate) fn font_for_entry(
        &self,
        entry: &Object,
        objects: &Objects,
    ) -> PdfResult<Option<FontHandle>> {
        if let Object::Reference(key) = entry {
            if let Some(cached) = self.fonts.borrow().get(key) {
                return Ok(Some(cached.clone()));
            }
            let resolved = objects.resolve(entry)?;
            if resolved.as_dictionary().is_none() {
                return Ok(None);
            }
            let handle = FontHandle::load(&resolved, objects)?;
            self.fonts.borrow_mut().insert(*key, handle.clone());
            return Ok(Some(handle));
        }
        if entry.as_dictionary().is_some()
            && let Some(identity) = object_identity(entry)
        {
            if let Some((_, cached)) = self.direct_fonts.borrow().get(&identity) {
                return Ok(Some(cached.clone()));
            }
            let handle = FontHandle::load(entry, objects)?;
            self.direct_fonts
                .borrow_mut()
                .insert(identity, (entry.clone(), handle.clone()));
            return Ok(Some(handle));
        }
        Ok(None)
    }
}

/// What `PDXObject.createXObject` makes of an `/XObject` entry.
#[derive(Clone, Debug)]
pub(crate) enum XObject {
    /// `PDFormXObject` or `PDTransparencyGroup`.
    Form(Rc<Stream>, FormKind),
    /// `PDImageXObject` or `PDPostScriptXObject`: nothing for text.
    Other,
}

/// Which form class `createXObject` instantiates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FormKind {
    /// `PDFormXObject`.
    Form,
    /// `PDTransparencyGroup` (`/Group` with `/S /Transparency`).
    TransparencyGroup,
}

/// `PDResources`: a resource dictionary, whether the document's cache
/// applies, and its own direct-font cache.
#[derive(Debug)]
pub(crate) struct Resources {
    /// The resource dictionary.
    dictionary: Dictionary,
    /// Whether the instance was built with the document's `ResourceCache`
    /// (`new PDResources()` has none).
    cached: bool,
    /// `directFontCache`: fonts given inline, by name.
    direct_fonts: RefCell<HashMap<String, FontHandle>>,
}

impl Resources {
    /// `new PDResources(dictionary, cache)`, with or without the cache.
    pub(crate) fn new(dictionary: Dictionary, cached: bool) -> Self {
        Self {
            dictionary,
            cached,
            direct_fonts: RefCell::new(HashMap::new()),
        }
    }

    /// `new PDResources()`: empty, uncached.
    pub(crate) fn empty() -> Self {
        Self::new(Dictionary::new(), false)
    }

    /// Whether the document's `ResourceCache` applies (`cache != null`).
    pub(crate) fn is_cached(&self) -> bool {
        self.cached
    }

    /// `getIndirect(kind, name)`: the raw entry's key when it is a reference.
    fn indirect(&self, kind: &str, name: &str, objects: &Objects) -> PdfResult<Option<ObjectKey>> {
        let Some(category) = dictionary_entry(&self.dictionary, kind, objects)? else {
            return Ok(None);
        };
        let entries = category.as_dictionary().expect("a dictionary entry");
        Ok(match entries.get(name) {
            Some(Object::Reference(key)) => Some(*key),
            _ => None,
        })
    }

    /// `get(kind, name)`: the resolved entry, `null` as `None`.
    fn get(&self, kind: &str, name: &str, objects: &Objects) -> PdfResult<Option<Object>> {
        let Some(category) = dictionary_entry(&self.dictionary, kind, objects)? else {
            return Ok(None);
        };
        objects.lookup(category.as_dictionary().expect("a dictionary entry"), name)
    }

    /// `getFont(name)`: from the document cache (an indirect font) or the
    /// direct-font cache, else created and cached.
    pub(crate) fn font(
        &self,
        name: &str,
        objects: &Objects,
        cache: &ResourceCache,
    ) -> PdfResult<Option<FontHandle>> {
        let indirect = self.indirect("Font", name, objects)?;
        if let Some(key) = indirect {
            if let Some(font) = cache.fonts.borrow().get(&key).filter(|_| self.cached) {
                return Ok(Some(font.clone()));
            }
        } else if let Some(font) = self.direct_fonts.borrow().get(name) {
            return Ok(Some(font.clone()));
        }
        let font = match self.get("Font", name, objects)? {
            Some(base) if base.as_dictionary().is_some() => Some(FontHandle::load(&base, objects)?),
            _ => None,
        };
        if let Some(font) = &font {
            match indirect {
                Some(key) if self.cached => {
                    cache.fonts.borrow_mut().insert(key, font.clone());
                }
                Some(_) => {}
                None => {
                    self.direct_fonts
                        .borrow_mut()
                        .insert(name.to_owned(), font.clone());
                }
            }
        }
        Ok(font)
    }

    /// `getExtGState(name)`: the dictionary when the entry is one.
    pub(crate) fn ext_g_state(&self, name: &str, objects: &Objects) -> PdfResult<Option<Object>> {
        Ok(self
            .get("ExtGState", name, objects)?
            .filter(|base| base.as_dictionary().is_some()))
    }

    /// `getProperties(name)`: the property list's dictionary when the entry
    /// is one.
    pub(crate) fn properties(&self, name: &str, objects: &Objects) -> PdfResult<Option<Object>> {
        Ok(self
            .get("Properties", name, objects)?
            .filter(|base| base.as_dictionary().is_some()))
    }

    /// `isImageXObject(name)`: a stream whose `/Subtype` is `/Image`.
    pub(crate) fn is_image_x_object(&self, name: &str, objects: &Objects) -> PdfResult<bool> {
        Ok(match self.get("XObject", name, objects)? {
            Some(Object::Stream(stream)) => {
                name_entry(&stream.dictionary, "Subtype", objects)?.as_deref() == Some("Image")
            }
            _ => false,
        })
    }

    /// `getXObject(name)` through `PDXObject.createXObject`: `None` for a
    /// missing entry; an `IOException` for a non-stream or an unknown
    /// `/Subtype`.
    pub(crate) fn x_object(&self, name: &str, objects: &Objects) -> PdfResult<Option<XObject>> {
        let Some(base) = self.get("XObject", name, objects)? else {
            return Ok(None);
        };
        let Object::Stream(stream) = base else {
            return Err(PdfError::Io(format!(
                "Unexpected object type: {}",
                java_class_name(&base)
            )));
        };
        let subtype = name_as_string(&stream.dictionary, "Subtype", objects)?;
        match subtype.as_deref() {
            // `isImageXObject` already skipped a `/Subtype /Image` name; a
            // string `(Image)` reaches the `PDImageXObject` constructor,
            // which only reads `/Filter` (no exception) and, as the form
            // constructors do, rewrites `/Type` and `/Subtype` as names
            // — invisible here, as the stream was parsed and decrypted
            // already and `DrawObject` does nothing with an image.
            Some("Image" | "PS") => Ok(Some(XObject::Other)),
            Some("Form") => {
                let group = dictionary_entry(&stream.dictionary, "Group", objects)?;
                let transparency = match group {
                    Some(group) => {
                        let entries = group.as_dictionary().expect("a dictionary entry");
                        name_entry(entries, "S", objects)?.as_deref() == Some("Transparency")
                    }
                    None => false,
                };
                let kind = if transparency {
                    FormKind::TransparencyGroup
                } else {
                    FormKind::Form
                };
                Ok(Some(XObject::Form(stream, kind)))
            }
            other => Err(PdfError::Io(format!(
                "Invalid XObject Subtype: {}",
                other.unwrap_or("null")
            ))),
        }
    }
}

/// `COSDictionary.getNameAsString(key)`: a name, or a string's text.
fn name_as_string(
    dictionary: &Dictionary,
    key: &str,
    objects: &Objects,
) -> PdfResult<Option<String>> {
    Ok(match objects.lookup(dictionary, key)? {
        Some(Object::Name(name)) => Some(name.to_string()),
        Some(Object::String(bytes)) => Some(String::from_utf16_lossy(
            &crate::tika::pdf::text::cos_string_text(&bytes),
        )),
        _ => None,
    })
}

/// The Java class name of a COS object, as `getClass().getName()` gives it.
fn java_class_name(object: &Object) -> &'static str {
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

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::ResourceCache;
    use crate::tika::pdf::cos::{Dictionary, Object, ObjectKey, Objects};

    fn helvetica_dict() -> Dictionary {
        let mut dict = Dictionary::new();
        dict.set("Type", Object::Name(Rc::from("Font")));
        dict.set("Subtype", Object::Name(Rc::from("Type1")));
        dict.set("BaseFont", Object::Name(Rc::from("Helvetica")));
        dict
    }

    #[test]
    fn font_for_entry_caches_indirect_and_direct_dictionaries() {
        let font_key = ObjectKey {
            number: 42,
            generation: 0,
        };
        let mut objects = Objects::default();
        objects
            .table
            .insert(font_key, Ok(Object::Dictionary(Rc::new(helvetica_dict()))));

        let cache = ResourceCache::new();
        let indirect_ref = Object::Reference(font_key);
        let first_indirect = cache
            .font_for_entry(&indirect_ref, &objects)
            .unwrap()
            .expect("indirect font");
        let second_indirect = cache
            .font_for_entry(&indirect_ref, &objects)
            .unwrap()
            .expect("cached indirect font");
        assert!(first_indirect.same_instance(&second_indirect));

        let direct_dict = Object::Dictionary(Rc::new(helvetica_dict()));
        let first_direct = cache
            .font_for_entry(&direct_dict, &objects)
            .unwrap()
            .expect("direct font");
        let second_direct = cache
            .font_for_entry(&direct_dict, &objects)
            .unwrap()
            .expect("cached direct font");
        assert!(first_direct.same_instance(&second_direct));
        assert!(!first_indirect.same_instance(&first_direct));

        assert!(
            cache
                .font_for_entry(&Object::Null, &objects)
                .unwrap()
                .is_none()
        );
    }
}
