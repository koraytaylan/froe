//! `de/GermanStemmer`: Caumanns' German stemmer, behind `GermanStemFilter`
//! (the SPI name `germanstem`, and `GermanAnalyzer` before `LUCENE_31`).
//!
//! The term is lower-cased (`de_DE`) first, and a term with any non-letter
//! comes back lower-cased but otherwise untouched. Stemming masks letter
//! pairs and clusters with placeholder symbols (`sch` → `$`, `ch` → `§`,
//! `ei` → `%`, `ie` → `&`, `ig` → `#`, `st` → `!`, a doubled letter's
//! second half → `*`), strips suffixes while the word stays long enough —
//! "long enough" counting the substitutions made — and unmasks again.
//! Java's `substCount =+ 2` (an assignment of two, not an increment) is
//! kept.

use super::buffer::{unit, unit_char};
use super::jdk_text::{is_letter, lower_case_with_locale};

/// `GermanStemmer.stem`.
pub(super) fn stem(term: &[u16]) -> Vec<u16> {
    let term = lower_case_with_locale(term);
    if !term.iter().all(|&unit| is_letter(unit)) {
        return term;
    }
    let mut buffer = term;
    let substitutions = substitute(&mut buffer);
    strip(&mut buffer, substitutions);
    optimize(&mut buffer, substitutions);
    resubstitute(&mut buffer);
    remove_particle_denotion(&mut buffer);
    buffer
}

fn ends_with(buffer: &[u16], suffix: &str) -> bool {
    let suffix: Vec<u16> = suffix.encode_utf16().collect();
    buffer.ends_with(&suffix)
}

fn last_is(buffer: &[u16], character: char) -> bool {
    buffer.last() == Some(&unit(character))
}

/// Masks pairs and clusters; answers how many substitutions it counted.
fn substitute(buffer: &mut Vec<u16>) -> usize {
    let mut out = Vec::with_capacity(buffer.len());
    let mut count = 0;
    let mut read = 0;
    while read < buffer.len() {
        let mut current = buffer[read];
        if out.last() == Some(&current) {
            current = unit('*');
        } else {
            match unit_char(current) {
                'ä' => current = unit('a'),
                'ö' => current = unit('o'),
                'ü' => current = unit('u'),
                'ß' => {
                    out.push(unit('s'));
                    out.push(unit('*'));
                    count += 1;
                    read += 1;
                    continue;
                }
                _ => {}
            }
        }
        let (masked, step, new_count) = mask_cluster(current, &buffer[read + 1..], count);
        out.push(masked);
        count = new_count;
        read += step;
    }
    *buffer = out;
    count
}

/// The cluster masks at one position, one at most: returns the output unit,
/// how many input units were consumed, and the updated substitution count.
fn mask_cluster(here_unit: u16, rest: &[u16], count: usize) -> (u16, usize, usize) {
    if rest.is_empty() {
        return (here_unit, 1, count);
    }
    let here = unit_char(here_unit);
    let next = unit_char(rest[0]);
    if rest.len() >= 2 && here == 's' && next == 'c' && rest[1] == unit('h') {
        // `substCount =+ 2`.
        return (unit('$'), 3, 2);
    }
    let mask = match (here, next) {
        ('c', 'h') => '§',
        ('e', 'i') => '%',
        ('i', 'e') => '&',
        ('i', 'g') => '#',
        ('s', 't') => '!',
        _ => return (here_unit, 1, count),
    };
    (unit(mask), 2, count + 1)
}

/// Removes suffixes while the word, counted with its substitutions, is
/// long enough.
fn strip(buffer: &mut Vec<u16>, substitutions: usize) {
    while buffer.len() > 3 {
        let counted = buffer.len() + substitutions;
        if (counted > 5 && ends_with(buffer, "nd"))
            || (counted > 4 && (ends_with(buffer, "em") || ends_with(buffer, "er")))
        {
            buffer.truncate(buffer.len() - 2);
        } else if ['e', 's', 'n', 't']
            .iter()
            .any(|&last| last_is(buffer, last))
        {
            buffer.pop();
        } else {
            break;
        }
    }
}

/// Female plurals (`-erin*`) and irregular plurals (`-z` → `-x`).
fn optimize(buffer: &mut Vec<u16>, substitutions: usize) {
    if buffer.len() > 5 && ends_with(buffer, "erin*") {
        buffer.pop();
        strip(buffer, substitutions);
    }
    if last_is(buffer, 'z') {
        let last = buffer.len() - 1;
        buffer[last] = unit('x');
    }
}

/// Undoes the masks.
fn resubstitute(buffer: &mut Vec<u16>) {
    let mut out = Vec::with_capacity(buffer.len());
    for &current in buffer.iter() {
        match unit_char(current) {
            '*' => {
                if let Some(&prev) = out.last() {
                    out.push(prev);
                }
            }
            '$' => out.extend_from_slice(&[unit('s'), unit('c'), unit('h')]),
            '§' => out.extend_from_slice(&[unit('c'), unit('h')]),
            '%' => out.extend_from_slice(&[unit('e'), unit('i')]),
            '&' => out.extend_from_slice(&[unit('i'), unit('e')]),
            '#' => out.extend_from_slice(&[unit('i'), unit('g')]),
            '!' => out.extend_from_slice(&[unit('s'), unit('t')]),
            _ => out.push(current),
        }
    }
    *buffer = out;
}

/// `ge-` … `ge-` particles: the first `gege` loses its first `ge`.
fn remove_particle_denotion(buffer: &mut Vec<u16>) {
    if buffer.len() > 4 {
        let gege: Vec<u16> = "gege".encode_utf16().collect();
        if let Some(at) = buffer.windows(4).position(|window| window == gege) {
            buffer.drain(at..at + 2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::stem;

    fn stemmed(word: &str) -> String {
        String::from_utf16_lossy(&stem(&word.encode_utf16().collect::<Vec<_>>()))
    }

    #[test]
    fn stems_lucene_examples() {
        assert_eq!(stemmed("Häuser"), "hau");
        assert_eq!(stemmed("Matrizen"), "matrix");
    }

    #[test]
    fn non_letters_are_only_lower_cased() {
        assert_eq!(stemmed("Häuser1"), "häuser1");
    }

    #[test]
    fn stems_100k_char_tokens_in_linear_time() {
        assert_eq!(stemmed(&"ß".repeat(100_000)), "ss".repeat(100_000));
        assert_eq!(stemmed(&"sch".repeat(50_000)), "sch".repeat(50_000));
    }
}
