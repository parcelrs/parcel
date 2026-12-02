//! Invisible characters that sneak into text written by tools and agents, or pasted from the web:
//! zero-width spaces and joiners, bidi controls, soft hyphens, odd spaces. They break string
//! comparisons and hide in diffs. Emoji keep their zero-width joiners.

use std::path::Path;

fn is_emoji(c: char) -> bool { matches!(c as u32, 0x1F000..=0x1FAFF | 0x2600..=0x27BF | 0xFE0F) }

/// What to do with `c` (preceded by `prev`, followed by `next`): None keeps it, Some("") drops it,
/// Some(" ") turns it into a plain space.
fn replacement(prev: Option<char>, c: char, next: Option<char>) -> Option<&'static str> {
    match c {
        '\u{200B}' | '\u{200C}' | '\u{2060}' | '\u{FEFF}' | '\u{00AD}' | '\u{180E}' | '\u{200E}' | '\u{200F}'
        | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' => Some(""),
        // Zero-width joiner: part of emoji like 👩‍💻, hidden anywhere else.
        '\u{200D}' => if prev.is_some_and(is_emoji) || next.is_some_and(is_emoji) { None } else { Some("") },
        '\u{00A0}' | '\u{202F}' | '\u{2007}' | '\u{2009}' | '\u{200A}' | '\u{3000}' => Some(" "),
        _ => None,
    }
}

/// How many characters `clean` would change.
pub fn count(text: &str) -> usize {
    let chars: Vec<char> = text.chars().collect();
    (0..chars.len()).filter(|&i| replacement(i.checked_sub(1).map(|j| chars[j]), chars[i], chars.get(i + 1).copied()).is_some()).count()
}

pub fn clean(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    for i in 0..chars.len() {
        match replacement(i.checked_sub(1).map(|j| chars[j]), chars[i], chars.get(i + 1).copied()) {
            None => out.push(chars[i]),
            Some(r) => out.push_str(r),
        }
    }
    out
}

/// Cleans a text file in place, keeping a leading byte order mark. Returns how many characters changed.
pub fn clean_file(path: &Path) -> anyhow::Result<usize> {
    let text = std::fs::read_to_string(path)?;
    let (bom, body) = match text.strip_prefix('\u{FEFF}') { Some(b) => ("\u{FEFF}", b), None => ("", text.as_str()) };
    let n = count(body);
    if n > 0 { crate::local::write_atomic(path, format!("{bom}{}", clean(body)).as_bytes())?; }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_hidden_but_keeps_emoji() {
        assert_eq!(clean("a\u{200B}b\u{00A0}c\u{202E}d"), "ab cd");
        assert_eq!(clean("👩\u{200D}💻"), "👩\u{200D}💻");
        assert_eq!(count("plain text"), 0);
        assert_eq!(count("x\u{FEFF}y\u{00AD}z"), 2);
    }
}
