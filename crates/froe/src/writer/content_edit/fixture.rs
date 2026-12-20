//! Test fixtures: a content tree described as data, written into memory
//! segments under a super-root, with a small compiled node-type registry
//! shaped as Oak's `TypeRegistration` stores it.

use crate::content::node::NodeState;
use crate::content::property::PropertyType;
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::model::{ContentPath, Operation, save_segments};
use crate::writer::content_edit::pipeline::{NewBinaries, StagedBatch, StagedSegments, stage};
use crate::writer::content_edit::session::values::SessionValues;
use crate::writer::content_edit::snapshot::node_at;
use crate::writer::content_edit::tree::{EditTree, WrittenContent};
use crate::writer::content_edit::{EditResult, parse_operation};
use crate::writer::memory_segments::MemorySegments;
use crate::writer::record_writer::{
    ChildNodesToWrite, PropertyToWrite, PropertyValuesToWrite, RecordWriter,
    sort_properties_for_template,
};
use crate::writer::segment_builder::GarbageCollectionGeneration;

pub(crate) const GENERATION: GarbageCollectionGeneration = GarbageCollectionGeneration {
    generation: 1,
    full_generation: 1,
    is_compacted: false,
};

pub(crate) fn writer() -> RecordWriter<MemorySegments> {
    RecordWriter::new(MemorySegments::default(), GENERATION)
}

/// A property as text values of one type.
#[derive(Clone)]
pub(crate) struct Prop {
    pub(crate) name: String,
    pub(crate) property_type: PropertyType,
    pub(crate) values: Vec<String>,
    pub(crate) multiple: bool,
    /// Binary values held in an external blob store: each value is its
    /// blob identifier.
    pub(crate) external: bool,
}

/// A node to write.
#[derive(Clone, Default)]
pub(crate) struct Node {
    pub(crate) primary: Option<String>,
    pub(crate) mixins: Vec<String>,
    pub(crate) properties: Vec<Prop>,
    pub(crate) children: Vec<(String, Node)>,
}

impl Node {
    pub(crate) fn typed(primary: &str) -> Self {
        Node {
            primary: Some(primary.to_owned()),
            ..Node::default()
        }
    }

    pub(crate) fn mixin(mut self, mixin: &str) -> Self {
        self.mixins.push(mixin.to_owned());
        self
    }

    pub(crate) fn prop(mut self, name: &str, property_type: PropertyType, value: &str) -> Self {
        self.properties.push(Prop {
            name: name.to_owned(),
            property_type,
            values: vec![value.to_owned()],
            multiple: false,
            external: false,
        });
        self
    }

    pub(crate) fn string(self, name: &str, value: &str) -> Self {
        self.prop(name, PropertyType::String, value)
    }

    pub(crate) fn boolean(self, name: &str, value: bool) -> Self {
        self.prop(
            name,
            PropertyType::Boolean,
            if value { "true" } else { "false" },
        )
    }

    pub(crate) fn names(mut self, name: &str, values: &[&str]) -> Self {
        self.properties.push(Prop {
            name: name.to_owned(),
            property_type: PropertyType::Name,
            values: values.iter().map(|value| (*value).to_owned()).collect(),
            multiple: true,
            external: false,
        });
        self
    }

    pub(crate) fn multiple(
        mut self,
        name: &str,
        property_type: PropertyType,
        values: &[&str],
    ) -> Self {
        self.properties.push(Prop {
            name: name.to_owned(),
            property_type,
            values: values.iter().map(|value| (*value).to_owned()).collect(),
            multiple: true,
            external: false,
        });
        self
    }

    /// A `BINARY` property whose values live in an external blob store,
    /// each given by its blob identifier.
    pub(crate) fn external(
        mut self,
        name: &str,
        blob_identifiers: &[&str],
        multiple: bool,
    ) -> Self {
        self.properties.push(Prop {
            name: name.to_owned(),
            property_type: PropertyType::Binary,
            values: blob_identifiers
                .iter()
                .map(|value| (*value).to_owned())
                .collect(),
            multiple,
            external: true,
        });
        self
    }

