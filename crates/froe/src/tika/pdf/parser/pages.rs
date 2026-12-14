//! `COSParser.checkPages(root)` after a rebuilt trailer: in the page
//! tree, kids that are not references to objects, or that are references
//! already visited or to missing objects, are removed (`COSArray.remove`,
//! the first element `equals` to the kid), and each pages dictionary's
//! `/Count` is set to the pages counted below it.
//!
//! `PDFBox` changes shared objects in place: a pool object reached twice
//! (a pages dictionary among its own kids, a kids array shared by two
//! nodes, the catalog serving as the pages root) is one object, and the
//! loop over a kids array goes on over its snapshot while nested calls
//! remove from the same array. The check reproduces that identity: pool
//! objects are checked out once and shared by key, a kids array is held
//! once by where it lives, and each element keeps an identity for
//! `equals` of arrays and dictionaries.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use super::document::CosParser;
use crate::tika::pdf::cos::{Dictionary, Object, ObjectKey, Objects, PdfError, PdfResult};

/// Nested pages dictionaries beyond which the JVM's stack, not `PDFBox`,
/// decides (`StackOverflowError`).
const LARGEST_DEPTH: usize = 2048;

/// A top-level object the check may change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Holder {
    /// A pool object.
    Pool(ObjectKey),
    /// The catalog `initialParse` holds after an object stream re-read
    /// replaced its pool entry.
    Detached,
}

/// Where a dictionary lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum DictionaryPlace {
    /// The holder itself.
    Whole(Holder),
    /// The holder's direct `/Pages` dictionary.
    Pages(Holder),
}

/// Where a kids array lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ArrayPlace {
    /// A pool array.
    Whole(ObjectKey),
    /// A dictionary's direct `/Kids` array.
    Kids(DictionaryPlace),
}

/// An array element with its identity.
#[derive(Clone, Debug)]
struct Element {
    /// The identity of a direct array or dictionary element.
    id: usize,
    /// The element.
    object: Object,
}

/// `COSString.getString()` as UTF-16 units: UTF-16 after a byte-order
/// mark (JDK replacement rules), else `PDFDocEncoding`.
pub(super) fn text_units(bytes: &[u8]) -> Vec<u16> {
    let big_endian = bytes.starts_with(&[0xFE, 0xFF]);
    if bytes.len() >= 2 && (big_endian || bytes.starts_with(&[0xFF, 0xFE])) {
        return utf16_units(&bytes[2..], big_endian);
    }
    bytes.iter().map(|&byte| pdf_doc_unit(byte)).collect()
}

/// One `PDFDocEncoding` code (unmapped 0xAD reads as U+0000).
fn pdf_doc_unit(byte: u8) -> u16 {
    /// 0x18–0x1F.
    const LOW: [u16; 8] = [
        0x02D8, 0x02C7, 0x02C6, 0x02D9, 0x02DD, 0x02DB, 0x02DA, 0x02DC,
    ];
    /// 0x7F–0xA0.
    const HIGH: [u16; 34] = [
        0xFFFD, 0x2022, 0x2020, 0x2021, 0x2026, 0x2014, 0x2013, 0x0192, 0x2044, 0x2039, 0x203A,
        0x2212, 0x2030, 0x201E, 0x201C, 0x201D, 0x2018, 0x2019, 0x201A, 0x2122, 0xFB01, 0xFB02,
        0x0141, 0x0152, 0x0160, 0x0178, 0x017D, 0x0131, 0x0142, 0x0153, 0x0161, 0x017E, 0xFFFD,
        0x20AC,
    ];
    match byte {
        0x18..=0x1F => LOW[usize::from(byte - 0x18)],
        0x7F..=0xA0 => HIGH[usize::from(byte - 0x7F)],
        0xAD => 0,
        other => u16::from(other),
    }
}

