//! The node-type registry as a query reads it: the primary and mixin type
//! sets a selector's filter carries, in Java `HashSet` order, and the
//! `NodeTypeInfo` view the engine and the indexes consult.
//!
//! QE §4.1, QI §2.5 and QL §4.3 specify it. Task 1328
//! `read-node-type-sets` of plan 0013 fills this module.