    pub(crate) fn child(mut self, name: &str, child: Node) -> Self {
        self.children.push((name.to_owned(), child));
        self
    }

    /// An orderable node's children, with `:childOrder` listing them.
    pub(crate) fn ordered(mut self) -> Self {
        let names: Vec<String> = self.children.iter().map(|(name, _)| name.clone()).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        self = self.names(":childOrder", &names);
        self
    }

    /// Replaces `primary` type `from` with `to` recursively across this subtree.
    pub(crate) fn replace_primary(mut self, from: &str, to: &str) -> Self {
        if self.primary.as_deref() == Some(from) {
            self.primary = Some(to.to_owned());
        }
        self.children = self
            .children
            .into_iter()
            .map(|(name, child)| (name, child.replace_primary(from, to)))
            .collect();
        self
    }
}

pub(crate) fn write<Sink: crate::writer::record_writer::SegmentSink>(
    writer: &mut RecordWriter<Sink>,
    node: &Node,
) -> RecordIdentifier {
    let mut properties = Vec::new();
    for property in &node.properties {
        let records: Vec<RecordIdentifier> = property
            .values
            .iter()
            .map(|value| {
                if property.external {
                    writer.write_external_binary_identifier(value).unwrap()
                } else {
                    writer.write_string(value).unwrap()
                }
            })
            .collect();
        properties.push(PropertyToWrite {
            name: property.name.clone(),
            property_type: property.property_type,
            values: if property.multiple {
                PropertyValuesToWrite::Multiple(records)
            } else {
                PropertyValuesToWrite::Single(records[0])
            },
        });
    }
    sort_properties_for_template(&mut properties);
    let children: Vec<(String, RecordIdentifier)> = node
        .children
        .iter()
        .map(|(name, child)| (name.clone(), write(writer, child)))
        .collect();
    let children = match children.len() {
        0 => ChildNodesToWrite::Zero,
        1 => {
            let (name, node) = children.into_iter().next().unwrap();
            ChildNodesToWrite::One { name, node }
        }
        _ => ChildNodesToWrite::Many(children),
    };
    writer
        .write_node(
            node.primary.as_deref(),
            &node.mixins,
            &children,
            &properties,
        )
        .unwrap()
}

/// One property definition of a type, as `TypeRegistration` compiles it.
pub(crate) struct PropertyDef {
    pub(crate) name: &'static str,
    pub(crate) key: &'static str,
    pub(crate) autocreated: bool,
    pub(crate) mandatory: bool,
    pub(crate) defaults: Option<&'static str>,
    pub(crate) constraints: Vec<&'static str>,
    pub(crate) protected: bool,
}

impl PropertyDef {
    pub(crate) fn new(name: &'static str, key: &'static str) -> Self {
        PropertyDef {
            name,
            key,
            autocreated: false,
            mandatory: false,
            defaults: None,
            constraints: Vec::new(),
            protected: false,
        }
    }

    /// The definition, protected.
    pub(crate) fn protected(self) -> Self {
        PropertyDef {
            protected: true,
            ..self
        }
    }
}

/// One named child-node definition.
pub(crate) struct ChildDef {
    pub(crate) name: &'static str,
    pub(crate) required_type: &'static str,
    pub(crate) mandatory: bool,
}

/// One node type.
#[expect(
    clippy::struct_excessive_bools,
    reason = "a test fixture mirroring the compiled node type's boolean flags one to one"
)]
pub(crate) struct TypeDef {
    pub(crate) name: &'static str,
    pub(crate) mixin: bool,
    pub(crate) is_abstract: bool,
    pub(crate) orderable: bool,
    pub(crate) supertypes: Vec<&'static str>,
    pub(crate) primary_subtypes: Vec<&'static str>,
    pub(crate) mixin_subtypes: Vec<&'static str>,
    pub(crate) properties: Vec<PropertyDef>,
    pub(crate) children: Vec<ChildDef>,
    pub(crate) residual_properties: bool,
    pub(crate) residual_children: bool,
}

