//! The judge's `enumerate` output, parsed so two indexes of the same
//! content can be compared as content rather than as text.
//!
//! `Corpus.enumerate` prints one line per field, term, posting, stored
//! value, doc value and norm, each keyed by Lucene's own **document
//! number**. That number is an artefact of the order documents were added
//! in, and the two sides of plan 0010's oracle do not share it: Oak's own
//! editor walks a node's children in the order its `MapRecord` yields them,
//! which is by the hash of each name, and froe's rebuild walks them sorted
//! by name. Neither order is part of the format — nothing in the index
//! records it, and no query can observe it — so comparing the two
//! enumerations line for line would compare the walk, not the index.
//!
//! What is comparable is every document *identified by its own `:path`*,
//! which Oak's document maker stores on every document it makes. This
//! module re-keys both enumerations by that path and renders them back in
//! one canonical order, so an equality is an equality of contents: the same
//! fields with the same options, the same terms with the same statistics,
//! the same postings with the same frequencies, positions and offsets, the
//! same stored values, doc values and norms, over the same documents.
//!
//! *Correction (task 1212).* The order is part of what a reader observes:
//! Lucene returns hits of equal score in document-number order, and Oak's
//! editor adds a node's document as it **leaves** the node, so its numbers
//! run post-order, children in `MapRecord` order, in the commit's reindex,
//! the lane's and an incremental commit alike. Once the contents agree,
//! [`compare`] also requires the live documents' paths, in document-number
//! order, to be the same sequence on both sides.

use std::collections::{BTreeMap, BTreeSet};

/// Oak's `FieldNames.PATH`, the stored field every document carries.
pub(crate) const PATH_FIELD: &str = ":path";

/// Oak's `FieldNames.FULLTEXT`, the node-scope fulltext field.
pub(crate) const FULLTEXT_FIELD: &str = ":fulltext";

/// One parsed enumeration, keyed by document path rather than by Lucene's
/// document number.
pub(crate) struct Enumeration {
    /// `numdocs`, the live document count.
    documents: u64,
    /// Every document's path, in the order this module canonicalizes them.
    paths: Vec<String>,
    /// Every live document's path, in document-number order: the order the
    /// writer added them in, as merges left it.
    order: Vec<String>,
    /// One line per field, by field name.
    fields: BTreeMap<String, String>,
    /// Every term's postings, by field and term.
    terms: BTreeMap<(String, String), Term>,
    /// Every stored value, by path, in the order the document carries them.
    stored: BTreeMap<String, Vec<StoredValue>>,
    /// Every doc value, by field and path.
    doc_values: BTreeMap<(String, String), String>,
    /// Every norm, by field and path.
    norms: BTreeMap<(String, String), String>,
}

/// One term's postings, by document path.
struct Term {
    postings: BTreeMap<String, Posting>,
}

/// One posting: the frequency and the positions-with-offsets that follow it.
struct Posting {
    frequency: u64,
    positions: String,
}

/// One stored value: the field it is on and its rendered value.
struct StoredValue {
    field: String,
    rendered: String,
}

impl Enumeration {
    /// Parses one `enumerate` output.
    ///
    /// # Panics
    ///
    /// When a line is not one this module knows, or when a document carries
    /// no `:path`: either means the judge's output changed shape, and a
    /// parser that silently skipped such a line would compare two subsets
    /// and call them equal.
    pub(crate) fn parse(text: &str) -> Self {
        let paths_by_document = document_paths(text);
        let mut documents = 0;
        let mut fields = BTreeMap::new();
        let mut terms: BTreeMap<(String, String), Term> = BTreeMap::new();
        let mut stored: BTreeMap<String, Vec<StoredValue>> = BTreeMap::new();
        let mut doc_values = BTreeMap::new();
        let mut norms = BTreeMap::new();
        let path_of = |number: &str| -> String {
            paths_by_document
                .get(number)
                .unwrap_or_else(|| panic!("document {number} carries no {PATH_FIELD}"))
                .clone()
        };

        for line in text.lines().filter(|line| !line.is_empty()) {
            let parts: Vec<&str> = line.split('\t').collect();
            match parts[0] {
                // The commit file's counter is the number of segments the
                // writer has created, which says how many flushes and
                // merges produced the index rather than what is in it. Oak
                // rebuilds through its own writer under its own merge
                // policy; froe writes one segment in one commit. The count
                // of live documents below is the comparable claim.
                "counter" => {}
                "numdocs" => documents = parts[1].parse().expect("numdocs is a number"),
                "field" => {
                    fields.insert(parts[1].to_owned(), line.to_owned());
                }
                "term" => {
                    terms.insert(
                        (parts[1].to_owned(), parts[2].to_owned()),
                        Term {
                            postings: BTreeMap::new(),
                        },
                    );
                }
                "posting" => {
                    let term = terms
                        .get_mut(&(parts[1].to_owned(), parts[2].to_owned()))
                        .expect("a posting follows its own term line");
                    term.postings.insert(
                        path_of(parts[3]),
                        Posting {
                            frequency: parts[4].parse().expect("a frequency is a number"),
                            positions: parts[5..].join("\t"),
                        },
                    );
                }
                "stored" => {
                    stored
                        .entry(path_of(parts[1]))
                        .or_default()
                        .push(StoredValue {
                            field: parts[2].to_owned(),
                            rendered: parts[3..].join("\t"),
                        });
                }
                "docvalue" => {
                    doc_values.insert(
                        (parts[1].to_owned(), path_of(parts[2])),
                        parts[3..].join("\t"),
                    );
                }
                "norm" => {
                    norms.insert(
                        (parts[1].to_owned(), path_of(parts[2])),
                        parts[3..].join("\t"),
                    );
                }
                other => panic!("the judge's enumeration carries an unknown line kind {other:?}"),
            }
        }

        let mut numbered: Vec<(u64, String)> = paths_by_document
            .into_iter()
            .map(|(number, path)| {
                let number = number
                    .parse()
                    .unwrap_or_else(|_| panic!("document number {number:?} is not a number"));
                (number, path)
            })
            .collect();
        numbered.sort();
        let order: Vec<String> = numbered.into_iter().map(|(_, path)| path).collect();
        let mut paths = order.clone();
        paths.sort();
        Self {
            documents,
            paths,
            order,
            fields,
            terms,
            stored,
            doc_values,
            norms,
        }
    }

