//! The conversation as the screen shows it: what the daemon pushes (text as it is written,
//! then the journal's entries) reduced to items, and those items drawn as lines.
//!
//! Everything is read from the JSON as the daemon wrote it: an unknown block or field is
//! skipped, so a newer harness never breaks the display.
//!
//! Text being written is revealed at a steady pace rather than in the jumps its deltas
//! come in: a live item keeps all the text received and shows a part of it that grows each
//! frame (see [`Transcript::advance`]). Each item's lines are kept until it changes, so a
//! frame wraps only the text that moved.
use super::theme::{self, ACCENT, BLUE, FAINT, GREEN, MUTED, RED, TEXT};
use super::wrap::{pad, wrap};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Lines of a tool's code or output shown while tools are collapsed.
const EXCERPT: usize = 6;
/// The same once expanded: a transcript stays scrollable whatever a tool printed.
const EXPANDED: usize = 200;

#[derive(Debug, PartialEq)]
pub struct Tool {
    pub id: String,
    pub name: String,
    pub input: String,
    /// `None` while it runs.
    pub status: Option<String>,
    pub output: String,
    pub error: Option<String>,
}

#[derive(Debug, PartialEq)]
pub enum Item {
    User(String),
    /// `live`: still being written, its text comes from deltas.
    Assistant {
        text: String,
        live: bool,
    },
    Reasoning {
        text: String,
        live: bool,
    },
    Tool(Tool),
    /// Something the harness says about the turn (refusal, limit, failed turn).
    Notice(String),
    Agent(String),
    /// A call codecli made that the harness refused.
    Error(String),
    Info(String),
}

/// The pace of the frames while text is being revealed (about 60 a second).
pub const FRAME: Duration = Duration::from_millis(16);
/// Text received is shown within this time, however it came.
const MOST_LAG: Duration = Duration::from_millis(250);
/// The text waiting is revealed as a share of it each frame: a steady stream shows about
/// this many seconds after it arrived.
const SMOOTHING: f64 = 0.15;
/// Characters a second revealed at least, so that the end of a message never crawls.
const LEAST_RATE: f64 = 80.0;

/// A live item's text, shown up to `shown` (a byte index on a character boundary).
#[derive(Debug)]
struct Reveal {
    at: usize,
    shown: usize,
    /// Where each delta ended in the text, and when it came: what came [`MOST_LAG`] ago
    /// is shown by then.
    marks: VecDeque<(usize, Instant)>,
}

/// What an item's lines were drawn from: the same key, the same lines.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Key {
    width: usize,
    expanded: bool,
    shown: Option<usize>,
    len: usize,
    more: usize,
    flags: u8,
}

