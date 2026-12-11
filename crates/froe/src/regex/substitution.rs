//! Replacement strings: `$n`, `${name}` and `\` escapes, read left to
//! right in UTF-16 units (spec §10.3).
//!
//! Written clean-room; no JDK or prior-port source consulted.

use super::engine::Span;
use super::syntax::Program;
use super::{JavaException, RegexError};

const BACKSLASH: u16 = b'\\' as u16;
const DOLLAR: u16 = b'$' as u16;
const OPEN_BRACE: u16 = b'{' as u16;
const CLOSE_BRACE: u16 = b'}' as u16;

fn illegal(message: impl Into<String>) -> RegexError {
    RegexError::Exception(JavaException::illegal_argument(message))
}

fn digit_of(unit: u16) -> Option<usize> {
    (u16::from(b'0')..=u16::from(b'9'))
        .contains(&unit)
        .then(|| usize::from(unit - u16::from(b'0')))
}

/// `replacement` with every reference replaced by the current match's
/// text, or the exception Java throws reading it.
pub(super) fn expand(
    replacement: &[u16],
    program: &Program,
    groups: &[Span],
    text: &[u16],
) -> Result<Vec<u16>, RegexError> {
    let mut expanded = Vec::with_capacity(replacement.len());
    let mut at = 0;
    while at < replacement.len() {
        let unit = replacement[at];
        at += 1;
        match unit {
            BACKSLASH => {
                let Some(&escaped) = replacement.get(at) else {
                    return Err(illegal("character to be escaped is missing"));
                };
                expanded.push(escaped);
                at += 1;
            }
            DOLLAR => {
                let group = reference(replacement, &mut at, program)?;
                if let Some((start, end)) = groups.get(group).copied().flatten() {
                    expanded.extend_from_slice(&text[start..end]);
                }
            }
            _ => expanded.push(unit),
        }
    }
    Ok(expanded)
}

/// The group a `$` reference names, the cursor after it.
fn reference(replacement: &[u16], at: &mut usize, program: &Program) -> Result<usize, RegexError> {
    let Some(&first) = replacement.get(*at) else {
        return Err(illegal("Illegal group reference: group index is missing"));
    };
    if first == OPEN_BRACE {
        *at += 1;
        return named_reference(replacement, at, program);
    }
    let Some(mut group) = digit_of(first) else {
        return Err(illegal("Illegal group reference"));
    };
    *at += 1;
    while let Some(digit) = replacement.get(*at).copied().and_then(digit_of) {
        let longer = group * 10 + digit;
        if longer > program.group_count {
            break;
        }
        group = longer;
        *at += 1;
    }
    if group > program.group_count {
        return Err(RegexError::Exception(JavaException::index_out_of_bounds(
            format!("No group {group}"),
        )));
    }
    Ok(group)
}

/// `${name}` after the `{`.
fn named_reference(
    replacement: &[u16],
    at: &mut usize,
    program: &Program,
) -> Result<usize, RegexError> {
    let start = *at;
    while replacement
        .get(*at)
        .is_some_and(|&unit| unit < 0x80 && (unit as u8).is_ascii_alphanumeric())
    {
        *at += 1;
    }
    let name: String = replacement[start..*at]
        .iter()
        .map(|&unit| char::from(unit as u8))
        .collect();
    if name.is_empty() {
        return Err(illegal("named capturing group has 0 length name"));
    }
    if replacement.get(*at) != Some(&CLOSE_BRACE) {
        return Err(illegal("named capturing group is missing trailing '}'"));
    }
    *at += 1;
    if name.as_bytes()[0].is_ascii_digit() {
        return Err(illegal(format!(
            "capturing group name {{{name}}} starts with digit character"
        )));
    }
    program
        .group_named(&name)
        .ok_or_else(|| illegal(format!("No group with name {{{name}}}")))
}
