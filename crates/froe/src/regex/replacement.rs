//! The replacement string of `Matcher.appendReplacement` and the methods
//! built on it — `docs/analysis/java-regex.md` §12.4.
//!
//! The replacement is read one UTF-16 unit at a time: `\` takes the next
//! unit literally, `$n` and `${name}` insert a group's capture (nothing
//! when the group captured nothing), anything else is copied.

use super::java_matcher::Matcher;
use super::{MatcherException, RegexError};

const BACKSLASH: u16 = b'\\' as u16;
const DOLLAR: u16 = b'$' as u16;
const OPEN_BRACE: u16 = b'{' as u16;
const CLOSE_BRACE: u16 = b'}' as u16;

fn digit(unit: u16) -> Option<usize> {
    unit.checked_sub(u16::from(b'0'))
        .filter(|&value| value <= 9)
        .map(usize::from)
}

fn is_name_unit(unit: u16) -> bool {
    u8::try_from(unit).is_ok_and(|byte| byte.is_ascii_alphanumeric())
}

/// The replacement with every escape and group reference resolved
/// against the matcher's current match.
pub(super) fn expand(matcher: &Matcher, replacement: &[u16]) -> Result<Vec<u16>, RegexError> {
    let mut output = Vec::with_capacity(replacement.len());
    let mut cursor = 0;
    while let Some(&unit) = replacement.get(cursor) {
        match unit {
            BACKSLASH => {
                cursor += 1;
                let Some(&escaped) = replacement.get(cursor) else {
                    return Err(MatcherException::illegal_argument(
                        "character to be escaped is missing",
                    ));
                };
                output.push(escaped);
                cursor += 1;
            }
            DOLLAR => {
                cursor += 1;
                let (group, after) = reference(matcher, replacement, cursor)?;
                cursor = after;
                let start = matcher.start(group)?;
                let end = matcher.end(group)?;
                if start != -1 && end != -1 {
                    output.extend_from_slice(matcher.group(group)?.unwrap_or(&[]));
                }
            }
            _ => {
                output.push(unit);
                cursor += 1;
            }
        }
    }
    Ok(output)
}

/// The group a `$` reference names, and the cursor after it; `cursor` is
/// just past the `$`.
fn reference(
    matcher: &Matcher,
    replacement: &[u16],
    cursor: usize,
) -> Result<(i64, usize), RegexError> {
    let Some(&first) = replacement.get(cursor) else {
        return Err(MatcherException::illegal_argument(
            "Illegal group reference: group index is missing",
        ));
    };
    if first == OPEN_BRACE {
        return named_reference(matcher, replacement, cursor + 1);
    }
    let Some(mut group) = digit(first) else {
        return Err(MatcherException::illegal_argument(
            "Illegal group reference",
        ));
    };
    let mut cursor = cursor + 1;
    while let Some(next) = replacement.get(cursor).copied().and_then(digit) {
        let longer = group * 10 + next;
        if longer > matcher.group_count() {
            break;
        }
        group = longer;
        cursor += 1;
    }
    Ok((i64::try_from(group).unwrap_or(i64::MAX), cursor))
}

/// `${name}`; `cursor` is just past the `{`.
fn named_reference(
    matcher: &Matcher,
    replacement: &[u16],
    cursor: usize,
) -> Result<(i64, usize), RegexError> {
    let mut end = cursor;
    while replacement.get(end).copied().is_some_and(is_name_unit) {
        end += 1;
    }
    let name: String = replacement[cursor..end]
        .iter()
        .map(|&unit| char::from(u8::try_from(unit).unwrap_or(b'?')))
        .collect();
    if name.is_empty() {
        return Err(MatcherException::illegal_argument(
            "named capturing group has 0 length name",
        ));
    }
    if replacement.get(end) != Some(&CLOSE_BRACE) {
        return Err(MatcherException::illegal_argument(
            "named capturing group is missing trailing '}'",
        ));
    }
    if name.as_bytes()[0].is_ascii_digit() {
        return Err(MatcherException::illegal_argument(format!(
            "capturing group name {{{name}}} starts with digit character"
        )));
    }
    let Some(group) = matcher.pattern().group_index(&name) else {
        return Err(MatcherException::illegal_argument(format!(
            "No group with name {{{name}}}"
        )));
    };
    Ok((i64::try_from(group).unwrap_or(i64::MAX), end + 1))
}