impl TypeDef {
    pub(crate) fn primary(name: &'static str) -> Self {
        TypeDef {
            name,
            mixin: false,
            is_abstract: false,
            orderable: false,
            supertypes: vec!["nt:base"],
            primary_subtypes: Vec::new(),
            mixin_subtypes: Vec::new(),
            properties: vec![
                PropertyDef {
                    mandatory: true,
                    ..PropertyDef::new("jcr:primaryType", "NAME").protected()
                },
                PropertyDef::new("jcr:mixinTypes", "NAMES").protected(),
            ],
            children: Vec::new(),
            residual_properties: true,
            residual_children: true,
        }
    }

    pub(crate) fn mixin(name: &'static str) -> Self {
        TypeDef {
            mixin: true,
            supertypes: Vec::new(),
            properties: Vec::new(),
            residual_properties: false,
            residual_children: false,
            ..TypeDef::primary(name)
        }
    }

    fn node(&self) -> Node {
        let mut node = Node::typed("nt:nodeType")
            .prop("jcr:nodeTypeName", PropertyType::Name, self.name)
            .boolean("jcr:isMixin", self.mixin)
            .boolean("jcr:isAbstract", self.is_abstract)
            .boolean("jcr:hasOrderableChildNodes", self.orderable)
            .names("rep:supertypes", &self.supertypes)
            .names("rep:primarySubtypes", &self.primary_subtypes)
            .names("rep:mixinSubtypes", &self.mixin_subtypes);
        let mandatory: Vec<&str> = self
            .properties
            .iter()
            .filter(|definition| definition.mandatory)
            .map(|definition| definition.name)
            .collect();
        node = node.names("rep:mandatoryProperties", &mandatory);
        let mandatory_children: Vec<&str> = self
            .children
            .iter()
            .filter(|definition| definition.mandatory)
            .map(|definition| definition.name)
            .collect();
        node = node.names("rep:mandatoryChildNodes", &mandatory_children);
        let protected: Vec<&str> = self
            .properties
            .iter()
            .filter(|definition| definition.protected)
            .map(|definition| definition.name)
            .collect();
        node = node.names("rep:protectedProperties", &protected);
        if !self.children.is_empty() {
            node = node.child("rep:namedChildNodeDefinitions", self.named_children());
        }
        node = node.child("rep:namedPropertyDefinitions", self.named_properties());
        self.residual_definitions(node)
    }

    /// `rep:namedChildNodeDefinitions`.
    fn named_children(&self) -> Node {
        let mut named = Node::typed("nt:unstructured");
        for definition in &self.children {
            named = named.child(
                definition.name,
                Node::typed("nt:unstructured").child(
                    definition.required_type,
                    Node::typed("nt:childNodeDefinition")
                        .boolean("jcr:mandatory", definition.mandatory)
                        .prop(
                            "jcr:defaultPrimaryType",
                            PropertyType::Name,
                            definition.required_type,
                        ),
                ),
            );
        }
        named
    }

    /// `rep:namedPropertyDefinitions`.
    fn named_properties(&self) -> Node {
        let mut named = Node::typed("nt:unstructured");
        for definition in &self.properties {
            let escaped = match definition.name {
                "jcr:uuid" => "rep:uuid",
                "jcr:primaryType" => "rep:primaryType",
                "jcr:mixinTypes" => "rep:mixinTypes",
                other => other,
            };
            let mut compiled = Node::typed("nt:propertyDefinition")
                .boolean("jcr:autoCreated", definition.autocreated)
                .boolean("jcr:mandatory", definition.mandatory)
                .boolean("jcr:protected", definition.protected)
                .boolean("jcr:multiple", definition.key.ends_with('S'))
                .string("jcr:requiredType", definition.key.trim_end_matches('S'));
            if let Some(defaults) = definition.defaults {
                // Stored in the definition's own type, as `TypeRegistration`
                // copies them.
                let default_type = match definition.key.trim_end_matches('S') {
                    "LONG" => PropertyType::Long,
                    "BOOLEAN" => PropertyType::Boolean,
                    "NAME" => PropertyType::Name,
                    "DATE" => PropertyType::Date,
                    _ => PropertyType::String,
                };
                compiled = compiled.multiple("jcr:defaultValues", default_type, &[defaults]);
            }
            if !definition.constraints.is_empty() {
                compiled = compiled.multiple(
                    "jcr:valueConstraints",
                    PropertyType::String,
                    &definition.constraints,
                );
            }
            named = named.child(
                escaped,
                Node::typed("nt:unstructured").child(definition.key, compiled),
            );
        }
        named
    }

