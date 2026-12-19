//! Merge canonical digest streams in traversal order. Each side needs just
//! one row, even if one repository has lost an entire subtree.

use std::cmp::Ordering;
use std::io::{BufRead, Write};

use super::{
    DigestSummary, Error, FORMAT_HEADER, Repository, Result, read_next_baseline_line,
    render_digest, split_digest_line, strip_line_ending,
};

/// Exact difference count and the lexically first paths for diagnostics.
#[derive(Debug, Default)]
pub struct PathSample {
    /// All paths in this category, including those omitted from the sample.
    pub count: u64,
    /// At most the requested number of paths, in the same order as the
    /// full comparison.
    pub paths: Vec<String>,
}

impl PathSample {
    fn record(&mut self, path: &str, limit: usize) {
        self.count += 1;
        if self.paths.len() == limit && self.paths.last().is_none_or(|last| path >= last.as_str()) {
            return;
        }
        let position = self.paths.partition_point(|prior| prior.as_str() < path);
        if self.paths.len() == limit {
            self.paths.pop();
        }
        self.paths.insert(position, path.to_owned());
    }
}

/// A bounded report of the differences between two canonical digests.
#[derive(Debug, Default)]
pub struct DigestReport {
    /// Paths with different properties.
    pub changed: PathSample,
    /// Paths present only in the baseline.
    pub removed: PathSample,
    /// Paths absent from the baseline.
    pub added: PathSample,
}

impl DigestReport {
    /// Whether the digests agree, even when the requested sample size was zero.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.changed.count == 0 && self.removed.count == 0 && self.added.count == 0
    }
}

// The renderer sorts the original UTF-8 names *before* escaping them.
// Compare components so /a/z precedes /a-b, even though '/' follows '-'.
fn name_bytes(name: &str) -> impl Iterator<Item = u8> + '_ {
    let mut bytes = name.bytes();
    std::iter::from_fn(move || match bytes.next()? {
        b'\\' => Some(match bytes.next()? {
            b'n' => b'\n',
            b't' => b'\t',
            b'r' => b'\r',
            b'u' => {
                // The sole Unicode escape in digest paths is U+001F.
                bytes.nth(3)?;
                0x1f
            }
            other => other,
        }),
        byte => Some(byte),
    })
}

fn section(path: &str) -> Result<u8> {
    match path {
        "#froe-digest" => Ok(0),
        "#excluded" => Ok(1),
        "#excluded-properties" => Ok(2),
        _ if path.starts_with('/') => Ok(3),
        "#super-root" => Ok(4),
        _ if path.starts_with("#checkpoint/") => Ok(5),
        _ => Err(Error::InvalidFormat {
            details: "unrecognized digest path or header".to_owned(),
        }),
    }
}

fn compare_paths(left: &str, right: &str) -> Result<Ordering> {
    if left == right {
        return Ok(Ordering::Equal);
    }
    let order = section(left)?.cmp(&section(right)?);
    if order != Ordering::Equal {
        return Ok(order);
    }
    let mut a = left.split('/');
    let mut b = right.split('/');
    loop {
        match (a.next(), b.next()) {
            (Some(x), Some(y)) if x == y => {}
            (Some(x), Some(y)) => {
                let order = name_bytes(x).cmp(name_bytes(y));
                if order == Ordering::Equal {
                    return Err(Error::InvalidFormat {
                        details: "ambiguous escaped digest path".to_owned(),
                    });
                }
                return Ok(order);
            }
            (None, _) => return Ok(Ordering::Less),
            (_, None) => return Ok(Ordering::Greater),
        }
    }
}

enum Current {
    Start,
    Added,
    EqualPrefix(usize),
    Changed,
}

struct Comparison<B> {
    current: Current,
    baseline: B,
    row: Vec<u8>,
    previous: String,
    report: DigestReport,
    limit: usize,
}

impl<B: BufRead> Comparison<B> {
    fn new(baseline: B, limit: usize) -> Result<Self> {
        let mut comparison = Self {
            current: Current::Start,
            baseline,
            limit,
            row: Vec::new(),
            previous: String::new(),
            report: DigestReport::default(),
        };
        comparison.advance()?;
        if comparison.line() != strip_line_ending(FORMAT_HEADER).as_bytes() {
            return Err(Error::InvalidFormat {
                details: "expected a format 3 baseline. Regenerate it from the original store."
                    .to_owned(),
            });
        }
        Ok(comparison)
    }

    fn line(&self) -> &[u8] {
        match self.row.strip_suffix(b"\n") {
            Some(row) => row.strip_suffix(b"\r").unwrap_or(row),
            None => &self.row,
        }
    }

    fn advance(&mut self) -> Result<()> {
        if let Some(line) = read_next_baseline_line(&mut self.baseline, &mut self.row)? {
            let path = split_digest_line(line).0;
            if !self.previous.is_empty() && compare_paths(&self.previous, path)? != Ordering::Less {
                return Err(Error::InvalidFormat {
                    details: "baseline paths are duplicated or out of canonical order".to_owned(),
                });
            }
            self.previous.clear();
            self.previous.push_str(path);
        }
        Ok(())
    }

    fn position_at(&mut self, path: &str) -> Result<bool> {
        while !self.row.is_empty() {
            match compare_paths(&self.previous, path)? {
                Ordering::Less => {
                    self.report.removed.record(&self.previous, self.limit);
                    self.advance()?;
                }
                Ordering::Equal => return Ok(true),
                Ordering::Greater => break,
            }
        }
        self.report.added.record(path, self.limit);
        Ok(false)
    }

