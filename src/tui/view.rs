//! The screen: the opening view or the session (conversation, status line, input or
//! permission card, sidebar), a footer, and the dialog that may open over them.
use super::activity;
use super::app::{App, Area, Find, InputArea, LinkArea, Phase, BYPASS, PLAN};
use super::dialog::{self, Dialog, Picker, PickerKind, Report, SignIn, SignInKind};
use super::files;
use super::icon;
use super::keymap::{Action as KeyAction, Keys};
use super::paste;
use super::sessions;
use super::theme::{
    self, BLUE, BORDER, BORDER_DIM, CYAN, FAINT, GREEN, HINT, LINK, MUTED, ORANGE, RED, STRONG,
    SURFACE, TEXT, YELLOW,
};
use super::transcript::{self, Item, SPINNER};
use super::wrap::{pad, truncate, width, wrap};
use crate::i18n;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};
use ratatui::Frame;
use serde_json::Value;
use unicode_width::UnicodeWidthChar;

/// Rows of text the input shows before it scrolls.
const INPUT_ROWS: usize = 8;
/// Columns from which the session shows its sidebar.
pub(super) const WIDE: u16 = 110;
const SIDEBAR: u16 = 40;
/// Columns the diagnosis takes at most: its longest rows are paths and verdicts.
const REPORT_WIDTH: u16 = 100;
/// Messages in line shown above the status line; the rest are counted.
const QUEUE_SHOWN: usize = 3;

fn key_hints(keys: &Keys, hints: &[(KeyAction, &str)]) -> String {
    hints
        .iter()
        .filter_map(|(action, what)| keys.label(*action).map(|key| format!("{key} {what}")))
        .collect::<Vec<_>>()
        .join(" · ")
}

fn vertical_keys(keys: &Keys) -> String {
    let up = keys.label(KeyAction::Up);
    let down = keys.label(KeyAction::Down);
    if (up.as_deref(), down.as_deref()) == (Some("↑"), Some("↓")) {
        "↑↓".to_owned()
    } else {
        up.into_iter().chain(down).collect::<Vec<_>>().join(" ")
    }
}

/// A key as Grok writes it in a hint: each word of a chord with a capital, a single
/// character as it is (`Ctrl+c`, `Shift+Tab`, `Esc`, `F3`, `↑↓`).
fn hint_key(key: &str) -> String {
    key.split('+')
        .map(|part| {
            let mut chars = part.chars();
            match (chars.next(), part.chars().nth(1)) {
                (Some(first), Some(_)) => first.to_uppercase().chain(chars).collect(),
                _ => part.to_owned(),
            }
        })
        .collect::<Vec<_>>()
        .join("+")
}

/// A hint of the hint bar: a key and what it does. Without a key, a plain word
/// (`2 queued`).
type Hint = (String, String);

fn hint(keys: &Keys, action: KeyAction, what: &str) -> Option<Hint> {
    keys.label(action)
        .map(|key| (hint_key(&key), what.to_owned()))
}

/// `Key:action  │  Key:action`, as Grok's hints: the key bold `TEXT`, `:action` and the
/// bars between two hints `HINT`. The hints that do not fit in `room` are left out from
/// the last.
fn hint_bar(hints: &[Hint], room: usize) -> Line<'static> {
    const BAR: &str = "  │  ";
    let mut spans = Vec::new();
    let mut used = 0;
    for (key, what) in hints {
        let bar = if spans.is_empty() { 0 } else { width(BAR) };
        let wide = match key.is_empty() {
            true => width(what),
            false => width(key) + 1 + width(what),
        };
        if used + bar + wide > room {
            break;
        }
        used += bar + wide;
        if bar > 0 {
            spans.push(Span::styled(BAR, theme::fg(HINT)));
        }
        if key.is_empty() {
            spans.push(Span::styled(what.clone(), theme::fg(HINT)));
        } else {
            spans.push(Span::styled(key.clone(), theme::bold(TEXT)));
            spans.push(Span::styled(format!(":{what}"), theme::fg(HINT)));
        }
    }
    Line::from(spans)
}

pub fn draw(frame: &mut Frame, app: &mut App) {
    let area = frame.area();
    *app.drawn.borrow_mut() = super::app::Drawn {
        columns: area.width,
        ..Default::default()
    };
    if area.width >= WIDE {
        app.sidebar_overlay = false;
    }
    let palette = app.palette();
    theme::with(palette, || {
        // The canvas is painted in both palettes, as Grok paints its own: every widget sits
        // on it, and no cell keeps the terminal's background.
        frame.render_widget(Block::new().style(theme::on_canvas(TEXT)), area);
        draw_screen(frame, app, area);
        selection(frame, app);
    });
}

fn draw_screen(frame: &mut Frame, app: &mut App, area: Rect) {
    INPUT_SLOT.set(None);
    if let Some(Dialog::Diff(viewer)) = &mut app.dialog {
        viewer.set_palette(theme::current());
    }
    // Resuming is a screen of its own, as in Codex: nothing of a session behind it.
    if let Some(Dialog::Picker(picker)) = &app.dialog {
        if picker.kind == PickerKind::Session {
            return sessions_screen(frame, area, app, picker);
        }
    }
    if let Some(Dialog::Rename {
        picker: Some(picker),
        input,
        error,
        ..
    }) = &app.dialog
    {
        sessions_screen(frame, area, app, picker);
        line_input_box(
            frame,
            area,
            input,
            error.as_deref(),
            &app.keys,
            tr!("Rename session", "Renommer la session"),
            tr!("save", "enregistrer"),
        );
        return;
    }
    let [main, bottom] = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(area);
    if app.home() && !app.finding() {
        home(frame, main, app);
    } else {
        let side = if main.width >= WIDE && !app.sidebar_hidden {
            SIDEBAR
        } else {
            0
        };
        let [body, aside] =
            Layout::horizontal([Constraint::Min(0), Constraint::Length(side)]).areas(main);
        session(frame, body, app, side > 0);
        if side > 0 {
            sidebar(frame, aside, app);
        }
    }
    if app.sidebar_overlay {
        let panel_width = main.width.min(SIDEBAR);
        let panel = Rect::new(main.right() - panel_width, main.y, panel_width, main.height);
        frame.render_widget(Clear, panel);
        frame.render_widget(Block::new().style(theme::on_surface(TEXT)), panel);
        sidebar(frame, panel, app);
        let close: Vec<Hint> = hint(&app.keys, KeyAction::Cancel, tr!("close", "fermer"))
            .into_iter()
            .collect();
        let bar = hint_bar(&close, usize::from(bottom.width.saturating_sub(1)));
        frame.render_widget(Paragraph::new(bar).right_aligned(), bottom);
        return;
    }
    footer(frame, bottom, app);
    match &app.dialog {
        // A menu the message opened is drawn with the input, above it.
        Some(Dialog::Picker(picker)) if picker.inline => {}
        Some(Dialog::Picker(picker)) => picker_box(frame, area, picker, app),
        Some(Dialog::SignIn(sign_in)) => sign_in_box(
            frame,
            area,
            sign_in,
            app.hover.as_ref(),
            &app.drawn,
            &app.keys,
        ),
        Some(Dialog::Report(report)) => {
            // /status is drawn in the input's place, with the session or the home screen.
            let scroll = match report.shows_status() {
                true => app.drawn.borrow().status_scroll,
                false => Some(report_box(frame, area, report, app)),
            };
            if let (Some(scroll), Some(Dialog::Report(report))) = (scroll, &mut app.dialog) {
                report.scroll = scroll;
            }
        }
        Some(Dialog::Diff(viewer)) => diff_box(frame, area, viewer, &app.keys),
        Some(Dialog::ConfirmUndo) => confirm_undo_box(frame, area, &app.keys),
        Some(Dialog::Agent { id, offset, .. }) => agent_box(frame, area, app, id, *offset),
        Some(Dialog::Rename { input, error, .. }) => line_input_box(
            frame,
            area,
            input,
            error.as_deref(),
            &app.keys,
            tr!("Rename session", "Renommer la session"),
            tr!("save", "enregistrer"),
        ),
        Some(Dialog::DenialNote { input, error, .. }) => line_input_box(
            frame,
            area,
            input,
            error.as_deref(),
            &app.keys,
            tr!("Tell the model why", "Dis au modèle pourquoi"),
            tr!("send", "envoyer"),
        ),
        Some(Dialog::Confirm { title, message, .. }) => {
            confirm_box(frame, area, title, message, &app.keys);
        }
        // Drawn below: it keeps its scroll within its rows.
        Some(Dialog::Help) | None => {}
    }
    if matches!(app.dialog, Some(Dialog::Help)) {
        help_box(frame, area, app);
    }
    if let Some(Dialog::Diff(viewer)) = &mut app.dialog {
        viewer.page = usize::from(area.height.saturating_sub(area.height / 5 + 9)).max(1);
    }
}

/// The columns of text an input box `outer` columns wide holds: its borders, its margins
/// and its prompt `❯ ` off.
fn input_text_width(outer: u16) -> usize {
    usize::from(outer.saturating_sub(6)).max(1)
}

/// Its rows of text and its two borders, as Grok's: what it runs with is on its border.
fn input_height(app: &App, outer: u16) -> u16 {
    let rows = app.editor.layout(input_text_width(outer)).0.len();
    rows.min(INPUT_ROWS) as u16 + 2 + u16::from(app.history_query().is_some())
}

/// A raised panel with a thick bar on its left: a card.
fn panel(frame: &mut Frame, area: Rect) -> Rect {
    let block = Block::new()
        .borders(Borders::LEFT)
        .border_type(BorderType::Thick)
        .border_style(theme::on_surface(TEXT))
        .style(theme::on_surface(TEXT));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    Rect {
        x: inner.x + 1,
        y: inner.y + 1,
        width: inner.width.saturating_sub(2),
        height: inner.height.saturating_sub(2),
    }
}

/// The composer, as Grok's: a rounded border on the canvas, the prompt `❯ ` before its text,
/// and what the next turn runs with on its bottom border (engine, model, effort, mode, each
/// a click away from its list), the border tinted by the mode.
fn input(frame: &mut Frame, mut area: Rect, app: &App) {
    if let Some(query) = app.history_query().filter(|_| area.height > 0) {
        area.height -= 1;
        let label = trf!("history: {query}", "historique : {query}");
        let row = Rect::new(area.x, area.bottom(), area.width, 1);
        frame.render_widget(
            Paragraph::new(truncate(&label, usize::from(row.width))).style(theme::fg(MUTED)),
            row,
        );
        if row.width > 0 {
            frame.set_cursor_position(Position::new(
                row.x + width(&label).min(usize::from(row.width - 1)) as u16,
                row.y,
            ));
        }
    }
    let idle = app.composer_idle;
    let (word, tint) = mode_look(&app.settings.mode);
    let border = if idle { theme::BORDER_IDLE } else { tint };
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(theme::on_canvas(border))
        .style(theme::on_canvas(if idle { MUTED } else { TEXT }));
    let inside = block.inner(area);
    frame.render_widget(block, area);
    // A column of margin and the prompt; rows that wrap stay under the text.
    let text = Rect {
        x: inside.x + 3,
        width: inside.width.saturating_sub(4),
        ..inside
    };
    let columns = input_text_width(area.width);
    let (rows, (row, column)) = app.editor.layout(columns);
    let shown = usize::from(text.height).max(1);
    let first = (row + 1).saturating_sub(shown);
    // Dimmer still while the focus is elsewhere, in the grey of a border, as Grok's.
    let placeholder = theme::fg(if idle { BORDER } else { FAINT });
    let lines: Vec<Line> = match app.editor.is_empty() {
        true if app.shell_mode => vec![Line::styled(
            tr!("Type a shell command…", "Saisis une commande shell…"),
            placeholder,
        )],
        true => vec![Line::styled(
            tr!("Ask anything…", "Demande quelque chose…"),
            placeholder,
        )],
        false => {
            let starts = app.editor.row_starts(columns);
            let selected = app.editor.selection();
            let names = app.mention_names();
            let blocks = app.editor.blocks().collect::<Vec<_>>();
            rows.iter()
                .enumerate()
                .skip(first)
                .take(shown)
                .map(|(at, row)| {
                    let start = starts.get(at).copied().unwrap_or_default();
                    input_row(row, start, selected.as_ref(), &names, &blocks)
                })
                .collect()
        }
    };
    frame.render_widget(Paragraph::new(lines), text);
    if inside.height > 0 && inside.width > 3 {
        let prompt = match (app.shell_mode, idle) {
            (true, _) => Span::styled("!", theme::bold(YELLOW)),
            (false, true) => Span::styled("❯", theme::fg(theme::FOCUS)),
            (false, false) => Span::styled("❯", theme::fg(TEXT)),
        };
        frame.render_widget(
            Paragraph::new(prompt),
            Rect::new(inside.x + 1, inside.y, 1, 1),
        );
    }
    // Where a click finds its character; not under a dialog, which draws over the input.
    if app.typing() {
        app.drawn.borrow_mut().input = Some(InputArea {
            x: text.x,
            y: text.y,
            width: text.width,
            height: text.height,
            first,
            columns,
        });
    }
    border_labels(frame, area, app, word, idle);
    if app.typing() {
        frame.set_cursor_position(Position::new(
            text.x + column as u16,
            text.y + (row - first) as u16,
        ));
    }
    if let Some(Dialog::Picker(picker)) = &app.dialog {
        if picker.inline {
            menu(frame, area, picker, &app.keys);
        }
    }
}

/// The mode's word on the composer's border, in its colour, and the border's tint, as
/// Grok writes its mode: `ask`, its Normal, has no word and the plain `BORDER`.
fn mode_look(mode: &str) -> (Option<(String, Style)>, Color) {
    match mode {
        // No card and no sandbox: said where the eye goes before each message.
        BYPASS => (
            Some(("⏵⏵ bypass permissions on".to_owned(), theme::bold(RED))),
            theme::BYPASS_BORDER,
        ),
        // Shift+tab's other side: the next turn changes nothing.
        PLAN => (
            Some(("plan".to_owned(), theme::fg(theme::PLAN))),
            theme::PLAN_BORDER,
        ),
        "auto" => (
            Some(("auto".to_owned(), theme::fg(theme::AUTO_REVIEW))),
            theme::AUTO_REVIEW_BORDER,
        ),
        "ask" => (None, BORDER),
        other => (Some((other.to_owned(), theme::fg(MUTED))), BORDER),
    }
}