/// An item's lines and what they were drawn from.
type Drawn = Option<(Key, Vec<Line<'static>>)>;

#[derive(Default)]
pub struct Transcript {
    pub items: Vec<Item>,
    reveals: Vec<Reveal>,
    /// The last frame that revealed text.
    stepped: Option<Instant>,
    /// Each item's lines, as last drawn.
    cache: RefCell<Vec<Drawn>>,
    /// The skills and agents a `$name` of a message names, drawn in blue.
    mentions: Vec<String>,
}

/// The code of a tool call when it has one, else its input as compact JSON.
fn input_text(input: &Value) -> String {
    match input.get("code").and_then(Value::as_str) {
        Some(code) => code.to_owned(),
        None if input.is_null() => String::new(),
        None => input.to_string(),
    }
}

impl Transcript {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn push(&mut self, item: Item) {
        self.items.push(item);
    }

    #[cfg(test)]
    pub fn tools(&self) -> usize {
        let is_tool = |item: &&Item| matches!(item, Item::Tool(_));
        self.items.iter().filter(is_tool).count()
    }

    /// Text as the model writes it: appended to the message being written, revealed
    /// from where it was.
    pub fn delta(&mut self, kind: &str, text: &str) {
        self.delta_at(kind, text, Instant::now());
    }

    pub fn delta_at(&mut self, kind: &str, text: &str, now: Instant) {
        let reasoning = kind == "reasoning";
        let live = match self.items.last() {
            Some(Item::Reasoning { live: true, .. }) => reasoning,
            Some(Item::Assistant { live: true, .. }) => !reasoning,
            _ => false,
        };
        if !live {
            let text = String::new();
            self.push(match reasoning {
                true => Item::Reasoning { text, live: true },
                false => Item::Assistant { text, live: true },
            });
        }
        let at = self.items.len() - 1;
        let end = match &mut self.items[at] {
            Item::Reasoning { text: so_far, .. } | Item::Assistant { text: so_far, .. } => {
                so_far.push_str(text);
                so_far.len()
            }
            _ => return,
        };
        let found = self.reveals.iter().position(|reveal| reveal.at == at);
        let found = found.unwrap_or_else(|| {
            self.reveals.push(Reveal {
                at,
                shown: 0,
                marks: VecDeque::new(),
            });
            self.reveals.len() - 1
        });
        self.reveals[found].marks.push_back((end, now));
    }

    /// The text of the item at `at`, if it is a message or a reasoning.
    fn live_text(&self, at: usize) -> Option<&str> {
        match self.items.get(at)? {
            Item::Assistant { text, .. } | Item::Reasoning { text, .. } => Some(text),
            _ => None,
        }
    }

    /// Text received and not shown yet: frames follow each other until it is.
    pub fn pending(&self) -> bool {
        self.reveals.iter().any(|reveal| {
            self.live_text(reveal.at)
                .is_some_and(|text| reveal.shown < text.len())
        })
    }

    /// One frame of the reveal at `now`. Each live item shows a share of what waits (so
    /// that a steady stream shows [`SMOOTHING`] seconds after it came), at least
    /// [`LEAST_RATE`] characters a second, and fast enough that no text is shown more
    /// than [`MOST_LAG`] after it came. Whether anything more is shown.
    pub fn advance(&mut self, now: Instant) -> bool {
        let elapsed = self
            .stepped
            .map_or(FRAME, |before| now.saturating_duration_since(before))
            .as_secs_f64();
        let mut moved = false;
        let mut reveals = std::mem::take(&mut self.reveals);
        for reveal in &mut reveals {
            let Some(text) = self.live_text(reveal.at) else {
                continue;
            };
            let rest = &text[reveal.shown..];
            let waiting = rest.chars().count();
            if waiting == 0 {
                continue;
            }
            while reveal
                .marks
                .front()
                .is_some_and(|(end, _)| *end <= reveal.shown)
            {
                reveal.marks.pop_front();
            }
            let share = waiting as f64 * (elapsed / SMOOTHING).min(1.0);
            let least = LEAST_RATE * elapsed;
            // The oldest text waiting is shown by the time it is MOST_LAG old: faster as
            // that time nears, so that it never comes in one jump.
            let due = reveal.marks.front().map_or(0.0, |&(end, came)| {
                let left = MOST_LAG.saturating_sub(now.saturating_duration_since(came));
                let before = text[reveal.shown..end.min(text.len())].chars().count() as f64;
                match left.as_secs_f64() {
                    left if left <= elapsed => before,
                    left => before * elapsed / left,
                }
            });
            let step = (share.max(least).max(due).ceil() as usize).clamp(1, waiting);
            let shown = rest
                .char_indices()
                .nth(step)
                .map_or(text.len(), |(at, _)| reveal.shown + at);
            moved |= shown != reveal.shown;
            reveal.shown = shown;
        }
        self.reveals = reveals;
        self.stepped = self.pending().then_some(now);
        moved
    }

    /// How much of the item at `at` is shown, when it is being revealed.
    fn shown(&self, at: usize) -> Option<usize> {
        self.reveals
            .iter()
            .find(|reveal| reveal.at == at)
            .map(|reveal| reveal.shown)
    }

    /// The item at `at` changed in place: its text shows whole, its lines are drawn again.
    fn changed(&mut self, at: usize) {
        self.reveals.retain(|reveal| reveal.at != at);
        if let Some(slot) = self.cache.get_mut().get_mut(at) {
            *slot = None;
        }
    }

    /// Entries the journal committed: a message replaces the text streamed for it, a
    /// tool result completes its call.
    pub fn entries(&mut self, entries: &Value) {
        for entry in entries.as_array().into_iter().flatten() {
            let role = entry["role"].as_str().unwrap_or_default();
            for block in entry["content"].as_array().into_iter().flatten() {
                self.block(role, block);
            }
        }
    }

    /// The conversation of a past session as `harness_transcript` gives it: the user's
    /// messages too, which a live session shows from the moment they are sent.
    pub fn history(&mut self, entries: &Value) {
        for entry in entries.as_array().into_iter().flatten() {
            let role = entry["role"].as_str().unwrap_or_default();
            for block in entry["content"].as_array().into_iter().flatten() {
                match (role, block["type"].as_str(), block["text"].as_str()) {
                    ("user", Some("text"), Some(text)) => {
                        // The list of attached files is the harness's, not the user's words.
                        let said = text.split("\n\nFiles attached by the user").next();
                        self.push(Item::User(said.unwrap_or_default().trim_end().to_owned()));
                    }
                    _ => self.block(role, block),
                }
            }
        }
        self.settle();
    }

    fn block(&mut self, role: &str, block: &Value) {
        let text = |key: &str| block[key].as_str().unwrap_or_default().to_owned();
        match (block["type"].as_str().unwrap_or_default(), role) {
            // The user's own message is on the screen since they sent it.
            ("text", "user") => {}
            ("text", "system") => self.push(Item::Notice(text("text"))),
            ("text", _) => {
                let live = |item: &Item| matches!(item, Item::Assistant { live: true, .. });
                match self.items.iter().rposition(live) {
                    Some(at) => {
                        self.items[at] = Item::Assistant {
                            text: text("text"),
                            live: false,
                        };
                        self.changed(at);
                    }
                    None => self.push(Item::Assistant {
                        text: text("text"),
                        live: false,
                    }),
                }
            }
            ("reasoning", _) => {
                let live = |item: &Item| matches!(item, Item::Reasoning { live: true, .. });
                match self.items.iter().rposition(live) {
                    Some(at) => {
                        self.items[at] = Item::Reasoning {
                            text: text("text"),
                            live: false,
                        };
                        self.changed(at);
                    }
                    None => self.push(Item::Reasoning {
                        text: text("text"),
                        live: false,
                    }),
                }
            }
            ("tool_use", _) => self.push(Item::Tool(Tool {
                id: text("id"),
                name: text("name"),
                input: input_text(&block["input"]),
                status: None,
                output: String::new(),
                error: None,
            })),
            ("tool_result", _) => {
                let id = text("toolUseId");
                let call = |item: &Item| matches!(item, Item::Tool(tool) if tool.id == id);
                let at = self.items.iter().rposition(call).unwrap_or_else(|| {
                    self.items.push(Item::Tool(Tool {
                        id: id.clone(),
                        name: tr!("tool", "outil").to_owned(),
                        input: String::new(),
                        status: None,
                        output: String::new(),
                        error: None,
                    }));
                    self.items.len() - 1
                });
                if let Item::Tool(tool) = &mut self.items[at] {
                    tool.status = Some(text("status"));
                    tool.output = text("output");
                    tool.error = block["error"].as_str().map(str::to_owned);
                }
                self.changed(at);
            }
            ("notice", _) => self.push(Item::Notice(text("text"))),
            ("agent", _) => {
                let what = [text("title"), text("text")]
                    .into_iter()
                    .find(|part| !part.is_empty())
                    .unwrap_or_default();
                let first = what.lines().next().unwrap_or_default();
                let step = text("step");
                self.push(Item::Agent(trf!(
                    "agent {step}: {first}",
                    "agent {step} : {first}"
                )));
            }
            _ => {}
        }
    }

    /// The names a `$` mention may take; the messages are drawn again when they change.
    pub fn set_mentions(&mut self, names: Vec<String>) {
        if self.mentions != names {
            self.mentions = names;
            self.cache.get_mut().clear();
        }
    }

    /// The turn ended: nothing is being written any more, what was is shown whole, and a
    /// tool without a result did not return.
    pub fn settle(&mut self) {
        self.reveals.clear();
        self.stepped = None;
        self.cache.get_mut().clear();
        for item in &mut self.items {
            match item {
                Item::Assistant { live, .. } | Item::Reasoning { live, .. } => *live = false,
                Item::Tool(tool) if tool.status.is_none() => {
                    tool.status = Some("no_result".to_owned())
                }
                _ => {}
            }
        }
    }

    /// What the lines of the item at `at` are drawn from.
    fn key(&self, at: usize, width: usize, expanded: bool) -> Key {
        let (len, more, flags) = match &self.items[at] {
            Item::User(text)
            | Item::Notice(text)
            | Item::Agent(text)
            | Item::Error(text)
            | Item::Info(text) => (text.len(), 0, 0),
            Item::Assistant { text, live } | Item::Reasoning { text, live } => {
                (text.len(), 0, u8::from(*live))
            }
            Item::Tool(tool) => (
                tool.input.len() + tool.name.len(),
                tool.output.len() + tool.error.as_ref().map_or(0, |error| error.len() + 1),
                match tool.status.as_deref() {
                    None => 0,
                    Some("ok") => 1,
                    Some(_) => 2,
                },
            ),
        };
        Key {
            width,
            expanded,
            shown: self.shown(at),
            len,
            more,
            flags,
        }
    }

    /// Each item's lines, drawn again only where they changed.
    fn draw_items(&self, width: usize, expanded: bool) {
        let mut cache = self.cache.borrow_mut();
        cache.resize_with(self.items.len(), || None);
        for (at, slot) in cache.iter_mut().enumerate() {
            let key = self.key(at, width, expanded);
            if slot.as_ref().is_some_and(|(drawn, _)| *drawn == key) {
                continue;
            }
            let mut lines = Vec::new();
            item_lines(
                &self.items[at],
                key.shown,
                width.max(8),
                expanded,
                &self.mentions,
                &mut lines,
            );
            *slot = Some((key, lines));
        }
    }

    /// Calls `each` with the lines of the conversation from `skip` on, `take` of them, a
    /// blank line between two items (the steps of a sub-agent follow each other as one
    /// block); the number of lines of the whole conversation.
    fn walk(
        &self,
        width: usize,
        expanded: bool,
        skip: usize,
        take: usize,
        mut each: impl FnMut(&Line<'static>),
    ) -> usize {
        self.draw_items(width, expanded);
        let cache = self.cache.borrow();
        let blank = Line::default();
        let wanted = skip..skip.saturating_add(take);
        let mut total = 0;
        let mut previous: Option<&Item> = None;
        for (item, slot) in self.items.iter().zip(cache.iter()) {
            let same_agent = matches!((previous, item), (Some(Item::Agent(_)), Item::Agent(_)));
            previous = Some(item);
            if total > 0 && !same_agent {
                if wanted.contains(&total) {
                    each(&blank);
                }
                total += 1;
            }
            let lines = slot.as_ref().map(|(_, lines)| lines.as_slice());
            for line in lines.unwrap_or_default() {
                if wanted.contains(&total) {
                    each(line);
                }
                total += 1;
            }
        }
        total
    }

    /// Lines of the whole conversation, `width` columns wide.
    pub fn line_count(&self, width: usize, expanded: bool) -> usize {
        self.walk(width, expanded, 0, 0, |_| {})
    }

    /// `take` lines of the conversation from `skip` on: only what the screen shows is copied.
    pub fn window(
        &self,
        width: usize,
        expanded: bool,
        skip: usize,
        take: usize,
    ) -> Vec<Line<'static>> {
        let mut lines = Vec::new();
        self.walk(width, expanded, skip, take, |line| lines.push(line.clone()));
        lines
    }

    /// Every item as lines `width` columns wide.
    #[cfg(test)]
    pub fn lines(&self, width: usize, expanded: bool) -> Vec<Line<'static>> {
        self.window(width, expanded, 0, usize::MAX)
    }
}