/// `new String(bytes, UTF_16BE/LE)`: the JDK's `UnicodeDecoder` over the
/// whole array with `REPLACE` (`crate::java_charset`).
fn utf16_units(bytes: &[u8], big_endian: bool) -> Vec<u16> {
    let name = if big_endian { "UTF-16BE" } else { "UTF-16LE" };
    crate::java_charset::Charset::for_name(name)
        .expect("the image's JDK has UTF-16BE and UTF-16LE")
        .decode_complete(bytes)
}

/// Canonical equality key matching `COSArray.remove(kid)` (`COSObject`,
/// `COSInteger` by `intValue`, `COSFloat` by float bits, `COSName`,
/// `COSBoolean`, `COSNull`, `COSString` by `getString()`, and direct
/// containers by element identity).
#[derive(PartialEq, Eq, Hash)]
enum EqualsKey {
    /// `COSObject`: same `ObjectKey`.
    Reference(ObjectKey),
    /// `COSInteger`: same `intValue`.
    Integer(i32),
    /// `COSFloat`: same float bits.
    Real(u32),
    /// `COSName`: same decoded name.
    Name(Rc<str>),
    /// `COSBoolean`.
    Boolean(bool),
    /// `COSNull`.
    Null,
    /// `COSString`: same `getString()` UTF-16 units.
    String(Vec<u16>),
    /// Direct arrays, dictionaries, and streams: compared by element identity.
    Identity(usize),
}

impl EqualsKey {
    /// Equality key for `element`.
    fn of(element: &Element) -> Self {
        match &element.object {
            Object::Reference(key) => Self::Reference(*key),
            Object::Integer(value) => Self::Integer(*value as i32),
            Object::Real(real) => Self::Real(real.value.to_bits()),
            Object::Name(name) => Self::Name(Rc::clone(name)),
            Object::Boolean(value) => Self::Boolean(*value),
            Object::Null => Self::Null,
            Object::String(bytes) => Self::String(text_units(bytes)),
            Object::Array(_) | Object::Dictionary(_) | Object::Stream(_) => {
                Self::Identity(element.id)
            }
        }
    }
}

/// A `/Kids` array supporting `O(1)` amortized front-removal by
/// `COSArray.remove(kid)` equality (`EqualsKey`).
#[derive(Default)]
struct KidsArray {
    /// Slots in array order; removed elements become `None`.
    elements: Vec<Option<Element>>,
    /// Intrusive singly-linked FIFO queues of indices per `EqualsKey`.
    next: Vec<Option<usize>>,
    /// `(head, tail)` index in `elements` for each active `EqualsKey`.
    queues: HashMap<EqualsKey, (usize, usize)>,
}

impl KidsArray {
    /// Builds an indexed `/Kids` array from its initial elements.
    fn new(elements: Vec<Element>) -> Self {
        let len = elements.len();
        let mut next = vec![None; len];
        let mut queues: HashMap<EqualsKey, (usize, usize)> = HashMap::new();
        for (index, element) in elements.iter().enumerate() {
            let key = EqualsKey::of(element);
            match queues.get_mut(&key) {
                Some((_, tail)) => {
                    next[*tail] = Some(index);
                    *tail = index;
                }
                None => {
                    queues.insert(key, (index, index));
                }
            }
        }
        Self {
            elements: elements.into_iter().map(Some).collect(),
            next,
            queues,
        }
    }

    /// Snapshot of the elements currently in the array.
    fn snapshot(&self) -> Vec<Element> {
        self.elements.iter().flatten().cloned().collect()
    }

    /// `COSArray.remove(kid)`: removes the first remaining element `equals`
    /// to `kid`, in `O(1)` amortized time.
    fn remove_equal(&mut self, kid: &Element) {
        let key = EqualsKey::of(kid);
        let Some((head, _)) = self.queues.get_mut(&key) else {
            return;
        };
        let index = *head;
        self.elements[index] = None;
        if let Some(next_head) = self.next[index].take() {
            *head = next_head;
        } else {
            self.queues.remove(&key);
        }
    }

    /// Consumes the array into its surviving COS objects, in order.
    fn into_objects(self) -> Vec<Object> {
        self.elements
            .into_iter()
            .flatten()
            .map(|element| element.object)
            .collect()
    }
}

