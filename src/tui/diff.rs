use super::{code, keymap::Action, theme};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use serde::Deserialize;
use serde_json::Value;
use std::path::Path;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Changes {
    pub state: String,
    pub files: Vec<File>,
    pub truncated: bool,
}

impl Changes {
    pub fn omitted_changes(&self) -> u64 {
        self.files
            .iter()
            .map(|file| {
                let shown = file.lines.iter().filter(|line| line.kind != " ").count() as u64;
                (file.add + file.del).saturating_sub(shown)
            })
            .sum()
    }
}

#[derive(Debug, Deserialize)]
pub struct File {
    pub path: String,
    pub add: u64,
    pub del: u64,
    pub binary: bool,
    lines: Vec<Row>,
}

#[derive(Debug, Deserialize)]
struct Row {
    a: Option<u32>,
    b: Option<u32>,
    kind: String,
    text: String,
}

/// The daemon's unified patch as rows for an approval card and its details box.
pub fn approval_rows(diff: &Value, room: usize, limit: usize) -> Vec<Line<'static>> {
    let style = theme::on_surface(theme::MUTED);
    let mut rows = Vec::new();
    if diff["truncated"] == true {
        rows.push(Line::styled(
            tr!(
                "Diff truncated by the harness.",
                "Diff tronqué par le harness."
            ),
            theme::on_surface(theme::YELLOW),
        ));
    }
    let patch = match diff["status"].as_str() {
        Some("binary") => tr!("Binary file", "Fichier binaire"),
        Some("text") => diff["diff"]
            .as_str()
            .filter(|text| !text.is_empty())
            .unwrap_or(tr!("No visible changes", "Aucun changement visible")),
        _ => tr!("Diff unavailable", "Diff indisponible"),
    };
    let mut old = None;
    let mut new = None;
    for line in patch.lines() {
        if let Some(hunk) = line.strip_prefix("@@ ") {
            let mut ranges = hunk.split_whitespace();
            let start = |range: Option<&str>, sign| -> Option<u32> {
                let range = range?.strip_prefix(sign)?;
                range.split(',').next()?.parse().ok()
            };
            old = start(ranges.next(), '-');
            new = start(ranges.next(), '+');
        }
        let (before, after, row_style) = match line.as_bytes().first() {
            Some(b'-') if old.is_some() => (
                old,
                None,
                theme::fg(theme::RED).bg(theme::color(theme::DIFF_REMOVED)),
            ),
            Some(b'+') if new.is_some() => (
                None,
                new,
                theme::fg(theme::GREEN).bg(theme::color(theme::DIFF_ADDED)),
            ),
            Some(b' ') => (old, new, theme::on_surface(theme::TEXT)),
            _ => (None, None, style),
        };
        let number = |n: Option<u32>| n.map(|n| n.to_string()).unwrap_or_default();
        let prefix = if before.is_some() || after.is_some() {
            format!("{:>5} {:>5} ", number(before), number(after))
        } else {
            String::new()
        };
        let gutter = prefix.len().min(room.saturating_sub(1) / 2);
        for (index, text) in super::wrap::wrap(line, room.saturating_sub(gutter))
            .into_iter()
            .enumerate()
        {
            if rows.len() >= limit {
                return rows;
            }
            let number = if index == 0 {
                super::wrap::truncate(prefix.trim_end(), gutter.saturating_sub(1))
            } else {
                String::new()
            };
            rows.push(Line::from(vec![
                Span::styled(super::wrap::pad(&number, gutter), style),
                Span::styled(text, row_style),
            ]));
        }
        old = before.map(|n| n.saturating_add(1)).or(old);
        new = after.map(|n| n.saturating_add(1)).or(new);
    }
    rows
}

#[derive(Debug, Default)]
pub struct Viewer {
    pub requested_path: Option<String>,
    pub answer: Option<Result<Changes, String>>,
    pub selected: usize,
    pub scroll: usize,
    pub page: usize,
    pub patch: Vec<Line<'static>>,
    pub(super) hunks: Vec<usize>,
    pub(super) palette: theme::Palette,
}

