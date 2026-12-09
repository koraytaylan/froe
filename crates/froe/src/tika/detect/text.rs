//! `TextDetector` and `TextStatistics` (tika-core 1.28.5,
//! `org.apache.tika.detect`), as `MimeTypes.getMimeType` runs them when no
//! magic matches: `new TextDetector(getMinLength())` tests up to 64 KiB,
//! so the whole prefix.

/// `TextStatistics`: a histogram of byte values.
struct Statistics {
    /// `counts`: how often each byte value occurs.
    counts: [usize; 256],
    /// `total`: the bytes counted.
    total: usize,
}

impl Statistics {
    /// `addData` over `data`.
    fn of(data: &[u8]) -> Self {
        let mut counts = [0; 256];
        for byte in data {
            counts[usize::from(*byte)] += 1;
        }
        Self {
            counts,
            total: data.len(),
        }
    }

    /// `count(from, to)`: an empty range (`from >= to`) counts nothing.
    fn count(&self, from: usize, to: usize) -> usize {
        self.counts
            .get(from..to)
            .map_or(0, |range| range.iter().sum())
    }

    /// `countSafeControl`: tab, line feed, carriage return, form feed and
    /// escape.
    fn safe_control(&self) -> usize {
        [0x09, 0x0A, 0x0D, 0x0C, 0x1B]
            .iter()
            .map(|byte| self.counts[*byte])
            .sum()
    }

    /// `isMostlyAscii`.
    fn is_mostly_ascii(&self) -> bool {
        let control = self.count(0, 0x20);
        let ascii = self.count(0x20, 128);
        let safe = self.safe_control();
        self.total > 0
            && (control - safe) * 100 < self.total * 2
            && (ascii + safe) * 100 > self.total * 90
    }

    /// `looksLikeUTF8`. Its test `count(0xf80, 0x100) == 0` counts an
    /// empty range, so it always holds.
    fn looks_like_utf8(&self) -> bool {
        let control = self.count(0, 0x20);
        let mut utf8 = self.count(0x20, 0x80);
        let safe = self.safe_control();
        let mut expected_continuation = 0;
        let leading = [
            self.count(0xC0, 0xE0),
            self.count(0xE0, 0xF0),
            self.count(0xF0, 0xF8),
        ];
        for (index, count) in leading.iter().enumerate() {
            utf8 += count;
            expected_continuation += (index + 1) * count;
        }
        let continuation = self.count(0x80, 0xC0);
        utf8 > 0
            && continuation <= expected_continuation
            && continuation + 3 >= expected_continuation
            && self.count(0xF80, 0x100) == 0
            && (control - safe) * 100 < utf8 * 2
    }
}

/// `TextDetector.detect`: whether `data` reads as plain text.
pub(super) fn is_text(data: &[u8]) -> bool {
    let statistics = Statistics::of(data);
    statistics.is_mostly_ascii() || statistics.looks_like_utf8()
}

#[cfg(test)]
mod tests {
    use super::is_text;

    /// ASCII and UTF-8 read as text; control bytes and nothing do not.
    #[test]
    fn text_and_binary() {
        assert!(is_text(b"plain words\r\n"));
        assert!(is_text("çok güzel".as_bytes()));
        assert!(!is_text(b"\x00\x01\x02\x03"));
        assert!(!is_text(b""));
    }
}
