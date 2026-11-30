//! The text being typed: a buffer of several lines and its cursor. An `[Image #N]` is one
//! block: one key deletes it, the cursor crosses it whole and never stops inside.
use super::paste::placeholders;
use std::ops::Range;
use unicode_width::UnicodeWidthChar;

#[derive(Default)]
pub struct Editor {
    text: String,
    /// Byte index in `text`, always on a character boundary.
    cursor: usize,
    /// A placeholder selected with a click: the next Backspace, Delete or typed text
    /// replaces it, any other key forgets it.
    selection: Option<Range<usize>>,
}

impl Editor {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn set(&mut self, text: String) {
        self.cursor = text.len();
        self.text = text;
        self.selection = None;
    }

    pub fn take(&mut self) -> String {
        self.cursor = 0;
        self.selection = None;
        std::mem::take(&mut self.text)
    }

    /// Selects `range` (a placeholder), the cursor at its end.
    pub fn select(&mut self, range: Range<usize>) {
        self.cursor = range.end;
        self.selection = Some(range);
    }

    /// Selects from `anchor` to `head`, either way, widened to the placeholders it touches;
    /// the cursor at `head`. An empty one selects nothing.
    pub fn select_between(&mut self, anchor: usize, head: usize) {
        let (mut start, mut end) = (anchor.min(head), anchor.max(head));
        for (range, _) in placeholders(&self.text) {
            if range.start < end && start < range.end {
                start = start.min(range.start);
                end = end.max(range.end);
            }
        }
        self.cursor = head.clamp(start, end);
        self.selection = (start < end).then_some(start..end);
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn selection(&self) -> Option<Range<usize>> {
        self.selection.clone()
    }

    pub fn forget_selection(&mut self) {
        self.selection = None;
    }

    /// Removes what is selected, the cursor where it was; false when nothing is.
    pub fn delete_selection(&mut self) -> bool {
        let Some(range) = self.selection.take() else {
            return false;
        };
        self.cursor = range.start;
        self.text.replace_range(range, "");
        true
    }

    /// The cursor at `at`, a byte index of the text; out of a placeholder it lands in.
    pub fn place(&mut self, at: usize) {
        self.selection = None;
        self.cursor = at.min(self.text.len());
        while !self.text.is_char_boundary(self.cursor) {
            self.cursor -= 1;
        }
        self.out_of_blocks(true);
    }

    /// The text before the cursor and the text after it.
    pub fn split(&self) -> (&str, &str) {
        self.text.split_at(self.cursor)
    }

    /// Replaces the text on each side of the cursor, which stays between them.
    pub fn replace(&mut self, before: String, after: &str) {
        self.selection = None;
        self.cursor = before.len();
        self.text = before + after;
    }

    pub fn insert(&mut self, ch: char) {
        self.text.insert(self.cursor, ch);
        self.cursor += ch.len_utf8();
    }

    /// Pasted text, its line ends made `\n`.
    pub fn insert_str(&mut self, text: &str) {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        self.text.insert_str(self.cursor, &text);
        self.cursor += text.len();
    }

    /// The placeholder that `inside` says of the cursor, if any.
    fn block(&self, inside: impl Fn(&Range<usize>, usize) -> bool) -> Option<Range<usize>> {
        placeholders(&self.text)
            .into_iter()
            .map(|(range, _)| range)
            .find(|range| inside(range, self.cursor))
    }

    /// A cursor left inside a placeholder goes to its start, or to its end.
    fn out_of_blocks(&mut self, to_end: bool) {
        if let Some(range) = self.block(|range, at| range.start < at && at < range.end) {
            self.cursor = if to_end { range.end } else { range.start };
        }
    }

    fn before(&self) -> Option<char> {
        self.text[..self.cursor].chars().next_back()
    }

    fn after(&self) -> Option<char> {
        self.text[self.cursor..].chars().next()
    }

    pub fn left(&mut self) {
        if let Some(range) = self.block(|range, at| range.end == at) {
            self.cursor = range.start;
        } else if let Some(ch) = self.before() {
            self.cursor -= ch.len_utf8();
        }
    }

    pub fn right(&mut self) {
        if let Some(range) = self.block(|range, at| range.start == at) {
            self.cursor = range.end;
        } else if let Some(ch) = self.after() {
            self.cursor += ch.len_utf8();
        }
    }

    pub fn backspace(&mut self) {
        if let Some(range) = self.block(|range, at| range.start < at && at <= range.end) {
            self.cursor = range.start;
            self.text.replace_range(range, "");
        } else if let Some(ch) = self.before() {
            self.cursor -= ch.len_utf8();
            self.text.remove(self.cursor);
        }
    }

    pub fn delete(&mut self) {
        if let Some(range) = self.block(|range, at| range.start <= at && at < range.end) {
            self.cursor = range.start;
            self.text.replace_range(range, "");
        } else if self.after().is_some() {
            self.text.remove(self.cursor);
        }
    }

    pub fn word_left(&mut self) {
        while self.before().is_some_and(char::is_whitespace) {
            self.left();
        }
        while self.before().is_some_and(|ch| !ch.is_whitespace()) {
            self.left();
        }
        self.out_of_blocks(false);
    }

    pub fn word_right(&mut self) {
        while self.after().is_some_and(char::is_whitespace) {
            self.right();
        }
        while self.after().is_some_and(|ch| !ch.is_whitespace()) {
            self.right();
        }
        self.out_of_blocks(true);
    }

    pub fn delete_word(&mut self) {
        let end = self.cursor;
        self.word_left();
        self.text.replace_range(self.cursor..end, "");
    }

    fn line_start(&self) -> usize {
        self.text[..self.cursor].rfind('\n').map_or(0, |at| at + 1)
    }

    fn line_end(&self) -> usize {
        self.text[self.cursor..]
            .find('\n')
            .map_or(self.text.len(), |at| self.cursor + at)
    }

    pub fn home(&mut self) {
        self.cursor = self.line_start();
    }

    pub fn end(&mut self) {
        self.cursor = self.line_end();
    }

    /// Up or down may land inside a placeholder: the cursor goes to its end.
    pub fn settle(&mut self) {
        self.out_of_blocks(true);
    }

    /// The byte index `column` characters into the line that starts at `start`.
    fn at_column(&self, start: usize, column: usize) -> usize {
        let line = self.text[start..].split('\n').next().unwrap_or_default();
        line.char_indices()
            .nth(column)
            .map_or(start + line.len(), |(at, _)| start + at)
    }

    /// One line up, same column; false on the first line.
    pub fn up(&mut self) -> bool {
        let start = self.line_start();
        if start == 0 {
            return false;
        }
        let column = self.text[start..self.cursor].chars().count();
        let previous = self.text[..start - 1].rfind('\n').map_or(0, |at| at + 1);
        self.cursor = self.at_column(previous, column);
        self.settle();
        true
    }

    /// One line down, same column; false on the last line.
    pub fn down(&mut self) -> bool {
        let end = self.line_end();
        if end == self.text.len() {
            return false;
        }
        let column = self.text[self.line_start()..self.cursor].chars().count();
        self.cursor = self.at_column(end + 1, column);
        self.settle();
        true
    }

    /// Where each row of [`Editor::layout`] starts in the text, as a byte index.
    pub fn row_starts(&self, width: usize) -> Vec<usize> {
        let width = width.max(1);
        let mut starts = vec![0];
        let mut used = 0;
        for (at, ch) in self.text.char_indices() {
            if ch == '\n' {
                starts.push(at + 1);
                used = 0;
                continue;
            }
            let w = ch.width().unwrap_or(0);
            if used + w > width {
                starts.push(at);
                used = 0;
            }
            used += w;
        }
        // The empty row `layout` adds for a cursor at the end of a full row.
        if self.cursor == self.text.len() && used >= width {
            starts.push(self.text.len());
        }
        starts
    }

    /// The byte index under the cell `column` of row `row`, as [`Editor::layout`] lays the
    /// text out `width` columns wide: before the character there, else the row's end.
    pub fn index_at(&self, width: usize, row: usize, column: usize) -> usize {
        let width = width.max(1);
        let (mut current, mut used) = (0, 0);
        for (at, ch) in self.text.char_indices() {
            if ch == '\n' {
                if current == row {
                    return at;
                }
                current += 1;
                used = 0;
                continue;
            }
            let w = ch.width().unwrap_or(0);
            if used + w > width {
                if current == row {
                    return at;
                }
                current += 1;
                used = 0;
            }
            if current == row && column < used + w.max(1) {
                return at;
            }
            used += w;
        }
        self.text.len()
    }

    /// The rows the text takes in a box `width` columns wide, and the row and column of
    /// the cursor there. A long line continues on the next row.
    pub fn layout(&self, width: usize) -> (Vec<String>, (usize, usize)) {
        let width = width.max(1);
        let mut rows = Vec::new();
        let (mut row, mut used) = (String::new(), 0);
        let mut cursor = (0, 0);
        for (at, ch) in self.text.char_indices() {
            if ch == '\n' {
                if at == self.cursor {
                    cursor = (rows.len(), used);
                }
                rows.push(std::mem::take(&mut row));
                used = 0;
                continue;
            }
            let w = ch.width().unwrap_or(0);
            if used + w > width {
                rows.push(std::mem::take(&mut row));
                used = 0;
            }
            if at == self.cursor {
                cursor = (rows.len(), used);
            }
            row.push(ch);
            used += w;
        }
        if self.cursor == self.text.len() {
            if used >= width {
                rows.push(std::mem::take(&mut row));
                used = 0;
            }
            cursor = (rows.len(), used);
        }
        rows.push(row);
        (rows, cursor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(text: &str) -> Editor {
        let mut editor = Editor::default();
        editor.insert_str(text);
        editor
    }

    #[test]
    fn a_cell_names_its_character_wherever_the_row_wraps() {
        let mut editor = Editor::default();
        editor.set("abcdef\nxy".into());
        // Four columns wide: `abcd`, `ef`, `xy`.
        assert_eq!(editor.row_starts(4), [0, 4, 7]);
        assert_eq!(editor.index_at(4, 0, 2), 2);
        assert_eq!(editor.index_at(4, 1, 1), 5);
        // Past a row's end: that end.
        assert_eq!(editor.index_at(4, 1, 3), 6);
        assert_eq!(editor.index_at(4, 2, 9), 9);
        assert_eq!(editor.index_at(4, 7, 0), 9);
    }

    #[test]
    fn a_selection_is_replaced_by_what_comes_next() {
        let mut editor = Editor::default();
        editor.set("a [Image #1] b".into());
        editor.select(2..12);
        assert!(editor.delete_selection());
        assert_eq!((editor.text(), editor.split().0), ("a  b", "a "));
        assert!(!editor.delete_selection());
        // A click inside a placeholder never leaves the cursor in it.
        editor.set("[Image #1]".into());
        editor.place(3);
        assert_eq!(editor.split().0, "[Image #1]");
    }

    #[test]
    fn a_placeholder_is_one_block_for_keys() {
        let mut editor = Editor::default();
        editor.set("a [Image #1] b".into());
        // From the end: ` b` one by one, then the whole placeholder.
        editor.backspace();
        editor.backspace();
        assert_eq!(editor.text(), "a [Image #1]");
        editor.backspace();
        assert_eq!(editor.text(), "a ");
        editor.set("[Image #1][Image #2]".into());
        editor.home();
        editor.right();
        assert_eq!(editor.split().0, "[Image #1]");
        editor.delete();
        assert_eq!(editor.text(), "[Image #1]");
        editor.left();
        assert_eq!(editor.split(), ("", "[Image #1]"));
        // A word move never stops inside.
        editor.set("x [Image #1] y".into());
        editor.end();
        editor.word_left();
        editor.word_left();
        assert_eq!(editor.split().0, "x ");
        editor.delete_word();
        assert_eq!(editor.text(), "[Image #1] y");
    }

    #[test]
    fn typing_and_erasing_follow_the_cursor() {
        let mut editor = typed("héllo");
        editor.left();
        editor.left();
        editor.backspace();
        editor.insert('L');
        assert_eq!(editor.text(), "héLlo");
        editor.home();
        editor.delete();
        editor.end();
        editor.insert('!');
        assert_eq!(editor.text(), "éLlo!");
    }

    #[test]
    fn words_are_crossed_and_erased_whole() {
        let mut editor = typed("un deux  trois");
        editor.word_left();
        editor.word_left();
        editor.insert('X');
        assert_eq!(editor.text(), "un Xdeux  trois");
        editor.word_right();
        editor.delete_word();
        assert_eq!(editor.text(), "un   trois");
    }

    #[test]
    fn up_and_down_keep_the_column_and_stop_at_the_ends() {
        let mut editor = typed("abcdef\nxy\n123456");
        assert!(!editor.down());
        assert!(editor.up());
        editor.insert('|');
        assert_eq!(editor.text(), "abcdef\nxy|\n123456");
        assert!(editor.up());
        editor.insert('|');
        assert_eq!(editor.text(), "abc|def\nxy|\n123456");
        assert!(!editor.up());
    }

    #[test]
    fn a_long_line_continues_on_the_next_row_with_its_cursor() {
        let mut editor = typed("abcdefgh\nz");
        assert_eq!(
            editor.layout(4),
            (vec!["abcd".into(), "efgh".into(), "z".into()], (2, 1))
        );
        editor.up();
        editor.end();
        // At the end of a full row inside the text: just after its last character.
        assert_eq!(editor.layout(4).1, (1, 4));
        // At the end of the text: the start of a new row.
        assert_eq!(
            typed("abcd").layout(4),
            (vec!["abcd".into(), String::new()], (1, 0))
        );
        assert_eq!(Editor::default().layout(4), (vec![String::new()], (0, 0)));
    }

    #[test]
    fn pasted_line_ends_become_newlines() {
        assert_eq!(typed("a\r\nb\rc").text(), "a\nb\nc");
    }
}