    /// The residual property and child-node definitions, when the type has
    /// them.
    fn residual_definitions(&self, mut node: Node) -> Node {
        if self.residual_properties {
            node = node.child(
                "rep:residualPropertyDefinitions",
                Node::typed("nt:unstructured")
                    .child(
                        "UNDEFINED",
                        Node::typed("nt:propertyDefinition")
                            .string("jcr:requiredType", "UNDEFINED"),
                    )
                    .child(
                        "UNDEFINEDS",
                        Node::typed("nt:propertyDefinition")
                            .string("jcr:requiredType", "UNDEFINED")
                            .boolean("jcr:multiple", true),
                    ),
            );
        }
        if self.residual_children {
            node = node.child(
                "rep:residualChildNodeDefinitions",
                Node::typed("nt:unstructured").child(
                    "nt:base",
                    Node::typed("nt:childNodeDefinition").prop(
                        "jcr:defaultPrimaryType",
                        PropertyType::Name,
                        "nt:unstructured",
                    ),
                ),
            );
        }
        node
    }
}

/// The registry most tests use, each type's `rep:primarySubtypes` filled
/// in as Oak's `TypeRegistration.apply` fills it ([`with_primary_subtypes`]).
pub(crate) fn standard_types() -> Vec<TypeDef> {
    with_primary_subtypes(standard_type_list())
}

/// `TypeRegistration.apply`'s `rep:primarySubtypes`: every primary type is
/// added to the list of each of its supertypes, which `mergeSupertypes`
/// has made transitive, in registry order.
pub(crate) fn with_primary_subtypes(mut types: Vec<TypeDef>) -> Vec<TypeDef> {
    let direct: Vec<(&'static str, Vec<&'static str>)> = types
        .iter()
        .map(|definition| (definition.name, definition.supertypes.clone()))
        .collect();
    let closure = |name: &'static str| {
        let mut found: Vec<&'static str> = Vec::new();
        let mut pending = vec![name];
        while let Some(next) = pending.pop() {
            for (_, supertypes) in direct.iter().filter(|(type_name, _)| *type_name == next) {
                for supertype in supertypes {
                    if !found.contains(supertype) {
                        found.push(supertype);
                        pending.push(supertype);
                    }
                }
            }
        }
        found
    };
    let subtypes: Vec<(&'static str, &'static str)> = types
        .iter()
        .filter(|definition| !definition.mixin)
        .flat_map(|definition| {
            closure(definition.name)
                .into_iter()
                .map(move |supertype| (supertype, definition.name))
        })
        .collect();
    for definition in &mut types {
        for (supertype, subtype) in &subtypes {
            if *supertype == definition.name && !definition.primary_subtypes.contains(subtype) {
                definition.primary_subtypes.push(subtype);
            }
        }
    }
    types
}