/// The composer's bottom border: `! Shell` on its left in shell mode; on its right
/// `─ Codex · GPT-6.2-Sol (high, fast) · plan ─╯`, each part a click away from its list.
/// When the border is too short, the speed goes first, then the effort, then the engine,
/// then the model is cut; the mode's word stays.
fn border_labels(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    word: Option<(String, Style)>,
    idle: bool,
) {
    if area.height < 2 || area.width < 8 {
        return;
    }
    let y = area.bottom() - 1;
    let dim = |style: Style| if idle { theme::fg(FAINT) } else { style };
    let mut left = 0;
    if app.shell_mode {
        let label = format!(" {} ", tr!("! Shell", "! Shell"));
        left = width(&label) + 1;
        frame.render_widget(
            Paragraph::new(Span::styled(label, theme::bold(YELLOW))),
            Rect::new(area.x + 2, y, area.width - 4, 1),
        );
    }
    // Inside `╰─` and `─╯`, a space each side, and the shell's label.
    let room = usize::from(area.width).saturating_sub(6 + left);
    let model = app.model_name();
    let parts = |engine: bool, effort: bool, speed: bool, model: &str| {
        let mut parts: Vec<(Span<'static>, Option<&'static str>)> = Vec::new();
        let separator = || (Span::styled(" · ", theme::fg(FAINT)), None);
        if engine {
            let style = theme::bold(app.family().color());
            parts.push((Span::styled(app.engine_name(), dim(style)), Some("engine")));
            parts.push(separator());
        }
        parts.push((
            Span::styled(model.to_owned(), dim(theme::fg(MUTED))),
            Some("model"),
        ));
        let effort = app.effort_name().filter(|_| effort);
        let speed = app.speed_name().filter(|_| speed);
        if effort.is_some() || speed.is_some() {
            parts.push((Span::styled(" (", dim(theme::fg(MUTED))), None));
            let both = effort.is_some() && speed.is_some();
            if let Some(effort) = effort {
                parts.push((Span::styled(effort, dim(theme::fg(MUTED))), Some("effort")));
            }
            if let Some(speed) = speed {
                if both {
                    parts.push((Span::styled(", ", dim(theme::fg(MUTED))), None));
                }
                parts.push((Span::styled(speed, dim(theme::fg(MUTED))), Some("speed")));
            }
            parts.push((Span::styled(")", dim(theme::fg(MUTED))), None));
        }
        if let Some((word, style)) = &word {
            parts.push(separator());
            parts.push((Span::styled(word.clone(), dim(*style)), Some("mode")));
        }
        parts
    };
    let wide = |parts: &[(Span, Option<&str>)]| parts.iter().map(|(span, _)| span.width()).sum();
    let mut chosen = [
        (true, true, true),
        (true, true, false),
        (true, false, false),
    ]
    .into_iter()
    .chain([(false, false, false)])
    .map(|(engine, effort, speed)| parts(engine, effort, speed, &model))
    .find(|parts| wide(parts) <= room);
    if chosen.is_none() {
        // The model cut to what is left beside the mode's word.
        let word = word.as_ref().map_or(0, |(word, _)| width(word) + 3);
        let model = truncate(&model, room.saturating_sub(word));
        chosen = Some(parts(false, false, false, &model)).filter(|parts| wide(parts) <= room);
    }
    let Some(parts) = chosen.filter(|parts| !parts.is_empty()) else {
        return;
    };
    let label: usize = wide(&parts);
    let mut x = area.right() - 3 - label as u16;
    let mut spans = vec![Span::styled(" ", theme::fg(FAINT))];
    for (span, command) in parts {
        let span_width = span.width() as u16;
        if let (Some(command), true) = (command, app.dialog.is_none()) {
            app.drawn.borrow_mut().toolbar.push((
                Area {
                    x,
                    y,
                    width: span_width,
                    height: 1,
                },
                command,
            ));
        }
        x += span_width;
        spans.push(span);
    }
    spans.push(Span::styled(" ", theme::fg(FAINT)));
    frame.render_widget(
        Paragraph::new(Line::from(spans)),
        Rect::new(area.right() - 4 - label as u16, y, label as u16 + 2, 1),
    );
}

/// Rows a menu shows at most, as Codex's.
const MENU_ROWS: usize = 8;

/// The menu a character typed in the message opened (`/`, `$`, `@`): against the input,
/// above it when the screen leaves room and under it otherwise, as wide as it. Each row
/// is a name, then what it is in `MUTED`.
fn menu(frame: &mut Frame, input: Rect, picker: &Picker, keys: &Keys) {
    let visible = picker.visible();
    let rows = visible.len().clamp(1, MENU_ROWS);
    let height = rows as u16 + 2;
    let screen = frame.area();
    let y = match input.y.checked_sub(height) {
        Some(above) => above,
        None => input.y + input.height,
    };
    let area = Rect {
        y,
        height: height.min(screen.height.saturating_sub(y)),
        ..input
    };
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(theme::on_surface(BORDER))
        .style(theme::on_surface(TEXT));
    let inner = block.inner(area);
    frame.render_widget(Clear, area);
    frame.render_widget(block, area);
    let room = usize::from(inner.width);
    let mut lines = Vec::new();
    if visible.is_empty() {
        let empty = match (picker.choices.is_empty(), picker.empty, picker.kind) {
            (true, Some(empty), _) => empty.to_owned(),
            (_, _, PickerKind::Command) => keys.label(KeyAction::Submit).map_or_else(
                || tr!("no command of that name", "aucune commande de ce nom").to_owned(),
                |key| {
                    trf!(
                        "no command of that name: {key} sends the line as a message",
                        "aucune commande de ce nom : {key} envoie la ligne comme un message"
                    )
                },
            ),
            _ => tr!("no result", "aucun résultat").to_owned(),
        };
        lines.push(Line::styled(
            format!(" {}", truncate(&empty, room.saturating_sub(1))),
            theme::on_surface(FAINT),
        ));
    }
    // The names end on one column, while they leave the descriptions room.
    let widest = visible.iter().map(|choice| width(&choice.label)).max();
    let widest = widest.unwrap_or(0).min(room / 2);
    let first = (picker.selected + 1).saturating_sub(rows);
    for (at, choice) in visible.iter().enumerate().skip(first).take(rows) {
        if picker.kind == PickerKind::File {
            lines.push(file_row(picker, choice, at == picker.selected, room));
            continue;
        }
        let label = pad(&truncate(&choice.label, widest), widest + 1);
        lines.push(choice_row(
            " ",
            &label,
            &choice.hint,
            at == picker.selected,
            room,
        ));
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

fn file_row(
    picker: &Picker,
    choice: &dialog::Choice,
    selected: bool,
    room: usize,
) -> Line<'static> {
    let path = choice.label.as_str();
    let path_room = room.saturating_sub(1);
    if path_room == 0 {
        return Line::default();
    }
    let show_hint = !choice.hint.is_empty() && width(path) + width(&choice.hint) + 2 <= path_room;
    let base = if selected {
        theme::selected()
    } else {
        theme::on_surface(TEXT)
    };
    let letters = files::fuzzy(path, &picker.filter, &picker.file_folder)
        .map_or_else(Vec::new, |matched| matched.letters);
    let mut spans = vec![Span::styled(" ", base)];
    let mut start = 0;
    if width(path) > path_room {
        spans.push(Span::styled("…", base));
        let mut left = path_room - 1;
        start = path.len();
        for (at, ch) in path.char_indices().rev() {
            let columns = ch.width().unwrap_or(0);
            if columns > left {
                break;
            }
            left -= columns;
            start = at;
        }
    }
    let matched = if selected {
        base.add_modifier(Modifier::UNDERLINED)
    } else {
        base.fg(theme::color(STRONG)).add_modifier(Modifier::BOLD)
    };
    spans.extend(path[start..].char_indices().map(|(at, ch)| {
        Span::styled(
            ch.to_string(),
            if letters.binary_search(&(start + at)).is_ok() {
                matched
            } else {
                base
            },
        )
    }));
    if show_hint {
        spans.push(Span::styled(
            format!("  {}", choice.hint),
            theme::on_surface(MUTED),
        ));
    }
    Line::from(spans)
}

/// A row of the input: its placeholders in blue, the text selected with the mouse on the
/// selection's background, a placeholder selected alone reversed. `start`: where the row
/// starts in the text.
fn input_row(
    row: &str,
    start: usize,
    selected: Option<&std::ops::Range<usize>>,
    names: &[String],
    blocks: &[std::ops::Range<usize>],
) -> Line<'static> {
    let mentions = paste::mentions(row, names);
    let only_one = selected.is_some_and(|range| blocks.contains(range));
    let style_at = |at: usize| {
        // A placeholder or a `$name` of a skill or an agent: drawn in blue.
        let image = blocks.iter().any(|range| range.contains(&(start + at)))
            || mentions.iter().any(|range| range.contains(&at));
        let chosen = selected.is_some_and(|range| range.contains(&(start + at)));
        match (image, chosen) {
            (true, true) if only_one => Style::new()
                .fg(theme::color(SURFACE))
                .bg(theme::color(BLUE))
                .add_modifier(Modifier::BOLD),
            (true, true) => Style::new()
                .fg(theme::color(BLUE))
                .bg(theme::color(theme::SELECTION)),
            (false, true) => Style::new().bg(theme::color(theme::SELECTION)),
            (true, false) => theme::on_canvas(BLUE),
            (false, false) => Style::new(),
        }
    };
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut current: Option<(Style, String)> = None;
    for (at, ch) in row.char_indices() {
        let style = style_at(at);
        match &mut current {
            Some((same, text)) if *same == style => text.push(ch),
            _ => {
                if let Some((style, text)) = current.take() {
                    spans.push(Span::styled(text, style));
                }
                current = Some((style, ch.to_string()));
            }
        }
    }
    if let Some((style, text)) = current {
        spans.push(Span::styled(text, style));
    }
    Line::from(spans)
}

fn card_lines(card: &Value, room: usize, height: usize, app: &App) -> Vec<Line<'static>> {
    let text = |key: &str| card[key].as_str().unwrap_or_default();
    let more = match app.cards.len() {
        0 | 1 => String::new(),
        count => trf!("  ({count} waiting)", "  ({count} en attente)"),
    };
    let mut lines = vec![Line::from(vec![
        Span::styled(
            tr!("Permission requested", "Autorisation demandée"),
            theme::bold(STRONG).bg(theme::color(SURFACE)),
        ),
        Span::styled(more, theme::on_surface(MUTED)),
    ])];
    for line in wrap(&format!("{} · {}", text("name"), text("summary")), room) {
        lines.push(Line::styled(line, theme::on_surface(TEXT)));
    }
    let input = match card["input"].get("code").and_then(Value::as_str) {
        Some(code) => code.to_owned(),
        None if card["input"].is_null() => String::new(),
        None => card["input"].to_string(),
    };
    let payload = app.card_payload().and_then(|result| result.as_ref().ok());
    let daemon_cut = payload.is_some_and(|payload| {
        payload["truncated"] == true
            || payload["payload"]
                .as_str()
                .and_then(|text| serde_json::from_str::<Value>(text).ok())
                .is_some_and(|full| full != card["input"])
    });
    let diff = card_write_diff(app, payload);
    let code = if let Some(diff) = diff {
        lines.extend(card_destination(card, room));
        // Leave the hint, taint, answers and conversation visible on short terminals.
        let visible = height.saturating_sub(lines.len() + 5).min(8);
        lines.extend(super::diff::approval_rows(diff, room, visible));
        Vec::new()
    } else {
        let code = wrap(input.trim_end(), room.saturating_sub(2));
        for line in code.iter().take(8).filter(|_| !input.is_empty()) {
            lines.push(Line::styled(format!("│ {line}"), theme::on_surface(MUTED)));
        }
        code
    };
    let details =
        app.supports("cardPayloadProtocol") && (code.len() > 8 || daemon_cut || diff.is_some());
    if let Some(key) = app.keys.label(KeyAction::CardDetails).filter(|_| details) {
        lines.push(Line::styled(
            trf!("│ … {key} full details", "│ … {key} détails complets"),
            theme::on_surface(FAINT),
        ));
    } else if code.len() > 8 {
        let left = code.len() - 8;
        lines.push(Line::styled(
            trf!("│ … {left} more line(s)", "│ … {left} ligne(s) de plus"),
            theme::on_surface(FAINT),
        ));
    }
    if let Some(taint) = card["taint"].as_str() {
        lines.push(Line::styled(taint.to_owned(), theme::on_surface(RED)));
    }
    lines.push(Line::default());
    let mut answers = Vec::new();
    let choices = dialog::card_answers(card);
    for (at, (label, key, _, _)) in choices.iter().enumerate() {
        let style = match at == app.card_selected {
            true => theme::selected(),
            false => theme::on_surface(MUTED),
        };
        answers.push(Span::styled(format!(" {label} ({key}) "), style));
        answers.push(Span::styled(" ", theme::on_surface(MUTED)));
    }
    if let Some(key) = app
        .keys
        .label(KeyAction::CardDenyNote)
        .filter(|_| app.supports("denialNoteProtocol"))
    {
        let label = trf!("{key} deny with a note", "{key} refuser avec une note");
        let hint = Span::styled(label, theme::on_surface(FAINT));
        if answers.iter().map(Span::width).sum::<usize>() + hint.width() <= room {
            answers.push(hint);
            lines.push(Line::from(answers));
        } else {
            lines.push(Line::from(answers));
            lines.push(Line::from(hint));
        }
    } else {
        lines.push(Line::from(answers));
    }
    if let Some((tool, server)) = app.card_project_rule() {
        let label = trf!(
            "Always for this project: {tool} on {server}",
            "Toujours pour ce projet : {tool} sur {server}"
        );
        let label = app
            .keys
            .label(KeyAction::CardAllowProject)
            .map_or_else(|| label.clone(), |key| format!("{label} ({key})"));
        let style = if app.card_selected == choices.len() {
            theme::selected()
        } else {
            theme::on_surface(MUTED)
        };
        lines.extend(
            wrap(&label, room)
                .into_iter()
                .map(|line| Line::styled(line, style)),
        );
    }
    lines
}

fn card_write_diff<'a>(app: &App, payload: Option<&'a Value>) -> Option<&'a Value> {
    if app.supports("cardWriteDiffProtocol") {
        payload.and_then(|payload| payload.get("writeDiff"))
    } else {
        None
    }
}

fn card_destination(card: &Value, room: usize) -> impl Iterator<Item = Line<'static>> {
    let path = card["input"]["path"].as_str().unwrap_or_default();
    wrap(&trf!("Destination: {path}", "Destination : {path}"), room)
        .into_iter()
        .map(|line| Line::styled(line, theme::on_surface(TEXT)))
}

/// A list row of the panel: its label, then its hint in the room left.
fn choice_row(mark: &str, label: &str, hint: &str, selected: bool, room: usize) -> Line<'static> {
    let label = truncate(&format!("{mark}{label}"), room);
    let left = room.saturating_sub(width(&label) + 2);
    let style = match selected {
        true => theme::selected(),
        false => theme::on_surface(TEXT),
    };
    let mut spans = vec![Span::styled(label, style)];
    if left > 3 && !hint.is_empty() {
        spans.push(Span::styled(
            format!("  {}", truncate(hint, left)),
            theme::on_surface(MUTED),
        ));
    }
    Line::from(spans)
}