    /// The live document count the judge reported.
    pub(crate) const fn document_count(&self) -> u64 {
        self.documents
    }

    /// Every document's path.
    pub(crate) fn document_paths(&self) -> &[String] {
        &self.paths
    }

    /// Every live document's path, in document-number order.
    pub(crate) fn document_order(&self) -> &[String] {
        &self.order
    }

    /// Whether the document order is the one a pre-order walk taking each
    /// node's children sorted by name would give: froe's walk before task
    /// 1212, which Oak's own order must differ from somewhere for a case to
    /// pin it.
    pub(crate) fn is_name_sorted_pre_order(&self) -> bool {
        let elements = |path: &str| -> Vec<String> {
            path.split('/')
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
                .collect()
        };
        self.order
            .windows(2)
            .all(|pair| elements(&pair[0]) <= elements(&pair[1]))
    }

    /// The canonical rendering: one line per fact, ordered by what the fact
    /// is about and never by what order a writer happened to add it in.
    pub(crate) fn render(&self) -> Vec<String> {
        let ordinal: BTreeMap<&str, usize> = self
            .paths
            .iter()
            .enumerate()
            .map(|(at, path)| (path.as_str(), at))
            .collect();
        let at = |path: &str| -> usize {
            *ordinal
                .get(path)
                .unwrap_or_else(|| panic!("{path} is not one of the enumerated documents"))
        };
        let mut lines = vec![format!("numdocs\t{}", self.documents)];
        lines.extend(self.fields.values().cloned());
        for ((field, term), postings) in &self.terms {
            let frequency: u64 = postings
                .postings
                .values()
                .map(|posting| posting.frequency)
                .sum();
            lines.push(format!(
                "term\t{field}\t{term}\t{}\t{frequency}",
                postings.postings.len()
            ));
            for (path, posting) in &postings.postings {
                lines.push(format!(
                    "posting\t{field}\t{term}\t{:08}\t{}\t{}",
                    at(path),
                    posting.frequency,
                    posting.positions
                ));
            }
        }
        for (path, values) in &self.stored {
            for value in values {
                lines.push(format!(
                    "stored\t{:08}\t{}\t{}",
                    at(path),
                    value.field,
                    value.rendered
                ));
            }
        }
        for ((field, path), rendered) in &self.doc_values {
            lines.push(format!("docvalue\t{field}\t{:08}\t{rendered}", at(path)));
        }
        for ((field, path), rendered) in &self.norms {
            lines.push(format!("norm\t{field}\t{:08}\t{rendered}", at(path)));
        }
        lines
    }
}

/// Every document number's `:path`, read from the stored values.
fn document_paths(text: &str) -> BTreeMap<String, String> {
    let mut paths = BTreeMap::new();
    for line in text.lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.first() != Some(&"stored") || parts.get(2) != Some(&PATH_FIELD) {
            continue;
        }
        let path = parts[4..].join("\t");
        let previous = paths.insert(parts[1].to_owned(), path.clone());
        assert!(
            previous.is_none() || previous.as_deref() == Some(path.as_str()),
            "document {} carries two different {PATH_FIELD} values",
            parts[1]
        );
    }
    assert!(
        !paths.is_empty(),
        "the enumeration carries no {PATH_FIELD} at all, so re-keying it by document would \
         compare nothing"
    );
    paths
}