/// [`standard_types`] before its subtype lists are filled in.
fn standard_type_list() -> Vec<TypeDef> {
    vec![
        TypeDef {
            is_abstract: true,
            supertypes: Vec::new(),
            ..TypeDef::primary("nt:base")
        },
        TypeDef {
            orderable: true,
            ..TypeDef::primary("nt:unstructured")
        },
        TypeDef::primary("nt:folder"),
        TypeDef::primary("sling:Folder"),
        TypeDef {
            orderable: true,
            ..TypeDef::primary("sling:OrderedFolder")
        },
        TypeDef::primary("rep:root"),
        TypeDef {
            properties: vec![
                PropertyDef {
                    mandatory: true,
                    ..PropertyDef::new("jcr:primaryType", "NAME").protected()
                },
                PropertyDef {
                    autocreated: true,
                    defaults: Some("new"),
                    ..PropertyDef::new("status", "STRING")
                },
            ],
            ..TypeDef::primary("my:defaulted")
        },
        TypeDef {
            is_abstract: true,
            ..TypeDef::primary("my:abstract")
        },
        TypeDef {
            properties: vec![PropertyDef {
                autocreated: true,
                mandatory: true,
                ..PropertyDef::new("jcr:uuid", "STRING").protected()
            }],
            mixin_subtypes: vec!["mix:versionable"],
            ..TypeDef::mixin("mix:referenceable")
        },
        TypeDef {
            properties: vec![
                PropertyDef {
                    autocreated: true,
                    ..PropertyDef::new("jcr:created", "DATE").protected()
                },
                PropertyDef {
                    autocreated: true,
                    ..PropertyDef::new("jcr:createdBy", "STRING").protected()
                },
            ],
            ..TypeDef::mixin("mix:created")
        },
        TypeDef::mixin("mix:title"),
        TypeDef {
            orderable: true,
            ..TypeDef::mixin("mix:orderable")
        },
        TypeDef {
            supertypes: vec!["mix:referenceable"],
            ..TypeDef::mixin("mix:versionable")
        },
        TypeDef::mixin("rep:MergeConflict"),
        TypeDef {
            residual_properties: true,
            ..TypeDef::mixin("my:residualMixin")
        },
        TypeDef::primary("oak:QueryIndexDefinition"),
        TypeDef {
            is_abstract: true,
            ..TypeDef::primary("rep:Policy")
        },
        TypeDef {
            supertypes: vec!["rep:Policy", "nt:base"],
            ..TypeDef::primary("rep:ACL")
        },
        TypeDef {
            is_abstract: true,
            ..TypeDef::primary("rep:Authorizable")
        },
        TypeDef {
            supertypes: vec!["rep:Authorizable", "nt:base"],
            ..TypeDef::primary("rep:User")
        },
        strict_type(),
    ]
    .into_iter()
    .chain(session_mixins())
    .collect()
}

/// The mixins whose items the session generates or protects:
/// `mix:lastModified`, `mix:lockable`, `mix:atomicCounter`.
fn session_mixins() -> Vec<TypeDef> {
    vec![
        TypeDef {
            properties: vec![
                PropertyDef {
                    autocreated: true,
                    ..PropertyDef::new("jcr:lastModified", "DATE")
                },
                PropertyDef {
                    autocreated: true,
                    ..PropertyDef::new("jcr:lastModifiedBy", "STRING")
                },
            ],
            ..TypeDef::mixin("mix:lastModified")
        },
        TypeDef {
            properties: vec![
                PropertyDef::new("jcr:lockOwner", "STRING").protected(),
                PropertyDef::new("jcr:lockIsDeep", "BOOLEAN").protected(),
            ],
            ..TypeDef::mixin("mix:lockable")
        },
        TypeDef {
            properties: vec![PropertyDef {
                autocreated: true,
                defaults: Some("0"),
                ..PropertyDef::new("oak:counter", "LONG").protected()
            }],
            ..TypeDef::mixin("mix:atomicCounter")
        },
    ]
}

/// `my:strict`: no residual definitions, mandatory and constrained
/// properties, and a mandatory child.
fn strict_type() -> TypeDef {
    TypeDef {
        residual_properties: false,
        residual_children: false,
        properties: vec![
            PropertyDef {
                mandatory: true,
                ..PropertyDef::new("jcr:primaryType", "NAME").protected()
            },
            PropertyDef::new("jcr:mixinTypes", "NAMES").protected(),
            PropertyDef {
                mandatory: true,
                ..PropertyDef::new("title", "STRING")
            },
            PropertyDef {
                constraints: vec!["nt:folder"],
                ..PropertyDef::new("kind", "NAME")
            },
            PropertyDef {
                constraints: vec!["/content/*"],
                ..PropertyDef::new("target", "PATH")
            },
            PropertyDef {
                constraints: vec!["[a-z]+"],
                ..PropertyDef::new("pattern", "STRING")
            },
            PropertyDef::new("jcr:uuid", "STRING"),
        ],
        children: vec![
            ChildDef {
                name: "content",
                required_type: "nt:folder",
                mandatory: false,
            },
            ChildDef {
                name: "body",
                required_type: "nt:folder",
                mandatory: true,
            },
        ],
        ..TypeDef::primary("my:strict")
    }
}