/// A question of the model: its options, then the free answer, one question at a time.
fn question_lines(
    request: &Value,
    asking: &mut dialog::Asking,
    room: usize,
    waiting: usize,
    review_rows: usize,
    keys: &Keys,
) -> Vec<Line<'static>> {
    let list = dialog::question_list(request);
    let Some(question) = list.get(asking.at) else {
        let mut lines = vec![Line::styled(
            tr!("Review your answers", "Relis tes réponses"),
            theme::bold(STRONG).bg(theme::color(SURFACE)),
        )];
        let mut rows = Vec::new();
        for (at, question) in list.iter().enumerate() {
            let answer = asking
                .draft(at)
                .map_or_else(Vec::new, |draft| draft.answer(question));
            let label = question["question"].as_str().unwrap_or_default();
            let answer = if answer.is_empty() {
                tr!("Unanswered", "Sans réponse").to_owned()
            } else {
                answer.join(", ")
            };
            rows.extend(wrap(&format!("{label} → {answer}"), room));
        }
        asking.review_scroll = asking
            .review_scroll
            .min(rows.len().saturating_sub(review_rows));
        lines.extend(
            rows.iter()
                .skip(asking.review_scroll)
                .take(review_rows)
                .map(|row| Line::styled(row.clone(), theme::on_surface(TEXT))),
        );
        let nav = vertical_keys(keys);
        let mut hints = Vec::new();
        if asking.confirm_blanks {
            hints.push(tr!("Unanswered questions", "Questions sans réponse").to_owned());
            hints.push(key_hints(
                keys,
                &[
                    (
                        KeyAction::Submit,
                        tr!("again to send", "à nouveau pour envoyer"),
                    ),
                    (KeyAction::QuestionPrevious, tr!("edit", "modifier")),
                ],
            ));
        } else {
            if !nav.is_empty() {
                hints.push(trf!("{nav} scroll", "{nav} défiler"));
            }
            hints.push(key_hints(
                keys,
                &[
                    (KeyAction::Submit, tr!("send", "envoyer")),
                    (KeyAction::QuestionPrevious, tr!("edit", "modifier")),
                    (KeyAction::Cancel, tr!("skip", "passer")),
                ],
            ));
        }
        let hint = hints
            .into_iter()
            .filter(|hint| !hint.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        lines.extend(
            wrap(&hint, room)
                .into_iter()
                .map(|line| Line::styled(line, theme::on_surface(FAINT))),
        );
        return lines;
    };
    let empty = dialog::AnswerDraft::default();
    let draft = asking.draft(asking.at).unwrap_or(&empty);
    let text = |key: &str| question[key].as_str().unwrap_or_default();
    let (number, count) = (asking.at + 1, list.len());
    let mut title = match count {
        1 => tr!("Question", "Question").to_owned(),
        _ => trf!("Question {number}/{count}", "Question {number}/{count}"),
    };
    if !text("header").is_empty() {
        title.push_str(&format!(" · {}", text("header")));
    }
    let more = match waiting {
        0 | 1 => String::new(),
        count => trf!("  ({count} waiting)", "  ({count} en attente)"),
    };
    let mut lines = vec![Line::from(vec![
        Span::styled(title, theme::bold(STRONG).bg(theme::color(SURFACE))),
        Span::styled(more, theme::on_surface(MUTED)),
    ])];
    for line in wrap(text("question"), room) {
        lines.push(Line::styled(line, theme::on_surface(TEXT)));
    }
    lines.push(Line::default());
    let options = question["options"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    let multi = question["multiSelect"].as_bool().unwrap_or(false);
    let selected = draft.selected.unwrap_or_default().min(options.len());
    let label_of = |option: &Value| option["label"].as_str().unwrap_or_default().to_owned();
    // The descriptions start on one column, while the labels leave them room.
    let widest = options.iter().map(|option| width(&label_of(option))).max();
    let widest = widest.unwrap_or(0).min(room / 2);
    for (at, option) in options.iter().enumerate() {
        let mark = match (multi, draft.checked.contains(&at)) {
            (false, _) => " ",
            (true, true) => " [x] ",
            (true, false) => " [ ] ",
        };
        let label = pad(&label_of(option), widest + 1);
        let hint = option["description"].as_str().unwrap_or_default();
        lines.push(choice_row(mark, &label, hint, at == selected, room));
    }
    let other = format!("{}{}", tr!("Other: ", "Autre : "), draft.other);
    let cursor = if selected == options.len() {
        "▏"
    } else {
        " "
    };
    lines.push(choice_row(
        " ",
        &format!("{other}{cursor}"),
        "",
        selected == options.len(),
        room,
    ));
    lines.push(Line::default());
    let nav = vertical_keys(keys);
    let mut hints = Vec::new();
    if !nav.is_empty() {
        hints.push(trf!("{nav} choose", "{nav} choisir"));
    }
    if multi {
        hints.push(key_hints(
            keys,
            &[(KeyAction::QuestionCheck, tr!("check", "cocher"))],
        ));
    }
    hints.push(tr!("type your own answer", "écris ta propre réponse").to_owned());
    hints.push(key_hints(
        keys,
        &[
            (KeyAction::Submit, tr!("confirm", "valider")),
            (KeyAction::Cancel, tr!("skip", "passer")),
        ],
    ));
    lines.push(Line::styled(
        truncate(
            &hints
                .into_iter()
                .filter(|hint| !hint.is_empty())
                .collect::<Vec<_>>()
                .join(" · "),
            room,
        ),
        theme::on_surface(FAINT),
    ));
    if count > 1 {
        let navigation = key_hints(
            keys,
            &[
                (KeyAction::QuestionNext, tr!("next", "suivante")),
                (KeyAction::QuestionPrevious, tr!("previous", "précédente")),
            ],
        );
        lines.push(Line::styled(
            truncate(&navigation, room),
            theme::on_surface(FAINT),
        ));
    }
    lines
}

/// What to do with the plan a turn just ended on.
fn plan_lines(selected: usize, room: usize, keys: &Keys) -> Vec<Line<'static>> {
    let mut lines = vec![Line::styled(
        tr!("Plan ready", "Plan prêt"),
        theme::bold(theme::PLAN).bg(theme::color(SURFACE)),
    )];
    let choices = dialog::plan_choices();
    // The hints start on one column.
    let widest = choices.iter().map(|(_, label, _)| width(label)).max();
    for (at, (_, label, hint)) in choices.into_iter().enumerate() {
        let label = pad(label, widest.unwrap_or(0) + 1);
        lines.push(choice_row(" ", &label, hint, at == selected, room));
    }
    lines.push(Line::default());
    let nav = vertical_keys(keys);
    let hint = key_hints(
        keys,
        &[
            (KeyAction::Submit, tr!("confirm", "valider")),
            (
                KeyAction::Cancel,
                tr!(
                    "or type to refine the plan",
                    "ou écris pour affiner le plan"
                ),
            ),
        ],
    );
    let hint = trf!("{nav} choose · {hint}", "{nav} choisir · {hint}");
    lines.push(Line::styled(
        truncate(&hint, room),
        theme::on_surface(FAINT),
    ));
    lines
}

fn conversation(frame: &mut Frame, area: Rect, app: &mut App) -> usize {
    let width = usize::from(area.width);
    app.transcript.set_tick(app.motion_tick());
    app.transcript
        .show_times(app.settings.chrome.timestamps != Some(false));
    let finding = app.finding();
    let query = app
        .find
        .as_ref()
        .filter(|_| finding)
        .map_or("", |find| find.editor.text());
    app.transcript.set_search(query);
    // Only the rows on screen are copied out of the transcript's lines.
    let rows = app.transcript.rows(width, app.expanded);
    let shown = usize::from(area.height);
    let most = rows.total.saturating_sub(shown);
    let mut first = app
        .reading
        .anchor
        .and_then(|anchor| rows.row(anchor))
        .unwrap_or(most)
        .min(most);
    let mut highlights = Vec::new();
    if let Some(find) = app.find.as_mut().filter(|_| finding) {
        highlights = app.transcript.hits(&rows);
        let total = highlights.len();
        let seek = find.seek || find.total == 0 || find.size != (width, shown);
        find.total = total;
        find.size = (width, shown);
        find.seek = false;
        let movement = std::mem::take(&mut find.movement);
        if total > 0 {
            let selected = find.selected.min(total - 1) as isize;
            find.selected = (selected + movement).rem_euclid(total as isize) as usize;
            if seek {
                let hit = &highlights[find.selected];
                let target = hit[0].row;
                let last = hit.last().unwrap().row;
                if target < first || last >= first + shown {
                    first = target.min(most);
                }
                app.reading.anchor = rows.anchor(first);
            }
        }
    }
    if first < most {
        app.reading.new_activity |=
            app.transcript
                .activity_below(&rows, first + shown, app.reading.revision);
    }
    app.reading.revision = app.transcript.revision;
    let window = app.transcript.window(&rows, first, shown);
    frame.render_widget(Paragraph::new(window.lines), area);
    if let Some(find) = &app.find {
        let buffer = frame.buffer_mut();
        for (index, hit) in highlights.into_iter().enumerate() {
            let style = if index == find.selected {
                theme::selected()
            } else {
                Style::new()
                    .fg(theme::color(TEXT))
                    .bg(theme::color(theme::SELECTION))
            };
            for part in hit {
                if (first..first + shown).contains(&part.row) {
                    let y = area.y + (part.row - first) as u16;
                    for column in part.columns.take_while(|&column| column < width) {
                        buffer[(area.x + column as u16, y)].set_style(style);
                    }
                }
            }
        }
    }
    let links: Vec<LinkArea> = window
        .links
        .into_iter()
        .map(|link| LinkArea {
            row: area.y + link.row as u16,
            from: area.x + link.from.min(width) as u16,
            to: area.x + link.to.min(width) as u16,
            url: link.url,
        })
        .collect();
    let mut drawn = app.drawn.borrow_mut();
    // The link under the mouse, if it is still where it was: underlined, on every row
    // its label takes when the rows follow each other.
    if let Some(hover) = app.hover.as_ref().filter(|hover| links.contains(hover)) {
        let buffer = frame.buffer_mut();
        for link in links
            .iter()
            .filter(|link| link.url == hover.url && link.row.abs_diff(hover.row) <= 1)
        {
            for x in link.from..link.to {
                let cell = &mut buffer[(x, link.row)];
                cell.set_style(cell.style().add_modifier(Modifier::UNDERLINED));
            }
        }
        drawn.hovered = Some(hover.url.clone());
    }
    drawn.links = links;
    // The buttons of the blocks' footers: a click copies what they hold.
    drawn.buttons = window
        .buttons
        .into_iter()
        .filter(|button| button.from < width)
        .map(|button| {
            let area = Area {
                x: area.x + button.from as u16,
                y: area.y + button.row as u16,
                width: (button.to.min(width) - button.from) as u16,
                height: 1,
            };
            (area, button.copy)
        })
        .collect();
    // The rows a click opens or closes: a reasoning, a step.
    drawn.opens = window
        .actions
        .iter()
        .enumerate()
        .filter_map(|(row, item)| item.map(|item| (area.y + row as u16, item)))
        .collect();
    drawn.more_output = window.more_output;
    drawn.conversation = Some(Area {
        x: area.x,
        y: area.y,
        width: area.width,
        height: area.height,
    });
    drawn.viewport = Some((rows, shown));
    most - first
}

/// The conversation's cells selected with the mouse, on the selection's background; when the
/// selection has just ended, their text for the clipboard, one line a row.
fn selection(frame: &mut Frame, app: &App) {
    let Some(selection) = app.screen_selection else {
        return;
    };
    // A selection made before the terminal shrank keeps to what the frame still has.
    let area = Rect::new(
        selection.area.x,
        selection.area.y,
        selection.area.width,
        selection.area.height,
    )
    .intersection(frame.area());
    let buffer = frame.buffer_mut();
    let mut rows = Vec::new();
    for y in area.y..area.y + area.height {
        let mut row = String::new();
        let mut any = false;
        for x in area.x..area.x + area.width {
            if !selection.contains(x, y) {
                continue;
            }
            any = true;
            let cell = &mut buffer[(x, y)];
            row.push_str(cell.symbol());
            cell.set_bg(theme::color(theme::SELECTION));
        }
        if any {
            rows.push(row.trim_end().to_owned());
        }
    }
    if app.copy_screen.replace(false) {
        let text = rows.join("\n");
        if !text.trim().is_empty() {
            app.drawn.borrow_mut().copy = Some(text);
        }
    }
}

/// The messages waiting for the turn to end, one line each, then how to send or edit them.
fn queue_lines(app: &App, room: usize) -> Vec<Line<'static>> {
    if app.queued.is_empty() {
        return Vec::new();
    }
    let mut lines: Vec<Line> = app
        .queued
        .iter()
        .take(QUEUE_SHOWN)
        .map(|message| {
            let text = &message.text;
            let first = text.lines().next().unwrap_or_default();
            let more = if text.lines().nth(1).is_some() {
                " …"
            } else {
                ""
            };
            let line = format!("  › {first}{more}");
            Line::styled(truncate(&line, room), theme::fg(MUTED))
        })
        .collect();
    if app.queued.len() > QUEUE_SHOWN {
        let more = app.queued.len() - QUEUE_SHOWN;
        lines.push(Line::styled(
            trf!("    … {more} more", "    … {more} de plus"),
            theme::fg(MUTED),
        ));
    }
    let hint = key_hints(
        &app.keys,
        &[
            (
                KeyAction::Force,
                tr!("to interrupt and send now", "pour interrompre et envoyer"),
            ),
            (KeyAction::Up, tr!("to edit", "pour modifier")),
        ],
    );
    if !hint.is_empty() {
        lines.push(Line::styled(
            truncate(&format!("    {hint}"), room),
            theme::fg(FAINT),
        ));
    }
    lines
}

/// Cells of each of the three steps of the progress bar.
const STEP_CELLS: usize = 4;

/// The progress of a turn that has shown nothing yet, its three steps (the session, the
/// engine's start, the model) on a bar: the steps done in `TEXT`, a light running along
/// the current one, the steps to come `FAINT`.
fn phase_bar(phase: Phase, tick: Option<usize>) -> Vec<Span<'static>> {
    let current = match phase {
        Phase::Preparing => 0,
        Phase::Starting => 1,
        Phase::Model => 2,
    };
    let mut spans = Vec::new();
    for step in 0..3 {
        for cell in 0..STEP_CELLS {
            let style = match step.cmp(&current) {
                std::cmp::Ordering::Less => theme::fg(TEXT),
                std::cmp::Ordering::Equal if tick.is_some_and(|tick| cell == tick % STEP_CELLS) => {
                    theme::bold(STRONG)
                }
                std::cmp::Ordering::Equal if tick.is_none() => theme::fg(TEXT),
                std::cmp::Ordering::Equal => theme::fg(MUTED),
                std::cmp::Ordering::Greater => theme::fg(FAINT),
            };
            let glyph = match step.cmp(&current) {
                std::cmp::Ordering::Greater => "─",
                _ => "━",
            };
            spans.push(Span::styled(glyph, style));
        }
    }
    spans.push(Span::raw(" "));
    spans
}

/// What the running turn does now, as Grok's status line says it: the step running and
/// what it acts on, the reasoning, the answer being written; before any, what the turn
/// waits for (its phase); else the engine at work. With the time since it began, when
/// the conversation dates it.
fn doing_now(app: &App) -> (String, String, Option<std::time::Duration>) {
    let engine = app.engine_name();
    match app.phase {
        Some(Phase::Preparing) => {
            let words = tr!("preparing the session", "préparation de la session");
            return (words.to_owned(), String::new(), None);
        }
        Some(Phase::Starting) => {
            return (
                trf!("starting {engine}", "démarrage de {engine}"),
                String::new(),
                None,
            )
        }
        Some(Phase::Model) => {
            return (
                trf!(
                    "{engine} is waiting for the model",
                    "{engine} attend le modèle"
                ),
                String::new(),
                None,
            )
        }
        None => {}
    }
    for item in app.transcript.items.iter().rev() {
        match item {
            Item::User(_) => break,
            Item::Tool(tool) if tool.status.is_none() => {
                let name = &tool.name;
                return (
                    trf!("Running {name}", "{name} en cours"),
                    tool.target.clone(),
                    tool.started.map(|at| at.elapsed()),
                );
            }
            Item::Reasoning(reasoning) if reasoning.thinking() => {
                let words = match reasoning.family {
                    theme::Family::Codex => tr!("Reasoning…", "Raisonnement…"),
                    _ => tr!("Thinking…", "Réflexion…"),
                };
                return (
                    words.to_owned(),
                    String::new(),
                    reasoning.since.map(|at| at.elapsed()),
                );
            }
            Item::Assistant { live: true, .. } => {
                return (
                    trf!("{engine} is writing", "{engine} écrit"),
                    String::new(),
                    None,
                )
            }
            _ => {}
        }
    }
    (
        trf!("{engine} is working", "{engine} travaille"),
        String::new(),
        None,
    )
}

/// The right of a running turn's status line, as Grok's: the turn's time, the tokens
/// the model sent (`⇣2.86k`) once its engine reported them, then `[stop]`, which stops
/// the turn as esc does.
fn status_right(app: &App) -> Vec<Span<'static>> {
    if !app.busy || !app.cards.is_empty() || !app.questions.is_empty() {
        return Vec::new();
    }
    let took = app.turn_started.map(|at| at.elapsed()).unwrap_or_default();
    let mut spans = vec![Span::styled(
        transcript::duration(took, true),
        theme::fg(HINT),
    )];
    if let Some(tokens) = app.turn_received() {
        spans.push(Span::styled(
            format!(" ⇣{}", short_count(tokens)),
            theme::fg(HINT),
        ));
    }
    spans.push(Span::styled(format!(" {}", stop_label()), theme::fg(HINT)));
    spans
}

fn stop_label() -> &'static str {
    tr!("[stop]", "[arrêt]")
}

