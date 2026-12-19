//! Merge canonical digest streams in traversal order. Retain only the
//! baseline path and compare property bytes through a bounded buffer.

use std::cmp::Ordering;
use std::io::{BufRead, Write};

use super::{
    DigestSummary, Error, FORMAT_HEADER, Repository, Result, render_digest, split_digest_line,
    strip_line_ending,
};

mod baseline;
use baseline::Baseline;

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
    FormatHeader,
    Start,
    Added,
    Matching,
    Changed,
}

struct Comparison<B> {
    current: Current,
    baseline: Baseline<B>,
    path: Option<String>,
    report: DigestReport,
    limit: usize,
}

impl<B: BufRead> Comparison<B> {
    fn new(baseline: B, limit: usize) -> Result<Self> {
        let mut comparison = Self {
            current: Current::FormatHeader,
            baseline: Baseline::new(baseline),
            limit,
            path: None,
            report: DigestReport::default(),
        };
        comparison.advance()?;
        let header = strip_line_ending(FORMAT_HEADER);
        let (path, _) = split_digest_line(header);
        let matches = comparison.path.as_deref() == Some(path)
            && comparison
                .baseline
                .match_prefix(&header.as_bytes()[path.len()..])?;
        let exhausted = comparison.baseline.finish_row()?;
        if !matches || !exhausted {
            return Err(Error::InvalidFormat {
                details: "expected a format 3 baseline. Regenerate it from the original store."
                    .to_owned(),
            });
        }
        Ok(comparison)
    }

    fn advance(&mut self) -> Result<()> {
        self.baseline.finish_row()?;
        let path = self.baseline.next_path()?;
        if let (Some(previous), Some(path)) = (&self.path, &path) {
            let ordering = compare_paths(previous, path).and_then(|order| {
                if order == Ordering::Less {
                    Ok(())
                } else {
                    Err(Error::InvalidFormat {
                        details: "baseline paths are duplicated or out of canonical order"
                            .to_owned(),
                    })
                }
            });
            if let Err(error) = ordering {
                self.baseline.finish_row()?;
                return Err(error);
            }
        }
        self.path = path;
        Ok(())
    }

    fn position_at(&mut self, path: &str) -> Result<bool> {
        while let Some(baseline_path) = &self.path {
            match compare_paths(baseline_path, path)? {
                Ordering::Less => {
                    self.report.removed.record(baseline_path, self.limit);
                    self.advance()?;
                }
                Ordering::Equal => return Ok(true),
                Ordering::Greater => break,
            }
        }
        self.report.added.record(path, self.limit);
        Ok(false)
    }

    // The first fragment contains the entire escaped path (or header).
    // Once aligned, compare just its suffix and subsequent property
    // fragments without materializing the serialized node.
    fn fragment(&mut self, part: &str) -> Result<()> {
        if matches!(self.current, Current::FormatHeader) {
            // The baseline header was already checked before rendering.
            if part.ends_with('\n') {
                self.advance()?;
                self.current = Current::Start;
            }
            return Ok(());
        }
        let mut text = strip_line_ending(part);
        if matches!(self.current, Current::Start) {
            let path = split_digest_line(text).0;
            self.current = if self.position_at(path)? {
                Current::Matching
            } else {
                Current::Added
            };
            text = &text[path.len()..];
        }
        if matches!(self.current, Current::Matching)
            && !self.baseline.match_prefix(text.as_bytes())?
        {
            self.current = Current::Changed;
        }
        if part.ends_with('\n') {
            if !matches!(self.current, Current::Added) {
                let exhausted = self.baseline.finish_row()?;
                if (!matches!(self.current, Current::Matching) || !exhausted)
                    && let Some(path) = &self.path
                {
                    self.report.changed.record(path, self.limit);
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
        while let Some(path) = &self.path {
            self.report.removed.record(path, self.limit);
            self.advance()?;
        }
        Ok(self.report)
    }
}

/// Renders exactly as [`super::digest_repository_excluding`] and compares
/// against a format 3 baseline in canonical traversal order. Retains at
/// most `sample_limit` paths per category in addition to the baseline path
/// and a fixed-size property comparison buffer.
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
    use std::io::{BufReader, Read};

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

    #[test]
    fn baseline_paths_and_values_cross_buffer_boundaries() {
        let baseline = concat!(
            "\r\n#froe-digest\t3\r\n\n",
            "#excluded\t/skip\\tname\r\n",
            "/\r\n",
            "/\\tname\tmessage=String:çağrı 😀\\n\\r\\t\\\\\r\n",
            "/a\r\n",
            "/é/漢字\tvalue=String:äé😀"
        );
        let current = concat!(
            "#froe-digest\t3\n",
            "#excluded\t/skip\\tname\n",
            "/\n",
            "/\\tname\tmessage=String:çağrı 😀\\n\\r\\t\\\\\n",
            "/a\n",
            "/é/漢字\tvalue=String:äé😀\n"
        );
        for capacity in [1, 2, 3, 5, 7, 8192] {
            let reader = BufReader::with_capacity(capacity, baseline.as_bytes());
            let mut comparison = Comparison::new(reader, 10).unwrap();
            for row in current.lines() {
                comparison.accept(row).unwrap();
            }
            assert!(
                comparison.finish().unwrap().is_empty(),
                "capacity {capacity}"
            );
        }
    }

    #[test]
    fn bare_cr_at_eof_is_compared_as_a_property_byte() {
        let baseline = b"#froe-digest\t3\n/a\tx=String:one\r";
        for capacity in [1, 2, 8192] {
            let reader = BufReader::with_capacity(capacity, &baseline[..]);
            let mut comparison = Comparison::new(reader, 10).unwrap();
            comparison.fragment(FORMAT_HEADER).unwrap();
            comparison.accept("/a\tx=String:one").unwrap();
            assert_eq!(comparison.finish().unwrap().changed.paths, ["/a"]);
        }
    }

    #[test]
    fn invalid_utf8_is_refused_in_matching_and_unmatched_rows() {
        for invalid_bytes in [&b"\xff"[..], &b"\xf0\x9f\x98"[..], &b"\xe2x"[..]] {
            for current_path in ["/a", "/b", "/0"] {
                let mut baseline = b"#froe-digest\t3\n/a\tx=String:prefix".to_vec();
                baseline.extend_from_slice(invalid_bytes);
                let reader = BufReader::with_capacity(1, baseline.as_slice());
                let outcome = (|| -> Result<DigestReport> {
                    let mut comparison = Comparison::new(reader, 10)?;
                    comparison.fragment(FORMAT_HEADER)?;
                    comparison.accept(current_path)?;
                    comparison.finish()
                })();
                assert!(matches!(
                    outcome,
                    Err(Error::InvalidFormat { details }) if details.contains("not valid UTF-8")
                ));
            }
        }
    }

    #[test]
    fn a_wide_row_is_compared_in_fragments() {
        let prefix = b"#froe-digest\t3\n/a\tx=String:";
        let fragment = "x".repeat(120_000);
        let reader = prefix
            .as_slice()
            .chain(std::io::repeat(b'x').take(9_600_000));
        let reader = BufReader::with_capacity(4096, reader);
        let mut comparison = Comparison::new(reader, 10).unwrap();
        comparison.fragment(FORMAT_HEADER).unwrap();
        comparison.fragment("/a").unwrap();
        comparison.fragment("\tx=String:").unwrap();
        for _ in 0..80 {
            comparison.fragment(&fragment).unwrap();
        }
        comparison.fragment("\n").unwrap();
        assert!(comparison.finish().unwrap().is_empty());
    }
}