/// The dictionary of a dictionary or stream, to change.
fn dictionary_of(object: &mut Object) -> Option<&mut Dictionary> {
    match object {
        Object::Dictionary(dictionary) => Some(Rc::make_mut(dictionary)),
        Object::Stream(stream) => Some(&mut Rc::make_mut(stream).dictionary),
        _ => None,
    }
}

/// The objects `checkPages` works on.
struct PageCheck<'p> {
    /// The pool as parsed.
    pool: &'p Objects,
    /// Pool objects checked out (`None`: not loaded).
    objects: HashMap<ObjectKey, Option<Object>>,
    /// The detached catalog.
    detached: Option<Object>,
    /// Kids arrays taken apart, by where they live.
    arrays: HashMap<ArrayPlace, KidsArray>,
    /// The order in which arrays were taken apart (written back in it).
    array_order: Vec<ArrayPlace>,
    /// The next element identity.
    next_id: usize,
    /// `set`: the pages nodes visited.
    seen: HashSet<ObjectKey>,
    /// Bare `R`s sharing a pool object (one object, one identity).
    aliases: &'p HashMap<ObjectKey, ObjectKey>,
}

impl PageCheck<'_> {
    /// `COSObject.getObject()` of a pool object, as changed so far.
    fn object(&mut self, key: ObjectKey) -> Option<&mut Object> {
        let key = self.aliases.get(&key).copied().unwrap_or(key);
        let pool = self.pool;
        self.objects
            .entry(key)
            .or_insert_with(|| match pool.table.get(&key) {
                Some(Ok(object)) => Some(object.clone()),
                _ => None,
            })
            .as_mut()
    }

    /// The object a holder is.
    fn holder(&mut self, holder: Holder) -> Option<&mut Object> {
        match holder {
            Holder::Pool(key) => self.object(key),
            Holder::Detached => self.detached.as_mut(),
        }
    }

    /// The dictionary at a place, to change.
    fn dictionary(&mut self, place: DictionaryPlace) -> Option<&mut Dictionary> {
        match place {
            DictionaryPlace::Whole(holder) => dictionary_of(self.holder(holder)?),
            DictionaryPlace::Pages(holder) => {
                let outer = dictionary_of(self.holder(holder)?)?;
                outer.get_mut("Pages").and_then(dictionary_of)
            }
        }
    }

    /// `getDictionaryObject(key)`: a reference resolved through the
    /// checked-out objects, `COSNull` as `null`.
    fn resolve(&mut self, value: Option<Object>) -> Option<Object> {
        let resolved = match value? {
            Object::Reference(key) => self.object(key)?.clone(),
            other => other,
        };
        (resolved != Object::Null).then_some(resolved)
    }

    /// Where the `/Kids` array of a pages dictionary lives, if it has one.
    fn kids_place(&mut self, place: DictionaryPlace) -> Option<ArrayPlace> {
        let kids = self.dictionary(place)?.get("Kids").cloned();
        match kids {
            Some(Object::Reference(key)) => {
                matches!(self.object(key), Some(Object::Array(_))).then_some(ArrayPlace::Whole(key))
            }
            Some(Object::Array(_)) => Some(ArrayPlace::Kids(place)),
            _ => None,
        }
    }

    /// The elements of a kids array, taken apart on first use.
    fn array(&mut self, place: ArrayPlace) -> &mut KidsArray {
        if !self.arrays.contains_key(&place) {
            let array = match place {
                ArrayPlace::Whole(key) => self.object(key).cloned(),
                ArrayPlace::Kids(dictionary) => self
                    .dictionary(dictionary)
                    .and_then(|dictionary| dictionary.get("Kids").cloned()),
            };
            let elements = match array {
                Some(Object::Array(array)) => array
                    .iter()
                    .map(|object| {
                        self.next_id += 1;
                        Element {
                            id: self.next_id,
                            object: object.clone(),
                        }
                    })
                    .collect(),
                _ => Vec::new(),
            };
            self.arrays.insert(place, KidsArray::new(elements));
            self.array_order.push(place);
        }
        self.arrays.entry(place).or_default()
    }

    /// `checkPagesDictionary(pagesDict, set)`: the pages counted.
    fn check_pages_dictionary(&mut self, place: DictionaryPlace, depth: usize) -> PdfResult<i32> {
        if depth > LARGEST_DEPTH {
            return Err(PdfError::Undecidable(
                crate::tika::Undecidable::StackDepth,
                "a page tree nested deeper than the JVM stack allows".into(),
            ));
        }
        let mut count = 0_i32;
        if let Some(kids) = self.kids_place(place) {
            let snapshot = self.array(kids).snapshot();
            for kid in snapshot {
                let key = match kid.object {
                    Object::Reference(key) if !self.seen.contains(&key) => key,
                    _ => {
                        self.array(kids).remove_equal(&kid);
                        continue;
                    }
                };
                count = count.wrapping_add(self.check_kid(kids, &kid, key, depth)?);
            }
        }
        if let Some(dictionary) = self.dictionary(place) {
            dictionary.set("Count", Object::Integer(i64::from(count)));
        }
        Ok(count)
    }

    /// One kid that is a reference not visited yet: removed when its
    /// object is missing, counted when a page, descended into when pages.
    fn check_kid(
        &mut self,
        kids: ArrayPlace,
        kid: &Element,
        key: ObjectKey,
        depth: usize,
    ) -> PdfResult<i32> {
        let object = self.object(key).cloned();
        let Some(object) = object.filter(|object| *object != Object::Null) else {
            self.array(kids).remove_equal(kid);
            return Ok(0);
        };
        let Some(dictionary) = object.as_dictionary() else {
            return Ok(0);
        };
        let node_type = self.resolve(dictionary.get("Type").cloned());
        Ok(match node_type.as_ref().and_then(Object::as_name) {
            Some("Pages") => {
                self.seen.insert(key);
                self.check_pages_dictionary(DictionaryPlace::Whole(Holder::Pool(key)), depth + 1)?
            }
            Some("Page") => 1,
            _ => 0,
        })
    }

    /// The kids arrays put back where they live.
    fn write_back(&mut self) {
        for place in self.array_order.clone() {
            let Some(kids) = self.arrays.remove(&place) else {
                continue;
            };
            let array = Object::Array(Rc::new(kids.into_objects()));
            match place {
                ArrayPlace::Whole(key) => {
                    if let Some(object) = self.object(key) {
                        *object = array;
                    }
                }
                ArrayPlace::Kids(dictionary) => {
                    if let Some(dictionary) = self.dictionary(dictionary) {
                        dictionary.set("Kids", array);
                    }
                }
            }
        }
    }
}

