//! Tika's `TikaAcroFormFixup`: `PDFParser.extractMetadata` calls
//! `getAcroForm(fixup)` once, which runs `PDFBox`'s
//! `AcroFormDefaultsProcessor.verifyOrCreateDefaults` on the form
//! dictionary before anything else reads it. The processor changes the
//! document's objects in place, so every later reader — the pages'
//! resources, the document information, the form itself — sees its
//! changes wherever it shares the changed dictionaries:
//!
//! * a `/DA` that is not a string becomes `(/Helv 0 Tf 0 g )`;
//! * a `/DR` that is not a dictionary becomes a new empty one, and so does
//!   its `/Font`;
//! * `/Helv` and `/ZaDb` are added to the font dictionary where it lacks
//!   the key, as the standard 14 `Helvetica` and `ZapfDingbats`
//!   dictionaries `PDType1Font` builds.
//!
//! froe's objects are shared by reference count; a change is made to the
//! nearest indirect object (or the trailer) that holds the changed
//! dictionary directly, which every reference then resolves to.

use std::rc::Rc;

use crate::tika::pdf::cos::{Dictionary, Object, ObjectKey, PdfResult};
use crate::tika::pdf::parser::LoadedDocument;

/// `AcroFormDefaultsProcessor`'s `adobeDefaultAppearanceString`.
const DEFAULT_APPEARANCE: &[u8] = b"/Helv 0 Tf 0 g ";

/// Where a dictionary is held: an indirect object or the trailer, then a
/// path of keys through direct dictionaries.
#[derive(Clone)]
struct Location {
    /// The object holding it.
    holder: Holder,
    /// The keys from the holder down to it.
    path: Vec<Rc<str>>,
}

/// The root of a [`Location`].
#[derive(Clone, Copy)]
enum Holder {
    /// The trailer dictionary.
    Trailer,
    /// An indirect object.
    Object(ObjectKey),
}

/// `getAcroForm(new TikaAcroFormFixup(document))`'s `apply`.
pub(super) fn apply(loaded: &mut LoadedDocument) -> PdfResult<()> {
    let root = Location {
        holder: Holder::Trailer,
        path: Vec::new(),
    };
    let Some(catalog) = child(loaded, &root, "Root")? else {
        return Ok(());
    };
    let Some(form) = child(loaded, &catalog, "AcroForm")? else {
        return Ok(());
    };
    // `getDefaultAppearance()`: `getString(DA, "")`.
    let appearance_empty = match get(loaded, &form, "DA")? {
        Some(Object::String(bytes)) => super::strings::text_string(&bytes).is_empty(),
        _ => true,
    };
    if appearance_empty {
        modify(loaded, &form, |dictionary| {
            dictionary.set("DA", Object::String(Rc::from(DEFAULT_APPEARANCE)));
        });
    }
    let resources = if let Some(resources) = child(loaded, &form, "DR")? {
        resources
    } else {
        modify(loaded, &form, |dictionary| {
            dictionary.set("DR", Object::Dictionary(Rc::new(Dictionary::new())));
        });
        within(&form, "DR")
    };
    let fonts = if let Some(fonts) = child(loaded, &resources, "Font")? {
        fonts
    } else {
        modify(loaded, &resources, |dictionary| {
            dictionary.set("Font", Object::Dictionary(Rc::new(Dictionary::new())));
        });
        within(&resources, "Font")
    };
    for (name, base_font) in [("Helv", "Helvetica"), ("ZaDb", "ZapfDingbats")] {
        if !holds(loaded, &fonts, name) {
            let font = standard_font(base_font);
            modify(loaded, &fonts, |dictionary| {
                dictionary.set(name, Object::Dictionary(Rc::new(font)));
            });
        }
    }
    Ok(())
}

