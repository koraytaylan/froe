//! Tika's `org.apache.tika.sax.xpath` matchers and `MatchingContentHandler`,
//! as far as `OpenDocumentMetaParser`'s expressions reach them.
//!
//! Matchers are shared by reference as the Java objects are, and the
//! identity tests of `SubtreeMatcher` and `CompositeMatcher.descend`
//! compare the same references.

use std::rc::Rc;

use crate::tika::Undecidable;
use crate::tika::sink::{Halt, Step};
use crate::tika::xml::sax::Attribute;

/// Maximum element nesting depth tracked inside ODF metadata.
pub(super) const MAX_META_DEPTH: usize = 100;

/// Inner matcher node without `Drop`, allowing iterative teardown in [`Matcher`].
#[derive(Debug)]
enum Kind {
    /// `Matcher.FAIL`.
    Fail,
    /// `ElementMatcher.INSTANCE`.
    Element,
    /// `TextMatcher.INSTANCE`.
    Text,
    /// `NamedAttributeMatcher`.
    Attribute(&'static str, &'static str),
    /// `SubtreeMatcher`.
    Subtree(Rc<Matcher>),
    /// `NamedElementMatcher`, a `ChildMatcher`.
    Named(&'static str, &'static str, Rc<Matcher>),
    /// `CompositeMatcher`.
    Composite(Rc<Matcher>, Rc<Matcher>),
}

impl Kind {
    fn take_children(&mut self, stack: &mut Vec<Rc<Matcher>>) {
        match std::mem::replace(self, Self::Fail) {
            Self::Fail | Self::Element | Self::Text | Self::Attribute(..) => {}
            Self::Subtree(then) | Self::Named(_, _, then) => stack.push(then),
            Self::Composite(a, b) => {
                stack.push(a);
                stack.push(b);
            }
        }
    }
}

/// A `Matcher`.
#[derive(Debug)]
pub(super) struct Matcher(Kind);

impl Drop for Matcher {
    fn drop(&mut self) {
        let mut stack = Vec::new();
        self.0.take_children(&mut stack);
        while let Some(mut node) = stack.pop() {
            if let Some(inner) = Rc::get_mut(&mut node) {
                inner.0.take_children(&mut stack);
            }
        }
    }
}

fn node(kind: Kind) -> Rc<Matcher> {
    Rc::new(Matcher(kind))
}

fn fail() -> Rc<Matcher> {
    node(Kind::Fail)
}

fn is_fail(matcher: &Matcher) -> bool {
    matches!(matcher.0, Kind::Fail)
}

/// `descend(namespace, name)`.
fn descend(matcher: &Rc<Matcher>, namespace: &str, name: &str) -> Rc<Matcher> {
    match &matcher.0 {
        Kind::Fail | Kind::Element | Kind::Text | Kind::Attribute(..) => fail(),
        Kind::Named(uri, local, then) => {
            if *uri == namespace && *local == name {
                Rc::clone(then)
            } else {
                fail()
            }
        }
        Kind::Subtree(then) => {
            let next = descend(then, namespace, name);
            if is_fail(&next) || Rc::ptr_eq(&next, then) {
                Rc::clone(matcher)
            } else {
                composite(next, Rc::clone(matcher))
            }
        }
        Kind::Composite(a, b) => {
            let next_a = descend(a, namespace, name);
            let next_b = descend(b, namespace, name);
            if is_fail(&next_a) {
                next_b
            } else if is_fail(&next_b) {
                next_a
            } else if Rc::ptr_eq(a, &next_a) && Rc::ptr_eq(b, &next_b) {
                Rc::clone(matcher)
            } else {
                composite(next_a, next_b)
            }
        }
    }
}

fn matches_element(matcher: &Matcher) -> bool {
    let mut stack = vec![matcher];
    while let Some(node) = stack.pop() {
        match &node.0 {
            Kind::Element => return true,
            Kind::Subtree(then) => stack.push(then),
            Kind::Composite(a, b) => {
                stack.push(b);
                stack.push(a);
            }
            Kind::Fail | Kind::Text | Kind::Attribute(..) | Kind::Named(..) => {}
        }
    }
    false
}