/// Compares two canonical renderings, naming the first difference.
///
/// Returns the failure rather than asserting it, so the phase's own
/// negative control can prove the comparison refuses what it must.
pub(crate) fn compare(
    left_name: &str,
    left: &Enumeration,
    right_name: &str,
    right: &Enumeration,
) -> Result<usize, String> {
    let left_paths: BTreeSet<&String> = left.document_paths().iter().collect();
    let right_paths: BTreeSet<&String> = right.document_paths().iter().collect();
    if left_paths != right_paths {
        let only_left: Vec<&&String> = left_paths.difference(&right_paths).take(5).collect();
        let only_right: Vec<&&String> = right_paths.difference(&left_paths).take(5).collect();
        return Err(format!(
            "the two indexes cover different documents: {} only in {left_name} (e.g. \
             {only_left:?}), {} only in {right_name} (e.g. {only_right:?})",
            left_paths.difference(&right_paths).count(),
            right_paths.difference(&left_paths).count(),
        ));
    }
    if left.document_count() != right.document_count() {
        return Err(format!(
            "{left_name} holds {} live documents and {right_name} {}",
            left.document_count(),
            right.document_count()
        ));
    }
    let one = left.render();
    let other = right.render();
    for (at, (first, second)) in one.iter().zip(&other).enumerate() {
        if first != second {
            return Err(format!(
                "line {}:\n    {left_name}: {first}\n    {right_name}: {second}",
                at + 1
            ));
        }
    }
    if one.len() != other.len() {
        let longer = if one.len() > other.len() {
            &one
        } else {
            &other
        };
        return Err(format!(
            "{left_name} renders {} lines and {right_name} {}; the first unmatched line is \
             {:?}",
            one.len(),
            other.len(),
            longer[one.len().min(other.len())]
        ));
    }
    compare_order(left_name, left, right_name, right)?;
    Ok(one.len())
}

/// The same documents in a different document-number order: the first
/// place the two sequences part.
fn compare_order(
    left_name: &str,
    left: &Enumeration,
    right_name: &str,
    right: &Enumeration,
) -> Result<(), String> {
    let first = left
        .document_order()
        .iter()
        .zip(right.document_order())
        .position(|(one, other)| one != other);
    match first {
        None => Ok(()),
        Some(at) => {
            let window = |order: &[String]| -> Vec<String> {
                order[at.saturating_sub(2)..(at + 3).min(order.len())].to_vec()
            };
            Err(format!(
                "the same documents in a different order: live document {} of {} is {:?} in \
                 {left_name} and {:?} in {right_name}\n    {left_name} around it: {:?}\n    \
                 {right_name} around it: {:?}",
                at + 1,
                left.document_order().len(),
                left.document_order()[at],
                right.document_order()[at],
                window(left.document_order()),
                window(right.document_order()),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Enumeration, compare};

    /// An enumeration of documents `paths`, numbered in the order given,
    /// each carrying only its `:path`.
    fn numbered(paths: &[&str]) -> Enumeration {
        let mut lines = vec!["counter\t1".to_owned(), format!("numdocs\t{}", paths.len())];
        for (number, path) in paths.iter().enumerate() {
            lines.push(format!("stored\t{number}\t:path\ttext\t{path}"));
        }
        Enumeration::parse(&lines.join("\n"))
    }

    /// The same documents numbered differently are refused, naming the
    /// first document the orders disagree on; the same order passes.
    #[test]
    fn the_comparison_refuses_the_same_documents_in_another_order() {
        let oak = numbered(&["/a/zz", "/a", "/b", "/"]);
        let same = numbered(&["/a/zz", "/a", "/b", "/"]);
        let other = numbered(&["/", "/a", "/a/zz", "/b"]);
        assert!(compare("oak", &oak, "froe", &same).is_ok());
        let refused = compare("oak", &oak, "froe", &other).expect_err("the order differs");
        assert!(refused.contains("different order"), "{refused}");
        assert!(
            refused.contains(r#""/a/zz" in oak and "/" in froe"#),
            "{refused}"
        );
    }

    /// Document numbers order numerically, not as text: document 10
    /// follows document 9.
    #[test]
    fn document_numbers_order_numerically() {
        let paths: Vec<String> = (0..12).map(|number| format!("/n{number}")).collect();
        let borrowed: Vec<&str> = paths.iter().map(String::as_str).collect();
        let enumeration = numbered(&borrowed);
        assert_eq!(enumeration.document_order(), paths.as_slice());
    }

    /// The pre-order, name-sorted shape is recognised, and a post-order
    /// one is not.
    #[test]
    fn the_name_sorted_pre_order_is_recognised() {
        assert!(numbered(&["/", "/a", "/a/zz", "/b"]).is_name_sorted_pre_order());
        assert!(!numbered(&["/a/zz", "/a", "/b", "/"]).is_name_sorted_pre_order());
    }
}