/// The status line's left side within `room` columns. `sidebar`: the side panel is shown,
/// and says the engine's rate limit; without it, the status line says it while nothing
/// else is said there.
fn status_line(app: &App, sidebar: bool, below: usize, room: usize) -> Line<'static> {
    if !app.cards.is_empty() || !app.questions.is_empty() {
        return Line::styled(
            tr!("  waiting for your answer", "  en attente de ta réponse"),
            theme::fg(YELLOW),
        );
    }
    if app.shell_waiting() && !app.busy {
        return Line::styled(
            tr!("  shell command in progress…", "  commande shell en cours…"),
            theme::fg(TEXT),
        );
    }
    if let Some(since) = app.compacting_since {
        let seconds = since.elapsed().as_secs();
        return Line::from(vec![
            Span::styled(
                format!("  {} ", SPINNER[app.motion_tick() % SPINNER.len()]),
                theme::fg(TEXT),
            ),
            Span::styled(
                trf!(
                    "compacting context · {seconds} s",
                    "compaction du contexte · {seconds} s"
                ),
                theme::fg(MUTED),
            ),
        ]);
    }
    if app.busy {
        let queued = match app.queued.len() {
            0 => String::new(),
            count => trf!(" · {count} queued", " · {count} en file"),
        };
        let mut spans = vec![Span::styled(
            format!("  {} ", SPINNER[app.motion_tick() % SPINNER.len()]),
            theme::fg(TEXT),
        )];
        if let Some(phase) = app.phase {
            spans.extend(phase_bar(phase, (!app.reduced_motion).then_some(app.tick)));
        }
        let (words, target, since) = doing_now(app);
        let seconds = since.map_or_else(String::new, |since| {
            format!(" {}", transcript::duration(since, true))
        });
        spans.push(Span::styled(words, theme::fg(TEXT)));
        // What the step acts on gives way first on a narrow line.
        let fixed: usize =
            spans.iter().map(Span::width).sum::<usize>() + width(&seconds) + width(&queued);
        if !target.is_empty() && fixed + 2 < room {
            let target = truncate(&target, room - fixed - 1);
            spans.push(Span::styled(format!(" {target}"), theme::fg(HINT)));
        }
        spans.push(Span::styled(seconds, theme::fg(HINT)));
        spans.push(Span::styled(queued, theme::fg(HINT)));
        return Line::from(spans);
    }
    // The limit first: on a narrow line, the scroll hint is what gets cut.
    let mut spans = Vec::new();
    if let (Some(limit), false) = (&app.transcript.limit, sidebar) {
        let color = match limit.contains("rejected") {
            true => RED,
            false => YELLOW,
        };
        spans.push(Span::styled(
            trf!("  limit {limit}", "  limite {limit}"),
            theme::fg(color),
        ));
    }
    if below > 0 {
        spans.push(Span::styled(
            trf!(
                "  ↑ {below} line(s) below · pgdn to go back",
                "  ↑ {below} ligne(s) plus bas · pg suiv pour y revenir"
            ),
            theme::fg(FAINT),
        ));
    }
    Line::from(spans)
}

/// The status line: what the turn does on the left, its time and `[stop]` on the right.
fn status_row(frame: &mut Frame, area: Rect, app: &App, sidebar: bool, below: usize) {
    let right = status_right(app);
    let right_width: usize = right.iter().map(Span::width).sum();
    let room = usize::from(area.width).saturating_sub(right_width + 2);
    let left = status_line(app, sidebar, below, room);
    frame.render_widget(Paragraph::new(left), area);
    if right.is_empty() || right_width + 4 > usize::from(area.width) {
        return;
    }
    frame.render_widget(Paragraph::new(Line::from(right)).right_aligned(), area);
    let stop = width(stop_label()) as u16;
    if app.dialog.is_none() {
        app.drawn.borrow_mut().toolbar.push((
            Area {
                x: area.right() - stop,
                y: area.y,
                width: stop,
                height: 1,
            },
            "stop",
        ));
    }
}

/// `29k`, `2.86k` (`2,86 k` in French), `256k`, `1.2M`: a count of tokens in three
/// figures at most, as Grok writes the context and what was received.
fn short_count(value: u64) -> String {
    let (number, decimals, unit) = match value {
        0..=999 => return value.to_string(),
        1_000..=9_999 => (value as f64 / 1e3, 2, "k"),
        10_000..=999_999 => (value as f64 / 1e3, 0, "k"),
        _ => (value as f64 / 1e6, 2, "M"),
    };
    let text = format!("{number:.decimals$}");
    let text = match text.contains('.') {
        true => text.trim_end_matches('0').trim_end_matches('.').to_owned(),
        false => text,
    };
    match i18n::lang() {
        i18n::Lang::En => format!("{text}{unit}"),
        i18n::Lang::Fr => format!("{} {unit}", text.replace('.', ",")),
    }
}

/// A folder as Grok shortens it: the home folder as `~`, every folder but the last two by
/// its first letter (`~/D/l/sandbox/termorch`).
fn short_folder(folder: &std::path::Path) -> String {
    use std::path::Component;
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .filter(|home| !home.is_empty())
        .map(std::path::PathBuf::from);
    let (start, rest) = match home
        .as_deref()
        .and_then(|home| folder.strip_prefix(home).ok())
    {
        Some(rest) => ("~".to_owned(), rest),
        None => (String::new(), folder),
    };
    let mut parts: Vec<String> = Vec::new();
    let mut root = start;
    for component in rest.components() {
        match component {
            Component::Prefix(prefix) => root.push_str(&prefix.as_os_str().to_string_lossy()),
            Component::RootDir => root.push(std::path::MAIN_SEPARATOR),
            other => parts.push(other.as_os_str().to_string_lossy().into_owned()),
        }
    }
    let kept = parts.len().saturating_sub(2);
    for part in parts.iter_mut().take(kept) {
        // `.config` keeps its dot: `.c`.
        let letters = if part.starts_with('.') { 2 } else { 1 };
        *part = part.chars().take(letters).collect();
    }
    let separator = std::path::MAIN_SEPARATOR.to_string();
    match (root.as_str(), parts.is_empty()) {
        (_, true) => root,
        ("~", false) => format!("~{separator}{}", parts.join(&separator)),
        _ => format!("{root}{}", parts.join(&separator)),
    }
}

thread_local! {
    /// The branch last read and when, by folder: read again two seconds later at most.
    static BRANCH: std::cell::RefCell<Option<(std::path::PathBuf, std::time::Instant, Option<String>)>> =
        const { std::cell::RefCell::new(None) };
}

/// The Git branch of `folder`, or its short commit when detached; `None` outside a
/// repository. Read from `HEAD` (a worktree's `.git` file names its own), at most every two
/// seconds.
fn branch(folder: &std::path::Path) -> Option<String> {
    BRANCH.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some((known, at, branch)) = cache.as_ref() {
            if known == folder && at.elapsed() < std::time::Duration::from_secs(2) {
                return branch.clone();
            }
        }
        let branch = read_branch(folder);
        *cache = Some((
            folder.to_path_buf(),
            std::time::Instant::now(),
            branch.clone(),
        ));
        branch
    })
}

fn read_branch(folder: &std::path::Path) -> Option<String> {
    for at in folder.ancestors() {
        let git = at.join(".git");
        let dir = if git.is_dir() {
            git
        } else if git.is_file() {
            let link = std::fs::read_to_string(&git).ok()?;
            at.join(link.trim().strip_prefix("gitdir:")?.trim())
        } else {
            continue;
        };
        let head = std::fs::read_to_string(dir.join("HEAD")).ok()?;
        let head = head.trim();
        return Some(match head.strip_prefix("ref: refs/heads/") {
            Some(branch) => branch.to_owned(),
            None => head.chars().take(7).collect(),
        });
    }
    None
}

/// The first row, as Grok's: the Git branch in `FAINT`, the folder shortened in `TEXT`
/// and `extra` after it; on the right, the context `29k / 256k` in `STRONG` once known
/// (`YELLOW` from 70 %, `RED` from 90 %), then `│` and `[Sidebar]`, a click away, when
/// `toggle`. The right side goes first when the row is short, then the left is cut.
fn top_row(frame: &mut Frame, area: Rect, app: &App, extra: Vec<Span<'static>>, toggle: bool) {
    if area.height == 0 || area.width == 0 {
        return;
    }
    let mut right: Vec<Span> = Vec::new();
    if let Some(tokens) = app.activity.tokens {
        let color = match app.activity.percent() {
            Some(90..) => RED,
            Some(70..) => YELLOW,
            _ => STRONG,
        };
        let context = match app.activity.window {
            Some(window) => format!("{} / {}", short_count(tokens), short_count(window)),
            None => short_count(tokens),
        };
        right.push(Span::styled(context, theme::fg(color)));
    }
    let label = tr!("[Sidebar]", "[Panneau]");
    if toggle {
        if !right.is_empty() {
            right.push(Span::styled(" │ ", theme::fg(FAINT)));
        }
        right.push(Span::styled(label, theme::fg(HINT)));
    }
    let mut left = Vec::new();
    if let Some(branch) = branch(&app.settings.folder) {
        left.push(Span::styled(format!("{branch} "), theme::fg(FAINT)));
    }
    left.push(Span::styled(
        short_folder(&app.settings.folder),
        theme::fg(TEXT),
    ));
    left.extend(extra);
    let left_width: usize = left.iter().map(Span::width).sum();
    let mut right_width: usize = right.iter().map(Span::width).sum();
    let columns = usize::from(area.width);
    // The right side keeps its place while the folder keeps 24 columns.
    if right_width > 0 && right_width + 2 + left_width.min(24) > columns {
        right.clear();
        right_width = 0;
    }
    let room = columns.saturating_sub(if right_width > 0 { right_width + 2 } else { 0 });
    let text: String = left.iter().map(|span| span.content.as_ref()).collect();
    let line = match left_width > room {
        // Too long: one span, cut, in the folder's colour.
        true => Line::styled(truncate(&text, room), theme::fg(TEXT)),
        false => Line::from(left),
    };
    frame.render_widget(Paragraph::new(line), area);
    if right_width == 0 {
        return;
    }
    frame.render_widget(Paragraph::new(Line::from(right)).right_aligned(), area);
    if toggle && app.dialog.is_none() {
        let wide = width(label) as u16;
        app.drawn.borrow_mut().toolbar.push((
            Area {
                x: area.right() - wide,
                y: area.y,
                width: wide,
                height: 1,
            },
            "sidebar",
        ));
    }
}

fn session(frame: &mut Frame, area: Rect, app: &mut App, sidebar: bool) {
    let area = Rect {
        x: area.x + 1,
        y: area.y + 1,
        width: area.width.saturating_sub(3),
        height: area.height.saturating_sub(1),
    };
    if area.y > 0 {
        let row = Rect::new(area.x, area.y - 1, area.width, 1);
        top_row(frame, row, app, Vec::new(), true);
    }
    // What waits for an answer takes the place of the input, under the conversation: a
    // permission first, then a question of the model, then what to do with a plan.
    let room = usize::from(area.width.saturating_sub(4)).max(1);
    let finding = app.finding();
    let queue = queue_lines(app, usize::from(area.width));
    let status = status_panel(
        app,
        room,
        usize::from(area.height).saturating_sub(queue.len() + 5),
    );
    let card = match (
        status,
        app.cards.front(),
        app.questions.front(),
        app.plan_offer.filter(|_| !finding),
    ) {
        // Asked for by the user, and closed by one key: it comes first.
        (Some(status), _, _, _) => Some(status),
        (None, Some(card), _, _) => Some(card_lines(
            card,
            room,
            usize::from(area.height).saturating_sub(queue.len() + 5),
            app,
        )),
        (None, None, Some(request), _) => Some(question_lines(
            request,
            &mut app.asking,
            room,
            app.questions.len(),
            usize::from(area.height)
                .saturating_sub(queue.len() + 8)
                .max(1),
            &app.keys,
        )),
        (None, None, None, Some(selected)) => Some(plan_lines(selected, room, &app.keys)),
        (None, None, None, None) => None,
    };
    let low = match &card {
        Some(lines) => lines.len() as u16 + 2,
        None if finding => 3,
        None => input_height(app, area.width),
    };
    // A blank row between the status line and the composer, so that neither touches.
    let [talk, waiting, status, activity, bottom] = Layout::vertical([
        Constraint::Min(1),
        Constraint::Length(queue.len() as u16),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(low),
    ])
    .areas(area);
    INPUT_SLOT.set(Some(bottom));
    let below = conversation(frame, talk, app);
    frame.render_widget(Paragraph::new(queue), waiting);
    status_row(frame, status, app, sidebar, below);
    toast(frame, activity, app);
    if below > 0 && app.reading.new_activity && activity.height > 0 {
        let label = tr!(
            "new activity · ↓ back to bottom",
            "nouvelle activité · ↓ retour en bas"
        );
        frame.render_widget(
            Paragraph::new(Line::styled(label, theme::fg(YELLOW))),
            activity,
        );
        app.drawn.borrow_mut().back_to_bottom = Some(Area {
            x: activity.x,
            y: activity.y,
            width: activity.width.min(width(label) as u16),
            height: 1,
        });
    }
    match card {
        Some(lines) => {
            let inner = panel(frame, bottom);
            frame.render_widget(Paragraph::new(lines), inner);
        }
        None => match &app.find {
            Some(find) => find_box(frame, bottom, find),
            None => input(frame, bottom, app),
        },
    }
}

/// A confirmation (`✓ copied`), as Grok's: right-aligned on `row`, the row above the
/// composer, for as long as a footer message stays.
fn toast(frame: &mut Frame, row: Rect, app: &App) {
    let Some(text) = app.toast_text().filter(|_| row.height > 0) else {
        return;
    };
    let text = truncate(&format!("✓ {text}"), usize::from(row.width));
    frame.render_widget(
        Paragraph::new(Line::styled(text, theme::bold(TEXT)).right_aligned()),
        row,
    );
}

fn find_box(frame: &mut Frame, area: Rect, find: &Find) {
    let border = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(theme::on_canvas(BORDER))
        .style(theme::on_canvas(TEXT));
    let inside = border.inner(area);
    frame.render_widget(border, area);
    if inside.height == 0 || inside.width < 5 {
        return;
    }
    let count = if find.total == 0 {
        tr!("no match", "aucun résultat").to_owned()
    } else {
        let (at, total) = (find.selected + 1, find.total);
        trf!("{at} of {total}", "{at} sur {total}")
    };
    let count = truncate(&count, usize::from(inside.width / 2));
    let room = usize::from(inside.width) - width(&count) - 3;
    let (rows, (row, column)) = find.editor.layout(room);
    let field = if find.editor.is_empty() {
        tr!("find in session…", "chercher dans la session…").to_owned()
    } else {
        rows[row].clone()
    };
    let field_style = if find.editor.is_empty() { FAINT } else { TEXT };
    let line = Line::from(vec![
        Span::raw(" "),
        Span::styled(
            pad(&truncate(&field, room), room),
            theme::on_canvas(field_style),
        ),
        Span::styled(format!(" {count} "), theme::on_canvas(MUTED)),
    ]);
    frame.render_widget(Paragraph::new(line), inside);
    frame.set_cursor_position(Position::new(
        inside.x + 1 + column.min(room) as u16,
        inside.y,
    ));
}

fn home(frame: &mut Frame, area: Rect, app: &App) {
    // The branch, the folder and where the task will work, on the first row; what the
    // harness refuses of the folder is said there instead, before the first message.
    let place = match app.settings.placement.as_deref() {
        Some("worktree") => tr!("isolated worktree", "worktree isolé"),
        Some(_) => tr!("in the folder itself", "dans le dossier lui-même"),
        None => "…",
    };
    let first = Rect::new(area.x + 1, area.y, area.width.saturating_sub(3), 1).intersection(area);
    match &app.folder_error {
        Some(error) => frame.render_widget(
            Paragraph::new(Line::styled(
                truncate(error, usize::from(first.width)),
                theme::fg(RED),
            )),
            first,
        ),
        None => {
            let place = Span::styled(format!(" · {place}"), theme::fg(FAINT));
            top_row(frame, first, app, vec![place], false);
        }
    }
    // The input at the bottom, as wide as the screen; /status opens in its place.
    let field_width = area.width.saturating_sub(2);
    let status = status_panel(
        app,
        usize::from(field_width.saturating_sub(4)).max(1),
        usize::from(area.height).saturating_sub(4),
    );
    let height = match &status {
        Some(lines) => lines.len() as u16 + 2,
        None => input_height(app, field_width),
    };
    let field_top = area.bottom().saturating_sub(height).max(area.y + 1);
    let field = Rect::new(area.x + 1, field_top, field_width, height).intersection(area);
    INPUT_SLOT.set(Some(field));
    match status {
        Some(lines) => {
            let inner = panel(frame, field);
            frame.render_widget(Paragraph::new(lines), inner);
        }
        None => input(frame, field, app),
    }
    // The row above the input keeps room for a toast.
    let above = field_top.saturating_sub(area.y + 2);
    card(frame, Rect::new(area.x, area.y + 1, area.width, above), app);
    if field_top > area.y + 1 {
        let row = Rect::new(field.x, field_top - 1, field.width.saturating_sub(1), 1);
        toast(frame, row, app);
    }
}

