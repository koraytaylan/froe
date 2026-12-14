//! `PDPageTree`: the page iterator and inheritable attributes.

use std::collections::HashSet;
use std::rc::Rc;

use crate::tika::pdf::cos::{Dictionary, Object, Objects, PdfError, PdfResult};
use crate::tika::pdf::parser::LoadedDocument;

use super::Page;

/// How deep `enqueueKids` may recurse before froe refuses: the JVM's stack
/// ends a deeper tree with a `StackOverflowError` at a depth froe cannot
/// predict.
const MAX_TREE_DEPTH: usize = 1000;

/// Whether two objects are the same `COSDictionary` instance (Java `==`):
/// the same shared dictionary or stream.
pub(crate) fn same_object(first: &Object, second: &Object) -> bool {
    match (first, second) {
        (Object::Dictionary(left), Object::Dictionary(right)) => Rc::ptr_eq(left, right),
        (Object::Stream(left), Object::Stream(right)) => Rc::ptr_eq(left, right),
        _ => false,
    }
}

/// Identity key for a `COSDictionary` or `COSStream` (`Rc::as_ptr` address),
/// matching [`same_object`] in `O(1)` while the object stays live.
pub(crate) fn object_identity(object: &Object) -> Option<(u8, usize)> {
    match object {
        Object::Dictionary(dictionary) => Some((0, Rc::as_ptr(dictionary) as usize)),
        Object::Stream(stream) => Some((1, Rc::as_ptr(stream) as usize)),
        _ => None,
    }
}

/// Set of visited dictionary/stream objects keyed by [`object_identity`],
/// retaining clones so no `Rc` can be dropped and have its address reused.
#[derive(Default)]
struct VisitedObjects {
    /// Identities of objects already visited.
    identities: HashSet<(u8, usize)>,
    /// Pinned `Object` clones keeping the `Rc` allocations alive.
    pinned: Vec<Object>,
}

impl VisitedObjects {
    /// Whether `object` has already been visited.
    fn contains(&self, object: &Object) -> bool {
        object_identity(object).is_some_and(|identity| self.identities.contains(&identity))
    }

    /// Inserts `object` if it has an identity and was not already present.
    fn insert(&mut self, object: &Object) {
        let Some(identity) = object_identity(object) else {
            return;
        };
        if self.identities.insert(identity) {
            self.pinned.push(object.clone());
        }
    }
}

/// `COSDictionary.getCOSName(key)`: the resolved value when it is a name.
pub(crate) fn name_entry(
    dictionary: &Dictionary,
    key: &str,
    objects: &Objects,
) -> PdfResult<Option<Rc<str>>> {
    Ok(match objects.lookup(dictionary, key)? {
        Some(Object::Name(name)) => Some(name),
        _ => None,
    })
}

/// `COSDictionary.getCOSDictionary(key)`: the resolved value when it is a
/// dictionary or a stream (`COSStream` is a `COSDictionary`).
pub(crate) fn dictionary_entry(
    dictionary: &Dictionary,
    key: &str,
    objects: &Objects,
) -> PdfResult<Option<Object>> {
    Ok(objects
        .lookup(dictionary, key)?
        .filter(|value| value.as_dictionary().is_some()))
}

/// `COSDictionary.getCOSArray(key)`: the resolved value when it is an array.
pub(crate) fn array_entry(
    dictionary: &Dictionary,
    key: &str,
    objects: &Objects,
) -> PdfResult<Option<Rc<Vec<Object>>>> {
    Ok(match objects.lookup(dictionary, key)? {
        Some(Object::Array(array)) => Some(array),
        _ => None,
    })
}

/// `COSArray.getObject(index)`: the element resolved, `COSNull` as `None`.
pub(crate) fn array_element(
    array: &[Object],
    index: usize,
    objects: &Objects,
) -> PdfResult<Option<Object>> {
    Ok(match objects.resolve(&array[index])? {
        Object::Null => None,
        value => Some(value),
    })
}

/// `PDDocument.getDocumentCatalog().getPages()` iterated: every page, in
/// the order `PDPageTree.PageIterator` yields them.
pub(crate) fn pages(document: &LoadedDocument) -> PdfResult<Vec<Page>> {
    let objects = &document.objects;
    let catalog = dictionary_entry(&document.trailer, "Root", objects)?;
    let root = match catalog {
        Some(catalog) => dictionary_entry(as_dictionary(&catalog), "Pages", objects)?,
        None => None,
    };
    let Some(root) = root else {
        return Err(PdfError::Runtime(
            "java.lang.IllegalArgumentException: page tree root cannot be null".into(),
        ));
    };
    let mut walk = Walk {
        objects,
        visited: VisitedObjects::default(),
        queue: Vec::new(),
    };
    if name_entry(as_dictionary(&root), "Type", objects)?.as_deref() == Some("Page") {
        // The constructor wraps a lone page in a synthetic `Pages` node.
        walk.enqueue_list(&[root], 0)?;
    } else {
        walk.enqueue(&root, 0)?;
    }
    Ok(walk.queue.into_iter().map(Page::new).collect())
}

