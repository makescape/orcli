//! Text cut to the width of a column of the terminal, by display width.
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Columns `text` takes in the terminal.
pub fn width(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

/// `text` followed by spaces up to `width` columns.
pub fn pad(text: &str, to: usize) -> String {
    let mut padded = text.to_owned();
    padded.extend(std::iter::repeat_n(' ', to.saturating_sub(width(text))));
    padded
}

/// `text` cut to `to` columns, its end replaced by `…` when it does not fit.
pub fn truncate(text: &str, to: usize) -> String {
    if width(text) <= to {
        return text.to_owned();
    }
    let mut cut = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let w = ch.width().unwrap_or(0);
        if used + w + 1 > to {
            break;
        }
        cut.push(ch);
        used += w;
    }
    cut.push('…');
    cut
}

/// The lines of `text` at most `width` columns wide: cut at a space when there is one,
/// in the middle of a word otherwise. Indentation is kept, a tab is four spaces.
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines = Vec::new();
    for raw in text.split('\n') {
        let raw = raw.trim_end_matches('\r').replace('\t', "    ");
        let (mut line, mut used) = (String::new(), 0);
        // Byte index in `line` just after its last space.
        let mut cut: Option<usize> = None;
        for ch in raw.chars() {
            let w = ch.width().unwrap_or(0);
            if used + w > width && !line.is_empty() {
                if ch == ' ' {
                    lines.push(std::mem::take(&mut line));
                    (used, cut) = (0, None);
                    continue;
                }
                let rest = match cut.take() {
                    Some(at) => line.split_off(at),
                    None => String::new(),
                };
                lines.push(line.trim_end().to_owned());
                used = self::width(&rest);
                line = rest;
            }
            line.push(ch);
            used += w;
            if ch == ' ' {
                cut = Some(line.len());
            }
        }
        lines.push(line);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_cut_at_a_space_and_a_long_word_in_its_middle() {
        assert_eq!(wrap("un deux trois", 8), ["un deux", "trois"]);
        assert_eq!(wrap("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(wrap("a\n\nb", 10), ["a", "", "b"]);
    }

    #[test]
    fn indentation_and_wide_characters_count_their_columns() {
        assert_eq!(wrap("    x = 1", 20), ["    x = 1"]);
        assert_eq!(wrap("日本語日本語", 6), ["日本語", "日本語"]);
        assert!(wrap("é".repeat(30).as_str(), 7)
            .iter()
            .all(|line| width(line) <= 7));
    }

    #[test]
    fn padding_and_truncation_follow_the_display_width() {
        assert_eq!(pad("ab", 4), "ab  ");
        assert_eq!(pad("abcdef", 4), "abcdef");
        assert_eq!(truncate("abcdef", 4), "abc…");
        assert_eq!(truncate("abc", 4), "abc");
    }
}
