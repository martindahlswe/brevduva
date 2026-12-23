//! Names, addresses, file names and subjects as they may be shown. Unicode has invisible characters that turn the
//! direction of the text after them, for mixing scripts; in a name someone else chose they can make the end of it look
//! like its middle ("invoice", then "exe.pdf" for a file that ends in .exe). The letters themselves decide the direction
//! of names in Hebrew or Arabic, so those read the same without them.

use std::borrow::Cow;

/// Starts or ends a stretch of text with a direction of its own (embeddings, overrides, isolates).
fn turns_direction(c: char) -> bool {
    matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// A single invisible mark that only nudges the text next to it (LRM, RLM, ALM).
fn direction_mark(c: char) -> bool {
    matches!(c, '\u{200e}' | '\u{200f}' | '\u{61c}')
}

/// `s` without the characters `gone`, and without control characters: a line break or a tab becomes a space.
fn without(s: &str, gone: fn(char) -> bool) -> Cow<'_, str> {
    if !s.chars().any(|c| c.is_control() || gone(c)) {
        return Cow::Borrowed(s);
    }
    let shown = |c: char| match c {
        '\t' | '\n' | '\r' => Some(' '),
        c if c.is_control() || gone(c) => None,
        c => Some(c),
    };
    Cow::Owned(s.chars().filter_map(shown).collect())
}

/// A person's name, an address or a file name. Joiners stay (Persian and Indic names and some emoji need them).
pub fn name(s: &str) -> Cow<'_, str> {
    without(s, |c| turns_direction(c) || direction_mark(c))
}

/// A subject: a sentence rather than a name, so the single marks that place punctuation right in mixed text stay.
pub fn subject(s: &str) -> Cow<'_, str> {
    without(s, turns_direction)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_invisible_changes_how_a_name_reads() {
        for c in "\u{202a}\u{202b}\u{202c}\u{202d}\u{202e}\u{2066}\u{2067}\u{2068}\u{2069}\u{200e}\u{200f}\u{61c}\0\u{7}\u{1b}\u{7f}\u{85}\u{9b}".chars() {
            assert_eq!(name(&format!("invoice{c}fdp.exe")), "invoicefdp.exe", "{c:?}");
        }
        assert_eq!(name("Ann\r\n Berg\t(work)"), "Ann   Berg (work)");
        assert_eq!(subject("\u{202e}Hi\u{2069} there\u{7}"), "Hi there");
    }

    #[test]
    fn real_names_in_any_script_stay_as_they_are() {
        for s in [
            "יעל כהן",
            "محمد عبد الله",
            "علی\u{200c}رضا",
            "ක්\u{200d}රිස්ටි",
            "Åsa 👩\u{200d}💻",
            "قرارداد نهایی.pdf",
            "O'Brien, J. <x>",
        ] {
            assert!(matches!(name(s), Cow::Borrowed(x) if x == s), "{s}");
        }
        assert_eq!(subject("שלום\u{200f}! Re: x"), "שלום\u{200f}! Re: x");
    }
}
