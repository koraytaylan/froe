//! `COSParser.parseDictObjects`: every object reachable from a dictionary,
//! parsed in file-offset order.

use std::collections::{BTreeMap, HashSet, VecDeque};

use super::document::CosParser;
use crate::tika::pdf::cos::{Dictionary, Object, ObjectKey, PdfError, PdfResult};

/// `getObjectId`: `number << 32 | generation`, the generation sign-extended.
fn object_id(key: ObjectKey) -> i64 {
    ((key.number as i64) << 32) | i64::from(key.generation as i32)
}

/// A `List<COSObject>` of `objToBeParsed`: `Collections.singletonList` for
/// an uncompressed object, an `ArrayList` for an object stream's objects.
enum Pending {
    /// `singletonList`.
    Single(ObjectKey),
    /// `ArrayList`.
    Several(Vec<ObjectKey>),
}

/// The queues of `parseDictObjects`.
#[derive(Default)]
struct Traversal {
    /// `toBeParsedList`.
    queue: VecDeque<Object>,
    /// `objToBeParsed`.
    by_offset: BTreeMap<i64, Pending>,
    /// `parsedObjects`.
    parsed: HashSet<i64>,
    /// `addedObjects`.
    added: HashSet<i64>,
}

impl Traversal {
    /// `addNewToList(queue, object, added)`.
    fn add(&mut self, object: &Object) {
        match object {
            Object::Reference(key) => {
                if self.added.insert(object_id(key.java_key())) {
                    self.queue.push_back(object.clone());
                }
            }
            Object::Dictionary(_) | Object::Stream(_) | Object::Array(_) => {
                self.queue.push_back(object.clone());
            }
            _ => {}
        }
    }

    /// `addNewToList` for every value of a dictionary.
    fn add_values(&mut self, dictionary: &Dictionary) {
        for (_, value) in dictionary.entries() {
            self.add(value);
        }
    }
}

impl CosParser<'_> {
    /// `parseDictObjects(dict, null)`.
    pub(crate) fn parse_dict_objects(&mut self, root: &Object) -> PdfResult<()> {
        let mut traversal = Traversal::default();
        if let Some(dictionary) = root.as_dictionary() {
            traversal.add_values(dictionary);
        }
        while !(traversal.queue.is_empty() && traversal.by_offset.is_empty()) {
            while let Some(object) = traversal.queue.pop_front() {
                match &object {
                    Object::Dictionary(dictionary) => traversal.add_values(dictionary),
                    Object::Stream(stream) => traversal.add_values(&stream.dictionary),
                    Object::Array(array) => array.iter().for_each(|element| traversal.add(element)),
                    Object::Reference(key) => self.schedule(&mut traversal, *key)?,
                    _ => {}
                }
            }
            let Some((_, pending)) = traversal.by_offset.pop_first() else {
                break;
            };
            let keys = match pending {
                Pending::Single(key) => vec![key],
                Pending::Several(keys) => keys,
            };
            for key in keys {
                let java = key.java_key();
                let parsed = self.parse_object_dynamically(
                    java.number as i64,
                    java.generation as i32,
                    false,
                )?;
                if let Some(parsed) = parsed {
                    // `obj.setObject(parsedObj)`: a bare `R` takes the object
                    // of `0 0`, the one it shares until that is replaced.
                    if key.is_bare() {
                        self.pool.table.insert(key, Ok(parsed.clone()));
                        self.bare_aliases.insert(key, java);
                    }
                    traversal.add(&parsed);
                    traversal.parsed.insert(object_id(java));
                }
            }
        }
        Ok(())
    }

    /// The `COSObject` case of `parseDictObjects`' inner loop: the object
    /// queued at its offset (its object stream's for a compressed one), or
    /// set to `COSNull` when the xref has no offset for it. A bare `R`
    /// goes by the key it reports, `0 0`.
    fn schedule(&mut self, traversal: &mut Traversal, key: ObjectKey) -> PdfResult<()> {
        let java = key.java_key();
        if traversal.parsed.contains(&object_id(java)) {
            return Ok(());
        }
        let Some(offset) = self
            .document_or_bf_offset(java)?
            .filter(|&offset| offset != 0)
        else {
            self.set_pool_object(java, Some(Object::Null));
            return Ok(());
        };
        if offset > 0 {
            traversal.by_offset.insert(offset, Pending::Single(key));
            return Ok(());
        }
        let stream_key = ObjectKey {
            number: i64::from(offset.wrapping_neg() as i32) as u64,
            generation: 0,
        };
        let mut stream_offset = self.document_xref.get(&stream_key).copied();
        if stream_offset.is_none_or(|offset| offset <= 0) {
            self.bf_search_for_objects()?;
            stream_offset = self
                .bf_objects
                .as_ref()
                .and_then(|found| found.get(&stream_key).copied());
            match stream_offset {
                Some(found) => {
                    self.document_xref.insert(stream_key, found);
                }
                None => return Ok(()),
            }
        }
        let stream_offset = stream_offset.unwrap_or_default();
        match traversal.by_offset.get_mut(&stream_offset) {
            None => {
                traversal
                    .by_offset
                    .insert(stream_offset, Pending::Several(vec![key]));
            }
            Some(Pending::Single(owner)) => {
                let (key, owner) = (java, owner.java_key());
                return Err(PdfError::Io(format!(
                    "COSObject{{{}, {}}} cannot be assigned to offset {stream_offset}, this belongs to COSObject{{{}, {}}}",
                    key.number as i64,
                    key.generation as i32,
                    owner.number as i64,
                    owner.generation as i32
                )));
            }
            Some(Pending::Several(keys)) => keys.push(key),
        }
        Ok(())
    }

    /// `COSObject.setObject` on a pool object (`None`: `null`): one that
    /// was loaded gets a new object, which the bare `R`s sharing the old one
    /// no longer follow.
    pub(crate) fn set_pool_object(&mut self, key: ObjectKey, object: Option<Object>) {
        if self.pool.table.contains_key(&key) {
            self.replaced.insert(key);
            self.bare_aliases.retain(|_, target| *target != key);
        }
        match object {
            Some(object) => {
                self.pool.table.insert(key, Ok(object));
            }
            None => {
                self.pool.table.remove(&key);
            }
        }
    }

    /// The document's xref offset of `key`, else (leniently) the
    /// brute-force search's, which then joins the document's xref.
    fn document_or_bf_offset(&mut self, key: ObjectKey) -> PdfResult<Option<i64>> {
        if let Some(&offset) = self.document_xref.get(&key) {
            return Ok(Some(offset));
        }
        self.bf_search_for_objects()?;
        let found = self
            .bf_objects
            .as_ref()
            .and_then(|found| found.get(&key).copied());
        if let Some(offset) = found {
            self.document_xref.insert(key, offset);
        }
        Ok(found)
    }
}
