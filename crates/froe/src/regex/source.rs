//! The text the parser sees: the pattern's code points with `\Q…\E`
//! rewritten away — `docs/analysis/java-regex.md` §2.
//!
//! Java removes quoting lexically, before parsing and including inside
//! character classes, by escaping every quoted metacharacter. That is why
//! `[\Q]\E]` is `[\]]` and why a quoted `a-c` inside a class is three
//! literals rather than a range.

/// The pattern's code points after `\Q…\E` removal.
pub(super) fn remove_quoting(points: Vec<u32>) -> Vec<u32> {
    let Some(open) = first_quote(&points) else {
        return points;
    };
    let mut rewritten = points[..open].to_vec();
    let mut position = open + 2;
    let mut in_quote = true;
    let mut begin_quote = true;
    while let Some(&point) = points.get(position) {
        position += 1;
        let following = points.get(position).copied();
        if point >= 0x80 || u8::try_from(point).is_ok_and(|byte| byte.is_ascii_alphabetic()) {
            rewritten.push(point);
        } else if u8::try_from(point).is_ok_and(|byte| byte.is_ascii_digit()) {
            if begin_quote {
                // `\x3` before the digit makes it `\x3N`, so an escape just
                // before the quote (`\0\Q1`) cannot swallow it.
                rewritten.extend([u32::from(b'\\'), u32::from(b'x'), u32::from(b'3')]);
            }
            rewritten.push(point);
        } else if point != u32::from(b'\\') {
            if in_quote {
                rewritten.push(u32::from(b'\\'));
            }
            rewritten.push(point);
        } else if in_quote {
            if following == Some(u32::from(b'E')) {
                position += 1;
                in_quote = false;
            } else {
                rewritten.extend([u32::from(b'\\'), u32::from(b'\\')]);
            }
        } else if following == Some(u32::from(b'Q')) {
            position += 1;
            in_quote = true;
            begin_quote = true;
            continue;
        } else {
            rewritten.push(point);
            if let Some(escaped) = following {
                rewritten.push(escaped);
                position += 1;
            }
        }
        begin_quote = false;
    }
    rewritten
}

/// The index of the first `\Q`, stepping over every other `\x` pair.
fn first_quote(points: &[u32]) -> Option<usize> {
    let mut position = 0;
    while position + 1 < points.len() {
        if points[position] != u32::from(b'\\') {
            position += 1;
        } else if points[position + 1] != u32::from(b'Q') {
            position += 2;
        } else {
            return Some(position);
        }
    }
    None
}