/// `text` wrapped, each line after `prefix`; at most `limit` lines, then the count left out.
fn excerpt(
    text: &str,
    prefix: &str,
    width: usize,
    limit: usize,
    style: ratatui::style::Style,
    lines: &mut Vec<Line<'static>>,
) {
    let text = text.trim_end();
    if text.is_empty() {
        return;
    }
    let wrapped = wrap(text, width.saturating_sub(prefix.chars().count()));
    for line in wrapped.iter().take(limit) {
        lines.push(Line::from(vec![
            Span::styled(prefix.to_owned(), theme::fg(FAINT)),
            Span::styled(line.clone(), style),
        ]));
    }
    if wrapped.len() > limit {
        lines.push(Line::from(vec![
            Span::styled(prefix.to_owned(), theme::fg(FAINT)),
            Span::styled(
                {
                    let left = wrapped.len() - limit;
                    trf!(
                        "… {left} more line(s) (ctrl+o)",
                        "… {left} ligne(s) de plus (ctrl+o)"
                    )
                },
                theme::fg(FAINT),
            ),
        ]));
    }
}

/// The model's answer: fenced code in its own colour, headings in bold, the rest as is.
fn answer(text: &str, width: usize, lines: &mut Vec<Line<'static>>) {
    let rows: Vec<&str> = text.trim_end().split('\n').collect();
    let mut at = 0;
    while at < rows.len() {
        let raw = rows[at];
        at += 1;
        // A fenced block, its language after the fence; one still being written (no
        // closing fence yet) is drawn as far as it goes.
        if let Some(language) = raw.trim_start().strip_prefix("```") {
            let start = at;
            while at < rows.len() && !rows[at].trim_start().starts_with("```") {
                at += 1;
            }
            super::code::block(language, &rows[start..at], width, lines);
            at += 1;
            continue;
        }
        let heading = raw.starts_with('#');
        let style = match heading {
            true => theme::bold(TEXT),
            false => theme::fg(TEXT),
        };
        let shown = match heading {
            true => raw.trim_start_matches('#').trim_start(),
            false => raw,
        };
        for line in wrap(shown, width.saturating_sub(2)) {
            let mut spans = vec![Span::raw("  ")];
            spans.extend(super::code::inline(&line, style));
            lines.push(Line::from(spans));
        }
    }
}