/// `new PDType1Font(baseFont)`'s dictionary: `/Type /Font`, `/Subtype
/// /Type1`, `/BaseFont`, and `/Encoding /WinAnsiEncoding` but for
/// `ZapfDingbats` and `Symbol`.
fn standard_font(base_font: &str) -> Dictionary {
    let mut font = Dictionary::new();
    font.set("Type", Object::Name(Rc::from("Font")));
    font.set("Subtype", Object::Name(Rc::from("Type1")));
    font.set("BaseFont", Object::Name(Rc::from(base_font)));
    if base_font != "ZapfDingbats" && base_font != "Symbol" {
        font.set("Encoding", Object::Name(Rc::from("WinAnsiEncoding")));
    }
    font
}

/// The location of a direct dictionary `key` inside `parent`.
fn within(parent: &Location, key: &str) -> Location {
    let mut path = parent.path.clone();
    path.push(Rc::from(key));
    Location {
        holder: parent.holder,
        path,
    }
}

/// The dictionary at `location`, as it is now.
fn dictionary_at(loaded: &LoadedDocument, location: &Location) -> PdfResult<Dictionary> {
    let mut current = match location.holder {
        Holder::Trailer => loaded.trailer.clone(),
        Holder::Object(key) => {
            let object = loaded.objects.resolve(&Object::Reference(key))?;
            object
                .as_dictionary()
                .cloned()
                .expect("a location holds a dictionary")
        }
    };
    for key in &location.path {
        current = current
            .get(key)
            .and_then(Object::as_dictionary)
            .cloned()
            .expect("a location's path runs through direct dictionaries");
    }
    Ok(current)
}

/// `getDictionaryObject(key)` of the dictionary at `location`.
fn get(loaded: &LoadedDocument, location: &Location, key: &str) -> PdfResult<Option<Object>> {
    let dictionary = dictionary_at(loaded, location)?;
    loaded.objects.lookup(&dictionary, key)
}

/// `containsKey(key)` of the dictionary at `location`.
fn holds(loaded: &LoadedDocument, location: &Location, key: &str) -> bool {
    dictionary_at(loaded, location).is_ok_and(|dictionary| dictionary.contains(key))
}

/// `getCOSDictionary(key)` of the dictionary at `location`, as a location:
/// an indirect dictionary is held by its object, a direct one by its
/// parent's holder.
fn child(loaded: &LoadedDocument, location: &Location, key: &str) -> PdfResult<Option<Location>> {
    let dictionary = dictionary_at(loaded, location)?;
    Ok(match dictionary.get(key) {
        Some(reference @ Object::Reference(target)) => loaded
            .objects
            .resolve(reference)?
            .as_dictionary()
            .map(|_| Location {
                holder: Holder::Object(*target),
                path: Vec::new(),
            }),
        Some(Object::Dictionary(_) | Object::Stream(_)) => Some(within(location, key)),
        _ => None,
    })
}

/// Changes the dictionary at `location` in place.
fn modify(loaded: &mut LoadedDocument, location: &Location, change: impl FnOnce(&mut Dictionary)) {
    match location.holder {
        Holder::Trailer => modify_in(&mut loaded.trailer, &location.path, change),
        Holder::Object(key) => {
            if let Some(Ok(object)) = loaded.objects.table.get_mut(&key) {
                match object {
                    Object::Dictionary(dictionary) => {
                        modify_in(Rc::make_mut(dictionary), &location.path, change);
                    }
                    Object::Stream(stream) => {
                        modify_in(&mut Rc::make_mut(stream).dictionary, &location.path, change);
                    }
                    _ => {}
                }
            }
        }
    }
}

/// Follows `path` down from `dictionary` and changes the dictionary there.
fn modify_in(dictionary: &mut Dictionary, path: &[Rc<str>], change: impl FnOnce(&mut Dictionary)) {
    let Some((first, rest)) = path.split_first() else {
        change(dictionary);
        return;
    };
    let Some(mut entry) = dictionary.get(first).cloned() else {
        return;
    };
    match &mut entry {
        Object::Dictionary(inner) => modify_in(Rc::make_mut(inner), rest, change),
        Object::Stream(inner) => modify_in(&mut Rc::make_mut(inner).dictionary, rest, change),
        _ => return,
    }
    dictionary.set(first, entry);
}
