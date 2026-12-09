//! `bg/BulgarianStemmer`: Nakov's light stemmer — the definite article,
//! then the plural, then a final vowel, then two rewrites.

use super::buffer::{ends_with, unit};

/// `BulgarianStemmer.stem`.
pub(super) fn stem(s: &mut [u16], len: usize) -> usize {
    if len < 4 {
        return len;
    }
    if len > 5 && ends_with(s, len, "ища") {
        return len - 3;
    }
    let mut len = remove_article(s, len);
    len = remove_plural(s, len);
    if len > 3 {
        if ends_with(s, len, "я") {
            len -= 1;
        }
        if ends_with(s, len, "а") || ends_with(s, len, "о") || ends_with(s, len, "е") {
            len -= 1;
        }
    }
    // The paper's `ен` → `н` rule, applied once.
    if len > 4 && ends_with(s, len, "ен") {
        s[len - 2] = unit('н');
        len -= 1;
    }
    if len > 5 && s[len - 2] == unit('ъ') {
        s[len - 2] = s[len - 1];
        len -= 1;
    }
    len
}

fn remove_article(s: &[u16], len: usize) -> usize {
    if len > 6 && ends_with(s, len, "ият") {
        return len - 3;
    }
    if len > 5
        && ["ът", "то", "те", "та", "ия"]
            .iter()
            .any(|suffix| ends_with(s, len, suffix))
    {
        return len - 2;
    }
    if len > 4 && ends_with(s, len, "ят") {
        return len - 2;
    }
    len
}

fn remove_plural(s: &mut [u16], len: usize) -> usize {
    if len > 6 {
        if ends_with(s, len, "овци") || ends_with(s, len, "ове") {
            return len - 3;
        }
        if ends_with(s, len, "еве") {
            s[len - 3] = unit('й');
            return len - 2;
        }
    }
    if len > 5 {
        if ends_with(s, len, "ища") {
            return len - 3;
        }
        if ends_with(s, len, "та") {
            return len - 2;
        }
        if ends_with(s, len, "ци") {
            s[len - 2] = unit('к');
            return len - 1;
        }
        if ends_with(s, len, "зи") {
            s[len - 2] = unit('г');
            return len - 1;
        }
        if s[len - 3] == unit('е') && s[len - 1] == unit('и') {
            s[len - 3] = unit('я');
            return len - 1;
        }
    }
    if len > 4 {
        if ends_with(s, len, "си") {
            s[len - 2] = unit('х');
            return len - 1;
        }
        if ends_with(s, len, "и") {
            return len - 1;
        }
    }
    len
}