/// The dictionary of an object known to be a dictionary or a stream.
pub(crate) fn as_dictionary(object: &Object) -> &Dictionary {
    object
        .as_dictionary()
        .expect("checked to be a dictionary or a stream")
}

/// `PageIterator`'s state while its constructor walks the tree.
struct Walk<'a> {
    /// The document's objects.
    objects: &'a Objects,
    /// `set`: the tree nodes with `/Kids` already entered.
    visited: VisitedObjects,
    /// The pages found, in order.
    queue: Vec<Object>,
}

impl Walk<'_> {
    /// `enqueueKids(node)`.
    fn enqueue(&mut self, node: &Object, depth: usize) -> PdfResult<()> {
        if depth > MAX_TREE_DEPTH {
            return Err(PdfError::Undecidable(
                crate::tika::Undecidable::StackDepth,
                "PDF page tree deeper than the JVM's stack is known to allow".into(),
            ));
        }
        let dictionary = as_dictionary(node);
        let type_name = name_entry(dictionary, "Type", self.objects)?;
        if type_name.as_deref() == Some("Pages") || dictionary.contains("Kids") {
            let kids = self.kids(dictionary)?;
            self.enqueue_list(&kids, depth)
        } else {
            if type_name.as_deref() == Some("Page") {
                self.queue.push(node.clone());
            }
            Ok(())
        }
    }

    /// The loop over `getKids(node)` in `enqueueKids`.
    fn enqueue_list(&mut self, kids: &[Object], depth: usize) -> PdfResult<()> {
        for kid in kids {
            if self.visited.contains(kid) {
                continue;
            }
            if as_dictionary(kid).contains("Kids") {
                self.visited.insert(kid);
            }
            self.enqueue(kid, depth + 1)?;
        }
        Ok(())
    }

    /// `getKids(node)`: dictionaries kept, a `null` element replaced by an
    /// empty page, anything else skipped.
    fn kids(&self, node: &Dictionary) -> PdfResult<Vec<Object>> {
        let Some(kids) = array_entry(node, "Kids", self.objects)? else {
            return Ok(Vec::new());
        };
        let mut result = Vec::with_capacity(kids.len());
        for index in 0..kids.len() {
            match array_element(&kids, index, self.objects)? {
                Some(kid) if kid.as_dictionary().is_some() => result.push(kid),
                Some(_) => {}
                None => {
                    let mut empty_page = Dictionary::new();
                    empty_page.set("Type", Object::Name(Rc::from("Page")));
                    result.push(Object::Dictionary(Rc::new(empty_page)));
                }
            }
        }
        Ok(result)
    }
}