/// A store whose content root holds `/jcr:system/jcr:nodeTypes` with
/// `types` and the given top-level children.
pub(crate) fn store(
    types: &[TypeDef],
    content: Vec<(&str, Node)>,
) -> (MemorySegments, RecordIdentifier) {
    let super_root = super_root(types, content);
    let mut writer = writer();
    let head = write(&mut writer, &super_root);
    (writer.finish().unwrap(), head)
}

/// The same tree written into a new store on disk at `directory`.
pub(crate) fn disk_store(
    directory: &std::path::Path,
    types: &[TypeDef],
    content: Vec<(&str, Node)>,
) {
    let super_root = super_root(types, content);
    std::fs::create_dir_all(directory).unwrap();
    let store = crate::writer::store_writer::WritableRepository::open(directory).unwrap();
    let generation = store.writing_generation().unwrap();
    let mut writer = store.record_writer(generation);
    let head = write(&mut writer, &super_root);
    writer.finish().unwrap();
    let previous = store.head();
    assert!(store.compare_and_set_head(previous, head));
    store.flush().unwrap();
    store.close().unwrap();
}

/// [`store`] with each type node passed through `edit`, for a registry Oak
/// would not write (a type node whose `jcr:nodeTypeName` is not a `NAME`).
pub(crate) fn store_editing_types(
    types: &[TypeDef],
    edit: &dyn Fn(&str, Node) -> Node,
    content: Vec<(&str, Node)>,
) -> (MemorySegments, RecordIdentifier) {
    let super_root = super_root_editing(types, edit, content);
    let mut writer = writer();
    let head = write(&mut writer, &super_root);
    (writer.finish().unwrap(), head)
}

/// [`disk_store`] with each type node passed through `edit`.
pub(crate) fn disk_store_editing_types(
    directory: &std::path::Path,
    types: &[TypeDef],
    edit: &dyn Fn(&str, Node) -> Node,
    content: Vec<(&str, Node)>,
) {
    let super_root = super_root_editing(types, edit, content);
    std::fs::create_dir_all(directory).unwrap();
    let store = crate::writer::store_writer::WritableRepository::open(directory).unwrap();
    let generation = store.writing_generation().unwrap();
    let mut writer = store.record_writer(generation);
    let head = write(&mut writer, &super_root);
    writer.finish().unwrap();
    let previous = store.head();
    assert!(store.compare_and_set_head(previous, head));
    store.flush().unwrap();
    store.close().unwrap();
}

/// The super-root of a fixture store.
fn super_root(types: &[TypeDef], content: Vec<(&str, Node)>) -> Node {
    super_root_editing(types, &|_, node| node, content)
}

/// [`super_root`], each type node passed through `edit`.
fn super_root_editing(
    types: &[TypeDef],
    edit: &dyn Fn(&str, Node) -> Node,
    content: Vec<(&str, Node)>,
) -> Node {
    let mut node_types = Node::typed("rep:nodeTypes");
    for definition in types {
        node_types = node_types.child(definition.name, edit(definition.name, definition.node()));
    }
    let prefixes = ["jcr", "nt", "mix", "rep", "sling", "my", "oak", "cq", "dam"];
    let mut namespaces = Node::typed("rep:Unstructured").child(
        "rep:nsdata",
        Node::typed("rep:Unstructured").multiple("rep:prefixes", PropertyType::String, &prefixes),
    );
    for prefix in prefixes {
        namespaces = namespaces.string(prefix, &format!("http://example.com/{prefix}"));
    }
    let mut root = Node::typed("rep:root").child(
        "jcr:system",
        Node::typed("rep:system")
            .child("jcr:nodeTypes", node_types)
            .child("rep:namespaces", namespaces),
    );
    for (name, node) in content {
        root = root.child(name, node);
    }
    Node::default()
        .child("root", root)
        .child("checkpoints", Node::default())
}