/// The lines of `item`; of a text being revealed, its first `shown` bytes only.
fn item_lines(
    item: &Item,
    shown: Option<usize>,
    width: usize,
    expanded: bool,
    mentions: &[String],
    lines: &mut Vec<Line<'static>>,
) {
    let limit = if expanded { EXPANDED } else { EXCERPT };
    let part = |text: &str| -> String {
        let end = shown.unwrap_or(text.len()).min(text.len());
        text[..end].to_owned()
    };
    match item {
        Item::User(text) => {
            let room = width.saturating_sub(3);
            for line in wrap(text, room) {
                let mut spans = vec![Span::styled("▌ ", theme::on_surface(ACCENT))];
                spans.extend(super::paste::spans(
                    &pad(&line, room + 1),
                    theme::on_surface(TEXT),
                    theme::on_surface(BLUE),
                    mentions,
                ));
                lines.push(Line::from(spans));
            }
        }
        Item::Assistant { text, .. } => answer(&part(text), width, lines),
        Item::Reasoning { text, live } => {
            let style = theme::fg(MUTED).add_modifier(Modifier::ITALIC);
            let limit = if *live || expanded { EXPANDED } else { 2 };
            excerpt(&part(text), "  ┊ ", width, limit, style, lines);
        }
        Item::Tool(tool) => {
            let (mark, color, state) = match tool.status.as_deref() {
                None => ("◇", ACCENT, tr!("running", "en cours")),
                Some("ok") => ("◆", GREEN, "ok"),
                Some(other) => ("◆", RED, other),
            };
            lines.push(Line::from(vec![
                Span::styled(format!("  {mark} "), theme::fg(color)),
                Span::styled(tool.name.clone(), theme::bold(TEXT)),
                Span::styled(format!("  {state}"), theme::fg(color)),
            ]));
            excerpt(&tool.input, "    │ ", width, limit, theme::fg(MUTED), lines);
            excerpt(&tool.output, "    ╎ ", width, limit, theme::fg(TEXT), lines);
            if let Some(error) = &tool.error {
                excerpt(error, "    ╎ ", width, limit, theme::fg(RED), lines);
            }
        }
        Item::Notice(text) => excerpt(text, "  ! ", width, EXPANDED, theme::fg(ACCENT), lines),
        Item::Agent(text) => excerpt(text, "  ◦ ", width, 1, theme::fg(MUTED), lines),
        Item::Error(text) => excerpt(text, "  ✗ ", width, EXPANDED, theme::fg(RED), lines),
        Item::Info(text) => excerpt(text, "  · ", width, EXPANDED, theme::fg(MUTED), lines),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn plain(lines: &[Line]) -> Vec<String> {
        lines
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect()
            })
            .collect()
    }

    #[test]
    fn the_committed_message_replaces_the_text_streamed_for_it() {
        let mut transcript = Transcript::default();
        transcript.delta("text", "Bon");
        transcript.delta("text", "jou");
        assert_eq!(
            transcript.items,
            [Item::Assistant {
                text: "Bonjou".into(),
                live: true
            }]
        );
        transcript.entries(&json!([
            { "role": "user", "content": [{ "type": "text", "text": "salut" }] },
            { "role": "assistant", "content": [{ "type": "text", "text": "Bonjour !" }] },
        ]));
        assert_eq!(
            transcript.items,
            [Item::Assistant {
                text: "Bonjour !".into(),
                live: false
            }]
        );
    }

    /// The text of the item at `at` as the screen shows it now.
    fn shown_text(transcript: &Transcript, at: usize) -> String {
        let text = transcript.live_text(at).unwrap_or_default();
        text[..transcript.shown(at).unwrap_or(text.len())].to_owned()
    }

    #[test]
    fn streamed_text_is_revealed_at_a_steady_pace_and_catches_up() {
        let start = Instant::now();
        let mut transcript = Transcript::default();
        // A burst of 400 characters, with a multi-byte one in it.
        let burst = "é".repeat(10) + &"a".repeat(390);
        transcript.delta_at("text", &burst, start);
        assert!(transcript.pending());
        assert_eq!(shown_text(&transcript, 0), "");
        let mut previous = 0;
        let mut frames = 0;
        let mut at = start;
        while transcript.pending() {
            at += FRAME;
            frames += 1;
            assert!(
                transcript.advance(at),
                "a frame with text waiting shows more"
            );
            let shown = shown_text(&transcript, 0).chars().count();
            assert!(shown > previous, "the reveal never stalls");
            // A share at a time, never a jump of more than a sixth of the burst.
            assert!(shown - previous < 70, "{} at once", shown - previous);
            previous = shown;
        }
        // Not in one jump, and never later than the longest lag.
        assert!(frames > 3, "{frames} frames");
        assert!(at - start <= MOST_LAG + FRAME, "{:?}", at - start);
        // Nothing waits: nothing moves, and no frame is asked for.
        assert!(!transcript.advance(at + FRAME));
        // A later delta is revealed from where the text was.
        transcript.delta_at("text", " suite", at + FRAME);
        assert!(transcript.pending());
        assert_eq!(shown_text(&transcript, 0).chars().count(), 400);
        transcript.advance(at + FRAME * 2);
        assert!(shown_text(&transcript, 0).chars().count() > 400);
    }

    #[test]
    fn a_steady_stream_is_shown_a_little_after_it_comes() {
        let start = Instant::now();
        let mut transcript = Transcript::default();
        // Ten characters every 50 ms, a frame every 16 ms, for two seconds.
        let mut received = 0;
        for frame in 1..=125u32 {
            let now = start + FRAME * frame;
            if frame % 3 == 0 {
                transcript.delta_at("text", "abcdefghij", now);
                received += 10;
            }
            transcript.advance(now);
            let lag = received - shown_text(&transcript, 0).len();
            // 250 ms of a stream of 200 characters a second.
            assert!(lag <= 50, "frame {frame}: {lag} characters behind");
        }
    }

    #[test]
    fn committed_or_settled_text_shows_whole_at_once() {
        let start = Instant::now();
        let mut transcript = Transcript::default();
        transcript.delta_at("reasoning", "je réfléchis", start);
        transcript.delta_at("text", "Bonjour, voici", start);
        transcript.advance(start + FRAME);
        assert!(shown_text(&transcript, 1).len() < "Bonjour, voici".len());
        transcript.entries(&json!([
            { "role": "assistant", "content": [{ "type": "text", "text": "Bonjour, voici tout." }] },
        ]));
        assert_eq!(shown_text(&transcript, 1), "Bonjour, voici tout.");
        assert_eq!(
            plain(&transcript.lines(40, false))[2],
            "  Bonjour, voici tout."
        );
        // The reasoning is still being revealed until the turn ends.
        assert!(transcript.pending());
        transcript.settle();
        assert!(!transcript.pending());
        assert_eq!(shown_text(&transcript, 0), "je réfléchis");
    }

    #[test]
    fn only_the_lines_asked_for_are_given_and_they_follow_changes() {
        let mut transcript = Transcript::default();
        for n in 0..50 {
            transcript.push(Item::Info(format!("ligne {n}")));
        }
        assert_eq!(transcript.line_count(40, false), 99);
        assert_eq!(
            plain(&transcript.window(40, false, 96, 10)),
            ["  · ligne 48", "", "  · ligne 49"]
        );
        // A tool's result changes its lines, kept until then.
        transcript.entries(&json!([{ "role": "assistant", "content": [
            { "type": "tool_use", "id": "t1", "name": "run_code", "input": null },
        ] }]));
        assert_eq!(
            plain(&transcript.window(40, false, 100, 5)),
            ["  ◇ run_code  en cours"]
        );
        transcript.entries(&json!([{ "role": "tool", "content": [
            { "type": "tool_result", "toolUseId": "t1", "status": "ok", "output": "" },
        ] }]));
        assert_eq!(
            plain(&transcript.window(40, false, 100, 5)),
            ["  ◆ run_code  ok"]
        );
    }

    #[test]
    fn a_tool_result_completes_its_call() {
        let mut transcript = Transcript::default();
        transcript.entries(&json!([{ "role": "assistant", "content": [
            { "type": "tool_use", "id": "t1", "name": "run_code", "input": { "code": "print(1)" } },
        ] }]));
        assert_eq!(transcript.tools(), 1);
        transcript.entries(&json!([{ "role": "tool", "content": [
            { "type": "tool_result", "toolUseId": "t1", "status": "ok", "output": "1\n" },
            { "type": "hologram" },
        ] }]));
        assert_eq!(
            transcript.items,
            [Item::Tool(Tool {
                id: "t1".into(),
                name: "run_code".into(),
                input: "print(1)".into(),
                status: Some("ok".into()),
                output: "1\n".into(),
                error: None,
            })]
        );
        assert_eq!(
            plain(&transcript.lines(40, false)),
            ["  ◆ run_code  ok", "    │ print(1)", "    ╎ 1"]
        );
    }

    #[test]
    fn a_long_cell_is_cut_until_tools_are_expanded() {
        let mut transcript = Transcript::default();
        let code: String = (1..=9).map(|n| format!("x{n}\n")).collect();
        transcript.entries(&json!([{ "role": "assistant", "content": [
            { "type": "tool_use", "id": "t1", "name": "run_code", "input": { "code": code } },
        ] }]));
        let collapsed = plain(&transcript.lines(40, false));
        assert_eq!(collapsed.len(), 1 + EXCERPT + 1);
        assert_eq!(
            collapsed.last().unwrap(),
            "    │ … 3 ligne(s) de plus (ctrl+o)"
        );
        assert_eq!(transcript.lines(40, true).len(), 1 + 9);
    }

    #[test]
    fn the_end_of_a_turn_leaves_nothing_being_written() {
        let mut transcript = Transcript::default();
        transcript.delta("reasoning", "hmm");
        transcript.entries(&json!([{ "role": "assistant", "content": [
            { "type": "tool_use", "id": "t1", "name": "run_code", "input": null },
        ] }]));
        transcript.settle();
        assert_eq!(
            transcript.items[0],
            Item::Reasoning {
                text: "hmm".into(),
                live: false
            }
        );
        assert!(
            matches!(&transcript.items[1], Item::Tool(tool) if tool.status.as_deref() == Some("no_result"))
        );
    }

    #[test]
    fn a_past_conversation_shows_the_user_s_messages_too() {
        let mut transcript = Transcript::default();
        transcript.history(&json!([
            { "role": "user", "content": [{ "type": "text",
              "text": "[Image #1] vois\n\nFiles attached by the user, in the task folder:\n- a.png" }] },
            { "role": "assistant", "content": [
                { "type": "text", "text": "Je regarde." },
                { "type": "tool_use", "id": "t1", "name": "run_code", "input": { "code": "1" } },
            ] },
        ]));
        assert_eq!(transcript.items[0], Item::User("[Image #1] vois".into()));
        assert_eq!(
            transcript.items[1],
            Item::Assistant {
                text: "Je regarde.".into(),
                live: false
            }
        );
        // A tool left without a result when the session closed did not return.
        assert!(
            matches!(&transcript.items[2], Item::Tool(tool) if tool.status.as_deref() == Some("no_result"))
        );
    }

    #[test]
    fn the_steps_of_a_sub_agent_follow_each_other() {
        let mut transcript = Transcript::default();
        transcript.entries(&json!([{ "role": "system", "content": [
            { "type": "agent", "step": "started", "title": "Vérifier" },
            { "type": "agent", "step": "finished", "title": "Vérifier" },
        ] }]));
        transcript.push(Item::Info("fin".into()));
        assert_eq!(
            plain(&transcript.lines(40, false)),
            [
                "  ◦ agent started : Vérifier",
                "  ◦ agent finished : Vérifier",
                "",
                "  · fin"
            ]
        );
    }

    #[test]
    fn an_answer_shows_its_code_apart_and_a_user_message_fills_its_row() {
        let mut transcript = Transcript::default();
        transcript.push(Item::User("salut".into()));
        transcript.push(Item::Assistant {
            text: "# Titre\nVoici :\n```py\nx = 1\n```".into(),
            live: false,
        });
        // The block is a panel: its language, its code, a margin row, each filling the width.
        assert_eq!(
            plain(&transcript.lines(12, false)),
            [
                "▌ salut     ",
                "",
                "  Titre",
                "  Voici :",
                "   py       ",
                "   x = 1    ",
                "            "
            ]
        );
    }
}