/// `PDPageTree.getInheritableAttribute(node, key)`: the node's own value,
/// else its `/Parent` (or `/P`) chain's while each parent is a `/Pages`
/// node, never visiting a node twice.
pub(crate) fn inheritable_attribute(
    node: &Object,
    key: &str,
    objects: &Objects,
) -> PdfResult<Option<Object>> {
    let mut visited = VisitedObjects::default();
    let mut current = node.clone();
    loop {
        if visited.contains(&current) {
            return Ok(None);
        }
        visited.insert(&current);
        let dictionary = as_dictionary(&current);
        if let Some(value) = objects.lookup(dictionary, key)? {
            return Ok(Some(value));
        }
        let parent = match objects.lookup(dictionary, "Parent")? {
            Some(parent) => Some(parent),
            None => objects.lookup(dictionary, "P")?,
        };
        let Some(parent) = parent.filter(|parent| parent.as_dictionary().is_some()) else {
            return Ok(None);
        };
        let parent_type = objects.lookup(as_dictionary(&parent), "Type")?;
        if !matches!(parent_type, Some(Object::Name(ref name)) if &**name == "Pages") {
            return Ok(None);
        }
        current = parent;
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::rc::Rc;

    use super::{inheritable_attribute, object_identity, pages, same_object};
    use crate::tika::pdf::cos::{Dictionary, Object, ObjectKey, Objects, Stream};
    use crate::tika::pdf::parser::LoadedDocument;

    fn key(number: u64) -> ObjectKey {
        ObjectKey {
            number,
            generation: 0,
        }
    }

    #[test]
    fn object_identity_distinguishes_dictionaries_and_streams_in_o1() {
        let dict_a = Object::Dictionary(Rc::new(Dictionary::new()));
        let dict_a_clone = dict_a.clone();
        let dict_b = Object::Dictionary(Rc::new(Dictionary::new()));
        let stream = Object::Stream(Rc::new(Stream {
            dictionary: Dictionary::new(),
            data: Rc::from(&b""[..]),
        }));

        assert_eq!(object_identity(&dict_a), object_identity(&dict_a_clone));
        assert_ne!(object_identity(&dict_a), object_identity(&dict_b));
        assert_ne!(object_identity(&dict_a), object_identity(&stream));
        assert!(same_object(&dict_a, &dict_a_clone));
        assert_eq!(object_identity(&Object::Null), None);
        assert_eq!(object_identity(&Object::Integer(1)), None);
    }

    #[test]
    fn twenty_thousand_intermediate_pages_and_deep_ancestors_run_linearly_with_cycle_detection() {
        let mut table = HashMap::new();
        let mut root_kids = Vec::with_capacity(20_001);

        // 20,000 intermediate `/Pages` nodes each holding 1 `/Page`, plus a
        // duplicate reference to the first `/Pages` node to verify cycle skip.
        for index in 0..20_000_u64 {
            let page_key = key(100_000 + index);
            let mut page_dict = Dictionary::new();
            page_dict.set("Type", Object::Name(Rc::from("Page")));
            table.insert(page_key, Ok(Object::Dictionary(Rc::new(page_dict))));

            let node_key = key(10 + index);
            let mut node_dict = Dictionary::new();
            node_dict.set("Type", Object::Name(Rc::from("Pages")));
            node_dict.set(
                "Kids",
                Object::Array(Rc::new(vec![Object::Reference(page_key)])),
            );
            table.insert(node_key, Ok(Object::Dictionary(Rc::new(node_dict))));
            root_kids.push(Object::Reference(node_key));
        }
        root_kids.push(Object::Reference(key(10)));

        let root_key = key(2);
        let mut root_dict = Dictionary::new();
        root_dict.set("Type", Object::Name(Rc::from("Pages")));
        root_dict.set("Kids", Object::Array(Rc::new(root_kids)));
        table.insert(root_key, Ok(Object::Dictionary(Rc::new(root_dict))));

        let catalog_key = key(1);
        let mut catalog_dict = Dictionary::new();
        catalog_dict.set("Type", Object::Name(Rc::from("Catalog")));
        catalog_dict.set("Pages", Object::Reference(root_key));
        table.insert(catalog_key, Ok(Object::Dictionary(Rc::new(catalog_dict))));

        let mut trailer = Dictionary::new();
        trailer.set("Root", Object::Reference(catalog_key));

        let document = LoadedDocument {
            objects: Objects { table },
            trailer,
            header_version: 1.4,
            security: None,
        };
        let found = pages(&document).expect("20k pages");
        assert_eq!(found.len(), 20_000);

        // Build a 20,000-node ancestor chain for `inheritable_attribute` and test
        // both inheritance from the root and cycle termination.
        let mut chain_table = HashMap::new();
        let top_key = key(1);
        let mut top_dict = Dictionary::new();
        top_dict.set("Type", Object::Name(Rc::from("Pages")));
        top_dict.set("Rotate", Object::Integer(90));
        chain_table.insert(top_key, Ok(Object::Dictionary(Rc::new(top_dict))));

        for index in 2..=20_000_u64 {
            let mut dict = Dictionary::new();
            dict.set("Type", Object::Name(Rc::from("Pages")));
            dict.set("Parent", Object::Reference(key(index - 1)));
            chain_table.insert(key(index), Ok(Object::Dictionary(Rc::new(dict))));
        }

        let mut leaf_dict = Dictionary::new();
        leaf_dict.set("Type", Object::Name(Rc::from("Page")));
        leaf_dict.set("Parent", Object::Reference(key(20_000)));
        let leaf_obj = Object::Dictionary(Rc::new(leaf_dict));

        let chain_objects = Objects { table: chain_table };
        let inherited = inheritable_attribute(&leaf_obj, "Rotate", &chain_objects)
            .expect("inherited attribute");
        assert_eq!(inherited, Some(Object::Integer(90)));

        // Close a cycle near the top and verify `inheritable_attribute` stops cleanly.
        let mut cyclic_table = chain_objects.table;
        let mut cyclic_top = Dictionary::new();
        cyclic_top.set("Type", Object::Name(Rc::from("Pages")));
        cyclic_top.set("Parent", Object::Reference(key(10_000)));
        cyclic_table.insert(top_key, Ok(Object::Dictionary(Rc::new(cyclic_top))));
        let cyclic_objects = Objects {
            table: cyclic_table,
        };
        assert_eq!(
            inheritable_attribute(&leaf_obj, "Rotate", &cyclic_objects).expect("cycle"),
            None
        );
    }
}
