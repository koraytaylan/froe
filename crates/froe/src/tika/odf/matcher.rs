//! Tika's `org.apache.tika.sax.xpath` matchers and `MatchingContentHandler`,
//! as far as `OpenDocumentMetaParser`'s expressions reach them.
//!
//! Matchers are shared by reference as the Java objects are, and the
//! identity tests of `SubtreeMatcher` and `CompositeMatcher.descend`
//! compare the same references.

use std::rc::Rc;

use crate::tika::xml::sax::Attribute;

/// A `Matcher`.
#[derive(Debug)]
pub(super) enum Matcher {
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

fn fail() -> Rc<Matcher> {
    Rc::new(Matcher::Fail)
}

fn is_fail(matcher: &Matcher) -> bool {
    matches!(matcher, Matcher::Fail)
}

/// `descend(namespace, name)`.
fn descend(matcher: &Rc<Matcher>, namespace: &str, name: &str) -> Rc<Matcher> {
    match &**matcher {
        Matcher::Fail | Matcher::Element | Matcher::Text | Matcher::Attribute(..) => fail(),
        Matcher::Named(uri, local, then) => {
            if *uri == namespace && *local == name {
                Rc::clone(then)
            } else {
                fail()
            }
        }
        Matcher::Subtree(then) => {
            let next = descend(then, namespace, name);
            if is_fail(&next) || Rc::ptr_eq(&next, then) {
                Rc::clone(matcher)
            } else {
                Rc::new(Matcher::Composite(next, Rc::clone(matcher)))
            }
        }
        Matcher::Composite(a, b) => {
            let next_a = descend(a, namespace, name);
            let next_b = descend(b, namespace, name);
            if is_fail(&next_a) {
                next_b
            } else if is_fail(&next_b) {
                next_a
            } else if Rc::ptr_eq(a, &next_a) && Rc::ptr_eq(b, &next_b) {
                Rc::clone(matcher)
            } else {
                Rc::new(Matcher::Composite(next_a, next_b))
            }
        }
    }
}

fn matches_element(matcher: &Matcher) -> bool {
    match matcher {
        Matcher::Element => true,
        Matcher::Subtree(then) => matches_element(then),
        Matcher::Composite(a, b) => matches_element(a) || matches_element(b),
        _ => false,
    }
}

fn matches_attribute(matcher: &Matcher, namespace: &str, name: &str) -> bool {
    match matcher {
        Matcher::Attribute(uri, local) => *uri == namespace && *local == name,
        Matcher::Subtree(then) => matches_attribute(then, namespace, name),
        Matcher::Composite(a, b) => {
            matches_attribute(a, namespace, name) || matches_attribute(b, namespace, name)
        }
        _ => false,
    }
}

fn matches_text(matcher: &Matcher) -> bool {
    match matcher {
        Matcher::Text => true,
        Matcher::Subtree(then) => matches_text(then),
        Matcher::Composite(a, b) => matches_text(a) || matches_text(b),
        _ => false,
    }
}

/// `XPathParser.parse("//<prefix>:<element>")` with `namespace` bound.
pub(super) fn element(namespace: &'static str, element: &'static str) -> Rc<Matcher> {
    Rc::new(Matcher::Subtree(Rc::new(Matcher::Named(
        namespace,
        element,
        Rc::new(Matcher::Element),
    ))))
}

/// `XPathParser.parse("//<prefix>:<element>//text()")`.
pub(super) fn element_text(namespace: &'static str, element: &'static str) -> Rc<Matcher> {
    Rc::new(Matcher::Subtree(Rc::new(Matcher::Named(
        namespace,
        element,
        Rc::new(Matcher::Subtree(Rc::new(Matcher::Text))),
    ))))
}

/// `XPathParser.parse("//<prefix>:<element>/@<prefix>:<attribute>")`.
pub(super) fn element_attribute(
    namespace: &'static str,
    element: &'static str,
    attribute: &'static str,
) -> Rc<Matcher> {
    Rc::new(Matcher::Subtree(Rc::new(Matcher::Named(
        namespace,
        element,
        Rc::new(Matcher::Attribute(namespace, attribute)),
    ))))
}

/// `new CompositeMatcher(a, b)`.
pub(super) fn composite(a: Rc<Matcher>, b: Rc<Matcher>) -> Rc<Matcher> {
    Rc::new(Matcher::Composite(a, b))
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
    pub(super) fn start<'a>(
        &mut self,
        uri: &str,
        local_name: &str,
        attributes: &'a [Attribute],
    ) -> Passed<'a> {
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
                self.matcher = composite(Rc::clone(&self.matcher), Rc::new(Matcher::Element));
            }
            Passed::Start(matches)
        } else {
            Passed::Nothing
        }
    }

    /// `endElement`.
    pub(super) fn end(&mut self) -> Passed<'static> {
        let passed = if matches_element(&self.matcher) {
            Passed::End
        } else {
            Passed::Nothing
        };
        if let Some(matcher) = self.stack.pop() {
            self.matcher = matcher;
        }
        passed
    }

    /// `characters`.
    pub(super) fn text(&self) -> bool {
        matches_text(&self.matcher)
    }
}