impl Viewer {
    pub fn set_palette(&mut self, palette: theme::Palette) {
        if self.palette != palette {
            self.palette = palette;
            let scroll = self.scroll;
            self.prepare_patch();
            self.scroll = scroll;
        }
    }

    pub fn receive(&mut self, answer: Result<Changes, String>) {
        if let (Ok(changes), Some(path)) = (&answer, self.requested_path.take()) {
            self.selected = changes
                .files
                .iter()
                .position(|file| file.path == path)
                .unwrap_or(0);
        }
        self.answer = Some(answer);
        self.prepare_patch();
    }

    pub fn key(&mut self, action: Action) {
        let Some(Ok(changes)) = &self.answer else {
            return;
        };
        let last = changes.files.len().saturating_sub(1);
        let selected = match action {
            Action::Up => self.selected.saturating_sub(1),
            Action::Down => (self.selected + 1).min(last),
            _ => self.selected,
        };
        if selected != self.selected {
            self.selected = selected;
            self.prepare_patch();
        }
        self.scroll = match action {
            Action::PageUp => self.scroll.saturating_sub(self.page),
            Action::PageDown => self.scroll.saturating_add(self.page),
            Action::DiffPreviousHunk => self
                .hunks
                .iter()
                .rev()
                .copied()
                .find(|&at| at < self.scroll)
                .unwrap_or(0),
            Action::DiffNextHunk => self
                .hunks
                .iter()
                .copied()
                .find(|&at| at > self.scroll)
                .unwrap_or(self.scroll),
            _ => self.scroll,
        }
        .min(self.patch.len().saturating_sub(self.page));
    }

    fn prepare_patch(&mut self) {
        theme::with(self.palette, || self.render_patch());
    }

    fn render_patch(&mut self) {
        self.patch.clear();
        self.hunks.clear();
        self.scroll = 0;
        let Some(file) = self
            .answer
            .as_ref()
            .and_then(|answer| answer.as_ref().ok())
            .and_then(|changes| changes.files.get(self.selected))
        else {
            return;
        };
        let language = Path::new(&file.path)
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or_default();
        let mut start = 0;
        while start < file.lines.len() {
            let (mut old_line, mut new_line) = (None, None);
            let end = file
                .lines
                .iter()
                .enumerate()
                .skip(start)
                .find_map(|(at, row)| {
                    let gap = matches!((old_line, row.a), (Some(a), Some(b)) if b > a + 1)
                        || matches!((new_line, row.b), (Some(a), Some(b)) if b > a + 1);
                    old_line = row.a.or(old_line);
                    new_line = row.b.or(new_line);
                    gap.then_some(at)
                })
                .unwrap_or(file.lines.len());
            let hunk = &file.lines[start..end];
            self.hunks.push(self.patch.len());
            // Use each side's own source so a removed quote or comment cannot colour the additions.
            let (old, new): (Vec<_>, Vec<_>) = (
                hunk.iter()
                    .filter(|row| row.a.is_some())
                    .map(|row| row.text.as_str())
                    .collect(),
                hunk.iter()
                    .filter(|row| row.b.is_some())
                    .map(|row| row.text.as_str())
                    .collect(),
            );
            let mut old = code::highlight(&old, language, theme::TEXT).into_iter();
            let mut new = code::highlight(&new, language, theme::TEXT).into_iter();
            for row in hunk {
                let before = row.a.and_then(|_| old.next());
                let after = row.b.and_then(|_| new.next());
                let number = |n: Option<u32>| n.map(|n| n.to_string()).unwrap_or_default();
                let (color, surface) = match row.kind.as_str() {
                    "+" => (theme::GREEN, theme::DIFF_ADDED),
                    "-" => (theme::RED, theme::DIFF_REMOVED),
                    _ => (theme::FAINT, theme::SURFACE),
                };
                let surface = theme::color(surface);
                let mut spans = vec![
                    Span::styled(
                        format!("{:>5} {:>5} ", number(row.a), number(row.b)),
                        theme::on_surface(theme::FAINT),
                    ),
                    Span::styled(format!("{} ", row.kind), theme::fg(color).bg(surface)),
                ];
                spans.extend(
                    after
                        .or(before)
                        .unwrap_or_default()
                        .into_iter()
                        .map(|(text, fg)| {
                            Span::styled(
                                text.replace('\t', "    "),
                                Style::new().fg(fg).bg(surface),
                            )
                        }),
                );
                self.patch.push(Line::from(spans));
            }
            start = end;
        }
    }
}

