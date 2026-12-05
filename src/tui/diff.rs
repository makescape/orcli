use super::{code, keymap::Action, theme};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use serde::Deserialize;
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