pub(crate) fn operations(lines: &[&str]) -> Vec<Operation> {
    lines
        .iter()
        .map(|line| parse_operation(line).unwrap())
        .collect()
}

pub(crate) fn path(text: &str) -> ContentPath {
    ContentPath::parse(text).unwrap()
}

/// Resolves and writes `lines` over `store`, segment by segment as the
/// pipeline cuts a batch at its save boundaries, merging what was written
/// into it. No hook runs: the tree's own effects are what is under test.
pub(crate) fn apply(
    store: &mut MemorySegments,
    head: RecordIdentifier,
    lines: &[&str],
) -> EditResult<Option<WrittenContent>> {
    let operations = operations(lines);
    let mut base = head;
    let mut commits: Vec<WrittenContent> = Vec::new();
    for segment in save_segments(&operations) {
        let (written, segments) = {
            let mut tree = EditTree::new(store, base)?;
            tree.set_batch_head(head);
            for index in segment {
                tree.apply(index, &operations[index])?;
            }
            let mut writer = writer();
            let written = tree.write(&mut writer)?;
            (written, writer.finish()?)
        };
        store.segments.extend(segments.segments);
        if let Some(written) = written {
            base = written.head;
            commits.push(written);
        }
    }
    if commits.len() <= 1 {
        return Ok(commits.pop());
    }
    let lists: Vec<&[crate::writer::content_edit::tree::ContentChange]> = commits
        .iter()
        .map(|commit| commit.changes.as_slice())
        .collect();
    let changes = crate::writer::content_edit::pipeline::net_changes(store, head, base, &lists)?;
    let last = commits
        .pop()
        .unwrap_or_else(|| unreachable!("two or more commits"));
    Ok(Some(WrittenContent {
        changes,
        nodes_written: commits
            .iter()
            .map(|commit| commit.nodes_written)
            .sum::<usize>()
            + last.nodes_written,
        binaries: commits
            .into_iter()
            .flat_map(|commit| commit.binaries)
            .chain(last.binaries)
            .collect(),
        ..last
    }))
}

pub(crate) fn node<'store>(
    store: &'store MemorySegments,
    head: RecordIdentifier,
    at: &str,
) -> Option<NodeState<'store>> {
    let root = NodeState::new(store, head)
        .child_node("root")
        .unwrap()
        .unwrap();
    node_at(root, &path(at)).unwrap()
}

/// `rep:primarySubtypes` as Oak's registry holds it: `nt:base` lists every
/// other primary type (each has it among its merged supertypes), and an
/// abstract supertype lists the types built on it.
#[test]
fn the_standard_registry_lists_primary_subtypes() {
    let types = standard_types();
    let subtypes = |name: &str| {
        types
            .iter()
            .find(|definition| definition.name == name)
            .map(|definition| definition.primary_subtypes.clone())
            .expect("the type")
    };
    let primaries: Vec<&str> = types
        .iter()
        .filter(|definition| !definition.mixin && definition.name != "nt:base")
        .map(|definition| definition.name)
        .collect();
    assert_eq!(subtypes("nt:base"), primaries);
    assert_eq!(subtypes("rep:Policy"), vec!["rep:ACL"]);
    assert_eq!(subtypes("rep:Authorizable"), vec!["rep:User"]);
    assert_eq!(subtypes("nt:unstructured"), Vec::<&str>::new());
    assert_eq!(subtypes("mix:referenceable"), Vec::<&str>::new());
}

/// Run binary input cases with the same staging pipeline as the edit command.
pub(crate) fn stage_with_binaries(
    segments: &StagedSegments<'_>,
    head: RecordIdentifier,
    operations: &[Operation],
    new_binaries: NewBinaries<'_>,
) -> EditResult<StagedBatch> {
    stage(
        segments,
        head,
        operations,
        new_binaries,
        &SessionValues::default(),
        false,
        &mut || Ok(RecordWriter::new(segments.sink(), GENERATION)),
    )
}