/// A row of an edit a step made, as the conversation shows it under the step: its line
/// numbers when the edit gives them, never guessed.
#[derive(Debug, Clone, PartialEq)]
pub struct EditRow {
    pub old: Option<u32>,
    pub new: Option<u32>,
    /// `'+'`, `'-'` or `' '`.
    pub kind: char,
    pub text: String,
}

/// The edits of one file.
#[derive(Debug, Clone, PartialEq)]
pub struct Edit {
    pub path: String,
    pub rows: Vec<EditRow>,
}

impl Edit {
    pub fn added(&self) -> usize {
        self.rows.iter().filter(|row| row.kind == '+').count()
    }

    pub fn removed(&self) -> usize {
        self.rows.iter().filter(|row| row.kind == '-').count()
    }
}

/// Lines a diff of two texts compares at most: past them, the old text is all removed and
/// the new one all added rather than spending the frame on it.
const MOST_COMPARED: usize = 400;

/// The rows that turn `old` into `new`, by their longest common lines; without line numbers,
/// which the strings alone do not give.
fn compare(old: &str, new: &str) -> Vec<EditRow> {
    let (old, new): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let row = |kind, text: &str| EditRow {
        old: None,
        new: None,
        kind,
        text: text.to_owned(),
    };
    if old.len() > MOST_COMPARED || new.len() > MOST_COMPARED {
        return old
            .iter()
            .map(|text| row('-', text))
            .chain(new.iter().map(|text| row('+', text)))
            .collect();
    }
    // The length of the longest common lines of each pair of tails.
    let mut common = vec![vec![0u16; new.len() + 1]; old.len() + 1];
    for a in (0..old.len()).rev() {
        for b in (0..new.len()).rev() {
            common[a][b] = match old[a] == new[b] {
                true => common[a + 1][b + 1] + 1,
                false => common[a + 1][b].max(common[a][b + 1]),
            };
        }
    }
    let (mut a, mut b, mut rows) = (0, 0, Vec::new());
    while a < old.len() || b < new.len() {
        if a < old.len() && b < new.len() && old[a] == new[b] {
            rows.push(row(' ', old[a]));
            (a, b) = (a + 1, b + 1);
        } else if b < new.len() && (a == old.len() || common[a][b + 1] >= common[a + 1][b]) {
            rows.push(row('+', new[b]));
            b += 1;
        } else {
            rows.push(row('-', old[a]));
            a += 1;
        }
    }
    rows
}

/// The rows of a unified diff, numbered by its hunks' ranges.
fn unified(patch: &str) -> Vec<EditRow> {
    let (mut old, mut new) = (None::<u32>, None::<u32>);
    let mut rows = Vec::new();
    for line in patch.lines() {
        if let Some(hunk) = line.strip_prefix("@@ ") {
            let mut ranges = hunk.split_whitespace();
            let start = |range: Option<&str>, sign| -> Option<u32> {
                range?.strip_prefix(sign)?.split(',').next()?.parse().ok()
            };
            old = start(ranges.next(), '-');
            new = start(ranges.next(), '+');
            continue;
        }
        if line.starts_with("--- ") || line.starts_with("+++ ") || old.is_none() && new.is_none() {
            continue;
        }
        let (kind, text) = match line.chars().next() {
            Some(kind @ ('+' | '-' | ' ')) => (kind, &line[1..]),
            None => (' ', ""),
            Some(_) => continue,
        };
        let (a, b) = match kind {
            '+' => (None, new),
            '-' => (old, None),
            _ => (old, new),
        };
        rows.push(EditRow {
            old: a,
            new: b,
            kind,
            text: text.to_owned(),
        });
        old = a.map(|n| n + 1).or(old);
        new = b.map(|n| n + 1).or(new);
    }
    rows
}