/// The opening screen's card, centered between the folder row and the input: Bloub on its
/// left, then the name, its version, its tagline and the keys that start something.
/// Bloub goes first when the room is short, then the whole card.
fn card(frame: &mut Frame, area: Rect, app: &App) {
    let card_width = area.width.saturating_sub(4).min(88);
    let mut lines = vec![
        Line::from(vec![
            Span::styled("▌", theme::fg(STRONG)),
            Span::styled("termorcli", theme::bold(STRONG)),
            Span::styled(format!("  {}", env!("CARGO_PKG_VERSION")), theme::fg(HINT)),
        ]),
        Line::styled(
            tr!(
                "a coding agent in your terminal",
                "un agent de code dans ton terminal"
            ),
            theme::fg(MUTED),
        ),
        Line::default(),
    ];
    let actions: Vec<(String, String)> = if app.shell_mode {
        app.keys
            .label(KeyAction::Cancel)
            .map(|key| (tr!("Leave shell", "Quitter le shell").to_owned(), key))
            .into_iter()
            .collect()
    } else {
        let key = |action, label: &str| app.keys.label(action).map(|key| (label.to_owned(), key));
        [
            key(KeyAction::Submit, tr!("Send", "Envoyer")),
            key(KeyAction::Newline, tr!("New line", "Nouvelle ligne")),
            Some((tr!("Commands", "Commandes").to_owned(), "/".to_owned())),
            Some((
                tr!("Resume a session", "Reprendre une session").to_owned(),
                tr!("/resume", "/reprendre").to_owned(),
            )),
            key(KeyAction::Interrupt, tr!("Quit", "Quitter")),
        ]
        .into_iter()
        .flatten()
        .collect()
    };
    // Under `--debug`, where every RPC line of this session is kept.
    let trace = crate::trace::path().map(|path| {
        let path = path.display();
        trf!("debug: trace in {path}", "debug : trace dans {path}")
    });
    let text_rows = lines.len() + actions.len() + trace.as_ref().map_or(0, |_| 2);
    // Inside the border, a column of margin on each side and a row above and below.
    let inner_width = usize::from(card_width.saturating_sub(4));
    let icon_width = icon::SIZE + 3;
    let rows_with_icon = text_rows.max(usize::from(icon::ROWS)) as u16 + 4;
    let with_icon = inner_width >= icon_width + 30 && area.height >= rows_with_icon;
    let card_height = match with_icon {
        true => rows_with_icon,
        false => text_rows as u16 + 4,
    };
    if card_width < 24 || area.height < card_height {
        return;
    }
    let rect = Rect::new(
        area.x + (area.width - card_width) / 2,
        area.y + (area.height - card_height) / 2,
        card_width,
        card_height,
    );
    frame.render_widget(
        Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(theme::fg(BORDER_DIM)),
        rect,
    );
    let mut inside = Rect::new(rect.x + 2, rect.y + 2, card_width - 4, card_height - 4);
    if with_icon {
        let place = Rect::new(inside.x, inside.y, icon::SIZE as u16, icon::ROWS);
        frame.render_widget(Paragraph::new(icon::lines(app.bloub_moves())), place);
        inside.x += icon_width as u16;
        inside.width -= icon_width as u16;
    }
    let room = usize::from(inside.width);
    for (label, key) in actions {
        let key = truncate(&key, room / 2);
        let label = truncate(&label, room.saturating_sub(width(&key) + 1));
        lines.push(Line::from(vec![
            Span::styled(pad(&label, room - width(&key)), theme::bold(STRONG)),
            Span::styled(key, theme::bold(TEXT)),
        ]));
    }
    if let Some(trace) = trace {
        lines.push(Line::default());
        lines.push(Line::styled(truncate(&trace, room), theme::fg(YELLOW)));
    }
    frame.render_widget(Paragraph::new(lines), inside);
}

/// A label in `HINT` and its value in `color`.
fn pair(label: &str, value: &str, room: usize, color: Color) -> Line<'static> {
    Line::from(vec![
        Span::styled(pad(label, 9), theme::fg(HINT)),
        Span::styled(truncate(value, room.saturating_sub(9)), theme::fg(color)),
    ])
}

/// The sidebar's Context section, as OpenCode shows it: the tokens of the context, the
/// share of the model's window they fill, what the task cost, then the tool calls it made.
/// A value not known yet is 0, until the harness says more (live, as the turn goes).
fn context_lines(app: &App) -> Vec<Line<'static>> {
    let known = &app.activity;
    let value = |text: String, unit: String| {
        Line::from(vec![
            Span::styled(text, theme::fg(STRONG)),
            Span::styled(unit, theme::fg(HINT)),
        ])
    };
    let percent = known.percent().unwrap_or(0);
    // A window filling up: yellow from 70 %, red from 90 %.
    let percent_color = match percent {
        90.. => RED,
        70.. => YELLOW,
        _ => STRONG,
    };
    let percent = match i18n::lang() {
        i18n::Lang::En => format!("{percent}%"),
        i18n::Lang::Fr => format!("{percent} %"),
    };
    vec![
        Line::styled(tr!("Context", "Contexte").to_owned(), theme::bold(TEXT)),
        value(
            activity::count(known.tokens.unwrap_or(0)),
            tr!(" tokens", " jetons").to_owned(),
        ),
        Line::from(vec![
            Span::styled(percent, theme::fg(percent_color)),
            Span::styled(tr!(" used", " utilisés").to_owned(), theme::fg(HINT)),
        ]),
        value(
            activity::dollars(known.usd.unwrap_or(0.0)),
            tr!(" spent", " dépensés").to_owned(),
        ),
        Line::from(vec![
            // Longer than the 9 columns of the other labels: two spaces, then the count.
            Span::styled(
                format!("{}  ", tr!("Tools Used", "Outils utilisés")),
                theme::fg(HINT),
            ),
            Span::styled(known.tools.unwrap_or(0).to_string(), theme::fg(STRONG)),
        ]),
    ]
}

/// Rows of the side panel for why the sandbox confines partially.
const REASON_ROWS: usize = 5;

