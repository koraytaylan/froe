//! The tokens of a generated Snowball stemmer's Java source.
//!
//! Java translates `\uXXXX` escapes before it lexes anything (JLS §3.3),
//! so this does too, over UTF-16 units; a string literal may then hold
//! any unit. Comments are dropped. Only the lexical forms the Snowball
//! compiler emits are known: anything else is refused.

/// One token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Token {
    /// An identifier or keyword.
    Word(String),
    /// A decimal integer literal, its `L` suffix dropped.
    Number(i64),
    /// A string literal, as UTF-16 units.
    Text(Vec<u16>),
    /// An operator or separator.
    Punct(&'static str),
}

/// The operators and separators, longest first so `<=` wins over `<`.
const PUNCTUATION: [&str; 25] = [
    "++", "--", "==", "!=", "<=", ">=", "||", "&&", "{", "}", "(", ")", "[", "]", ";", ",", ":",
    "=", "<", ">", "+", "-", "!", "@", ".",
];

/// Lexes a whole source file.
pub(super) fn tokenize(source: &str) -> Result<Vec<Token>, String> {
    let units = translate_unicode_escapes(source)?;
    let mut tokens = Vec::new();
    let mut at = 0;
    while at < units.len() {
        let unit = units[at];
        if is_space(unit) {
            at += 1;
        } else if starts_with(&units, at, "//") {
            at = skip_line(&units, at);
        } else if starts_with(&units, at, "/*") {
            at = skip_block_comment(&units, at)?;
        } else if unit == u16::from(b'"') {
            let (text, next) = string_literal(&units, at)?;
            tokens.push(Token::Text(text));
            at = next;
        } else if is_word_start(unit) {
            let next = scan(&units, at, is_word_part);
            tokens.push(Token::Word(String::from_utf16_lossy(&units[at..next])));
            at = next;
        } else if is_digit(unit) {
            let (number, next) = number_literal(&units, at)?;
            tokens.push(Token::Number(number));
            at = next;
        } else {
            let punct = PUNCTUATION
                .iter()
                .find(|punct| starts_with(&units, at, punct))
                .ok_or_else(|| format!("unexpected character U+{unit:04X} at unit {at}"))?;
            tokens.push(Token::Punct(punct));
            at += punct.len();
        }
    }
    Ok(tokens)
}

/// JLS §3.3: a backslash preceded by an even number of backslashes,
/// followed by one or more `u` and four hex digits, is one UTF-16 unit.
fn translate_unicode_escapes(source: &str) -> Result<Vec<u16>, String> {
    let raw: Vec<u16> = source.encode_utf16().collect();
    let mut translated = Vec::with_capacity(raw.len());
    let mut at = 0;
    let mut backslashes = 0usize;
    while at < raw.len() {
        let unit = raw[at];
        if unit == u16::from(b'\\')
            && backslashes.is_multiple_of(2)
            && raw.get(at + 1) == Some(&u16::from(b'u'))
        {
            let mut digits_at = at + 1;
            while raw.get(digits_at) == Some(&u16::from(b'u')) {
                digits_at += 1;
            }
            let digits = raw
                .get(digits_at..digits_at + 4)
                .map(String::from_utf16_lossy)
                .ok_or("a truncated unicode escape")?;
            let value =
                u16::from_str_radix(&digits, 16).map_err(|_| format!("bad escape \\u{digits}"))?;
            translated.push(value);
            at = digits_at + 4;
            backslashes = 0;
            continue;
        }
        backslashes = if unit == u16::from(b'\\') {
            backslashes + 1
        } else {
            0
        };
        translated.push(unit);
        at += 1;
    }
    Ok(translated)
}

/// A string literal from its opening quote; the generator emits no escape
/// but the unicode ones, already translated, so any other is refused.
fn string_literal(units: &[u16], open: usize) -> Result<(Vec<u16>, usize), String> {
    let mut at = open + 1;
    let mut text = Vec::new();
    loop {
        match units.get(at).copied() {
            None => return Err("an unterminated string literal".into()),
            Some(unit) if unit == u16::from(b'"') => return Ok((text, at + 1)),
            Some(unit) if unit == u16::from(b'\\') || unit == u16::from(b'\n') => {
                return Err(format!("an unsupported string escape at unit {at}"));
            }
            Some(unit) => text.push(unit),
        }
        at += 1;
    }
}

fn number_literal(units: &[u16], start: usize) -> Result<(i64, usize), String> {
    let end = scan(units, start, is_digit);
    let digits = String::from_utf16_lossy(&units[start..end]);
    let number = digits
        .parse::<i64>()
        .map_err(|_| format!("bad number {digits}"))?;
    let next = if units.get(end) == Some(&u16::from(b'L')) {
        end + 1
    } else {
        end
    };
    Ok((number, next))
}

fn skip_line(units: &[u16], at: usize) -> usize {
    scan(units, at, |unit| unit != u16::from(b'\n'))
}

fn skip_block_comment(units: &[u16], at: usize) -> Result<usize, String> {
    let mut next = at + 2;
    while next + 1 < units.len() {
        if starts_with(units, next, "*/") {
            return Ok(next + 2);
        }
        next += 1;
    }
    Err("an unterminated comment".into())
}

fn scan(units: &[u16], from: usize, keep: impl Fn(u16) -> bool) -> usize {
    units[from..]
        .iter()
        .position(|&unit| !keep(unit))
        .map_or(units.len(), |offset| from + offset)
}

fn starts_with(units: &[u16], at: usize, prefix: &str) -> bool {
    prefix
        .bytes()
        .enumerate()
        .all(|(offset, byte)| units.get(at + offset) == Some(&u16::from(byte)))
}

fn is_space(unit: u16) -> bool {
    matches!(unit, 0x20 | 0x09 | 0x0a | 0x0c | 0x0d)
}

fn is_digit(unit: u16) -> bool {
    (u16::from(b'0')..=u16::from(b'9')).contains(&unit)
}

fn is_word_start(unit: u16) -> bool {
    unit == u16::from(b'_')
        || (u16::from(b'a')..=u16::from(b'z')).contains(&unit)
        || (u16::from(b'A')..=u16::from(b'Z')).contains(&unit)
}

fn is_word_part(unit: u16) -> bool {
    is_word_start(unit) || is_digit(unit)
}

#[cfg(test)]
mod tests {
    use super::{Token, tokenize};

    #[test]
    fn translates_escapes_and_drops_comments() {
        let tokens = tokenize("x = \"l\\u00F8s\"; // c\n/* d */ 1L").expect("lexed");
        assert_eq!(
            tokens,
            [
                Token::Word("x".into()),
                Token::Punct("="),
                Token::Text(vec![0x6c, 0xf8, 0x73]),
                Token::Punct(";"),
                Token::Number(1),
            ]
        );
    }

    #[test]
    fn refuses_unknown_characters() {
        assert!(tokenize("a # b").is_err());
    }
}
