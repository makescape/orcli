//! The conversation as the screen shows it: what the daemon pushes (text as it is written,
//! then the journal's entries) reduced to items, and those items drawn as lines.
//!
//! Everything is read from the JSON as the daemon wrote it: an unknown block or field is
//! skipped, so a newer harness never breaks the display.
use super::theme::{self, ACCENT, BLUE, FAINT, GREEN, MUTED, RED, TEXT};
use super::wrap::{pad, wrap};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use serde_json::Value;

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

#[derive(Default)]
pub struct Transcript {
    pub items: Vec<Item>,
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

    pub fn tools(&self) -> usize {
        let is_tool = |item: &&Item| matches!(item, Item::Tool(_));
        self.items.iter().filter(is_tool).count()
    }

    /// Text as the model writes it: appended to the message being written.
    pub fn delta(&mut self, kind: &str, text: &str) {
        match (kind, self.items.last_mut()) {
            (
                "reasoning",
                Some(Item::Reasoning {
                    text: so_far,
                    live: true,
                }),
            ) => so_far.push_str(text),
            ("reasoning", _) => self.push(Item::Reasoning {
                text: text.to_owned(),
                live: true,
            }),
            (
                _,
                Some(Item::Assistant {
                    text: so_far,
                    live: true,
                }),
            ) => so_far.push_str(text),
            _ => self.push(Item::Assistant {
                text: text.to_owned(),
                live: true,
            }),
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
                        }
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
                        }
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

    /// The turn ended: nothing is being written any more, and a tool without a result
    /// did not return.
    pub fn settle(&mut self) {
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

    /// Every item as lines `width` columns wide, a blank line between two items; the steps
    /// of a sub-agent follow each other as one block.
    pub fn lines(&self, width: usize, expanded: bool) -> Vec<Line<'static>> {
        let mut lines = Vec::new();
        let mut previous: Option<&Item> = None;
        for item in &self.items {
            let same_agent = matches!((previous, item), (Some(Item::Agent(_)), Item::Agent(_)));
            if !lines.is_empty() && !same_agent {
                lines.push(Line::default());
            }
            previous = Some(item);
            item_lines(item, width.max(8), expanded, &mut lines);
        }
        lines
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
    let mut code = false;
    for raw in text.trim_end().split('\n') {
        if raw.trim_start().starts_with("```") {
            code = !code;
            continue;
        }
        let style = match (code, raw.starts_with('#')) {
            (true, _) => theme::fg(BLUE),
            (false, true) => theme::bold(TEXT),
            (false, false) => theme::fg(TEXT),
        };
        let (prefix, room) = match code {
            true => ("    ", width.saturating_sub(4)),
            false => ("  ", width.saturating_sub(2)),
        };
        let shown = match !code && raw.starts_with('#') {
            true => raw.trim_start_matches('#').trim_start(),
            false => raw,
        };
        for line in wrap(shown, room) {
            lines.push(Line::from(vec![
                Span::raw(prefix),
                Span::styled(line, style),
            ]));
        }
    }
}

fn item_lines(item: &Item, width: usize, expanded: bool, lines: &mut Vec<Line<'static>>) {
    let limit = if expanded { EXPANDED } else { EXCERPT };
    match item {
        Item::User(text) => {
            let room = width.saturating_sub(3);
            for line in wrap(text, room) {
                let mut spans = vec![Span::styled("▌ ", theme::on_surface(ACCENT))];
                spans.extend(super::paste::spans(
                    &pad(&line, room + 1),
                    theme::on_surface(TEXT),
                    theme::on_surface(BLUE),
                ));
                lines.push(Line::from(spans));
            }
        }
        Item::Assistant { text, .. } => answer(text, width, lines),
        Item::Reasoning { text, live } => {
            let style = theme::fg(MUTED).add_modifier(Modifier::ITALIC);
            let limit = if *live || expanded { EXPANDED } else { 2 };
            excerpt(text, "  ┊ ", width, limit, style, lines);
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
        assert_eq!(
            plain(&transcript.lines(12, false)),
            ["▌ salut     ", "", "  Titre", "  Voici :", "    x = 1"]
        );
    }
}
