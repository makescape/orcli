//! Code in an answer: a fenced block on a neutral panel with its syntax highlighted (syntect,
//! the grammars `bat` uses), its language in its first row; `inline code` on the same panel
//! colour, without its backticks.
use super::find::{self, Matcher};
use super::theme::{self, FAINT, SURFACE, TEXT};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use std::sync::OnceLock;
use syntect::easy::HighlightLines;
use syntect::highlighting::{Theme, ThemeSet};
use syntect::parsing::{SyntaxReference, SyntaxSet};
use unicode_width::UnicodeWidthChar;

/// The narrowest a code panel is, in columns of code.
const MIN_PANEL: usize = 24;

/// Columns of the conversation before a block's panel.
const INDENT: usize = 2;

fn syntaxes() -> &'static SyntaxSet {
    static SYNTAXES: OnceLock<SyntaxSet> = OnceLock::new();
    SYNTAXES.get_or_init(SyntaxSet::load_defaults_newlines)
}

/// A syntax theme whose colours read on the current surface.
fn highlighting() -> &'static Theme {
    static THEMES: OnceLock<ThemeSet> = OnceLock::new();
    let name = match theme::current() {
        theme::Palette::Dark => "base16-ocean.dark",
        theme::Palette::Light => "InspiredGitHub",
    };
    &THEMES.get_or_init(ThemeSet::load_defaults).themes[name]
}

/// The grammar of a fence's language, by its name or its usual extension; TypeScript and
/// JSX, which the default grammars lack, read as JavaScript.
fn syntax(language: &str) -> Option<&'static SyntaxReference> {
    let token = language.trim().to_ascii_lowercase();
    let token = match token.as_str() {
        "ts" | "tsx" | "typescript" | "jsx" | "mjs" | "cjs" => "js",
        "shell" | "zsh" | "console" | "ps1" | "powershell" | "pwsh" => "sh",
        "py3" => "py",
        "yml" => "yaml",
        "jsonc" => "json",
        other => other,
    };
    if token.is_empty() {
        return None;
    }
    syntaxes().find_syntax_by_token(token)
}

/// Each line of `code` as `(text, colour)` pieces: highlighted when its language is known,
/// else in `plain`.
pub fn highlight(code: &[&str], language: &str, plain: Color) -> Vec<Vec<(String, Color)>> {
    let Some(syntax) = syntax(language) else {
        return code
            .iter()
            .map(|line| vec![((*line).to_owned(), theme::color(plain))])
            .collect();
    };
    let mut highlighter = HighlightLines::new(syntax, highlighting());
    code.iter()
        .map(|line| {
            let with_end = format!("{line}\n");
            match highlighter.highlight_line(&with_end, syntaxes()) {
                Ok(pieces) => pieces
                    .into_iter()
                    .map(|(style, text)| {
                        let colour = style.foreground;
                        (
                            text.trim_end_matches('\n').to_owned(),
                            Color::Rgb(colour.r, colour.g, colour.b),
                        )
                    })
                    .filter(|(text, _)| !text.is_empty())
                    .collect(),
                Err(_) => vec![((*line).to_owned(), theme::color(plain))],
            }
        })
        .collect()
}

/// `pieces` cut into rows `room` columns wide, each piece keeping its colour.
fn wrap_pieces(pieces: &[(String, Color)], room: usize) -> Vec<Vec<(String, Color)>> {
    let room = room.max(1);
    let mut rows = vec![Vec::new()];
    let mut used = 0;
    for (text, colour) in pieces {
        let mut current = String::new();
        for ch in text.chars() {
            // A tab is drawn as four spaces.
            let (shown, width) = match ch {
                '\t' => ("    ".to_owned(), 4),
                _ => (ch.to_string(), ch.width().unwrap_or(0)),
            };
            if used + width > room && used > 0 {
                if !current.is_empty() {
                    rows.last_mut()
                        .unwrap()
                        .push((std::mem::take(&mut current), *colour));
                }
                rows.push(Vec::new());
                used = 0;
            }
            current.push_str(&shown);
            used += width;
        }
        if !current.is_empty() {
            rows.last_mut().unwrap().push((current, *colour));
        }
    }
    rows
}