    // The renderer begins a row with its entire escaped path (or a
    // complete header) and terminates it with LF. Compare the intervening
    // fragments in place, retaining only the baseline row.
    fn fragment(&mut self, part: &str) -> Result<()> {
        let text = strip_line_ending(part);
        if matches!(self.current, Current::Start) {
            self.current = if self.position_at(split_digest_line(text).0)? {
                Current::EqualPrefix(0)
            } else {
                Current::Added
            };
        }
        if let Current::EqualPrefix(offset) = self.current {
            self.current = if self.line()[offset..].starts_with(text.as_bytes()) {
                Current::EqualPrefix(offset + text.len())
            } else {
                Current::Changed
            };
        }
        if part.ends_with('\n') {
            if !matches!(self.current, Current::Added) {
                if !matches!(self.current, Current::EqualPrefix(n) if n == self.line().len()) {
                    self.report.changed.record(&self.previous, self.limit);
                }
                self.advance()?;
            }
            self.current = Current::Start;
        }
        Ok(())
    }

    #[cfg(test)]
    fn accept(&mut self, line: &str) -> Result<()> {
        self.fragment(line)?;
        self.fragment("\n")
    }

    fn finish(mut self) -> Result<DigestReport> {
        while !self.row.is_empty() {
            self.report.removed.record(&self.previous, self.limit);
            self.advance()?;
        }
        Ok(self.report)
    }
}

/// Renders exactly as [`super::digest_repository_excluding`] and compares
/// against a format 3 baseline in canonical traversal order. Retains at
/// most `sample_limit` paths per category in addition to the current rows.
/// An incompatible format or unordered baseline fails the comparison.
pub fn compare_repository_digest(
    repository: &Repository,
    excluded_content_prefixes: &[String],
    excluded_property_prefixes: &[String],
    output: &mut (impl Write + ?Sized),
    baseline: impl BufRead,
    sample_limit: usize,
) -> Result<(DigestSummary, DigestReport)> {
    let mut comparison = Comparison::new(baseline, sample_limit)?;
    let summary = render_digest(
        repository,
        excluded_content_prefixes,
        excluded_property_prefixes,
        &mut |line| {
            comparison.fragment(line)?;
            output.write_all(line.as_bytes())?;
            Ok(())
        },
    )?;
    let report = comparison.finish()?;
    output.flush()?;
    Ok((summary, report))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_follows_unescaped_depth_first_order_across_sections() {
        let old = concat!(
            "#froe-digest\t3\r\n#excluded\t/skip\n/\n/a\n/a/x\n/a-b\n/",
            "\\tname\n"
        );
        // A tab sorts ahead of 'a' before escaping. A reordered baseline
        // must not produce invented additions or removals.
        let mut invalid = Comparison::new(old.as_bytes(), 20).unwrap();
        invalid.accept("#froe-digest\t3").unwrap();
        assert!(invalid.finish().is_err());

        let baseline = "#froe-digest\t3\r\n#excluded\t/skip\n/\n/\\tname\n/a\n/a/x\n/a-b\n#super-root\n#checkpoint/b";
        let current = "#froe-digest\t3\n/\n/\\tname\n/a\n/a/y\n/a-b\tx=Long:1\n#super-root\n#checkpoint/a\n#checkpoint/b\n";
        let mut comparison = Comparison::new(baseline.as_bytes(), 20).unwrap();
        for row in current.lines() {
            comparison.accept(row).unwrap();
        }
        let report = comparison.finish().unwrap();
        let expected = super::super::compare_digests(baseline, current);
        assert_eq!(report.changed.paths, expected.changed);
        assert_eq!(report.removed.paths, expected.removed);
        assert_eq!(report.added.paths, expected.added);
    }

    #[test]
    fn a_large_removed_subtree_only_retains_the_sample() {
        use std::fmt::Write as _;
        let mut baseline = FORMAT_HEADER.to_owned();
        for i in 0..10_000 {
            writeln!(baseline, "/item{i:05}\tdata=String:removed").unwrap();
        }
        for limit in [0, 3] {
            let mut comparison = Comparison::new(baseline.as_bytes(), limit).unwrap();
            comparison.accept(strip_line_ending(FORMAT_HEADER)).unwrap();
            let report = comparison.finish().unwrap();
            assert_eq!(report.removed.count, 10_000);
            assert_eq!(report.removed.paths.len(), limit);
            assert!(!report.is_empty());
        }
    }

    #[test]
    fn incompatible_baselines_are_refused() {
        assert!(Comparison::new(&b"/\n#super-root\n"[..], 20).is_err());
        assert!(Comparison::new(&b"#froe-digest\t2\n/\n#super-root\n"[..], 20).is_err());
    }

    #[test]
    fn fragmented_rows_match_only_when_both_end_at_the_same_byte() {
        let baseline = "#froe-digest\t3\n/a\tx=String:one\n/b\tx=String:two\n/c\tx=String:three\n";
        let mut comparison = Comparison::new(baseline.as_bytes(), 10).unwrap();
        comparison.fragment(FORMAT_HEADER).unwrap();
        for (path, value) in [("/a", "one"), ("/b", "tw"), ("/c", "three!"), ("/d", "")] {
            for fragment in [path, "\tx=String:", value, "\n"] {
                comparison.fragment(fragment).unwrap();
            }
        }
        let report = comparison.finish().unwrap();
        assert_eq!(report.changed.paths, ["/b", "/c"]);
        assert_eq!(report.added.paths, ["/d"]);
    }
}