fn matches_attribute(matcher: &Matcher, namespace: &str, name: &str) -> bool {
    let mut stack = vec![matcher];
    while let Some(node) = stack.pop() {
        match &node.0 {
            Kind::Attribute(uri, local) if *uri == namespace && *local == name => return true,
            Kind::Subtree(then) => stack.push(then),
            Kind::Composite(a, b) => {
                stack.push(b);
                stack.push(a);
            }
            Kind::Fail | Kind::Element | Kind::Text | Kind::Attribute(..) | Kind::Named(..) => {}
        }
    }
    false
}

fn matches_text(matcher: &Matcher) -> bool {
    let mut stack = vec![matcher];
    while let Some(node) = stack.pop() {
        match &node.0 {
            Kind::Text => return true,
            Kind::Subtree(then) => stack.push(then),
            Kind::Composite(a, b) => {
                stack.push(b);
                stack.push(a);
            }
            Kind::Fail | Kind::Element | Kind::Attribute(..) | Kind::Named(..) => {}
        }
    }
    false
}

fn collect_leaves(matcher: Rc<Matcher>, out: &mut Vec<Rc<Matcher>>) {
    let mut stack = vec![matcher];
    while let Some(item) = stack.pop() {
        match &item.0 {
            Kind::Fail => {}
            Kind::Composite(a, b) => {
                stack.push(Rc::clone(b));
                stack.push(Rc::clone(a));
            }
            _ => {
                if !out.iter().any(|existing| Rc::ptr_eq(existing, &item)) {
                    out.push(item);
                }
            }
        }
    }
}

fn balanced_composite(mut leaves: Vec<Rc<Matcher>>) -> Rc<Matcher> {
    if leaves.is_empty() {
        return fail();
    }
    while leaves.len() > 1 {
        let mut next = Vec::with_capacity(leaves.len().div_ceil(2));
        let mut iter = leaves.into_iter();
        while let Some(a) = iter.next() {
            match iter.next() {
                Some(b) => next.push(node(Kind::Composite(a, b))),
                None => next.push(a),
            }
        }
        leaves = next;
    }
    leaves.pop().unwrap_or_else(fail)
}

/// `XPathParser.parse("//<prefix>:<element>")` with `namespace` bound.
pub(super) fn element(namespace: &'static str, element: &'static str) -> Rc<Matcher> {
    node(Kind::Subtree(node(Kind::Named(
        namespace,
        element,
        node(Kind::Element),
    ))))
}

/// `XPathParser.parse("//<prefix>:<element>//text()")`.
pub(super) fn element_text(namespace: &'static str, element: &'static str) -> Rc<Matcher> {
    node(Kind::Subtree(node(Kind::Named(
        namespace,
        element,
        node(Kind::Subtree(node(Kind::Text))),
    ))))
}

/// `XPathParser.parse("//<prefix>:<element>/@<prefix>:<attribute>")`.
pub(super) fn element_attribute(
    namespace: &'static str,
    element: &'static str,
    attribute: &'static str,
) -> Rc<Matcher> {
    node(Kind::Subtree(node(Kind::Named(
        namespace,
        element,
        node(Kind::Attribute(namespace, attribute)),
    ))))
}

/// `new CompositeMatcher(a, b)`, flattened and deduplicated by `Rc` identity.
pub(super) fn composite(a: Rc<Matcher>, b: Rc<Matcher>) -> Rc<Matcher> {
    if is_fail(&a) {
        return b;
    }
    if is_fail(&b) || Rc::ptr_eq(&a, &b) {
        return a;
    }
    if !matches!(a.0, Kind::Composite(..)) && !matches!(b.0, Kind::Composite(..)) {
        return node(Kind::Composite(a, b));
    }
    let a_ref = Rc::clone(&a);
    let b_ref = Rc::clone(&b);
    let mut leaves = Vec::new();
    collect_leaves(a, &mut leaves);
    let a_len = leaves.len();
    collect_leaves(b, &mut leaves);
    if leaves.len() == a_len {
        return a_ref;
    }
    if a_len < leaves.len() {
        let mut b_leaves = Vec::new();
        collect_leaves(Rc::clone(&b_ref), &mut b_leaves);
        if b_leaves.len() == leaves.len() {
            return b_ref;
        }
    }
    balanced_composite(leaves)
}

