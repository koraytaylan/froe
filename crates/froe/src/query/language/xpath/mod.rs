//! `XPath` → SQL-2: the `XPath` tokenizer, prefixes, the location path,
//! selectors, predicates, operands and functions, path unions, ISO 9075
//! name decoding, the statement optimisation and the rendering of the
//! converted statement as SQL-2 text.
//!
//! QL §7.1–§7.7, §7.9, §7.10 and §15 specify the conversion; QL §7.8
//! specifies the optimisation. Task 1324 `convert-xpath-to-sql2` of
//! plan 0013 fills this module; task 1325 `optimise-xpath-statements`
//! fills its `optimise` child.
