//! String measurements that match what clients of this API already count.

/// Length in UTF-16 units, which is what a browser reports for the same text.
pub fn length(text: &str) -> usize {
    text.encode_utf16().count()
}

/// Keeps at most `max` UTF-16 units without splitting a character.
pub fn truncate(text: &str, max: usize) -> &str {
    let mut units = 0;
    for (index, character) in text.char_indices() {
        units += character.len_utf16();
        if units > max {
            return &text[..index];
        }
    }
    text
}

/// The last `count` characters.
pub fn tail(text: &str, count: usize) -> String {
    let start = text.chars().count().saturating_sub(count);
    text.chars().skip(start).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_and_cuts_by_utf16_units() {
        assert_eq!(length("a😀"), 3);
        assert_eq!(truncate("a😀b", 2), "a");
        assert_eq!(truncate("a😀b", 3), "a😀");
        assert_eq!(tail("abcdef", 4), "cdef");
    }
}
