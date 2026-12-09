//! `PDPageTree`: the page iterator and inheritable attributes.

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
        visited: Vec::new(),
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
    visited: Vec<Object>,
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
            if self.visited.iter().any(|seen| same_object(seen, kid)) {
                continue;
            }
            if as_dictionary(kid).contains("Kids") {
                self.visited.push(kid.clone());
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
    let mut visited: Vec<Object> = Vec::new();
    let mut current = node.clone();
    loop {
        if visited.iter().any(|seen| same_object(seen, &current)) {
            return Ok(None);
        }
        visited.push(current.clone());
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