/// The files of a patch in Codex's own format (`*** Begin Patch`): no line numbers.
fn codex_patch(patch: &str) -> Vec<Edit> {
    let mut edits: Vec<Edit> = Vec::new();
    for line in patch.lines() {
        let file = ["*** Add File: ", "*** Update File: ", "*** Delete File: "]
            .iter()
            .find_map(|mark| line.strip_prefix(mark));
        if let Some(path) = file {
            edits.push(Edit {
                path: path.trim().to_owned(),
                rows: Vec::new(),
            });
            continue;
        }
        let Some(edit) = edits.last_mut() else {
            continue;
        };
        if line.starts_with("***") || line.starts_with("@@") {
            continue;
        }
        if let Some(kind @ ('+' | '-' | ' ')) = line.chars().next() {
            edit.rows.push(EditRow {
                old: None,
                new: None,
                kind,
                text: line[1..].to_owned(),
            });
        }
    }
    edits.retain(|edit| !edit.rows.is_empty());
    edits
}

/// What a step that edits files changed, read from its input as the engines write it:
/// Claude Code's `old_string` and `new_string` (one, or several under `edits`), a whole
/// file's `content`, a unified `diff` or `patch` (alone or for each of `changes`), or a
/// patch in Codex's format. Empty when the input says none of these.
pub fn edits_of(input: &Value) -> Vec<Edit> {
    let path = ["file_path", "path", "filePath", "file"]
        .iter()
        .find_map(|key| input[*key].as_str())
        .unwrap_or_default()
        .to_owned();
    let text = |value: &Value, key: &str| value[key].as_str().map(str::to_owned);
    let pair = |value: &Value| {
        Some(compare(
            &text(value, "old_string")?,
            &text(value, "new_string")?,
        ))
    };
    if let Some(rows) = pair(input) {
        return vec![Edit { path, rows }];
    }
    if let Some(edits) = input["edits"].as_array() {
        let rows: Vec<EditRow> = edits.iter().filter_map(pair).flatten().collect();
        return match rows.is_empty() {
            true => Vec::new(),
            false => vec![Edit { path, rows }],
        };
    }
    for key in ["diff", "patch", "input"] {
        if let Some(patch) = input[key].as_str() {
            if patch.trim_start().starts_with("*** Begin Patch") {
                return codex_patch(patch);
            }
            let rows = unified(patch);
            if !rows.is_empty() {
                return vec![Edit { path, rows }];
            }
        }
    }
    if let Some(changes) = input["changes"].as_array() {
        return changes
            .iter()
            .filter_map(|change| {
                let rows = unified(change["diff"].as_str()?);
                (!rows.is_empty()).then(|| Edit {
                    path: text(change, "path").unwrap_or_default(),
                    rows,
                })
            })
            .collect();
    }
    if let Some(content) = text(input, "content").filter(|_| !path.is_empty()) {
        let rows = content
            .lines()
            .enumerate()
            .map(|(at, line)| EditRow {
                old: None,
                new: Some(at as u32 + 1),
                kind: '+',
                text: line.to_owned(),
            })
            .collect();
        return vec![Edit { path, rows }];
    }
    Vec::new()
}