/// A row of the panel: `indent` columns, its margins and `content` on the surface, filled
/// to `inner`.
fn panel_row(content: Vec<Span<'static>>, inner: usize, indent: usize) -> Line<'static> {
    let used: usize = content.iter().map(Span::width).sum();
    let mut spans = vec![
        Span::raw(" ".repeat(indent)),
        Span::styled(" ", theme::on_surface(TEXT)),
    ];
    spans.extend(content);
    spans.push(Span::styled(
        " ".repeat(inner.saturating_sub(used) + 1),
        theme::on_surface(TEXT),
    ));
    Line::from(spans)
}

/// A fenced block of an answer `width` columns wide: its language, then its code, on the
/// panel colour from the indent to the right edge.
pub fn block(
    language: &str,
    code: &[&str],
    width: usize,
    lines: &mut Vec<Line<'static>>,
    search: Option<&mut Matcher<'_>>,
) {
    let label = language.trim();
    render_panel(label, label, code, width, INDENT, TEXT, (lines, search));
}

/// A panel `width` columns wide from `indent` on: `label` in its first row, then `code`
/// highlighted by `language` (in `plain` when it is not known), then a margin row.
pub fn panel(
    label: &str,
    language: &str,
    code: &[&str],
    width: usize,
    indent: usize,
    plain: Color,
    lines: &mut Vec<Line<'static>>,
) {
    render_panel(label, language, code, width, indent, plain, (lines, None));
}

fn render_panel(
    label: &str,
    language: &str,
    code: &[&str],
    width: usize,
    indent: usize,
    plain: Color,
    (lines, mut search): (&mut Vec<Line<'static>>, Option<&mut Matcher<'_>>),
) {
    // The indent, then one column of margin on each side of the code. The panel is as
    // wide as its longest row (a tab is four columns), at least MIN_PANEL, and never
    // wider than the conversation: a short block is not a wide box.
    let room = width.saturating_sub(indent + 2).max(1);
    let longest = code
        .iter()
        .map(|row| {
            row.chars()
                .map(|ch| match ch {
                    '\t' => 4,
                    other => other.width().unwrap_or(0),
                })
                .sum::<usize>()
        })
        .chain([label.chars().count(), MIN_PANEL])
        .max()
        .unwrap_or(0);
    let inner = longest.min(room).max(1);
    lines.push(panel_row(
        vec![Span::styled(label.to_owned(), theme::on_surface(FAINT))],
        inner,
        indent,
    ));
    for (raw, pieces) in code.iter().zip(highlight(code, language, plain)) {
        let start = lines.len();
        for row in wrap_pieces(&pieces, inner) {
            let content = row
                .into_iter()
                .map(|(text, colour)| {
                    Span::styled(text, Style::new().fg(colour).bg(theme::color(SURFACE)))
                })
                .collect();
            lines.push(panel_row(content, inner, indent));
        }
        if let Some(search) = search.as_deref_mut() {
            search.record(
                &raw.replace('\t', "    "),
                lines[start..].iter().enumerate().flat_map(|(row, line)| {
                    find::pieces(
                        &line.spans[2..line.spans.len() - 1],
                        start + row,
                        indent + 1,
                    )
                }),
            );
        }
    }
    lines.push(panel_row(Vec::new(), inner, indent));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(line: &Line) -> String {
        line.spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect()
    }

    #[test]
    fn a_rust_block_is_highlighted_on_the_panel_with_its_language() {
        let mut lines = Vec::new();
        block(
            "rust",
            &["fn main() {", "    println!(\"Hello\");", "}"],
            40,
            &mut lines,
            None,
        );
        // The language, the three rows of code, a closing margin row.
        assert_eq!(lines.len(), 5);
        assert!(text(&lines[0]).starts_with("   rust"));
        assert!(text(&lines[1]).starts_with("   fn main() {"));
        // A short block is as wide as its longest row, at least MIN_PANEL columns: the
        // indent, a margin, the code, a margin.
        for line in &lines {
            assert_eq!(line.width(), INDENT + 1 + MIN_PANEL + 1);
            assert!(line.spans[1..]
                .iter()
                .all(|span| span.style.bg == Some(SURFACE)));
        }
        // `fn` and the string are coloured apart from the plain text.
        let fn_colour = lines[1]
            .spans
            .iter()
            .find(|span| span.content == "fn")
            .unwrap()
            .style
            .fg;
        assert!(fn_colour.is_some_and(|colour| colour != TEXT));
        let quoted = lines[2]
            .spans
            .iter()
            .find(|span| span.content.contains("Hello"))
            .unwrap();
        assert_ne!(quoted.style.fg, fn_colour);
    }

    #[test]
    fn an_unknown_language_is_plain_and_long_rows_wrap_in_colour() {
        let mut lines = Vec::new();
        block("", &["abcdefghij"], 10, &mut lines, None);
        // 6 columns of code a row: `abcdef`, `ghij`.
        assert_eq!(text(&lines[1]).trim(), "abcdef");
        assert_eq!(text(&lines[2]).trim(), "ghij");
        assert!(lines[1]
            .spans
            .iter()
            .any(|span| span.style.fg == Some(TEXT)));
        assert!(syntax("tsx").is_some() && syntax("klingon").is_none());
    }
}