fn sidebar(frame: &mut Frame, area: Rect, app: &App) {
    let block = Block::new()
        .borders(Borders::LEFT)
        .border_style(theme::fg(BORDER_DIM));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let inner = Rect {
        x: inner.x + 2,
        y: inner.y + 1,
        width: inner.width.saturating_sub(3),
        height: inner.height.saturating_sub(1),
    };
    let room = usize::from(inner.width);
    let heading = |text: &str| Line::styled(text.to_owned(), theme::bold(TEXT));
    let title = wrap(
        app.title
            .as_deref()
            .unwrap_or(tr!("New session", "Nouvelle session")),
        room,
    );
    let mut lines: Vec<Line> = title
        .iter()
        .take(3)
        .map(|line| Line::styled(line.clone(), theme::bold(STRONG)))
        .collect();
    let folder = app.settings.folder.file_name().map_or_else(
        || app.settings.folder.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    let asked = !app.cards.is_empty() || !app.questions.is_empty();
    let running = app.busy || app.compacting_since.is_some();
    let (state, state_color) = match (app.lost, asked, running) {
        (true, _, _) => (tr!("stopped", "arrêté"), RED),
        (_, true, _) => (tr!("waiting for you", "attend ta réponse"), YELLOW),
        (_, _, true) => (tr!("running", "en cours"), CYAN),
        _ => (tr!("ready", "prêt"), GREEN),
    };
    let (place, place_color) = match app.settings.placement.as_deref() {
        Some("worktree") => (tr!("isolated worktree", "worktree isolé"), GREEN),
        Some(_) => (tr!("folder", "dossier"), STRONG),
        None => ("…", STRONG),
    };
    lines.extend([
        Line::default(),
        heading("Session"),
        pair(tr!("Folder", "Dossier"), &folder, room, STRONG),
        pair(
            tr!("Engine", "Moteur"),
            &app.engine_name(),
            room,
            app.family().color(),
        ),
        pair(tr!("Model", "Modèle"), &app.model_name(), room, BLUE),
        pair(
            "Effort",
            &app.effort_name().unwrap_or_else(|| "…".to_owned()),
            room,
            BLUE,
        ),
        match app.settings.mode.as_str() {
            BYPASS => Line::from(vec![
                Span::styled(pad("Mode", 9), theme::fg(HINT)),
                Span::styled(
                    truncate(
                        tr!("bypass (kernel unsandboxed)", "bypass (noyau hors sandbox)"),
                        room.saturating_sub(9),
                    ),
                    theme::bold(RED),
                ),
            ]),
            PLAN => Line::from(vec![
                Span::styled(pad("Mode", 9), theme::fg(HINT)),
                Span::styled(
                    truncate(tr!("plan", "plan"), room.saturating_sub(9)),
                    theme::fg(theme::PLAN),
                ),
            ]),
            "auto" => pair("Mode", "auto", room, theme::AUTO_REVIEW),
            mode => pair("Mode", mode, room, STRONG),
        },
        pair(tr!("Place", "Lieu"), place, room, place_color),
        pair(tr!("State", "État"), state, room, state_color),
    ]);
    // The engine's last rate limit, under the state: a warning in yellow, a refusal in red.
    if let Some(limit) = &app.transcript.limit {
        let color = match limit.contains("rejected") {
            true => RED,
            false => YELLOW,
        };
        lines.push(pair(tr!("Limit", "Limite"), limit, room, color));
    }
    lines.push(Line::default());
    lines.extend(context_lines(app));
    // The engine's own task list, as Claude Code keeps it in view: the last one it set.
    let todos = &app.transcript.todos;
    if !todos.is_empty() {
        let done = todos
            .iter()
            .filter(|todo| todo.state == transcript::TodoState::Done)
            .count();
        lines.extend([
            Line::default(),
            Line::from(vec![
                Span::styled(tr!("Tasks", "Tâches").to_owned(), theme::bold(TEXT)),
                Span::styled(format!("  {done}/{}", todos.len()), theme::fg(FAINT)),
            ]),
        ]);
        lines.extend(todos.iter().map(|todo| transcript::todo_row(todo, 0, room)));
    }
    lines.extend([Line::default(), heading(tr!("Changes", "Changements"))]);
    if app.changes.is_empty() {
        lines.push(Line::styled(
            tr!("none yet", "aucun pour l’instant"),
            theme::fg(FAINT),
        ));
    }
    // A short panel: a three-row title gives up its last row, so that a changed file or
    // the counter keeps one above the smallest foot (harness, sandbox).
    if title.len() >= 3
        && !app.changes.is_empty()
        && lines.len() + 1 + 2 > usize::from(inner.height)
    {
        lines.remove(2);
        lines[1] = Line::styled(
            truncate(&format!("{} …", title[1]), room),
            theme::bold(STRONG),
        );
    }
    let mut about = vec![truncate(
        &format!("harness {}", app.harness_version.as_deref().unwrap_or("…")),
        room,
    )];
    let sandbox = match app.status["sandbox"].is_string() {
        true => crate::doctor::sandbox_line(&app.status),
        false => "…".to_owned(),
    };
    // On one row when the panel is short: the sections above and a row of the changed
    // files come first, the foot never grows over them.
    let label = format!("sandbox {sandbox}");
    let rows_above = lines.len() + usize::from(!app.changes.is_empty());
    let room_below = usize::from(inner.height).saturating_sub(rows_above);
    let wrapped = wrap(&label, room);
    match about.len() + wrapped.len() > room_below {
        true => about.push(truncate(&label, room)),
        false => about.extend(wrapped),
    }
    // Why it confines partially: its first rows here, as many as the panel leaves
    // above the foot (the sections above and a row of the changed files first), all
    // of it in /doctor.
    if let Some(reason) = crate::doctor::sandbox_reason(&app.status) {
        let pointer = tr!("all of it: /doctor", "en entier : /doctor").to_owned();
        let reserved = lines.len() + about.len() + usize::from(!app.changes.is_empty());
        let fits = usize::from(inner.height)
            .saturating_sub(reserved)
            .min(REASON_ROWS + 1);
        let rows = wrap(&reason, room);
        if rows.len() <= fits {
            about.extend(rows);
        } else if fits > 0 {
            let kept = fits - 1;
            about.extend(rows[..kept.saturating_sub(1)].iter().cloned());
            if kept > 0 {
                about.push(truncate(&format!("{} …", rows[kept - 1]), room));
            }
            about.push(pointer);
        }
    }
    // The rows left above the foot of the panel, as tall as the sandbox and its reason
    // make it: the changed files, then « … more » when they do not all fit, then
    // « /apply ». What has no row left is not drawn, rather than drawn under the foot.
    let free = usize::from(inner.height).saturating_sub(lines.len() + about.len());
    // « /apply » only below a changed file or the counter, never in their place.
    let apply = !app.changes.is_empty()
        && app.settings.placement.as_deref() == Some("worktree")
        && free > 1;
    let rows = free - usize::from(apply);
    let shown = match app.changes.len() <= rows {
        true => app.changes.len(),
        false => rows.saturating_sub(1),
    };
    for change in app.changes.iter().take(shown) {
        app.drawn.borrow_mut().changed_files.push((
            Area {
                x: inner.x,
                y: inner.y + lines.len() as u16,
                width: inner.width,
                height: 1,
            },
            change.path.clone(),
        ));
        let (added, removed) = (format!(" +{}", change.add), format!(" −{}", change.del));
        let counts = width(&added) + width(&removed);
        let color = match change.status.as_str() {
            "A" => GREEN,
            "D" => RED,
            _ => ORANGE,
        };
        lines.push(Line::from(vec![
            Span::styled(format!("{} ", change.status), theme::fg(color)),
            Span::styled(
                truncate(&change.path, room.saturating_sub(2 + counts)),
                theme::fg(TEXT),
            ),
            Span::styled(added, theme::fg(GREEN)),
            Span::styled(removed, theme::fg(RED)),
        ]));
    }
    if app.changes.len() > shown && rows > 0 {
        let more = app.changes.len() - shown;
        lines.push(Line::styled(
            trf!("… {more} more", "… {more} de plus"),
            theme::fg(FAINT),
        ));
    }
    if apply {
        lines.push(Line::styled(
            tr!("/apply to bring them over", "/appliquer pour les reporter"),
            theme::fg(FAINT),
        ));
    }
    frame.render_widget(Paragraph::new(lines), inner);
    let height = (about.len() as u16).min(inner.height);
    let foot = Rect {
        y: inner.y + inner.height.saturating_sub(height),
        height,
        ..inner
    };
    // Each row as wide as the panel: what the sections above left under it is covered.
    let about: Vec<Line> = about
        .into_iter()
        .map(|row| Line::styled(pad(&row, room), theme::fg(FAINT)))
        .collect();
    frame.render_widget(Paragraph::new(about), foot);
}

/// The footer, as Grok's: the keys that matter in the state the screen is in, as
/// `Key:action  │  Key:action`. A message wins: a link's address under the mouse, a
/// second quit to confirm, then what the footer has to say (a confirmation is a toast).
fn footer(frame: &mut Frame, area: Rect, app: &App) {
    let area = Rect {
        x: area.x + 1,
        width: area.width.saturating_sub(2),
        ..area
    };
    let room = usize::from(area.width);
    let hovered = app.drawn.borrow().hovered.clone();
    let line = if let Some(url) = hovered {
        let text = trf!("ctrl+click opens {url}", "ctrl+clic ouvre {url}");
        Line::styled(truncate(&text, room), theme::fg(LINK))
    } else if app.quit_pending() {
        let key = app
            .keys
            .label(KeyAction::Interrupt)
            .map_or_else(String::new, |key| hint_key(&key));
        let again = tr!("press again to quit", "appuie encore pour quitter");
        hint_bar(&[(key, again.to_owned())], room)
    } else if let Some(text) = app.flash_text().filter(|_| app.toast_text().is_none()) {
        Line::styled(truncate(text, room), theme::fg(STRONG))
    } else {
        hint_bar(&state_hints(app), room)
    };
    frame.render_widget(Paragraph::new(line), area);
}

/// The keys the footer offers, by what the screen is in: a menu or a dialog, a card, a
/// question, a plan to decide, a search, the shell, a running turn, a draft, or nothing
/// typed yet. Messages in line are counted first.
fn state_hints(app: &App) -> Vec<Hint> {
    let keys = &app.keys;
    let key = |action, what: &str| hint(keys, action, what);
    let arrows = vertical_keys(keys);
    let nav = |what: &str| (!arrows.is_empty()).then(|| (arrows.clone(), what.to_owned()));
    // The card reads its keys as they are, whatever the key map says.
    let literal = |key: &str, what: &str| Some((key.to_owned(), what.to_owned()));
    let mut hints: Vec<Option<Hint>> = Vec::new();
    let queued = app.queued.len();
    if queued > 0 {
        hints.push(Some((
            String::new(),
            trf!("{queued} queued", "{queued} en file"),
        )));
    }
    let close = tr!("close", "fermer");
    let choose = tr!("choose", "choisir");
    let confirm = tr!("confirm", "valider");
    match &app.dialog {
        Some(Dialog::Picker(picker)) if picker.inline => hints.extend([
            nav(tr!("move", "déplacer")),
            key(KeyAction::Complete, tr!("complete", "compléter")),
            key(KeyAction::Submit, choose),
            key(KeyAction::Cancel, close),
        ]),
        Some(Dialog::Picker(_)) => hints.extend([
            nav(tr!("move", "déplacer")),
            key(KeyAction::Submit, choose),
            key(KeyAction::Cancel, close),
        ]),
        Some(_) => hints.push(key(KeyAction::Cancel, close)),
        None if !app.cards.is_empty() => hints.extend([
            literal("Tab", tr!("next answer", "réponse suivante")),
            literal(tr!("Enter", "Entrée"), confirm),
            literal(tr!("Esc", "Échap"), tr!("deny", "refuser")),
        ]),
        None if !app.questions.is_empty() => hints.extend([
            nav(choose),
            key(KeyAction::Submit, confirm),
            key(KeyAction::Cancel, tr!("skip", "passer")),
        ]),
        None if app.plan_offer.is_some() => hints.extend([
            nav(choose),
            key(KeyAction::Submit, confirm),
            key(KeyAction::Cancel, tr!("keep planning", "continuer le plan")),
        ]),
        None if app.find.is_some() => hints.extend([
            key(KeyAction::Submit, tr!("next match", "résultat suivant")),
            key(KeyAction::Cancel, close),
        ]),
        None if app.shell_mode => hints.extend([
            key(KeyAction::Submit, tr!("run", "exécuter")),
            key(KeyAction::Cancel, tr!("leave shell", "quitter le shell")),
        ]),
        None if app.busy || app.halting => {
            hints.push(key(KeyAction::Cancel, tr!("interrupt", "interrompre")));
            if !app.editor.is_empty() {
                let enter = match app.composer_steers() {
                    true => tr!("steer turn", "orienter le tour"),
                    false => tr!("queue", "mettre en file"),
                };
                hints.push(key(KeyAction::Submit, enter));
                hints.push(key(
                    KeyAction::Force,
                    tr!("interrupt and send", "interrompre et envoyer"),
                ));
            }
            hints.push(key(KeyAction::Details, tr!("tools", "outils")));
        }
        None if !app.editor.is_empty() => hints.extend([
            key(KeyAction::Submit, tr!("send", "envoyer")),
            key(KeyAction::Newline, tr!("new line", "nouvelle ligne")),
            key(KeyAction::Editor, tr!("editor", "éditeur")),
            key(KeyAction::Commands, tr!("commands", "commandes")),
        ]),
        None => hints.extend([
            key(KeyAction::Plan, "plan"),
            key(KeyAction::Commands, tr!("commands", "commandes")),
            key(KeyAction::Details, tr!("tools", "outils")),
            key(KeyAction::Interrupt, tr!("quit", "quitter")),
        ]),
    }
    hints.into_iter().flatten().collect()
}

thread_local! {
    /// Where the input of this frame is (or the card in its place): a dialog opens there.
    static INPUT_SLOT: std::cell::Cell<Option<Rect>> = const { std::cell::Cell::new(None) };
}

/// A dialog's box. It opens in the input's place, as wide as it: from the input's first row
/// down, moved up when the screen ends before it does, so that in a session it stands on
/// the footer and on the opening screen it leaves the name above it. A screen without an
/// input (the list of sessions) gets it a fifth down, centered, up to `most` columns.
fn overlay(frame: &mut Frame, area: Rect, most: u16, height: u16, title: &str) -> Rect {
    let rect = match INPUT_SLOT.get() {
        Some(slot) => {
            let last = area.bottom().saturating_sub(1);
            let top = slot.y.min(last.saturating_sub(height)).max(area.y);
            Rect::new(slot.x, top, slot.width, height)
        }
        None => {
            let box_width = area.width.saturating_sub(4).min(most);
            Rect::new(
                area.x + (area.width.saturating_sub(box_width)) / 2,
                area.y + area.height / 5,
                box_width,
                height,
            )
        }
    }
    .intersection(area);
    frame.render_widget(Clear, rect);
    let block = Block::bordered()
        .border_style(theme::on_surface(BORDER_DIM))
        .title(Span::styled(
            format!(" {title} "),
            theme::bold(STRONG).bg(theme::color(SURFACE)),
        ))
        .style(theme::on_surface(TEXT));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    Rect {
        x: inner.x + 1,
        width: inner.width.saturating_sub(2),
        ..inner
    }
}

fn confirm_undo_box(frame: &mut Frame, area: Rect, keys: &Keys) {
    let inner = overlay(
        frame,
        area,
        66,
        8,
        tr!("Undo last turn", "Annuler le dernier tour"),
    );
    frame.render_widget(
        Paragraph::new(vec![
            Line::styled(
                tr!(
                    "The task’s files go back to their state before this turn and the kernel restarts.",
                    "Les fichiers de la tâche retrouvent leur état d’avant ce tour et le noyau redémarre."
                ),
                theme::on_surface(TEXT),
            ),
            Line::default(),
            Line::styled(
                key_hints(keys, &[
                    (KeyAction::Submit, tr!("undo", "annuler le tour")),
                    (KeyAction::Cancel, tr!("cancel", "fermer")),
                ]),
                theme::on_surface(FAINT),
            ),
        ])
        .wrap(ratatui::widgets::Wrap { trim: true }),
        inner,
    );
}

fn picker_box(frame: &mut Frame, area: Rect, picker: &Picker, app: &App) {
    let keys = &app.keys;
    let visible = picker.visible();
    let rows = visible.len().clamp(1, 12);
    let inner = overlay(frame, area, 66, rows as u16 + 6, picker.title);
    let room = usize::from(inner.width);
    let mut lines = vec![
        Line::from(vec![
            Span::styled("› ", theme::on_surface(TEXT)),
            match picker.filter.is_empty() {
                true if picker.kind == PickerKind::ReviewCustom => {
                    Span::styled(tr!("instructions…", "consignes…"), theme::on_surface(FAINT))
                }
                true => Span::styled(tr!("filter…", "filtrer…"), theme::on_surface(FAINT)),
                false => Span::styled(picker.filter.clone(), theme::on_surface(TEXT)),
            },
        ]),
        Line::default(),
    ];
    if visible.is_empty() {
        let empty = match (picker.choices.is_empty(), picker.empty) {
            (true, Some(empty)) => empty,
            _ => tr!("no result", "aucun résultat"),
        };
        lines.push(Line::styled(
            truncate(empty, room),
            theme::on_surface(FAINT),
        ));
    }
    let first = (picker.selected + 1).saturating_sub(rows);
    for (at, choice) in visible.iter().enumerate().skip(first).take(rows) {
        let hint_room = if picker.kind == PickerKind::Mode {
            room.saturating_sub(width(&choice.label) + 3)
        } else {
            room / 2
        };
        let hint = truncate(&choice.hint, hint_room);
        let marked;
        let label = if choice.favorite {
            marked = format!("◆ {}", choice.label);
            &marked
        } else {
            &choice.label
        };
        let label = truncate(label, room.saturating_sub(width(&hint) + 3));
        let gap = room.saturating_sub(width(&label) + width(&hint) + 2);
        let (main, aside): (Style, Style) = match at == picker.selected {
            true => (theme::selected(), theme::selected()),
            false => (theme::on_surface(TEXT), theme::on_surface(MUTED)),
        };
        lines.push(Line::from(vec![
            Span::styled(format!(" {label}{}", " ".repeat(gap)), main),
            Span::styled(format!("{hint} "), aside),
        ]));
    }
    // What leaves the list: back to the palette for a list it opened.
    let review = matches!(
        picker.kind,
        PickerKind::ReviewCustom | PickerKind::ReviewBase | PickerKind::ReviewCommit
    );
    let nav = if picker.kind == PickerKind::ReviewCustom {
        String::new()
    } else {
        vertical_keys(keys)
    };
    let mut hints = vec![
        (
            KeyAction::Submit,
            if review {
                tr!("review", "lancer la revue")
            } else {
                tr!("choose", "choisir")
            },
        ),
        (
            KeyAction::Cancel,
            if picker.back || review {
                tr!("back", "retour")
            } else {
                tr!("close", "fermer")
            },
        ),
    ];
    if picker.kind == PickerKind::Model {
        hints.insert(1, (KeyAction::ModelFavorite, tr!("favorite", "favori")));
    }
    if picker.kind == PickerKind::Agents
        && picker
            .chosen()
            .is_some_and(|choice| app.agent_interrupt_target(&choice.id).is_some())
    {
        hints.insert(1, (KeyAction::AgentInterrupt, tr!("stop", "arrêter")));
    }
    let choices = key_hints(keys, &hints);
    let keys = [
        (!nav.is_empty()).then(|| trf!("{nav} move", "{nav} déplacer")),
        (!choices.is_empty()).then_some(choices),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ");
    lines.push(Line::default());
    lines.push(Line::styled(
        truncate(&keys, room),
        theme::on_surface(FAINT),
    ));
    frame.render_widget(Paragraph::new(lines), inner);
    frame.set_cursor_position(Position::new(
        inner.x + 2 + width(&picker.filter) as u16,
        inner.y,
    ));
}

/// `label` among `options`, the chosen one marked.
fn options(label: &str, choices: &[&str], chosen: usize) -> Vec<Span<'static>> {
    let mut spans = vec![Span::styled(format!("{label} "), theme::fg(MUTED))];
    for (at, choice) in choices.iter().enumerate() {
        spans.push(match at == chosen {
            true => Span::styled(format!(" {choice} "), theme::selected()),
            false => Span::styled(format!(" {choice} "), theme::fg(MUTED)),
        });
    }
    spans.push(Span::raw("    "));
    spans
}

/// The whole terminal for `termorcli resume`: the filters, what is typed, the sessions with
/// how long ago they ran, and the keys.
fn sessions_screen(frame: &mut Frame, area: Rect, app: &App, picker: &Picker) {
    let can_archive = app.daemon_session_metadata();
    let [head, list, foot] = Layout::vertical([
        Constraint::Length(5),
        Constraint::Min(1),
        Constraint::Length(2 + u16::from(can_archive)),
    ])
    .areas(area);
    let mut filters = options(
        tr!("Folder:", "Dossier :"),
        &[tr!("this folder", "ce dossier"), tr!("all", "tous")],
        usize::from(app.sessions_all),
    );
    filters.extend(options(
        tr!("Sort:", "Tri :"),
        &[
            tr!("last message", "dernier message"),
            tr!("creation", "création"),
        ],
        usize::from(app.sessions_by_created),
    ));
    if can_archive {
        filters.extend(options(
            tr!("Show:", "Afficher :"),
            &[tr!("active", "actives"), tr!("archived", "archivées")],
            usize::from(app.sessions_archived),
        ));
    }
    let typed = match picker.filter.is_empty() {
        true => Span::styled(
            tr!("type to search…", "tape pour chercher…"),
            theme::fg(FAINT),
        ),
        false => Span::styled(picker.filter.clone(), theme::fg(TEXT)),
    };
    frame.render_widget(
        Paragraph::new(vec![
            Line::from(vec![
                Span::styled("▌", theme::fg(STRONG)),
                Span::styled(
                    tr!("Resume a session", "Reprendre une session"),
                    theme::bold(TEXT),
                ),
            ]),
            Line::default(),
            Line::from(filters),
            Line::default(),
            Line::from(vec![Span::styled("› ", theme::fg(TEXT)), typed]),
        ]),
        Rect {
            x: head.x + 1,
            width: head.width.saturating_sub(2),
            ..head
        },
    );
    frame.set_cursor_position(Position::new(
        head.x + 3 + width(&picker.filter) as u16,
        head.y + 4,
    ));

    let visible = picker.visible();
    let room = usize::from(list.width.saturating_sub(2));
    let rows = usize::from(list.height.saturating_sub(1)).max(1);
    let preview_state = app.session_preview.as_ref().and_then(|(id, preview)| {
        visible
            .get(picker.selected)
            .filter(|choice| &choice.id == id)
            .map(|_| preview)
    });
    let preview = preview_state.map_or_else(Vec::new, |preview| {
        let line = |text| Line::styled(text, theme::fg(MUTED));
        match preview {
            sessions::Preview::Loading => vec![line(
                tr!(
                    "  reading recent exchanges…",
                    "  lecture des échanges récents…"
                )
                .to_owned(),
            )],
            sessions::Preview::Loaded(exchanges) if exchanges.is_empty() => {
                vec![line(tr!("  no exchanges", "  aucun échange").to_owned())]
            }
            sessions::Preview::Loaded(exchanges) => exchanges
                .iter()
                .map(|(user, excerpt)| {
                    let role = if *user {
                        tr!("You", "Toi")
                    } else {
                        tr!("Assistant", "Assistant")
                    };
                    line(truncate(&format!("  {role}: {excerpt}"), room))
                })
                .collect(),
            sessions::Preview::Error(error) => {
                vec![Line::styled(truncate(error, room), theme::fg(RED))]
            }
        }
    });
    let preview_rows = preview.len().min(rows.saturating_sub(2));
    let status_rows = usize::from(app.sessions_loading)
        + usize::from(app.sessions_error.is_some())
        + usize::from(app.flash_text().is_some());
    let rows = rows.saturating_sub(preview_rows + status_rows).max(1);
    let first = (picker.selected + 1).saturating_sub(rows);
    let now = sessions::now_ms();
    let mut lines = vec![Line::default()];
    if visible.is_empty() && status_rows == 0 {
        lines.push(Line::styled(
            match (app.sessions.is_empty(), app.sessions_all) {
                (true, false) => tr!(
                    " no session in this folder · tab for every folder",
                    " aucune session dans ce dossier · tab pour tous les dossiers"
                ),
                (true, true) => tr!(" no session to resume", " aucune session à reprendre"),
                (false, _) => tr!(" no session matches", " aucune session ne correspond"),
            },
            theme::fg(FAINT),
        ));
    }
    for (at, choice) in visible.iter().enumerate().skip(first).take(rows) {
        let past = app.sessions.iter().find(|past| past.id == choice.id);
        let at_ms = past.map_or(0, |past| match app.sessions_by_created {
            true => past.created_ms,
            false => past.at_ms,
        });
        let when = pad(&sessions::ago(at_ms, now), 16);
        let folder = match app.sessions_all {
            true => format!("  {}", choice.hint),
            false => String::new(),
        };
        let title_room = room.saturating_sub(width(&when) + width(&folder) + 2);
        let title = truncate(&choice.label, title_room);
        let gap = " ".repeat(title_room.saturating_sub(width(&title)));
        let (main, aside) = match at == picker.selected {
            true => (theme::selected(), theme::selected()),
            false => (theme::fg(TEXT), theme::fg(MUTED)),
        };
        lines.push(Line::from(vec![
            Span::styled(format!(" {when}"), aside),
            Span::styled(format!("{title}{gap}"), main),
            Span::styled(format!("{folder} "), aside),
        ]));
        if at == picker.selected {
            lines.extend(preview.iter().skip(preview.len() - preview_rows).cloned());
        }
    }
    if app.sessions_loading {
        lines.push(Line::styled(
            tr!(
                " reading older sessions…",
                " lecture des sessions précédentes…"
            ),
            theme::fg(FAINT),
        ));
    }
    if let Some(error) = &app.sessions_error {
        lines.push(Line::styled(truncate(error, room), theme::fg(RED)));
    }
    if let Some(message) = app.flash_text() {
        lines.push(Line::styled(truncate(message, room), theme::fg(STRONG)));
    }
    frame.render_widget(
        Paragraph::new(lines),
        Rect {
            x: list.x + 1,
            width: list.width.saturating_sub(2),
            ..list
        },
    );

    let count = match visible.len() {
        0 => "0 / 0".to_owned(),
        total => format!("{} / {total}", picker.selected + 1),
    };
    let keys = key_hints(
        &app.keys,
        &[
            (KeyAction::Submit, tr!("resume", "reprendre")),
            (KeyAction::SessionPreview, tr!("preview", "aperçu")),
            (KeyAction::SessionRename, tr!("rename", "renommer")),
            (KeyAction::SessionFolders, tr!("folders", "dossiers")),
            (KeyAction::SessionSort, tr!("sort", "tri")),
            (KeyAction::Cancel, tr!("close", "fermer")),
            (KeyAction::Interrupt, tr!("quit", "quitter")),
        ],
    );
    let keys_room = usize::from(foot.width).saturating_sub(width(&count) + 4);
    let mut keys = vec![
        Line::styled("─".repeat(usize::from(foot.width)), theme::fg(FAINT)),
        Line::styled(format!(" {}", truncate(&keys, keys_room)), theme::fg(MUTED)),
    ];
    if can_archive {
        let archive_keys = key_hints(
            &app.keys,
            &[
                (
                    KeyAction::SessionArchiveFilter,
                    if app.sessions_archived {
                        tr!("show active", "voir les actives")
                    } else {
                        tr!("show archived", "voir les archives")
                    },
                ),
                (
                    KeyAction::SessionArchiveToggle,
                    if app.sessions_archived {
                        tr!("restore", "restaurer")
                    } else {
                        tr!("archive", "archiver")
                    },
                ),
            ],
        );
        keys.push(Line::styled(format!(" {archive_keys}"), theme::fg(MUTED)));
    }
    frame.render_widget(Paragraph::new(keys), foot);
    frame.render_widget(
        Paragraph::new(Line::styled(format!("{count} "), theme::fg(FAINT)).right_aligned()),
        Rect {
            y: foot.y + 1,
            height: 1,
            ..foot
        },
    );
}

/// A sign-in to a provider: its page in the browser and the code it may give, or the
/// API key to paste, never shown.
fn confirm_box(frame: &mut Frame, area: Rect, title: &str, message: &str, keys: &Keys) {
    let room = usize::from(area.width.saturating_sub(4).min(66).saturating_sub(4));
    let mut lines: Vec<_> = wrap(message, room)
        .into_iter()
        .map(|line| Line::styled(line, theme::on_surface(TEXT)))
        .collect();
    let inner = overlay(
        frame,
        area,
        66,
        (lines.len() + 4).min(usize::from(area.height)) as u16,
        title,
    );
    let hint = key_hints(
        keys,
        &[
            (KeyAction::Submit, tr!("confirm", "confirmer")),
            (KeyAction::Cancel, tr!("cancel", "annuler")),
        ],
    );
    lines.truncate(usize::from(inner.height.saturating_sub(2)));
    lines.push(Line::default());
    lines.push(Line::styled(hint, theme::on_surface(FAINT)));
    frame.render_widget(Paragraph::new(lines), inner);
}

fn line_input_box(
    frame: &mut Frame,
    area: Rect,
    input: &super::editor::Editor,
    error: Option<&str>,
    keys: &Keys,
    title: &str,
    submit: &str,
) {
    let inner = overlay(frame, area, 66, 6, title);
    let room = usize::from(inner.width.saturating_sub(2));
    let before = input.split().0;
    let skip = width(before).saturating_sub(room.saturating_sub(1));
    let mut skipped = 0;
    let start = input
        .text()
        .char_indices()
        .find_map(|(at, ch)| {
            if skipped >= skip {
                return Some(at);
            }
            skipped += ch.width().unwrap_or(0);
            None
        })
        .unwrap_or(input.text().len());
    let shown = truncate(&input.text()[start..], room);
    let cursor = width(before).saturating_sub(skipped) as u16;
    let lines = vec![
        Line::from(vec![
            Span::styled("› ", theme::on_surface(TEXT)),
            Span::styled(shown, theme::on_surface(TEXT)),
        ]),
        Line::styled(
            truncate(error.unwrap_or_default(), room),
            theme::on_surface(RED),
        ),
        Line::styled(
            truncate(
                &key_hints(
                    keys,
                    &[
                        (KeyAction::Submit, submit),
                        (KeyAction::Cancel, tr!("cancel", "annuler")),
                    ],
                ),
                room,
            ),
            theme::on_surface(FAINT),
        ),
    ];
    frame.render_widget(Paragraph::new(lines), inner);
    if room > 0 {
        frame.set_cursor_position(Position::new(inner.x + 2 + cursor, inner.y));
    }
}

fn sign_in_box(
    frame: &mut Frame,
    area: Rect,
    sign_in: &SignIn,
    hover: Option<&LinkArea>,
    drawn: &std::cell::RefCell<super::app::Drawn>,
    keys: &Keys,
) {
    // The rows the link takes, as `(row among the lines, columns)`.
    let mut link_rows: Vec<(usize, usize)> = Vec::new();
    let room = usize::from(area.width.saturating_sub(8).min(66)).max(1);
    let say = |text: &str, colour| -> Vec<Line<'static>> {
        wrap(text, room)
            .into_iter()
            .map(|line| Line::styled(line, theme::on_surface(colour)))
            .collect()
    };
    let mut lines = Vec::new();
    let copy_key = keys.label(KeyAction::Yank);
    let prompt = match &sign_in.kind {
        // A sign-in that ended: nothing to wait for, open or type any more; its error and
        // how to leave or try again.
        SignInKind::Browser { .. } if sign_in.ended => None,
        // A sign-in by device code (ChatGPT on Linux): no browser opens, the page is opened
        // by hand on any device and the code typed there, the code alone on its row.
        SignInKind::Browser { .. } if sign_in.device.is_some() => {
            if let Some(device) = &sign_in.device {
                let (url, code) = (&device.url, &device.code);
                lines.extend(say(
                    &trf!(
                        "Open {url} and type the code {code}",
                        "Ouvre {url} et saisis le code {code}"
                    ),
                    TEXT,
                ));
                lines.push(Line::default());
                lines.push(Line::styled(
                    format!("  {code}"),
                    theme::on_surface(STRONG).add_modifier(Modifier::BOLD),
                ));
                lines.push(Line::default());
                let completion = tr!(
                    "the sign-in ends here by itself",
                    "la connexion se termine ici d’elle-même"
                );
                let hint = copy_key.as_ref().map_or_else(
                    || completion.to_owned(),
                    |key| {
                        trf!(
                            "{key} copies the code · {completion}",
                            "{key} copie le code · {completion}"
                        )
                    },
                );
                lines.extend(say(&hint, MUTED));
            }
            None
        }
        // Accepted, unless the sign-in failed since: its error, below, has the last word.
        SignInKind::Browser { .. } if sign_in.device_done && sign_in.error.is_none() => {
            lines.extend(say(
                tr!(
                    "Code accepted: signing in…",
                    "Code accepté : connexion en cours…"
                ),
                TEXT,
            ));
            None
        }
        // A device code is expected (Linux) and not there yet: no browser to speak of, and
        // no page offered to click.
        SignInKind::Browser { .. } if sign_in.device_expected || sign_in.device_done => {
            if sign_in.error.is_none() {
                lines.extend(say(
                    tr!(
                        "waiting for the sign-in code…",
                        "en attente du code de connexion…"
                    ),
                    FAINT,
                ));
            }
            None
        }
        SignInKind::Browser { provider } => {
            lines.extend(say(
                tr!(
                    "A page opens in your browser to sign in.",
                    "Une page s’ouvre dans ton navigateur pour te connecter."
                ),
                TEXT,
            ));
            match &sign_in.url {
                None => lines.extend(say(
                    tr!("waiting for its link…", "en attente de son lien…"),
                    FAINT,
                )),
                // The link whole, cut at the width of the box: ctrl+y copies it in one piece.
                Some(url) => {
                    let hint = copy_key.as_ref().map_or_else(
                        || {
                            tr!(
                                "If it did not open: ctrl+click opens it:",
                                "Si elle ne s’est pas ouverte : ctrl+clic l’ouvre :"
                            )
                            .to_owned()
                        },
                        |key| {
                            trf!(
                            "If it did not open: ctrl+click opens it, {key} copies it:",
                            "Si elle ne s’est pas ouverte : ctrl+clic l’ouvre, {key} la copie :"
                        )
                        },
                    );
                    lines.extend(say(&hint, MUTED));
                    let chars: Vec<char> = url.chars().collect();
                    for piece in chars.chunks(room).take(8) {
                        link_rows.push((lines.len(), piece.len()));
                        let piece: String = piece.iter().collect();
                        lines.push(Line::styled(piece, theme::on_surface(LINK)));
                    }
                }
            }
            // Claude may end on a page that gives a code to paste back.
            (provider == "claude").then(|| {
                tr!(
                    "If the page gives a code, paste it here:",
                    "Si la page donne un code, colle-le ici :"
                )
            })
        }
        SignInKind::ApiKey { endpoint_name, .. } => {
            lines.extend(say(
                &trf!(
                    "Paste your {endpoint_name} API key. The harness keeps it in its vault; it is never shown.",
                    "Colle ta clé d’API {endpoint_name}. Le harness la garde dans son coffre ; elle n’est jamais affichée."
                ),
                TEXT,
            ));
            Some(tr!("Key:", "Clé :"))
        }
    };
    let mut cursor = None;
    if let Some(prompt) = prompt {
        lines.push(Line::default());
        lines.extend(say(prompt, MUTED));
        let shown = match sign_in.kind {
            SignInKind::ApiKey { .. } => "•".repeat(sign_in.input.chars().count()),
            SignInKind::Browser { .. } => sign_in.input.clone(),
        };
        let shown = truncate(&shown, room.saturating_sub(3));
        cursor = Some((lines.len(), 2 + width(&shown)));
        lines.push(Line::from(vec![
            Span::styled("› ", theme::on_surface(TEXT)),
            Span::styled(shown, theme::on_surface(TEXT)),
        ]));
    }
    if sign_in.saving {
        lines.extend(say(tr!("saving…", "enregistrement…"), FAINT));
    }
    if let Some(error) = &sign_in.error {
        lines.extend(say(error, RED));
    }
    lines.push(Line::default());
    // Wrapped at its spaces: `/login` is never cut on a narrow terminal.
    let mut hints = Vec::new();
    if prompt.is_some() && !sign_in.ended {
        hints.push((KeyAction::Submit, tr!("to send", "pour envoyer")));
    }
    let cancel = if sign_in.ended {
        tr!("to close", "pour fermer")
    } else {
        tr!("to cancel", "pour annuler")
    };
    hints.push((KeyAction::Cancel, cancel));
    let keys = key_hints(keys, &hints);
    let retry = sign_in
        .ended
        .then(|| tr!("/login to try again", "/login pour réessayer").to_owned());
    let hint = (!keys.is_empty())
        .then_some(keys)
        .into_iter()
        .chain(retry)
        .collect::<Vec<_>>()
        .join(" · ");
    lines.extend(say(&hint, FAINT));
    let title = trf!("Sign in to {}", "Connexion à {}", sign_in.name);
    let inner = overlay(frame, area, 70, lines.len() as u16 + 2, &title);
    frame.render_widget(Paragraph::new(lines), inner);
    // The link is one link over every row it takes: the terminal, which sees rows, would
    // open only the piece under the mouse. Nothing behind the box is a link meanwhile.
    let links: Vec<LinkArea> = match &sign_in.url {
        Some(url) => link_rows
            .iter()
            .map(|(row, columns)| LinkArea {
                row: inner.y + *row as u16,
                from: inner.x,
                to: inner.x + (*columns as u16).min(inner.width),
                url: url.clone(),
            })
            .filter(|link| link.row < inner.y + inner.height)
            .collect(),
        None => Vec::new(),
    };
    if hover.is_some_and(|hover| links.contains(hover)) {
        let buffer = frame.buffer_mut();
        for link in &links {
            for x in link.from..link.to {
                let cell = &mut buffer[(x, link.row)];
                cell.set_style(cell.style().add_modifier(Modifier::UNDERLINED));
            }
        }
    }
    let mut drawn = drawn.borrow_mut();
    drawn.links = links;
    drawn.hovered = None;
    drop(drawn);
    if let Some((row, column)) = cursor {
        frame.set_cursor_position(Position::new(inner.x + column as u16, inner.y + row as u16));
    }
}