impl CosParser<'_> {
    /// `checkPages(root)`, only after a rebuilt trailer. `detached` is the
    /// catalog `initialParse` holds when an object stream re-read replaced
    /// its pool entry; it comes back as the check left it.
    pub(crate) fn check_pages(
        &mut self,
        root_key: ObjectKey,
        detached: Option<Object>,
    ) -> PdfResult<Option<Object>> {
        if !self.trailer_was_rebuilt {
            return Ok(detached);
        }
        let holder = if detached.is_some() {
            Holder::Detached
        } else {
            Holder::Pool(root_key)
        };
        let mut check = PageCheck {
            pool: &self.pool,
            objects: HashMap::new(),
            detached,
            arrays: HashMap::new(),
            array_order: Vec::new(),
            next_id: 0,
            seen: HashSet::new(),
            aliases: &self.bare_aliases,
        };
        let pages = check
            .dictionary(DictionaryPlace::Whole(holder))
            .and_then(|root| root.get("Pages").cloned());
        let place = match pages {
            Some(Object::Reference(key)) => check
                .object(key)
                .is_some_and(|object| object.as_dictionary().is_some())
                .then_some(DictionaryPlace::Whole(Holder::Pool(key))),
            Some(Object::Dictionary(_) | Object::Stream(_)) => Some(DictionaryPlace::Pages(holder)),
            _ => None,
        };
        let result = match place {
            Some(place) => check.check_pages_dictionary(place, 0).map(|_| ()),
            None => Ok(()),
        };
        check.write_back();
        let PageCheck {
            objects, detached, ..
        } = check;
        for (key, object) in objects {
            if let Some(object) = object {
                self.pool.table.insert(key, Ok(object));
            }
        }
        for (&bare, target) in &self.bare_aliases {
            if let Some(object) = self.pool.table.get(target).cloned() {
                self.pool.table.insert(bare, object);
            }
        }
        result.map(|()| detached)
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use crate::tika::pdf::cos::{Dictionary, Object, ObjectKey};
    use crate::tika::pdf::parser::document::CosParser;

    fn key(number: u64) -> ObjectKey {
        ObjectKey {
            number,
            generation: 0,
        }
    }

    fn dict_obj(entries: Vec<(&str, Object)>) -> Object {
        let mut dict = Dictionary::new();
        for (name, value) in entries {
            dict.set(name, value);
        }
        Object::Dictionary(Rc::new(dict))
    }

    #[test]
    fn check_pages_filters_fifty_thousand_invalid_and_duplicate_kids_in_linear_time() {
        let mut parser = CosParser::new(b"");
        parser.trailer_was_rebuilt = true;

        let catalog_key = key(1);
        let root_pages_key = key(2);
        let child_pages_key = key(3);
        let page1_key = key(4);
        let page2_key = key(5);
        let leaf_page_key = key(6);

        let mut kids = Vec::with_capacity(50_005);
        kids.push(Object::Reference(child_pages_key));
        kids.push(Object::Reference(page1_key));
        for idx in 0..25_000_i64 {
            kids.push(Object::Integer(idx));
            kids.push(Object::Reference(
                key(100_000 + u64::try_from(idx).unwrap()),
            ));
        }
        // Duplicate `/Pages` kid removes the *first* `child_pages_key` (index 0),
        // preserving `COSArray.remove(kid)` semantics.
        kids.push(Object::Reference(child_pages_key));
        kids.push(Object::Null);
        kids.push(Object::String(Rc::from(b"bad".as_slice())));
        kids.push(Object::Reference(page2_key));

        parser.pool.table.insert(
            catalog_key,
            Ok(dict_obj(vec![
                ("Type", Object::Name(Rc::from("Catalog"))),
                ("Pages", Object::Reference(root_pages_key)),
            ])),
        );
        parser.pool.table.insert(
            root_pages_key,
            Ok(dict_obj(vec![
                ("Type", Object::Name(Rc::from("Pages"))),
                ("Kids", Object::Array(Rc::new(kids))),
            ])),
        );
        parser.pool.table.insert(
            child_pages_key,
            Ok(dict_obj(vec![
                ("Type", Object::Name(Rc::from("Pages"))),
                (
                    "Kids",
                    Object::Array(Rc::new(vec![Object::Reference(leaf_page_key)])),
                ),
            ])),
        );
        for page_key in [page1_key, page2_key, leaf_page_key] {
            parser.pool.table.insert(
                page_key,
                Ok(dict_obj(vec![("Type", Object::Name(Rc::from("Page")))])),
            );
        }

        let detached = parser.check_pages(catalog_key, None).unwrap();
        assert!(detached.is_none());

        let root_pages = parser
            .pool
            .table
            .get(&root_pages_key)
            .unwrap()
            .as_ref()
            .unwrap()
            .as_dictionary()
            .unwrap();
        assert_eq!(root_pages.get("Count"), Some(&Object::Integer(3)));
        let Some(Object::Array(surviving)) = root_pages.get("Kids") else {
            panic!("expected Kids array");
        };
        assert_eq!(
            surviving.as_slice(),
            &[
                Object::Reference(page1_key),
                Object::Reference(child_pages_key),
                Object::Reference(page2_key),
            ]
        );
    }
}