/// What `MatchingContentHandler` passes on to its delegate.
pub(super) enum Passed<'a> {
    /// `startElement` with the matching attributes.
    Start(Vec<&'a Attribute>),
    /// `endElement`.
    End,
    /// Nothing.
    Nothing,
}

/// `MatchingContentHandler`'s state.
pub(super) struct Matching {
    matcher: Rc<Matcher>,
    stack: Vec<Rc<Matcher>>,
}

impl Matching {
    /// A handler matching `matcher`.
    pub(super) fn new(matcher: Rc<Matcher>) -> Self {
        Self {
            matcher,
            stack: Vec::new(),
        }
    }

    /// `startElement`.
    ///
    /// # Errors
    ///
    /// Returns [`Halt::undecidable`] with [`Undecidable::Heap`] once nesting
    /// exceeds [`MAX_META_DEPTH`].
    pub(super) fn start<'a>(
        &mut self,
        uri: &str,
        local_name: &str,
        attributes: &'a [Attribute],
    ) -> Step<Passed<'a>> {
        if self.stack.len() >= MAX_META_DEPTH {
            return Err(Halt::undecidable(
                Undecidable::Heap,
                "ODF metadata nesting depth exceeds limit",
            ));
        }
        let next = descend(&self.matcher, uri, local_name);
        self.stack.push(std::mem::replace(&mut self.matcher, next));
        let matches: Vec<&Attribute> = attributes
            .iter()
            .filter(|attribute| {
                matches_attribute(&self.matcher, &attribute.uri, &attribute.local_name)
            })
            .collect();
        if matches_element(&self.matcher) || !matches.is_empty() {
            if !matches_element(&self.matcher) {
                self.matcher = composite(Rc::clone(&self.matcher), node(Kind::Element));
            }
            Ok(Passed::Start(matches))
        } else {
            Ok(Passed::Nothing)
        }
    }

    /// `endElement`.
    pub(super) fn end(&mut self) -> Passed<'static> {
        let passed = if matches_element(&self.matcher) {
            Passed::End
        } else {
            Passed::Nothing
        };
        self.pop();
        passed
    }

    /// Pops one element frame from the stack without emitting an end event.
    pub(super) fn pop(&mut self) {
        if let Some(matcher) = self.stack.pop() {
            self.matcher = matcher;
        }
    }

    /// `characters`.
    pub(super) fn text(&self) -> bool {
        matches_text(&self.matcher)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tika::ExtractionError;

    #[test]
    fn deep_composite_drop_is_iterative() {
        let mut current = node(Kind::Element);
        for _ in 0..50_000 {
            current = node(Kind::Composite(current, node(Kind::Text)));
        }
        drop(current);
    }

    #[test]
    fn composite_deduplicates_nested_subtree_descents() {
        let ns = "urn:oasis:names:tc:opendocument:xmlns:meta:1.0";
        let root = composite(element(ns, "keyword"), element_text(ns, "keyword"));
        let mut matching = Matching::new(Rc::clone(&root));
        for _ in 0..MAX_META_DEPTH {
            assert!(matching.start(ns, "keyword", &[]).is_ok());
        }
        let mut leaves = Vec::new();
        collect_leaves(Rc::clone(&matching.matcher), &mut leaves);
        assert!(
            leaves.len() <= 4,
            "expected deduplicated leaves, got {}",
            leaves.len()
        );
        let err = matching.start(ns, "keyword", &[]).err().expect("depth cap");
        assert!(matches!(
            err,
            Halt::Error(ExtractionError::Undecidable {
                cause: Undecidable::Heap,
                ..
            })
        ));
    }
}