fn agent_box(frame: &mut Frame, area: Rect, app: &App, id: &str, offset: Option<usize>) {
    let steps = app
        .transcript
        .agent_steps()
        .filter(|step| step.id == id)
        .collect::<Vec<_>>();
    let Some(first) = steps.first() else { return };
    let finished = steps
        .iter()
        .rev()
        .copied()
        .find(|step| step.step == "finished");
    let height = area.height.saturating_sub(area.height / 5 + 2);
    let title = truncate(
        &first.name,
        usize::from(area.width.saturating_sub(12)).min(90),
    );
    let inner = overlay(frame, area, REPORT_WIDTH, height, &title);
    let [header, body, keys] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .areas(inner);
    let color = match finished.map(|step| step.ok) {
        Some(Some(false)) => RED,
        Some(_) => GREEN,
        None => TEXT,
    };
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(&first.engine, theme::on_surface(BLUE)),
            Span::styled("  ", theme::on_surface(MUTED)),
            Span::styled(transcript::agent_state(finished), theme::on_surface(color)),
        ])),
        header,
    );
    let room = usize::from(body.width);
    let mut lines = Vec::new();
    for step in steps {
        lines.push(Line::styled(
            transcript::agent_step_label(step).to_owned(),
            theme::on_surface(MUTED),
        ));
        lines.extend(
            wrap(&step.text, room.saturating_sub(2))
                .into_iter()
                .map(|line| Line::styled(format!("  {line}"), theme::on_surface(TEXT))),
        );
    }
    let page = usize::from(body.height);
    let last = lines.len().saturating_sub(page);
    let first = offset.unwrap_or(last).min(last);
    app.drawn.borrow_mut().agent_scroll = (first, last, page);
    frame.render_widget(
        Paragraph::new(lines.into_iter().skip(first).take(page).collect::<Vec<_>>()),
        body,
    );
    let nav = vertical_keys(&app.keys);
    let hints = key_hints(
        &app.keys,
        &[
            (KeyAction::End, tr!("follow", "suivre")),
            (KeyAction::Cancel, tr!("back", "retour")),
        ],
    );
    let first = (!nav.is_empty()).then(|| trf!("{nav} scroll", "{nav} défiler"));
    let hint = first
        .into_iter()
        .chain((!hints.is_empty()).then_some(hints))
        .collect::<Vec<_>>()
        .join(" · ");
    frame.render_widget(
        Paragraph::new(truncate(&hint, room)).style(theme::on_surface(FAINT)),
        keys,
    );
}