/// The rows of `edit` under its step, `indent` columns in, at most `limit` of them: each
/// line's numbers (the old and the new one, as far as the edit gives them, else its `+` or
/// `-`) in `HINT`, `GREEN` or `RED`, then its code highlighted by the file's language, an
/// added or removed line on its own background up to the right edge. How many lines of
/// the edit the limit left out comes back.
pub fn edit_lines(
    edit: &Edit,
    width: usize,
    indent: usize,
    limit: usize,
    lines: &mut Vec<Line<'static>>,
) -> usize {
    let language = Path::new(&edit.path)
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default();
    let digits = |numbers: &mut dyn Iterator<Item = Option<u32>>| {
        numbers.flatten().max().map(|n| n.to_string().len())
    };
    let old_digits = digits(&mut edit.rows.iter().map(|row| row.old));
    let new_digits = digits(&mut edit.rows.iter().map(|row| row.new));
    let gutter = match (old_digits, new_digits) {
        (None, None) => 1,
        (Some(old), None) => old,
        (None, Some(new)) => new,
        (Some(old), Some(new)) => old + 1 + new,
    };
    let room = width.saturating_sub(indent + gutter + 2).max(1);
    // Each side highlighted on its own, so that a removed quote cannot colour the rest.
    let side = |keep: fn(&EditRow) -> bool| {
        let code: Vec<&str> = edit
            .rows
            .iter()
            .filter(|row| keep(row))
            .map(|row| row.text.as_str())
            .collect();
        code::highlight(&code, language, theme::TEXT)
    };
    let old = side(|row| row.kind != '+');
    let new = side(|row| row.kind != '-');
    let (mut old, mut new) = (old.into_iter(), new.into_iter());
    let (mut shown, mut left) = (0, 0);
    for row in &edit.rows {
        let before = (row.kind != '+').then(|| old.next()).flatten();
        let after = (row.kind != '-').then(|| new.next()).flatten();
        if shown >= limit {
            left += 1;
            continue;
        }
        let (colour, background) = match row.kind {
            '+' => (theme::GREEN, Some(theme::DIFF_ADDED)),
            '-' => (theme::RED, Some(theme::DIFF_REMOVED)),
            _ => (theme::HINT, None),
        };
        let mark = match (old_digits, new_digits) {
            (None, None) => row.kind.to_string(),
            _ => [(row.old, old_digits), (row.new, new_digits)]
                .into_iter()
                .filter_map(|(n, digits)| {
                    let n = n.map(|n| n.to_string()).unwrap_or_default();
                    digits.map(|digits| format!("{n:>digits$}"))
                })
                .collect::<Vec<_>>()
                .join(" "),
        };
        let pieces = after.or(before).unwrap_or_default();
        let wrapped = wrap_coloured(&pieces, room);
        for (at, part) in wrapped.into_iter().enumerate() {
            if shown >= limit {
                break;
            }
            let mut spans = vec![
                Span::raw(" ".repeat(indent)),
                Span::styled(
                    match at {
                        0 => mark.clone(),
                        _ => " ".repeat(gutter),
                    },
                    theme::fg(colour),
                ),
                Span::raw("  "),
            ];
            let style = |fg: ratatui::style::Color| match background {
                Some(background) => Style::new().fg(fg).bg(theme::color(background)),
                None => Style::new().fg(fg),
            };
            let mut used = 0;
            for (text, fg) in part {
                used += super::wrap::width(&text);
                spans.push(Span::styled(text, style(fg)));
            }
            if let Some(background) = background {
                spans.push(Span::styled(
                    " ".repeat(room.saturating_sub(used)),
                    theme::fg(theme::TEXT).bg(theme::color(background)),
                ));
            }
            lines.push(Line::from(spans));
            shown += 1;
        }
    }
    left
}

/// Coloured pieces cut into rows `room` columns wide; a tab is four spaces.
fn wrap_coloured(
    pieces: &[(String, ratatui::style::Color)],
    room: usize,
) -> Vec<Vec<(String, ratatui::style::Color)>> {
    use unicode_width::UnicodeWidthChar;
    let mut rows = vec![Vec::new()];
    let mut used = 0;
    for (text, colour) in pieces {
        let mut current = String::new();
        for ch in text.replace('\t', "    ").chars() {
            let width = ch.width().unwrap_or(0);
            if used + width > room && used > 0 {
                if !current.is_empty() {
                    rows.last_mut()
                        .unwrap()
                        .push((std::mem::take(&mut current), *colour));
                }
                rows.push(Vec::new());
                used = 0;
            }
            current.push(ch);
            used += width;
        }
        if !current.is_empty() {
            rows.last_mut().unwrap().push((current, *colour));
        }
    }
    rows
}
