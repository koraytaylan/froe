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
    let mut count = 0;
    let mut at = 0;
    while at < buffer.len() {
        if at > 0 && buffer[at] == buffer[at - 1] {
            buffer[at] = unit('*');
        } else {
            match unit_char(buffer[at]) {
                'ä' => buffer[at] = unit('a'),
                'ö' => buffer[at] = unit('o'),
                'ü' => buffer[at] = unit('u'),
                'ß' => {
                    buffer[at] = unit('s');
                    buffer.insert(at + 1, unit('s'));
                    count += 1;
                }
                _ => {}
            }
        }
        if at + 1 < buffer.len() {
            count = mask_cluster(buffer, at, count);
        }
        at += 1;
    }
    count
}

/// The cluster masks at one position, one at most.
fn mask_cluster(buffer: &mut Vec<u16>, at: usize, count: usize) -> usize {
    let here = unit_char(buffer[at]);
    let next = unit_char(buffer[at + 1]);
    if at + 2 < buffer.len() && here == 's' && next == 'c' && buffer[at + 2] == unit('h') {
        buffer[at] = unit('$');
        buffer.drain(at + 1..at + 3);
        // `substCount =+ 2`.
        return 2;
    }
    let mask = match (here, next) {
        ('c', 'h') => '§',
        ('e', 'i') => '%',
        ('i', 'e') => '&',
        ('i', 'g') => '#',
        ('s', 't') => '!',
        _ => return count,
    };
    buffer[at] = unit(mask);
    buffer.remove(at + 1);
    count + 1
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
    let mut at = 0;
    while at < buffer.len() {
        let expansion = match unit_char(buffer[at]) {
            '*' => {
                buffer[at] = buffer[at - 1];
                None
            }
            '$' => Some(('s', "ch")),
            '§' => Some(('c', "h")),
            '%' => Some(('e', "i")),
            '&' => Some(('i', "e")),
            '#' => Some(('i', "g")),
            '!' => Some(('s', "t")),
            _ => None,
        };
        if let Some((first, rest)) = expansion {
            buffer[at] = unit(first);
            for (offset, unit) in rest.encode_utf16().enumerate() {
                buffer.insert(at + 1 + offset, unit);
            }
        }
        at += 1;
    }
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
}