fn diff_box(frame: &mut Frame, area: Rect, viewer: &super::diff::Viewer, bindings: &Keys) {
    let height = area.height.saturating_sub(area.height / 5 + 2);
    let inner = overlay(
        frame,
        area,
        140,
        height,
        tr!("Task changes", "Changements de la tâche"),
    );
    let [scope, status, body, keys] = Layout::vertical([
        Constraint::Length(2),
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(2),
    ])
    .areas(inner);
    let label = tr!(
        "Changes since the task started, excluding the folder’s uncommitted work.",
        "Changements depuis le début de la tâche, hors modifications non validées du dossier."
    );
    frame.render_widget(
        Paragraph::new(label)
            .wrap(ratatui::widgets::Wrap { trim: true })
            .style(theme::on_surface(MUTED)),
        scope,
    );
    let hints = key_hints(
        bindings,
        &[
            (
                KeyAction::DiffPreviousHunk,
                tr!("previous hunk", "bloc précédent"),
            ),
            (KeyAction::DiffNextHunk, tr!("next hunk", "bloc suivant")),
            (KeyAction::PageUp, tr!("scroll up", "défiler vers le haut")),
            (
                KeyAction::PageDown,
                tr!("scroll down", "défiler vers le bas"),
            ),
            (KeyAction::Cancel, tr!("close", "fermer")),
        ],
    );
    let nav = vertical_keys(bindings);
    let files = (!nav.is_empty()).then(|| trf!("{nav} file", "{nav} fichier"));
    let hint = files
        .into_iter()
        .chain((!hints.is_empty()).then_some(hints))
        .collect::<Vec<_>>()
        .join(" · ");
    frame.render_widget(
        Paragraph::new(hint)
            .wrap(ratatui::widgets::Wrap { trim: true })
            .style(theme::on_surface(FAINT)),
        keys,
    );
    let changes = match &viewer.answer {
        Some(Ok(changes)) if changes.state == "folderMissing" => Err((
            tr!(
                "the task folder is missing",
                "le dossier de la tâche a disparu"
            ),
            RED,
        )),
        Some(Ok(changes)) if changes.state == "starting" => {
            Err((tr!("the task is starting…", "la tâche démarre…"), FAINT))
        }
        Some(Ok(changes)) if changes.files.is_empty() => Err((
            tr!("no changes to show", "aucun changement à afficher"),
            FAINT,
        )),
        Some(Ok(changes)) => Ok(changes),
        Some(Err(error)) => Err((error.as_str(), RED)),
        None => Err((tr!("reading changes…", "lecture des changements…"), FAINT)),
    };
    let changes = match changes {
        Ok(changes) => changes,
        Err((message, color)) => {
            frame.render_widget(
                Paragraph::new(message).style(theme::on_surface(color)),
                body,
            );
            return;
        }
    };
    if changes.truncated {
        let omitted = changes.omitted_changes();
        let message = if omitted == 0 {
            tr!(
                "truncated: context lines omitted",
                "diff tronqué : lignes de contexte omises"
            )
            .to_owned()
        } else {
            trf!(
                "truncated: {omitted} changed lines omitted",
                "diff tronqué : {omitted} lignes modifiées omises"
            )
        };
        frame.render_widget(
            Paragraph::new(message).style(theme::on_surface(YELLOW)),
            status,
        );
    }
    let [files, _, patch] = Layout::horizontal([
        Constraint::Length((body.width / 3).min(42)),
        Constraint::Length(1),
        Constraint::Min(0),
    ])
    .areas(body);
    let start = viewer
        .selected
        .saturating_sub(usize::from(files.height.saturating_sub(1)));
    let rows = changes
        .files
        .iter()
        .enumerate()
        .skip(start)
        .take(usize::from(files.height))
        .map(|(index, file)| {
            let counts = format!("+{} −{}", file.add, file.del);
            let room = usize::from(files.width);
            let label = truncate(&file.path, room.saturating_sub(width(&counts) + 2));
            choice_row("", &label, &counts, index == viewer.selected, room)
        })
        .collect::<Vec<_>>();
    frame.render_widget(Paragraph::new(rows), files);
    let Some(file) = changes.files.get(viewer.selected) else {
        return;
    };
    let rows = if file.binary {
        vec![Line::styled(
            tr!("binary file", "fichier binaire"),
            theme::on_surface(MUTED),
        )]
    } else if viewer.patch.is_empty() {
        vec![Line::styled(
            tr!("no patch lines", "aucune ligne de diff"),
            theme::on_surface(MUTED),
        )]
    } else {
        let shown = usize::from(patch.height);
        let start = viewer.scroll.min(viewer.patch.len().saturating_sub(shown));
        viewer
            .patch
            .iter()
            .skip(start)
            .take(shown)
            .cloned()
            .collect()
    };
    frame.render_widget(Paragraph::new(rows), patch);
}

/// The diagnosis or session status, as tall as the terminal allows and scrollable.
fn report_box(frame: &mut Frame, area: Rect, report: &Report, app: &App) -> usize {
    // The width `overlay` leaves inside its box: its borders and a column each side.
    let room = usize::from(
        area.width
            .saturating_sub(4)
            .min(REPORT_WIDTH)
            .saturating_sub(4),
    );
    if report.card.is_some() {
        return scrollable_report(
            frame,
            area,
            tr!("Full details", "Détails complets"),
            card_payload_lines(app, room),
            report.scroll,
            &app.keys,
        );
    }
    let (title, text) = match (&report.command, &report.answers) {
        (Some(command), _) => (command.kind.title(), command.lines()),
        (_, Some(answers)) => {
            let head: Vec<(String, String)> = crate::trace::path()
                .map(|path| ("trace".to_owned(), path.display().to_string()))
                .into_iter()
                .collect();
            (
                tr!("Diagnosis", "Diagnostic"),
                crate::doctor::render(answers, &head),
            )
        }
        _ => (
            tr!("Diagnosis", "Diagnostic"),
            vec![tr!("asking the harness…", "interrogation du harness…").to_owned()],
        ),
    };
    let usable = format!("{}{}", crate::doctor::VERDICT, tr!("usable", "utilisable"));
    // Each line of the report with its style, then wrapped: what goes on to a next row
    // keeps the style and stays under its value.
    let mut rows: Vec<Line> = Vec::new();
    for line in &text {
        let trimmed = line.trim_start();
        let indented = line.len() > trimmed.len();
        let style = match trimmed.starts_with(crate::doctor::VERDICT) {
            // Usable, or usable on its CLI's login (« utilisable : connecté via … »).
            true if trimmed.starts_with(&usable) => theme::on_surface(GREEN),
            true => theme::on_surface(RED),
            // An engine's name, or the terminal's, the head of its block.
            false
                if !indented
                    && (trimmed.ends_with(')') || trimmed == crate::doctor::terminal_heading()) =>
            {
                theme::on_surface(TEXT).add_modifier(Modifier::BOLD)
            }
            // What to do about what the terminal block found.
            false if trimmed.starts_with(crate::doctor::fix_mark()) => theme::on_surface(YELLOW),
            false => theme::on_surface(TEXT),
        };
        let hang = if indented { 4 } else { 0 };
        for (at, row) in wrap(line, room.saturating_sub(hang))
            .into_iter()
            .enumerate()
        {
            let row = match at {
                0 => row,
                _ => format!("{}{}", " ".repeat(hang), row.trim_start()),
            };
            rows.push(Line::styled(row, style));
        }
    }
    scrollable_report(frame, area, title, rows, report.scroll, &app.keys)
}

/// `/status`, when it is open: its tabs, the open one scrolled within `most` rows, and its
/// keys. It takes the place of the input, as a card does, so it covers nothing.
fn status_panel(app: &App, room: usize, most: usize) -> Option<Vec<Line<'static>>> {
    let Some(Dialog::Report(report)) = &app.dialog else {
        return None;
    };
    let status = report.status.as_ref().filter(|_| report.shows_status())?;
    let rows = status.rows(app, sessions::now_ms(), room);
    // The tabs and the blank row under them, then a blank row and the keys.
    let shown = rows.len().min(most.saturating_sub(4)).max(1);
    let scroll = report.scroll.min(rows.len().saturating_sub(shown));
    app.drawn.borrow_mut().status_scroll = Some(scroll);
    let mut lines = vec![status.tabs(), Line::default()];
    lines.extend(rows.into_iter().skip(scroll).take(shown));
    lines.resize(shown + 2, Line::default());
    lines.push(Line::default());
    let keys = &app.keys;
    let sides = [KeyAction::Left, KeyAction::Right].map(|side| keys.label(side));
    let sides = match (sides[0].as_deref(), sides[1].as_deref()) {
        (Some("←"), Some("→")) => Some("←→".to_owned()),
        _ => None,
    };
    let switch: Vec<String> = keys
        .label(KeyAction::Complete)
        .into_iter()
        .chain(sides)
        .collect();
    let switch = switch.join(" ");
    let mut hints = vec![trf!("{switch} tabs", "{switch} onglets")];
    if status.on_stats() {
        hints.push(key_hints(
            keys,
            &[(KeyAction::Submit, tr!("period", "période"))],
        ));
    }
    let nav = vertical_keys(keys);
    hints.push(trf!("{nav} scroll", "{nav} défiler"));
    hints.push(key_hints(
        keys,
        &[(KeyAction::Cancel, tr!("close", "fermer"))],
    ));
    lines.push(Line::styled(hints.join(" · "), theme::on_surface(FAINT)));
    Some(lines)
}

fn card_payload_lines(app: &App, room: usize) -> Vec<Line<'static>> {
    let payload = match app.card_payload() {
        None => {
            return vec![Line::styled(
                tr!("asking the harness…", "interrogation du harness…"),
                theme::on_surface(MUTED),
            )]
        }
        Some(Err(error)) => {
            return wrap(error, room)
                .into_iter()
                .map(|line| Line::styled(line, theme::on_surface(RED)))
                .collect()
        }
        Some(Ok(payload)) => payload,
    };
    let mut rows = Vec::new();
    if let Some(diff) = card_write_diff(app, Some(payload)) {
        if let Some(card) = app.cards.front() {
            rows.extend(card_destination(card, room));
        }
        rows.extend(super::diff::approval_rows(diff, room, usize::MAX));
        rows.push(Line::default());
    }
    if payload["truncated"] == true {
        rows.push(Line::styled(
            tr!(
                "Payload truncated by the harness.",
                "Contenu tronqué par le harness."
            ),
            theme::on_surface(YELLOW),
        ));
    }
    let raw = payload["payload"].as_str().unwrap_or_default();
    let mut input = serde_json::from_str::<Value>(raw).ok();
    if let Some(fields) = input.as_mut().and_then(Value::as_object_mut) {
        for (field, default) in [("code", "python"), ("command", "sh")] {
            if let Some(text) = fields.get(field).and_then(Value::as_str).map(str::to_owned) {
                fields.remove(field);
                let language = fields
                    .get("language")
                    .and_then(Value::as_str)
                    .unwrap_or(default);
                let label = match field {
                    "code" => tr!("Code", "Code"),
                    _ => tr!("Command", "Commande"),
                };
                super::code::panel(
                    label,
                    language,
                    &text.lines().collect::<Vec<_>>(),
                    room,
                    0,
                    TEXT,
                    &mut rows,
                );
            }
        }
    }
    if let Some(input) =
        input.filter(|input| !input.as_object().is_some_and(serde_json::Map::is_empty))
    {
        let formatted = serde_json::to_string_pretty(&input).unwrap_or_default();
        super::code::panel(
            tr!("Input", "Entrée"),
            "json",
            &formatted.lines().collect::<Vec<_>>(),
            room,
            0,
            TEXT,
            &mut rows,
        );
    } else if rows.is_empty() || payload["truncated"] == true {
        super::code::panel(
            tr!("Input", "Entrée"),
            "json",
            &raw.lines().collect::<Vec<_>>(),
            room,
            0,
            TEXT,
            &mut rows,
        );
    }
    rows
}

fn scrollable_report(
    frame: &mut Frame,
    area: Rect,
    title: &str,
    rows: Vec<Line<'static>>,
    offset: usize,
    keys: &Keys,
) -> usize {
    // From a fifth of the way down to two rows above the footer, borders and keys aside.
    let most = area.height.saturating_sub(area.height / 5 + 2);
    let height = most.min(rows.len().min(usize::from(u16::MAX) - 4) as u16 + 4);
    let inner = overlay(frame, area, REPORT_WIDTH, height, title);
    let shown = usize::from(inner.height.saturating_sub(2));
    let scroll = offset.min(rows.len().saturating_sub(shown));
    let mut lines: Vec<Line> = rows.into_iter().skip(scroll).take(shown).collect();
    lines.resize(shown, Line::default());
    lines.push(Line::default());
    let nav = vertical_keys(keys);
    let close = key_hints(keys, &[(KeyAction::Cancel, tr!("close", "fermer"))]);
    let hint = trf!("{nav} scroll · {close}", "{nav} défiler · {close}");
    lines.push(Line::styled(hint, theme::on_surface(FAINT)));
    frame.render_widget(Paragraph::new(lines), inner);
    scroll
}

fn help_box(frame: &mut Frame, area: Rect, app: &mut App) {
    let mut help: Vec<_> = app
        .keys
        .help(|action| {
            let protocol = match action {
                KeyAction::CardDetails => "cardPayloadProtocol",
                KeyAction::CardDenyNote => "denialNoteProtocol",
                KeyAction::CardAllowProject | KeyAction::Command("rules") => "projectRuleProtocol",
                KeyAction::ShellMode => "userShellProtocol",
                KeyAction::AgentInterrupt => "agentInterruptProtocol",
                _ => return true,
            };
            app.supports(protocol)
        })
        .collect();
    help.extend(
        [
            (
                "/",
                tr!(
                    "Type a command at the start",
                    "Taper une commande au début de la saisie"
                ),
            ),
            (
                "$",
                tr!(
                    "Name a skill or an agent",
                    "Nommer une compétence ou un agent"
                ),
            ),
            (
                "@",
                tr!("Name a file or a folder", "Nommer un fichier ou un dossier"),
            ),
        ]
        .map(|(key, what)| (key.to_owned(), what.to_owned())),
    );
    // The box, its title and the closing row take six rows; the keys scroll in the rest.
    let room = usize::from(area.height.saturating_sub(area.height / 5 + 6)).max(1);
    let shown = help.len().min(room);
    let hidden = help.len() - shown;
    app.help_scroll = app.help_scroll.min(hidden);
    let inner = overlay(frame, area, 100, shown as u16 + 4, tr!("Help", "Aide"));
    let keys_width = 42.min(usize::from(inner.width) / 2);
    let mut lines: Vec<Line> = help
        .iter()
        .skip(app.help_scroll)
        .take(shown)
        .map(|(keys, what)| {
            Line::from(vec![
                Span::styled(
                    pad(keys, keys_width),
                    theme::on_surface(STRONG).add_modifier(Modifier::BOLD),
                ),
                Span::styled(what.clone(), theme::on_surface(TEXT)),
            ])
        })
        .collect();
    lines.push(Line::default());
    let more = if hidden > 0 {
        let nav = vertical_keys(&app.keys);
        if nav.is_empty() {
            String::new()
        } else {
            trf!("{nav} more · ", "{nav} la suite · ")
        }
    } else {
        String::new()
    };
    lines.push(Line::styled(
        format!(
            "{more}{}",
            tr!("any key to close", "une touche pour fermer")
        ),
        theme::on_surface(FAINT),
    ));
    frame.render_widget(Paragraph::new(lines), inner);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{with, Lang};

    #[test]
    fn keys_are_written_as_grok_writes_them() {
        assert_eq!(hint_key("ctrl+c"), "Ctrl+c");
        assert_eq!(hint_key("shift+tab"), "Shift+Tab");
        assert_eq!(hint_key("maj+entrée"), "Maj+Entrée");
        assert_eq!(hint_key("esc"), "Esc");
        assert_eq!(hint_key("↑↓"), "↑↓");
        assert_eq!(hint_key("F3"), "F3");
        let hints = [
            ("Esc".to_owned(), "close".to_owned()),
            (String::new(), "2 queued".to_owned()),
        ];
        let text = |line: Line| {
            line.spans
                .iter()
                .map(|span| span.content.clone())
                .collect::<String>()
        };
        assert_eq!(text(hint_bar(&hints, 40)), "Esc:close  │  2 queued");
        assert_eq!(text(hint_bar(&hints, 12)), "Esc:close");
    }

    #[test]
    fn counts_and_folders_are_short_as_grok_s() {
        let short = |value| with(Lang::En, || short_count(value));
        assert_eq!(short(950), "950");
        assert_eq!(short(1_300), "1.3k");
        assert_eq!(short(2_860), "2.86k");
        assert_eq!(short(29_400), "29k");
        assert_eq!(short(256_000), "256k");
        assert_eq!(short(1_250_000), "1.25M");
        assert_eq!(with(Lang::Fr, || short_count(2_860)), "2,86 k");
        let separator = std::path::MAIN_SEPARATOR;
        let folder: std::path::PathBuf = ["/", "tmp", "grok-rea", "demo"].iter().collect();
        let expected = format!("{separator}t{separator}grok-rea{separator}demo");
        if !cfg!(windows) {
            assert_eq!(short_folder(&folder), expected);
            let config: std::path::PathBuf = ["/", "srv", ".config", "a", "b"].iter().collect();
            assert_eq!(short_folder(&config), "/s/.c/a/b");
            assert_eq!(short_folder(std::path::Path::new("/")), "/");
        }
    }

    #[test]
    fn the_branch_is_read_from_head_in_a_repository_or_a_worktree() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read_branch(dir.path()), None);
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        assert_eq!(read_branch(&repo.join("deep/er")).as_deref(), Some("main"));
        // Detached: the short commit.
        std::fs::write(repo.join(".git/HEAD"), "0123456789abcdef\n").unwrap();
        assert_eq!(read_branch(&repo).as_deref(), Some("0123456"));
        // A worktree's `.git` is a file naming its own folder.
        let own = repo.join(".git/worktrees/wt");
        std::fs::create_dir_all(&own).unwrap();
        std::fs::write(own.join("HEAD"), "ref: refs/heads/feature\n").unwrap();
        let worktree = dir.path().join("wt");
        std::fs::create_dir_all(&worktree).unwrap();
        std::fs::write(
            worktree.join(".git"),
            format!("gitdir: {}\n", own.display()),
        )
        .unwrap();
        assert_eq!(read_branch(&worktree).as_deref(), Some("feature"));
    }
}
