//! `COSDictionary` and `COSArray` getters as `PDFBox` 2.0.35 defines them,
//! over the shared object model.

use std::rc::Rc;

use super::strings::text_string;
use crate::tika::pdf::cos::{Dictionary, Object, ObjectKey, Objects, PdfResult, Stream};

/// A resolved `COSDictionary` — a `COSStream` is one too — keeping the
/// identity Java compares with `==`.
#[derive(Clone, Debug)]
pub(super) enum Node {
    /// A plain dictionary.
    Plain(Rc<Dictionary>),
    /// A stream, seen as its dictionary.
    Stream(Rc<Stream>),
}

impl Node {
    /// The dictionary an object is, if it is one (`instanceof COSDictionary`).
    pub(super) fn of(object: &Object) -> Option<Self> {
        match object {
            Object::Dictionary(dictionary) => Some(Self::Plain(Rc::clone(dictionary))),
            Object::Stream(stream) => Some(Self::Stream(Rc::clone(stream))),
            _ => None,
        }
    }

    /// An empty dictionary, as `new COSDictionary()`.
    pub(super) fn empty() -> Self {
        Self::Plain(Rc::new(Dictionary::new()))
    }

    /// The entries.
    pub(super) fn dictionary(&self) -> &Dictionary {
        match self {
            Self::Plain(dictionary) => dictionary,
            Self::Stream(stream) => &stream.dictionary,
        }
    }

    /// The object's identity, for Java's identity comparisons and hash sets.
    pub(super) fn identity(&self) -> usize {
        match self {
            Self::Plain(dictionary) => Rc::as_ptr(dictionary) as usize,
            Self::Stream(stream) => Rc::as_ptr(stream) as usize,
        }
    }
}

/// `getDictionaryObject(key)`: the resolved value, `COSNull` as absent.
pub(super) fn item(
    objects: &Objects,
    dictionary: &Dictionary,
    key: &str,
) -> PdfResult<Option<Object>> {
    objects.lookup(dictionary, key)
}

/// `getCOSDictionary(key)`.
pub(super) fn dictionary(
    objects: &Objects,
    dictionary: &Dictionary,
    key: &str,
) -> PdfResult<Option<Node>> {
    Ok(item(objects, dictionary, key)?.as_ref().and_then(Node::of))
}

/// `getCOSArray(key)`.
pub(super) fn array(
    objects: &Objects,
    dictionary: &Dictionary,
    key: &str,
) -> PdfResult<Option<Rc<Vec<Object>>>> {
    Ok(match item(objects, dictionary, key)? {
        Some(Object::Array(array)) => Some(array),
        _ => None,
    })
}

/// `getString(key)`: a string's text, else `null`.
pub(super) fn string(
    objects: &Objects,
    dictionary: &Dictionary,
    key: &str,
) -> PdfResult<Option<String>> {
    Ok(match item(objects, dictionary, key)? {
        Some(Object::String(bytes)) => Some(text_string(&bytes)),
        _ => None,
    })
}

/// `getNameAsString(key)`: a name, or a string's text.
pub(super) fn name_or_string(
    objects: &Objects,
    dictionary: &Dictionary,
    key: &str,
) -> PdfResult<Option<String>> {
    Ok(match item(objects, dictionary, key)? {
        Some(Object::Name(name)) => Some(name.to_string()),
        Some(Object::String(bytes)) => Some(text_string(&bytes)),
        _ => None,
    })
}

/// `getInt(key, default)`: a number's `intValue`.
pub(super) fn integer(
    objects: &Objects,
    dictionary: &Dictionary,
    key: &str,
    default: i32,
) -> PdfResult<i32> {
    Ok(item(objects, dictionary, key)?
        .and_then(|value| value.as_i32())
        .unwrap_or(default))
}

/// `COSArray.getObject(index)`: the element resolved, `COSNull` as `null`.
pub(super) fn element(objects: &Objects, element: &Object) -> PdfResult<Option<Object>> {
    Ok(match objects.resolve(element)? {
        Object::Null => None,
        resolved => Some(resolved),
    })
}

/// How many times `key` is referenced from the trailer and every loaded
/// object: whether a dictionary `PDFBox` changes in place can be seen from
/// elsewhere.
pub(super) fn reference_count(objects: &Objects, trailer: &Dictionary, key: ObjectKey) -> usize {
    let mut count = count_in_dictionary(trailer, key);
    for object in objects.table.values().flatten() {
        count += count_in(object, key);
    }
    count
}

/// References to `key` inside `object`.
fn count_in(object: &Object, key: ObjectKey) -> usize {
    match object {
        Object::Reference(found) => usize::from(*found == key),
        Object::Array(array) => array.iter().map(|element| count_in(element, key)).sum(),
        Object::Dictionary(dictionary) => count_in_dictionary(dictionary, key),
        Object::Stream(stream) => count_in_dictionary(&stream.dictionary, key),
        _ => 0,
    }
}

/// References to `key` among a dictionary's values.
fn count_in_dictionary(dictionary: &Dictionary, key: ObjectKey) -> usize {
    dictionary
        .entries()
        .map(|(_, value)| count_in(value, key))
        .sum()
}
