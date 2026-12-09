//! What a non-validating parse takes from the DTD: which elements have
//! element-only content (their whitespace is ignorable), attribute types
//! and defaults, and general and parameter entities. The subsets are
//! scanned in `declarations` and `subset`; the bundle's `hyphenation.dtd`
//! as the external subset is known by its declarations.

use std::collections::HashMap;
use std::rc::Rc;

use super::namespaces::TagAttribute;

/// A general entity's declaration.
pub(super) enum EntityDeclaration {
    /// Replacement text.
    Internal(Rc<Vec<u16>>),
    /// A `SYSTEM` or `PUBLIC` entity.
    External {
        /// The public identifier.
        public: Option<Vec<u16>>,
        /// The system identifier as declared.
        system: Vec<u16>,
        /// The declaring entity's expanded system identifier.
        base: String,
        /// Whether it is unparsed (`NDATA`).
        unparsed: bool,
    },
}

/// An attribute's declaration.
struct AttributeDeclaration {
    name: Vec<u16>,
    cdata: bool,
    default: Option<Vec<u16>>,
}

/// The declarations the parse uses, the first of each kind binding.
#[derive(Default)]
pub(super) struct Grammar {
    element_content: HashMap<Vec<u16>, bool>,
    attributes: HashMap<Vec<u16>, Vec<AttributeDeclaration>>,
    entities: HashMap<Vec<u16>, EntityDeclaration>,
    /// The general entities declared in the external subset.
    external_subset_entities: Vec<Vec<u16>>,
    parameter_entities: HashMap<Vec<u16>, ParameterEntity>,
}

/// A parameter entity's declaration.
pub(super) enum ParameterEntity {
    /// Replacement text.
    Internal(Rc<Vec<u16>>),
    /// A `SYSTEM` or `PUBLIC` entity.
    External {
        /// The public identifier.
        public: Option<Vec<u16>>,
        /// The system identifier as declared.
        system: Vec<u16>,
        /// The declaring entity's expanded system identifier.
        base: String,
    },
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

impl Grammar {
    /// `<!ELEMENT>`: whether its content is element-only; the first
    /// declaration binds.
    pub(super) fn declare_element(&mut self, name: Vec<u16>, children: bool) {
        self.element_content.entry(name).or_insert(children);
    }

    /// An attribute of `<!ATTLIST>`; the first declaration binds.
    pub(super) fn declare_attribute(
        &mut self,
        element: &[u16],
        name: Vec<u16>,
        cdata: bool,
        default: Option<Vec<u16>>,
    ) {
        let declarations = self.attributes.entry(element.to_vec()).or_default();
        if !declarations
            .iter()
            .any(|declaration| declaration.name == name)
        {
            declarations.push(AttributeDeclaration {
                name,
                cdata,
                default,
            });
        }
    }

    /// A general `<!ENTITY>`; the first declaration binds. `in_external_subset`
    /// marks one the external subset declares.
    pub(super) fn declare_entity(
        &mut self,
        name: Vec<u16>,
        declaration: EntityDeclaration,
        in_external_subset: bool,
    ) {
        if self.entities.contains_key(&name) {
            return;
        }
        if in_external_subset {
            self.external_subset_entities.push(name.clone());
        }
        self.entities.insert(name, declaration);
    }

    /// `isEntityDeclInExternalSubset`.
    pub(super) fn declared_in_external_subset(&self, name: &[u16]) -> bool {
        self.external_subset_entities
            .iter()
            .any(|declared| declared == name)
    }

    /// A parameter `<!ENTITY %>`; the first declaration binds.
    pub(super) fn declare_parameter_entity(&mut self, name: Vec<u16>, entity: ParameterEntity) {
        self.parameter_entities.entry(name).or_insert(entity);
    }

    /// The parameter entity `name`.
    pub(super) fn parameter_entity(&self, name: &[u16]) -> Option<&ParameterEntity> {
        self.parameter_entities.get(name)
    }

    /// The general entity `name`.
    pub(super) fn entity(&self, name: &[u16]) -> Option<&EntityDeclaration> {
        self.entities.get(name)
    }

    /// Whether `name` is declared with element-only content.
    pub(super) fn has_element_content(&self, name: &[u16]) -> bool {
        self.element_content.get(name).copied().unwrap_or(false)
    }

    /// `hyphenation.dtd`'s declarations, after the internal subset's: its
    /// root has element-only content, every attribute is CDATA without a
    /// default.
    pub(super) fn add_hyphenation_dtd(&mut self) {
        let declarations = [
            ("hyphenation-info", true),
            ("hyphen-char", false),
            ("hyphen-min", false),
            ("classes", false),
            ("exceptions", false),
            ("patterns", false),
            ("hyphen", false),
        ];
        for (name, children) in declarations {
            self.element_content.entry(units(name)).or_insert(children);
        }
    }

    /// The attribute value as declared: tokenized types have their spaces
    /// collapsed.
    pub(super) fn normalize(&self, element: &[u16], name: &[u16], value: Vec<u16>) -> Vec<u16> {
        let cdata = self
            .attributes
            .get(element)
            .and_then(|declarations| {
                declarations
                    .iter()
                    .find(|declaration| declaration.name == name)
            })
            .is_none_or(|declaration| declaration.cdata);
        if cdata {
            return value;
        }
        let mut out = Vec::new();
        for word in value
            .split(|&unit| unit == 0x20)
            .filter(|word| !word.is_empty())
        {
            if !out.is_empty() {
                out.push(0x20);
            }
            out.extend_from_slice(word);
        }
        out
    }

    /// The declared defaults of attributes the tag left out, by raw name,
    /// in declaration order.
    pub(super) fn defaults(
        &self,
        element: &[u16],
        attributes: &[TagAttribute],
    ) -> Vec<(Vec<u16>, Vec<u16>)> {
        let Some(declarations) = self.attributes.get(element) else {
            return Vec::new();
        };
        declarations
            .iter()
            .filter_map(|declaration| {
                let default = declaration.default.as_ref()?;
                let specified = attributes
                    .iter()
                    .any(|attribute| attribute.name.raw == declaration.name);
                (!specified).then(|| {
                    let value = self.normalize(element, &declaration.name, default.clone());
                    (declaration.name.clone(), value)
                })
            })
            .collect()
    }
}
