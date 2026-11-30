//! The conversation as the screen shows it: what the daemon pushes (text as it is written,
//! then the journal's entries) reduced to items, and those items drawn as lines, as a chat:
//! the user's messages in bubbles on the right, each turn of the model under a header that
//! names its engine, its reasoning in one row, its tool calls as a timeline of steps, and a
//! footer that says how the turn ended.
//!
//! Everything is read from the JSON as the daemon wrote it: an unknown block or field is
//! skipped, so a newer harness never breaks the display.
//!
//! Text being written is revealed at a steady pace rather than in the jumps its deltas
//! come in: a live item keeps all the text received and shows a part of it that grows each
//! frame (see [`Transcript::advance`]). Each item's lines are kept until it changes, so a
//! frame wraps only the text that moved.
use super::theme::{self, Family, ACCENT, BLUE, FAINT, GREEN, MUTED, RED, TEXT};
use super::wrap::{pad, truncate, width as text_width, wrap};
use crate::i18n::{self, Lang};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::collections::{HashSet, VecDeque};
use std::time::{Duration, Instant};

/// Lines of a reasoning shown below its row while the model reasons.
const THINKING_LINES: usize = 3;
/// Lines of a tool's input, output or reasoning shown once expanded: a transcript stays
/// scrollable whatever a tool printed.
const EXPANDED: usize = 200;
/// The same number of dots in every frame: frames of 3 and 4 dots read as a blink.
pub const SPINNER: [&str; 8] = ["⣾", "⣽", "⣻", "⢿", "⡿", "⣟", "⣯", "⣷"];

/// A step of a sub-agent, as the harness journals it (`agent.started`, `.cell`, `.output`,
/// `.message`, `.finished`).
#[derive(Debug, Clone, PartialEq)]
pub struct AgentStep {
    /// The sub-agent's id: the steps of one agent share it.
    pub id: String,
    pub step: String,
    /// Its title, or the declared agent's name.
    pub name: String,
    /// The first line of what the step says.
    pub text: String,
    /// `Some(false)`: a finished agent that failed.
    pub ok: Option<bool>,
}

#[derive(Debug, PartialEq)]
pub struct Tool {
    pub id: String,
    pub name: String,
    /// Its code when it has one, else its input as compact JSON.
    pub input: String,
    /// The language its input is highlighted in once expanded; empty: plain.
    pub language: &'static str,
    /// What it acts on, in one line: the first line of its code, or its main argument.
    pub target: String,
    /// `None` while it runs.
    pub status: Option<String>,
    pub output: String,
    pub error: Option<String>,
    /// When the call appeared, and how long it took to its result (the client's clock).
    pub started: Option<Instant>,
    pub took: Option<Duration>,
    /// The sub-agents it delegated to, their steps in order.
    pub agents: Vec<AgentStep>,
    /// Drawn in blue: a web step of an engine that searches the web (Grok).
    pub web: bool,
}

/// The header of a turn of the model: what it runs on.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Head {
    pub family: Family,
    pub engine: String,
    pub model: String,
    pub effort: Option<String>,
}

/// What the model wrote before it answered.
#[derive(Debug, PartialEq)]
pub struct Reasoning {
    pub text: String,
    /// Still being written: its text comes from deltas.
    pub live: bool,
    pub family: Family,
    /// The first delta, and the time to the first item after it: the model is thinking
    /// while the first is known and not the second.
    pub since: Option<Instant>,
    pub took: Option<Duration>,
}

impl Reasoning {
    pub fn thinking(&self) -> bool {
        self.since.is_some() && self.took.is_none()
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Outcome {
    Done,
    Stopped,
    Failed,
}

/// The end of a turn: how it ended, how long it ran, the tools it called, and what the
/// activity says of the context and of the cost of the turn.
#[derive(Debug, Clone, PartialEq)]
pub struct Footer {
    pub outcome: Outcome,
    pub took: Duration,
    pub tools: usize,
    pub tokens: Option<u64>,
    pub usd: Option<f64>,
}

#[derive(Debug, PartialEq)]
pub enum Item {
    User(String),
    Head(Head),
    /// `live`: still being written, its text comes from deltas.
    Assistant {
        text: String,
        live: bool,
    },
    Reasoning(Reasoning),
    Tool(Tool),
    /// Steps of sub-agents that no `delegate` call of the turn holds.
    Agents(Vec<AgentStep>),
    /// Something the harness says about the turn (refusal, limit, failed turn).
    Notice(String),
    /// A call codecli made that the harness refused.
    Error(String),
    Info(String),
    Footer(Footer),
}

impl Item {
    /// A step of the timeline: two of them in a row are joined by a rule.
    fn is_step(&self) -> bool {
        matches!(self, Item::Tool(_) | Item::Agents(_))
    }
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
    open: bool,
    english: bool,
    shown: Option<usize>,
    len: u64,
    more: u64,
    flags: u64,
    /// What moves with time: the spinner's frame, the seconds of a reasoning.
    clock: u64,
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
    /// The header of the turn that started, drawn before its first item.
    head: Option<Head>,
    /// The engine of the turn: the word of its reasoning, its web steps.
    family: Family,
    /// Where the turn running started in `items`.
    turn_from: usize,
    /// The items clicked open, or closed when all are expanded.
    toggled: HashSet<usize>,
    /// The spinner's frame of the next drawing.
    tick: Cell<usize>,
}

/// The code of a tool call when it has one, else its input as compact JSON.
fn input_text(input: &Value) -> String {
    match input.get("code").and_then(Value::as_str) {
        Some(code) => code.to_owned(),
        None if input.is_null() => String::new(),
        None => input.to_string(),
    }
}

/// The language a call's input is read in: `run_code` runs Python, a shell its command.
fn input_language(name: &str, input: &Value) -> &'static str {
    let name = name.to_ascii_lowercase();
    if input.get("code").and_then(Value::as_str).is_some() {
        return match name.as_str() {
            "shell" | "bash" | "powershell" => "sh",
            _ => "python",
        };
    }
    match input {
        Value::Null => "",
        _ => "json",
    }
}

/// What a call acts on, in one line: the first line of its code, else its main argument.
fn target_of(input: &Value) -> String {
    let first_line = |text: &str| {
        text.lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or_default()
            .to_owned()
    };
    let flat = |value: &Value| match value {
        Value::String(text) => Some(first_line(text)),
        Value::Array(parts) if parts.iter().all(Value::is_string) => Some(
            parts
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(" "),
        ),
        _ => None,
    };
    const KEYS: [&str; 12] = [
        "code",
        "command",
        "cmd",
        "file_path",
        "filePath",
        "path",
        "pattern",
        "query",
        "url",
        "description",
        "title",
        "prompt",
    ];
    for key in KEYS {
        if let Some(found) = input
            .get(key)
            .and_then(flat)
            .filter(|text| !text.is_empty())
        {
            return found;
        }
    }
    // A delegation: the title of its first agent.
    if let Some(title) = input["agents"][0]["title"].as_str() {
        return first_line(title);
    }
    match input {
        Value::Object(fields) => fields
            .values()
            .find_map(|value| flat(value).filter(|text| !text.is_empty()))
            .unwrap_or_default(),
        Value::Null => String::new(),
        other => first_line(&other.to_string()),
    }
}

/// The kind of a tool, read from its name.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Delegate,
    Web,
    Search,
    Write,
    Read,
    Run,
    Other,
}

impl Kind {
    pub fn of(name: &str) -> Self {
        let name = name.to_ascii_lowercase();
        let has = |words: &[&str]| words.iter().any(|word| name.contains(word));
        if has(&["delegate", "agent", "task", "spawn"]) {
            Self::Delegate
        } else if has(&["web", "fetch", "browse", "url", "http"]) {
            Self::Web
        } else if has(&["search", "grep", "glob", "find"]) {
            Self::Search
        } else if has(&["write", "edit", "patch", "create", "replace", "apply"]) {
            Self::Write
        } else if has(&["read", "view", "open", "list", "cat"]) {
            Self::Read
        } else if has(&[
            "run", "exec", "shell", "bash", "command", "code", "python", "terminal",
        ]) {
            Self::Run
        } else {
            Self::Other
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Delegate => "⑂",
            Self::Web => "◍",
            Self::Search => "⌕",
            Self::Write => "✎",
            Self::Read => "▤",
            Self::Run => "⌘",
            Self::Other => "•",
        }
    }
}

/// `12s` (`12 s` in French); under ten seconds with its tenth when `tenths`; then
/// `1m 04s` (`1 min 04 s`).
pub fn duration(took: Duration, tenths: bool) -> String {
    let french = i18n::lang() == Lang::Fr;
    let seconds = took.as_secs();
    if seconds >= 60 {
        let (minutes, rest) = (seconds / 60, seconds % 60);
        return match french {
            true => format!("{minutes} min {rest:02} s"),
            false => format!("{minutes}m {rest:02}s"),
        };
    }
    let text = match tenths && seconds < 10 {
        true => format!("{:.1}", took.as_secs_f64()),
        false => seconds.to_string(),
    };
    match french {
        true => format!("{} s", text.replace('.', ",")),
        false => format!("{text}s"),
    }
}

/// `11.2k` (`11,2 k` in French), `950`, `1.3M`.
fn compact(value: u64) -> String {
    let french = i18n::lang() == Lang::Fr;
    let (number, unit) = match value {
        0..=999 => return value.to_string(),
        1_000..=999_999 => (value as f64 / 1_000.0, "k"),
        _ => (value as f64 / 1_000_000.0, "M"),
    };
    let text = format!("{number:.1}");
    match french {
        true => format!("{} {unit}", text.replace('.', ",")),
        false => format!("{text}{unit}"),
    }
}

impl Transcript {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn push(&mut self, item: Item) {
        self.add(item, Instant::now());
    }

    /// `item` at the end: an item after a reasoning ends its time, and the first item of
    /// what the model does in a turn comes after the turn's header.
    fn add(&mut self, item: Item, now: Instant) {
        if !matches!(item, Item::Reasoning(_)) {
            self.close_thinking(now);
        }
        let content = matches!(
            item,
            Item::Assistant { .. } | Item::Reasoning(_) | Item::Tool(_) | Item::Agents(_)
        );
        if content {
            if let Some(head) = self.head.take() {
                self.items.push(Item::Head(head));
            }
        }
        self.items.push(item);
    }

    /// A reasoning still timed ends now: something else came after it.
    fn close_thinking(&mut self, now: Instant) {
        let from = self.turn_from.min(self.items.len());
        let mut closed = Vec::new();
        for (at, item) in self.items.iter_mut().enumerate().skip(from) {
            if let Item::Reasoning(reasoning) = item {
                if let (Some(since), None) = (reasoning.since, reasoning.took) {
                    reasoning.took = Some(now.saturating_duration_since(since));
                    closed.push(at);
                }
            }
        }
        for at in closed {
            self.forget_lines(at);
        }
    }

    /// `later` after this conversation: a message sent while a past one was being read,
    /// its turn still running.
    pub fn append(&mut self, later: Transcript) {
        let from = self.items.len();
        self.items.extend(later.items);
        self.turn_from = from + later.turn_from;
        (self.head, self.family) = (later.head, later.family);
    }

    /// A turn starts: its header comes before what the model does first.
    pub fn begin_turn(&mut self, head: Head) {
        self.family = head.family;
        self.head = Some(head);
        self.turn_from = self.items.len();
    }

    /// The turn ended: nothing is being written any more, and its footer says how.
    pub fn end_turn(
        &mut self,
        outcome: Outcome,
        took: Duration,
        tokens: Option<u64>,
        usd: Option<f64>,
    ) {
        self.settle();
        let tools = self.items[self.turn_from.min(self.items.len())..]
            .iter()
            .filter(|item| matches!(item, Item::Tool(_)))
            .count();
        self.items.push(Item::Footer(Footer {
            outcome,
            took,
            tools,
            tokens,
            usd,
        }));
        self.turn_from = self.items.len();
    }

    /// The activity read after the last turn ended: its footer says it.
    pub fn update_footer(&mut self, tokens: Option<u64>, usd: Option<f64>) {
        let footer = |item: &Item| matches!(item, Item::Footer(_));
        let Some(at) = self.items.iter().rposition(footer) else {
            return;
        };
        if let Item::Footer(footer) = &mut self.items[at] {
            if footer.outcome != Outcome::Done {
                return;
            }
            (footer.tokens, footer.usd) = (tokens.or(footer.tokens), usd.or(footer.usd));
        }
        self.forget_lines(at);
    }

    /// Whether the item at `at` shows all it holds: clicked open, or all expanded and
    /// not clicked closed.
    fn open(&self, at: usize, expanded: bool) -> bool {
        expanded != self.toggled.contains(&at)
    }

    /// A click on the row of a reasoning or of a step: it opens, or closes.
    pub fn toggle(&mut self, at: usize) {
        if !self.toggled.remove(&at) {
            self.toggled.insert(at);
        }
    }

    /// The spinner's frame the next drawing shows.
    pub fn set_tick(&self, tick: usize) {
        self.tick.set(tick);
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
            Some(Item::Reasoning(Reasoning { live: true, .. })) => reasoning,
            Some(Item::Assistant { live: true, .. }) => !reasoning,
            _ => false,
        };
        if !live {
            let text = String::new();
            let item = match reasoning {
                true => Item::Reasoning(Reasoning {
                    text,
                    live: true,
                    family: self.family,
                    since: Some(now),
                    took: None,
                }),
                false => Item::Assistant { text, live: true },
            };
            self.add(item, now);
        }
        let at = self.items.len() - 1;
        let end = match &mut self.items[at] {
            Item::Reasoning(Reasoning { text: so_far, .. })
            | Item::Assistant { text: so_far, .. } => {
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
            Item::Assistant { text, .. } | Item::Reasoning(Reasoning { text, .. }) => Some(text),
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

    /// The lines of the item at `at` are drawn again.
    fn forget_lines(&mut self, at: usize) {
        if let Some(slot) = self.cache.get_mut().get_mut(at) {
            *slot = None;
        }
    }

    /// The item at `at` changed in place: its text shows whole, its lines are drawn again.
    fn changed(&mut self, at: usize) {
        self.reveals.retain(|reveal| reveal.at != at);
        self.forget_lines(at);
    }

    /// Entries the journal committed: a message replaces the text streamed for it, a
    /// tool result completes its call.
    pub fn entries(&mut self, entries: &Value) {
        let now = Instant::now();
        for entry in entries.as_array().into_iter().flatten() {
            let role = entry["role"].as_str().unwrap_or_default();
            for block in entry["content"].as_array().into_iter().flatten() {
                self.block(role, block, now);
            }
        }
    }

    /// The conversation of a past session as `harness_transcript` gives it: the user's
    /// messages too, which a live session shows from the moment they are sent. Each turn
    /// is headed by `head`, when it is known.
    pub fn history(&mut self, entries: &Value, head: Option<Head>) {
        let now = Instant::now();
        for entry in entries.as_array().into_iter().flatten() {
            let role = entry["role"].as_str().unwrap_or_default();
            for block in entry["content"].as_array().into_iter().flatten() {
                match (role, block["type"].as_str(), block["text"].as_str()) {
                    ("user", Some("text"), Some(text)) => {
                        // The list of attached files is the harness's, not the user's words.
                        let said = text.split("\n\nFiles attached by the user").next();
                        self.push(Item::User(said.unwrap_or_default().trim_end().to_owned()));
                        if let Some(head) = &head {
                            self.begin_turn(head.clone());
                        }
                    }
                    _ => self.block(role, block, now),
                }
            }
        }
        self.settle();
    }

    fn block(&mut self, role: &str, block: &Value, now: Instant) {
        let text = |key: &str| block[key].as_str().unwrap_or_default().to_owned();
        match (block["type"].as_str().unwrap_or_default(), role) {
            // The user's own message is on the screen since they sent it.
            ("text", "user") => {}
            ("text", "system") => self.add(Item::Notice(text("text")), now),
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
                    None => self.add(
                        Item::Assistant {
                            text: text("text"),
                            live: false,
                        },
                        now,
                    ),
                }
            }
            ("reasoning", _) => {
                let live =
                    |item: &Item| matches!(item, Item::Reasoning(Reasoning { live: true, .. }));
                match self.items.iter().rposition(live) {
                    Some(at) => {
                        if let Item::Reasoning(reasoning) = &mut self.items[at] {
                            reasoning.text = text("text");
                            reasoning.live = false;
                        }
                        self.changed(at);
                    }
                    // Committed without deltas: nothing says how long it took.
                    None => self.add(
                        Item::Reasoning(Reasoning {
                            text: text("text"),
                            live: false,
                            family: self.family,
                            since: None,
                            took: None,
                        }),
                        now,
                    ),
                }
            }
            ("tool_use", _) => {
                let name = text("name");
                let input = &block["input"];
                let web = self.family == Family::Grok && Kind::of(&name) == Kind::Web;
                self.add(
                    Item::Tool(Tool {
                        id: text("id"),
                        language: input_language(&name, input),
                        target: target_of(input),
                        input: input_text(input),
                        name,
                        status: None,
                        output: String::new(),
                        error: None,
                        started: Some(now),
                        took: None,
                        agents: Vec::new(),
                        web,
                    }),
                    now,
                );
            }
            ("tool_result", _) => {
                let id = text("toolUseId");
                let call = |item: &Item| matches!(item, Item::Tool(tool) if tool.id == id);
                let at = match self.items.iter().rposition(call) {
                    Some(at) => at,
                    None => {
                        self.add(
                            Item::Tool(Tool {
                                id: id.clone(),
                                name: tr!("tool", "outil").to_owned(),
                                input: String::new(),
                                language: "",
                                target: String::new(),
                                status: None,
                                output: String::new(),
                                error: None,
                                started: None,
                                took: None,
                                agents: Vec::new(),
                                web: false,
                            }),
                            now,
                        );
                        self.items.len() - 1
                    }
                };
                if let Item::Tool(tool) = &mut self.items[at] {
                    tool.status = Some(text("status"));
                    tool.output = text("output");
                    tool.error = block["error"].as_str().map(str::to_owned);
                    tool.took = tool
                        .started
                        .map(|started| now.saturating_duration_since(started));
                }
                self.changed(at);
            }
            ("notice", _) => self.add(Item::Notice(text("text")), now),
            ("agent", _) => {
                let what = [text("title"), text("text")]
                    .into_iter()
                    .find(|part| !part.is_empty())
                    .unwrap_or_default();
                let name = [text("title"), text("agent"), text("engine")]
                    .into_iter()
                    .find(|part| !part.is_empty())
                    .unwrap_or_else(|| tr!("agent", "agent").to_owned());
                let said = match text("text") {
                    said if said.trim().is_empty() => what,
                    said => said,
                };
                let step = AgentStep {
                    id: text("agentId"),
                    step: text("step"),
                    name,
                    text: said
                        .lines()
                        .map(str::trim)
                        .find(|line| !line.is_empty())
                        .unwrap_or_default()
                        .to_owned(),
                    ok: block["ok"].as_bool(),
                };
                self.agent(step, now);
            }
            _ => {}
        }
    }

    /// A step of a sub-agent: under the `delegate` call of the turn that started it, else
    /// with the steps before it.
    fn agent(&mut self, step: AgentStep, now: Instant) {
        let turn = self
            .items
            .iter()
            .rposition(|item| matches!(item, Item::User(_)))
            .map_or(0, |at| at + 1);
        let delegate = |item: &Item| matches!(item, Item::Tool(tool) if Kind::of(&tool.name) == Kind::Delegate);
        if let Some(at) = self.items[turn..].iter().rposition(delegate) {
            let at = turn + at;
            if let Item::Tool(tool) = &mut self.items[at] {
                tool.agents.push(step);
            }
            return self.forget_lines(at);
        }
        let last = self.items.len().checked_sub(1);
        if let Some(Item::Agents(steps)) = self.items.last_mut() {
            steps.push(step);
            if let Some(at) = last {
                self.forget_lines(at);
            }
            return;
        }
        self.add(Item::Agents(vec![step]), now);
    }

    /// The names a `$` mention may take; the messages are drawn again when they change.
    pub fn set_mentions(&mut self, names: Vec<String>) {
        if self.mentions != names {
            self.mentions = names;
            self.cache.get_mut().clear();
        }
    }

    /// The turn ended: nothing is being written any more, what was is shown whole, a
    /// reasoning's time ends, and a tool without a result did not return.
    pub fn settle(&mut self) {
        self.close_thinking(Instant::now());
        self.reveals.clear();
        self.stepped = None;
        self.head = None;
        self.cache.get_mut().clear();
        for item in &mut self.items {
            match item {
                Item::Assistant { live, .. } | Item::Reasoning(Reasoning { live, .. }) => {
                    *live = false
                }
                Item::Tool(tool) if tool.status.is_none() => {
                    tool.status = Some("no_result".to_owned())
                }
                _ => {}
            }
        }
    }

    /// What the lines of the item at `at` are drawn from.
    fn key(&self, at: usize, width: usize, expanded: bool) -> Key {
        let tick = self.tick.get() as u64;
        let millis = |took: Option<Duration>| took.map_or(0, |took| took.as_millis() as u64 + 1);
        let steps_len = |steps: &[AgentStep]| {
            steps
                .iter()
                .map(|step| (step.text.len() + step.step.len() + 1) as u64)
                .sum::<u64>()
        };
        let (len, more, flags, clock) = match &self.items[at] {
            Item::User(text) | Item::Notice(text) | Item::Error(text) | Item::Info(text) => {
                (text.len() as u64, 0, 0, 0)
            }
            Item::Head(head) => (
                (head.engine.len() + head.model.len()) as u64,
                head.effort
                    .as_ref()
                    .map_or(0, |effort| effort.len() as u64 + 1),
                0,
                0,
            ),
            Item::Assistant { text, live } => (text.len() as u64, 0, u64::from(*live), 0),
            Item::Reasoning(reasoning) => {
                let thinking = reasoning.thinking();
                let clock = match reasoning.since.filter(|_| thinking) {
                    Some(since) => (tick << 20) | since.elapsed().as_secs(),
                    None => 0,
                };
                (
                    reasoning.text.len() as u64,
                    millis(reasoning.took),
                    u64::from(reasoning.live) | (u64::from(thinking) << 1),
                    clock,
                )
            }
            Item::Tool(tool) => {
                let running = tool.status.is_none() || agents_running(&tool.agents);
                (
                    (tool.input.len() + tool.name.len()) as u64,
                    (tool.output.len() + tool.error.as_ref().map_or(0, |error| error.len() + 1))
                        as u64
                        + (steps_len(&tool.agents) << 24),
                    match tool.status.as_deref() {
                        None => 0,
                        Some("ok") => 1,
                        Some(_) => 2,
                    } | (millis(tool.took) << 2),
                    if running { tick + 1 } else { 0 },
                )
            }
            Item::Agents(steps) => (
                steps.len() as u64,
                steps_len(steps),
                0,
                if agents_running(steps) { tick + 1 } else { 0 },
            ),
            Item::Footer(footer) => (
                footer.tokens.map_or(0, |tokens| tokens + 1),
                footer.usd.map_or(0, |usd| usd.to_bits()),
                footer.outcome as u64 | ((footer.tools as u64) << 2),
                footer.took.as_secs(),
            ),
        };
        Key {
            width,
            open: self.open(at, expanded),
            english: i18n::lang() == Lang::En,
            shown: self.shown(at),
            len,
            more,
            flags,
            clock,
        }
    }

    /// Each item's lines, drawn again only where they changed.
    fn draw_items(&self, width: usize, expanded: bool) {
        let mut cache = self.cache.borrow_mut();
        cache.resize_with(self.items.len(), || None);
        let tick = self.tick.get();
        for (at, slot) in cache.iter_mut().enumerate() {
            let key = self.key(at, width, expanded);
            if slot.as_ref().is_some_and(|(drawn, _)| *drawn == key) {
                continue;
            }
            let mut lines = Vec::new();
            let look = Look {
                width: width.max(8),
                open: key.open,
                tick,
                mentions: &self.mentions,
            };
            item_lines(&self.items[at], key.shown, &look, &mut lines);
            *slot = Some((key, lines));
        }
    }

    /// Calls `each` with the lines of the conversation from `skip` on, `take` of them, and
    /// with the item a click on that line opens or closes (the first line of a finished
    /// reasoning or of a step); the number of lines of the whole conversation.
    ///
    /// Between two items, a blank line; none after a turn's header, and a rule between
    /// two steps of the timeline.
    fn walk(
        &self,
        width: usize,
        expanded: bool,
        skip: usize,
        take: usize,
        mut each: impl FnMut(&Line<'static>, Option<usize>),
    ) -> usize {
        self.draw_items(width, expanded);
        let cache = self.cache.borrow();
        let blank = Line::default();
        let join = Line::styled("  │", theme::fg(FAINT));
        let wanted = skip..skip.saturating_add(take);
        let mut total = 0;
        let mut previous: Option<&Item> = None;
        for (at, (item, slot)) in self.items.iter().zip(cache.iter()).enumerate() {
            let between = match previous {
                None | Some(Item::Head(_)) => None,
                Some(before) if before.is_step() && item.is_step() => Some(&join),
                Some(_) => Some(&blank),
            };
            previous = Some(item);
            if let Some(line) = between {
                if wanted.contains(&total) {
                    each(line, None);
                }
                total += 1;
            }
            let opens = match item {
                Item::Reasoning(reasoning) => !reasoning.thinking(),
                Item::Tool(_) | Item::Agents(_) => true,
                _ => false,
            };
            let lines = slot.as_ref().map(|(_, lines)| lines.as_slice());
            for (row, line) in lines.unwrap_or_default().iter().enumerate() {
                if wanted.contains(&total) {
                    each(line, (opens && row == 0).then_some(at));
                }
                total += 1;
            }
        }
        total
    }

    /// Lines of the whole conversation, `width` columns wide.
    pub fn line_count(&self, width: usize, expanded: bool) -> usize {
        self.walk(width, expanded, 0, 0, |_, _| {})
    }

    /// `take` lines of the conversation from `skip` on: only what the screen shows is
    /// copied; with each, the item a click on it opens or closes.
    pub fn window(
        &self,
        width: usize,
        expanded: bool,
        skip: usize,
        take: usize,
    ) -> (Vec<Line<'static>>, Vec<Option<usize>>) {
        let mut lines = Vec::new();
        let mut opens = Vec::new();
        self.walk(width, expanded, skip, take, |line, item| {
            lines.push(line.clone());
            opens.push(item);
        });
        (lines, opens)
    }

    /// Every item as lines `width` columns wide.
    #[cfg(test)]
    pub fn lines(&self, width: usize, expanded: bool) -> Vec<Line<'static>> {
        self.window(width, expanded, 0, usize::MAX).0
    }
}

/// Whether one of the sub-agents of `steps` has not finished.
fn agents_running(steps: &[AgentStep]) -> bool {
    let mut ids: Vec<&str> = steps.iter().map(|step| step.id.as_str()).collect();
    ids.dedup();
    ids.iter().any(|id| {
        !steps
            .iter()
            .any(|step| step.id == *id && step.step == "finished")
    })
}

/// How an item is drawn: its width, whether it shows all it holds, the spinner's frame,
/// the names a `$` mention takes.
struct Look<'a> {
    width: usize,
    open: bool,
    tick: usize,
    mentions: &'a [String],
}

impl Look<'_> {
    fn spinner(&self) -> &'static str {
        SPINNER[self.tick % SPINNER.len()]
    }
}

/// `text` wrapped, each line after `prefix`; at most `limit` lines, then the count left out.
fn excerpt(
    text: &str,
    prefix: &str,
    width: usize,
    limit: usize,
    style: Style,
    lines: &mut Vec<Line<'static>>,
) {
    let text = text.trim_end();
    if text.is_empty() {
        return;
    }
    let wrapped = wrap(text, width.saturating_sub(text_width(prefix)));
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

/// The user's message: a bubble on the surface at the right of the conversation, at most
/// three quarters of its width, its placeholders and mentions in blue.
fn bubble(text: &str, look: &Look, lines: &mut Vec<Line<'static>>) {
    let most = (look.width * 3 / 4).max(8).min(look.width);
    let rows = wrap(text, most.saturating_sub(2));
    let inner = rows.iter().map(|row| text_width(row)).max().unwrap_or(0);
    let left = look.width.saturating_sub(inner + 2);
    for row in rows {
        let mut spans = vec![
            Span::raw(" ".repeat(left)),
            Span::styled(" ", theme::on_surface(TEXT)),
        ];
        spans.extend(super::paste::spans(
            &pad(&row, inner),
            theme::on_surface(TEXT),
            theme::on_surface(BLUE),
            look.mentions,
        ));
        spans.push(Span::styled(" ", theme::on_surface(TEXT)));
        lines.push(Line::from(spans));
    }
}

/// `◆ Codex · GPT-6.2-Sol · high`: the mark and the engine in the engine's colour.
fn head_line(head: &Head, width: usize) -> Line<'static> {
    let color = head.family.color();
    let mut rest = String::new();
    for part in [Some(&head.model), head.effort.as_ref()]
        .into_iter()
        .flatten()
    {
        if !part.is_empty() {
            rest.push_str(" · ");
            rest.push_str(part);
        }
    }
    let engine = truncate(&head.engine, width.saturating_sub(4));
    let room = width.saturating_sub(4 + text_width(&engine));
    Line::from(vec![
        Span::styled("  ◆ ", theme::fg(color)),
        Span::styled(engine, theme::bold(color)),
        Span::styled(truncate(&rest, room), theme::fg(MUTED)),
    ])
}

/// The word of a reasoning: Codex reasons, the others think.
fn reasoning_label(reasoning: &Reasoning) -> String {
    let codex = reasoning.family == Family::Codex;
    if reasoning.thinking() {
        return match codex {
            true => tr!("Reasoning…", "Raisonnement…"),
            false => tr!("Thinking…", "Réflexion…"),
        }
        .to_owned();
    }
    match (reasoning.took.map(|took| duration(took, false)), codex) {
        (Some(took), true) => trf!("Reasoned for {took}", "Raisonnement : {took}"),
        (Some(took), false) => trf!("Thought for {took}", "Réflexion : {took}"),
        (None, true) => tr!("Reasoning", "Raisonnement").to_owned(),
        (None, false) => tr!("Thought", "Réflexion").to_owned(),
    }
}

/// While the model reasons, `⣾ Thinking… 4s` and its last lines; then one row,
/// `▸ Thought for 6s`, that opens on its text.
fn reasoning_lines(reasoning: &Reasoning, text: &str, look: &Look, lines: &mut Vec<Line<'static>>) {
    let style = theme::fg(MUTED).add_modifier(Modifier::ITALIC);
    let label = reasoning_label(reasoning);
    if reasoning.thinking() {
        let seconds = reasoning
            .since
            .map_or(Duration::ZERO, |since| since.elapsed());
        lines.push(Line::from(vec![
            Span::styled(
                format!("  {} ", look.spinner()),
                theme::fg(reasoning.family.color()),
            ),
            Span::styled(
                format!("{label} {}", duration(seconds, false)),
                theme::fg(MUTED),
            ),
        ]));
        let wrapped = wrap(text.trim_end(), look.width.saturating_sub(4));
        let wrapped: Vec<&String> = wrapped.iter().filter(|line| !line.is_empty()).collect();
        let from = wrapped.len().saturating_sub(THINKING_LINES);
        for line in &wrapped[from..] {
            lines.push(Line::from(vec![
                Span::styled("  │ ", theme::fg(FAINT)),
                Span::styled((*line).clone(), style),
            ]));
        }
        return;
    }
    let arrow = if look.open { "▾" } else { "▸" };
    lines.push(Line::from(vec![
        Span::styled(format!("  {arrow} "), theme::fg(FAINT)),
        Span::styled(label, theme::fg(MUTED)),
    ]));
    if look.open {
        excerpt(text, "  │ ", look.width, EXPANDED, style, lines);
    }
}

/// The state of a step: its spinner while it runs, `✓` or `✗` once it ended.
fn mark(running: bool, ok: bool, look: &Look) -> (&'static str, ratatui::style::Color) {
    match (running, ok) {
        (true, _) => (look.spinner(), ACCENT),
        (false, true) => ("✓", GREEN),
        (false, false) => ("✗", RED),
    }
}

/// One row of the timeline: `  ✓ ⌘ run_code  print(1)        0.4s`, the target cut to
/// what fits and the duration at the right edge.
fn step_row(
    indent: usize,
    state: (&'static str, ratatui::style::Color),
    icon: Option<(&'static str, Style)>,
    name: (&str, Style),
    target: &str,
    took: Option<Duration>,
    width: usize,
) -> Line<'static> {
    let took = took.map(|took| duration(took, true)).unwrap_or_default();
    let mut spans = vec![
        Span::raw(" ".repeat(indent)),
        Span::styled(format!("{} ", state.0), theme::fg(state.1)),
    ];
    let mut used = indent + 2;
    if let Some((icon, style)) = icon {
        spans.push(Span::styled(format!("{icon} "), style));
        used += 2;
    }
    let name_text = truncate(name.0, width.saturating_sub(used + 1));
    used += text_width(&name_text);
    spans.push(Span::styled(name_text, name.1));
    let tail = match took.is_empty() {
        true => 0,
        false => text_width(&took) + 2,
    };
    let room = width.saturating_sub(used + 2 + tail);
    if !target.is_empty() && room >= 4 {
        let target = truncate(target, room);
        used += 2 + text_width(&target);
        spans.push(Span::styled(format!("  {target}"), theme::fg(MUTED)));
    }
    if !took.is_empty() && used + tail <= width {
        let gap = width - used - text_width(&took);
        spans.push(Span::styled(
            format!("{}{took}", " ".repeat(gap)),
            theme::fg(FAINT),
        ));
    }
    Line::from(spans)
}

/// The sub-agents of `steps`, one row each under their step (`indent` columns in), their
/// every step below them when `open`.
fn agent_rows(steps: &[AgentStep], indent: usize, look: &Look, lines: &mut Vec<Line<'static>>) {
    let mut ids: Vec<&str> = Vec::new();
    for step in steps {
        if !ids.contains(&step.id.as_str()) {
            ids.push(&step.id);
        }
    }
    for id in ids {
        let own: Vec<&AgentStep> = steps.iter().filter(|step| step.id == id).collect();
        let finished = own.iter().find(|step| step.step == "finished");
        let state = mark(
            finished.is_none(),
            finished.is_none_or(|step| step.ok != Some(false)),
            look,
        );
        let last = own.last().map(|step| step_said(step)).unwrap_or_default();
        let name = own
            .first()
            .map(|step| step.name.as_str())
            .unwrap_or_default();
        lines.push(step_row(
            indent,
            state,
            None,
            (name, theme::fg(TEXT)),
            &last,
            None,
            look.width,
        ));
        if look.open {
            for step in &own {
                lines.push(Line::from(vec![
                    Span::raw(" ".repeat(indent + 2)),
                    Span::styled("· ", theme::fg(FAINT)),
                    Span::styled(
                        truncate(&step_said(step), look.width.saturating_sub(indent + 4)),
                        theme::fg(MUTED),
                    ),
                ]));
            }
        }
    }
}

/// `cell: print(1)`: a step of a sub-agent and what it says, in the interface's language.
fn step_said(step: &AgentStep) -> String {
    let what = match step.step.as_str() {
        "started" => tr!("started", "démarré"),
        "cell" => tr!("cell", "cellule"),
        "output" => tr!("output", "sortie"),
        "message" => tr!("message", "message"),
        "finished" => tr!("finished", "terminé"),
        other => other,
    };
    match step.text.is_empty() {
        true => what.to_owned(),
        false => format!("{what}: {}", step.text),
    }
}

/// `text` on a panel under a step, at most [`EXPANDED`] of its lines.
fn tool_panel(
    label: &str,
    language: &str,
    text: &str,
    plain: ratatui::style::Color,
    width: usize,
    lines: &mut Vec<Line<'static>>,
) {
    let text = text.trim_end();
    if text.is_empty() {
        return;
    }
    let rows: Vec<&str> = text
        .split('\n')
        .map(|row| row.trim_end_matches('\r'))
        .collect();
    let shown = &rows[..rows.len().min(EXPANDED)];
    super::code::panel(label, language, shown, width, 4, plain, lines);
    if rows.len() > shown.len() {
        let left = rows.len() - shown.len();
        lines.push(Line::styled(
            trf!("    … {left} more line(s)", "    … {left} ligne(s) de plus"),
            theme::fg(FAINT),
        ));
    }
}

fn tool_lines(tool: &Tool, look: &Look, lines: &mut Vec<Line<'static>>) {
    let kind = Kind::of(&tool.name);
    let (icon_style, name_style) = match tool.web {
        true => (theme::bold(BLUE), theme::bold(BLUE)),
        false => (theme::fg(MUTED), theme::bold(TEXT)),
    };
    let running = tool.status.is_none();
    let ok = matches!(tool.status.as_deref(), None | Some("ok"));
    lines.push(step_row(
        2,
        mark(running, ok, look),
        Some((kind.icon(), icon_style)),
        (&tool.name, name_style),
        &tool.target,
        tool.took,
        look.width,
    ));
    agent_rows(&tool.agents, 6, look, lines);
    if look.open {
        let label = match tool.language {
            "" | "json" => tr!("input", "entrée"),
            language => language,
        };
        tool_panel(label, tool.language, &tool.input, TEXT, look.width, lines);
        tool_panel(
            tr!("output", "sortie"),
            "",
            &tool.output,
            TEXT,
            look.width,
            lines,
        );
        if let Some(error) = &tool.error {
            tool_panel(tr!("error", "erreur"), "", error, RED, look.width, lines);
        }
        return;
    }
    // A step that failed says why without being opened.
    if !ok {
        let why = tool.error.as_deref().unwrap_or(&tool.output);
        if let Some(first) = why.lines().map(str::trim).find(|line| !line.is_empty()) {
            lines.push(Line::from(vec![
                Span::styled("    ╰ ", theme::fg(FAINT)),
                Span::styled(
                    truncate(first, look.width.saturating_sub(6)),
                    theme::fg(RED),
                ),
            ]));
        }
    }
}

fn footer_line(footer: &Footer) -> Line<'static> {
    let took = duration(footer.took, false);
    let (text, color) = match footer.outcome {
        Outcome::Stopped => (
            trf!("■ stopped after {took}", "■ arrêté après {took}"),
            FAINT,
        ),
        Outcome::Failed => (trf!("✗ failed after {took}", "✗ échec après {took}"), RED),
        Outcome::Done => {
            let mut parts = vec![trf!("✓ done in {took}", "✓ terminé en {took}")];
            match footer.tools {
                0 => {}
                1 => parts.push(tr!("1 tool", "1 outil").to_owned()),
                count => parts.push(trf!("{count} tools", "{count} outils")),
            }
            if let Some(tokens) = footer.tokens.filter(|tokens| *tokens > 0) {
                let tokens = compact(tokens);
                parts.push(trf!("{tokens} tokens", "{tokens} jetons"));
            }
            if let Some(usd) = footer.usd.filter(|usd| *usd > 0.0) {
                parts.push(super::activity::dollars(usd));
            }
            (parts.join(" · "), FAINT)
        }
    };
    Line::styled(format!("  {text}"), theme::fg(color))
}

/// The lines of `item`; of a text being revealed, its first `shown` bytes only.
fn item_lines(item: &Item, shown: Option<usize>, look: &Look, lines: &mut Vec<Line<'static>>) {
    let width = look.width;
    let part = |text: &str| -> String {
        let end = shown.unwrap_or(text.len()).min(text.len());
        text[..end].to_owned()
    };
    match item {
        Item::User(text) => bubble(text, look, lines),
        Item::Head(head) => lines.push(head_line(head, width)),
        Item::Assistant { text, .. } => answer(&part(text), width, lines),
        Item::Reasoning(reasoning) => {
            reasoning_lines(reasoning, &part(&reasoning.text), look, lines)
        }
        Item::Tool(tool) => tool_lines(tool, look, lines),
        Item::Agents(steps) => {
            let running = agents_running(steps);
            let ok = !steps
                .iter()
                .any(|step| step.step == "finished" && step.ok == Some(false));
            let mut names: Vec<&str> = Vec::new();
            for step in steps {
                if !names.contains(&step.name.as_str()) {
                    names.push(&step.name);
                }
            }
            lines.push(step_row(
                2,
                mark(running, ok, look),
                Some((Kind::Delegate.icon(), theme::fg(MUTED))),
                (tr!("sub-agents", "sous-agents"), theme::bold(TEXT)),
                &names.join(", "),
                None,
                width,
            ));
            agent_rows(steps, 6, look, lines);
        }
        Item::Notice(text) => excerpt(text, "  ! ", width, EXPANDED, theme::fg(ACCENT), lines),
        Item::Error(text) => excerpt(text, "  ✗ ", width, EXPANDED, theme::fg(RED), lines),
        Item::Info(text) => excerpt(text, "  · ", width, EXPANDED, theme::fg(MUTED), lines),
        Item::Footer(footer) => lines.push(footer_line(footer)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::with;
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

    /// The rows as text, their trailing spaces off.
    fn rows(transcript: &Transcript, width: usize, expanded: bool) -> Vec<String> {
        plain(&transcript.lines(width, expanded))
            .into_iter()
            .map(|row| row.trim_end().to_owned())
            .collect()
    }

    /// The colour of the first span of `line` that holds `text`.
    fn colour_of(line: &Line, text: &str) -> Option<ratatui::style::Color> {
        line.spans
            .iter()
            .find(|span| span.content.contains(text))
            .and_then(|span| span.style.fg.or(line.style.fg))
    }

    fn head(family: Family, engine: &str) -> Head {
        Head {
            family,
            engine: engine.into(),
            model: "GPT-6.2-Sol".into(),
            effort: Some("high".into()),
        }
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
        transcript.delta_at("text", "Bonjour, voici", start + Duration::from_secs(3));
        transcript.advance(start + FRAME);
        assert!(shown_text(&transcript, 1).len() < "Bonjour, voici".len());
        transcript.entries(&json!([
            { "role": "assistant", "content": [{ "type": "text", "text": "Bonjour, voici tout." }] },
        ]));
        assert_eq!(shown_text(&transcript, 1), "Bonjour, voici tout.");
        // The reasoning ended when the text began: one row that says how long it took.
        assert_eq!(
            rows(&transcript, 40, false),
            ["  ▸ Réflexion : 3 s", "", "  Bonjour, voici tout."]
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
            plain(&transcript.window(40, false, 96, 10).0),
            ["  · ligne 48", "", "  · ligne 49"]
        );
        // A tool's result changes its lines, kept until then.
        transcript.entries(&json!([{ "role": "assistant", "content": [
            { "type": "tool_use", "id": "t1", "name": "run_code", "input": null },
        ] }]));
        assert_eq!(
            plain(&transcript.window(40, false, 100, 5).0),
            ["  ⣾ ⌘ run_code"]
        );
        // The spinner turns with the ticks.
        transcript.set_tick(1);
        assert_eq!(
            plain(&transcript.window(40, false, 100, 5).0),
            ["  ⣽ ⌘ run_code"]
        );
        transcript.entries(&json!([{ "role": "tool", "content": [
            { "type": "tool_result", "toolUseId": "t1", "status": "ok", "output": "" },
        ] }]));
        let done = plain(&transcript.window(40, false, 100, 5).0);
        assert!(done[0].starts_with("  ✓ ⌘ run_code "), "{done:?}");
        // Its duration at the right edge.
        assert!(
            done[0].ends_with(" s") && done[0].chars().count() == 40,
            "{done:?}"
        );
    }

    #[test]
    fn a_tool_result_completes_its_call_and_a_click_opens_it() {
        let mut transcript = Transcript::default();
        transcript.entries(&json!([{ "role": "assistant", "content": [
            { "type": "tool_use", "id": "t1", "name": "run_code", "input": { "code": "\nprint(1)\nprint(2)" } },
        ] }]));
        assert_eq!(transcript.tools(), 1);
        transcript.entries(&json!([{ "role": "tool", "content": [
            { "type": "tool_result", "toolUseId": "t1", "status": "ok", "output": "1\n2\n" },
            { "type": "hologram" },
        ] }]));
        let Item::Tool(tool) = &transcript.items[0] else {
            panic!("{:?}", transcript.items);
        };
        assert_eq!(
            (
                tool.name.as_str(),
                tool.input.as_str(),
                tool.output.as_str()
            ),
            ("run_code", "\nprint(1)\nprint(2)", "1\n2\n")
        );
        assert_eq!(
            (tool.status.as_deref(), tool.language),
            (Some("ok"), "python")
        );
        // The first line of its code is its target; it took the time to its result.
        assert_eq!(tool.target, "print(1)");
        assert!(tool.took.is_some());
        let collapsed = rows(&transcript, 40, false);
        assert_eq!(collapsed.len(), 1);
        assert!(collapsed[0].starts_with("  ✓ ⌘ run_code  print(1)"));
        // A click on its row opens it: its code, highlighted as Python, then its output.
        let (_, opens) = transcript.window(40, false, 0, 10);
        assert_eq!(opens, [Some(0)]);
        transcript.toggle(0);
        let open = rows(&transcript, 40, false);
        assert_eq!(
            open[1..],
            [
                "     python",
                "",
                "     print(1)",
                "     print(2)",
                "",
                "     sortie",
                "     1",
                "     2",
                ""
            ]
        );
        let lines = transcript.lines(40, false);
        let print = lines[3].spans.iter().find(|span| span.content == "print");
        assert!(print.is_some_and(|span| span.style.fg != Some(TEXT)));
        // ctrl+o expands all, and the one clicked open closes then.
        assert_eq!(rows(&transcript, 40, true).len(), 1);
        transcript.toggle(0);
        assert_eq!(rows(&transcript, 40, true).len(), 10);
    }

    #[test]
    fn a_failed_step_says_why_and_steps_in_a_row_are_joined() {
        let mut transcript = Transcript::default();
        transcript.entries(&json!([{ "role": "assistant", "content": [
            { "type": "tool_use", "id": "a", "name": "Read", "input": { "file_path": "src/main.rs" } },
            { "type": "tool_use", "id": "b", "name": "Grep", "input": { "pattern": "fn main" } },
            { "type": "tool_use", "id": "c", "name": "WebFetch", "input": { "url": "https://x.dev" } },
            { "type": "tool_use", "id": "d", "name": "apply_patch", "input": { "changes": {} } },
            { "type": "tool_use", "id": "e", "name": "mystery", "input": null },
        ] }, { "role": "tool", "content": [
            { "type": "tool_result", "toolUseId": "a", "status": "ok", "output": "" },
            { "type": "tool_result", "toolUseId": "b", "status": "error", "output": "",
              "error": "motif invalide\ndétails" },
        ] }]));
        let lines = transcript.lines(60, false);
        let shown = rows(&transcript, 60, false);
        assert!(
            shown[0].starts_with("  ✓ ▤ Read  src/main.rs"),
            "{shown:#?}"
        );
        assert_eq!(shown[1], "  │");
        assert!(shown[2].starts_with("  ✗ ⌕ Grep  fn main"));
        assert_eq!(shown[3], "    ╰ motif invalide");
        assert_eq!(shown[4], "  │");
        assert!(shown[5].starts_with("  ⣾ ◍ WebFetch  https://x.dev"));
        assert!(shown[7].starts_with("  ⣾ ✎ apply_patch"));
        assert_eq!(shown[9], "  ⣾ • mystery");
        assert_eq!(colour_of(&lines[0], "✓"), Some(GREEN));
        assert_eq!(colour_of(&lines[1], "│"), Some(FAINT));
        assert_eq!(colour_of(&lines[2], "✗"), Some(RED));
        assert_eq!(colour_of(&lines[3], "motif"), Some(RED));
        assert_eq!(colour_of(&lines[5], "⣾"), Some(ACCENT));
        // Text between two steps breaks the rule.
        transcript.push(Item::Assistant {
            text: "Voilà.".into(),
            live: false,
        });
        assert_eq!(rows(&transcript, 60, false)[10..], ["", "  Voilà."]);
    }

    #[test]
    fn a_tool_s_kind_and_target_are_read_from_its_name_and_input() {
        let kinds = [
            ("run_code", "⌘"),
            ("shell", "⌘"),
            ("Bash", "⌘"),
            ("read_file", "▤"),
            ("Write", "✎"),
            ("apply_patch", "✎"),
            ("Glob", "⌕"),
            ("web_search", "◍"),
            ("WebFetch", "◍"),
            ("delegate", "⑂"),
            ("Task", "⑂"),
            ("todo", "•"),
        ];
        for (name, icon) in kinds {
            assert_eq!(Kind::of(name).icon(), icon, "{name}");
        }
        assert_eq!(
            target_of(&json!({ "command": ["git", "status"] })),
            "git status"
        );
        assert_eq!(
            target_of(&json!({ "agents": [{ "title": "Revue", "prompt": "P" }] })),
            "Revue"
        );
        assert_eq!(target_of(&json!({ "other": "valeur" })), "valeur");
        assert_eq!(input_language("shell", &json!({ "code": "ls" })), "sh");
        assert_eq!(input_language("Read", &json!({ "file_path": "a" })), "json");
    }

    #[test]
    fn a_grok_web_step_stands_out_in_blue() {
        let mut transcript = Transcript::default();
        transcript.begin_turn(head(Family::Grok, "Grok"));
        transcript.entries(&json!([{ "role": "assistant", "content": [
            { "type": "tool_use", "id": "w", "name": "web_search", "input": { "query": "rust" } },
            { "type": "tool_use", "id": "r", "name": "run_code", "input": { "code": "1" } },
        ] }]));
        let lines = transcript.lines(60, false);
        assert_eq!(colour_of(&lines[0], "Grok"), Some(BLUE));
        assert_eq!(colour_of(&lines[1], "web_search"), Some(BLUE));
        assert_eq!(colour_of(&lines[3], "run_code"), Some(TEXT));
    }

    #[test]
    fn a_turn_s_header_names_its_engine_in_the_engine_s_colour() {
        for (family, engine, colour) in [
            (Family::Codex, "Codex", GREEN),
            (Family::Claude, "Claude Code", ACCENT),
            (Family::Grok, "Grok", BLUE),
            (Family::OpenCode, "OpenCode", theme::VIOLET),
            (Family::Other, "Autre", ACCENT),
        ] {
            let mut transcript = Transcript::default();
            transcript.push(Item::User("salut".into()));
            transcript.begin_turn(head(family, engine));
            // Nothing of the turn yet: no header.
            assert_eq!(transcript.items.len(), 1);
            transcript.delta("text", "Bonjour");
            transcript.settle();
            let lines = transcript.lines(60, false);
            let shown = rows(&transcript, 60, false);
            assert_eq!(shown[2], format!("  ◆ {engine} · GPT-6.2-Sol · high"));
            // The answer right under it.
            assert_eq!(shown[3], "  Bonjour");
            assert_eq!(colour_of(&lines[2], "◆"), Some(colour));
            assert_eq!(colour_of(&lines[2], engine), Some(colour));
            assert_eq!(colour_of(&lines[2], "GPT"), Some(MUTED));
        }
    }

    #[test]
    fn reasoning_is_live_then_one_row_that_opens() {
        let start = Instant::now();
        let mut transcript = Transcript::default();
        transcript.begin_turn(head(Family::Claude, "Claude Code"));
        transcript.delta_at("reasoning", "un\ndeux\ntrois\nquatre", start);
        // All of it shown, as the frames would.
        while transcript.advance(start + Duration::from_secs(1)) {}
        // While it reasons: the spinner, the seconds, its last three lines behind a rule.
        let live = rows(&transcript, 40, false);
        assert_eq!(live[0], "  ◆ Claude Code · GPT-6.2-Sol · high");
        assert!(live[1].starts_with("  ⣾ Réflexion… "), "{live:#?}");
        assert_eq!(live[2..], ["  │ deux", "  │ trois", "  │ quatre"]);
        let lines = transcript.lines(40, false);
        assert_eq!(colour_of(&lines[1], "⣾"), Some(ACCENT));
        let italic = lines[2].spans[1].style;
        assert_eq!(italic.fg, Some(MUTED));
        assert!(italic.add_modifier.contains(Modifier::ITALIC));
        // Its row is not one a click opens while it runs.
        assert_eq!(transcript.window(40, false, 0, 9).1, [None; 5]);
        // The first other item ends it: one row, with the time it took.
        transcript.delta_at("text", "Voici.", start + Duration::from_secs(6));
        transcript.settle();
        let done = rows(&transcript, 40, false);
        assert_eq!(done[1], "  ▸ Réflexion : 6 s");
        assert_eq!(done[2..], ["", "  Voici."]);
        with(Lang::En, || {
            assert_eq!(rows(&transcript, 40, false)[1], "  ▸ Thought for 6s");
        });
        // A click on that row, or ctrl+o, opens it.
        assert_eq!(transcript.window(40, false, 0, 9).1[1], Some(1));
        transcript.toggle(1);
        let open = rows(&transcript, 40, false);
        assert_eq!(
            open[1..6],
            [
                "  ▾ Réflexion : 6 s",
                "  │ un",
                "  │ deux",
                "  │ trois",
                "  │ quatre"
            ]
        );
        transcript.toggle(1);
        assert_eq!(rows(&transcript, 40, true)[1], "  ▾ Réflexion : 6 s");
    }

    #[test]
    fn codex_reasons_where_the_others_think() {
        let start = Instant::now();
        let mut transcript = Transcript::default();
        transcript.begin_turn(head(Family::Codex, "Codex"));
        transcript.delta_at("reasoning", "plan", start);
        assert!(rows(&transcript, 40, false)[1].starts_with("  ⣾ Raisonnement… "));
        with(Lang::En, || {
            assert!(rows(&transcript, 40, false)[1].starts_with("  ⣾ Reasoning… 0s"));
        });
        transcript.entries(&json!([{ "role": "assistant", "content": [
            { "type": "tool_use", "id": "t", "name": "run_code", "input": { "code": "1" } },
        ] }]));
        let lines = transcript.lines(40, false);
        assert_eq!(colour_of(&lines[0], "Codex"), Some(GREEN));
        with(Lang::En, || {
            assert!(rows(&transcript, 40, false)[1].starts_with("  ▸ Reasoned for 0s"));
        });
        // A reasoning committed without deltas: its row, no time.
        let mut past = Transcript::default();
        past.entries(&json!([{ "role": "assistant", "content": [
            { "type": "reasoning", "text": "pensé" },
        ] }]));
        assert_eq!(rows(&past, 40, false), ["  ▸ Réflexion"]);
    }

    #[test]
    fn the_end_of_a_turn_leaves_nothing_being_written() {
        let mut transcript = Transcript::default();
        transcript.delta("reasoning", "hmm");
        transcript.entries(&json!([{ "role": "assistant", "content": [
            { "type": "tool_use", "id": "t1", "name": "run_code", "input": null },
        ] }]));
        transcript.settle();
        assert!(matches!(
            &transcript.items[0],
            Item::Reasoning(reasoning)
                if reasoning.text == "hmm" && !reasoning.live && !reasoning.thinking()
        ));
        assert!(
            matches!(&transcript.items[1], Item::Tool(tool) if tool.status.as_deref() == Some("no_result"))
        );
    }

    #[test]
    fn a_past_conversation_shows_the_user_s_messages_too() {
        let mut transcript = Transcript::default();
        transcript.history(
            &json!([
                { "role": "user", "content": [{ "type": "text",
                  "text": "[Image #1] vois\n\nFiles attached by the user, in the task folder:\n- a.png" }] },
                { "role": "assistant", "content": [
                    { "type": "text", "text": "Je regarde." },
                    { "type": "tool_use", "id": "t1", "name": "run_code", "input": { "code": "1" } },
                ] },
            ]),
            Some(head(Family::Codex, "Codex")),
        );
        assert_eq!(transcript.items[0], Item::User("[Image #1] vois".into()));
        assert!(matches!(&transcript.items[1], Item::Head(head) if head.engine == "Codex"));
        assert_eq!(
            transcript.items[2],
            Item::Assistant {
                text: "Je regarde.".into(),
                live: false
            }
        );
        // A tool left without a result when the session closed did not return.
        assert!(
            matches!(&transcript.items[3], Item::Tool(tool) if tool.status.as_deref() == Some("no_result"))
        );
    }

    #[test]
    fn sub_agents_are_grouped_under_their_delegation() {
        let mut transcript = Transcript::default();
        transcript.push(Item::User("relis".into()));
        transcript.entries(&json!([
            { "role": "assistant", "content": [
                { "type": "tool_use", "id": "d", "name": "delegate",
                  "input": { "agents": [{ "agent": "codex-review", "title": "Revue", "prompt": "P" }] } },
            ] },
            { "role": "system", "content": [
                { "type": "agent", "agentId": "a1", "step": "started", "title": "Revue", "text": "Relis tout" },
                { "type": "agent", "agentId": "a1", "step": "cell", "title": "Revue", "text": "print(1)\nprint(2)" },
                { "type": "agent", "agentId": "a2", "step": "started", "title": "Tests", "text": "Lance" },
            ] },
        ]));
        // Under the call: one row an agent, with its last step; no row of their own.
        assert_eq!(transcript.items.len(), 2);
        let shown = rows(&transcript, 60, false);
        assert!(shown[2].starts_with("  ⣾ ⑂ delegate  Revue"), "{shown:#?}");
        assert_eq!(shown[3], "      ⣾ Revue  cellule: print(1)");
        assert_eq!(shown[4], "      ⣾ Tests  démarré: Lance");
        transcript.entries(&json!([
            { "role": "system", "content": [
                { "type": "agent", "agentId": "a1", "step": "finished", "title": "Revue", "text": "RAS", "ok": true },
                { "type": "agent", "agentId": "a2", "step": "finished", "title": "Tests", "text": "", "ok": false },
            ] },
            { "role": "tool", "content": [
                { "type": "tool_result", "toolUseId": "d", "status": "ok", "output": "RAS" },
            ] },
        ]));
        let lines = transcript.lines(60, false);
        let shown = rows(&transcript, 60, false);
        assert_eq!(shown[3], "      ✓ Revue  terminé: RAS");
        assert_eq!(shown[4], "      ✗ Tests  terminé: Tests");
        assert_eq!(colour_of(&lines[4], "✗"), Some(RED));
        // Opened: every step of each agent.
        transcript.toggle(1);
        let open = rows(&transcript, 60, false);
        assert_eq!(
            open[3..7],
            [
                "      ✓ Revue  terminé: RAS",
                "        · démarré: Relis tout",
                "        · cellule: print(1)",
                "        · terminé: RAS"
            ]
        );
        // Without a delegation, they gather in a step of their own.
        let mut alone = Transcript::default();
        alone.entries(&json!([{ "role": "system", "content": [
            { "type": "agent", "agentId": "x", "step": "started", "title": "Vérifier" },
            { "type": "agent", "agentId": "x", "step": "finished", "title": "Vérifier" },
        ] }]));
        alone.push(Item::Info("fin".into()));
        assert_eq!(
            rows(&alone, 40, false),
            [
                "  ✓ ⑂ sous-agents  Vérifier",
                "      ✓ Vérifier  terminé: Vérifier",
                "",
                "  · fin"
            ]
        );
    }

    #[test]
    fn a_user_message_is_a_bubble_on_the_right() {
        let mut transcript = Transcript::default();
        transcript.set_mentions(vec!["pdf".into()]);
        transcript.push(Item::User("salut $pdf".into()));
        let lines = transcript.lines(40, false);
        let shown = plain(&lines);
        // Right-aligned: its text with a column of margin each side, ending at the edge.
        assert_eq!(shown, [format!("{} salut $pdf ", " ".repeat(28))]);
        assert!(lines[0].spans[1..]
            .iter()
            .all(|span| span.style.bg == Some(theme::SURFACE)));
        assert_eq!(lines[0].spans[0].style.bg, None);
        assert_eq!(colour_of(&lines[0], "$pdf"), Some(BLUE));
        // A long one wraps within three quarters of the width.
        let mut long = Transcript::default();
        long.push(Item::User("mot ".repeat(20)));
        let rows = plain(&long.lines(40, false));
        assert!(rows.len() > 1);
        for row in &rows {
            assert_eq!(text_width(row), 40);
            assert!(row.starts_with(&" ".repeat(10)), "{row:?}");
        }
    }

    #[test]
    fn an_answer_shows_its_code_apart() {
        let mut transcript = Transcript::default();
        transcript.push(Item::Assistant {
            text: "# Titre\nVoici :\n```py\nx = 1\n```".into(),
            live: false,
        });
        // The block is a panel: its language, its code, a margin row, each filling the width.
        assert_eq!(
            plain(&transcript.lines(12, false)),
            [
                "  Titre",
                "  Voici :",
                "   py       ",
                "   x = 1    ",
                "            "
            ]
        );
    }

    #[test]
    fn a_turn_ends_with_a_footer_that_says_how() {
        let footer = |outcome, tools, tokens, usd| {
            let mut transcript = Transcript::default();
            transcript.push(Item::User("x".into()));
            transcript.begin_turn(head(Family::Codex, "Codex"));
            for n in 0..tools {
                transcript.entries(&json!([{ "role": "assistant", "content": [
                    { "type": "tool_use", "id": format!("t{n}"), "name": "run_code", "input": null },
                ] }]));
            }
            transcript.end_turn(outcome, Duration::from_secs(12), tokens, usd);
            let lines = transcript.lines(80, false);
            let last = lines.last().cloned().unwrap();
            (
                plain(std::slice::from_ref(&last))[0].clone(),
                last.spans[0].style.fg.or(last.style.fg),
            )
        };
        assert_eq!(
            footer(Outcome::Done, 3, Some(11_234), Some(0.0234)),
            (
                "  ✓ terminé en 12 s · 3 outils · 11,2 k jetons · 0,02 $".to_owned(),
                Some(FAINT)
            )
        );
        with(Lang::En, || {
            assert_eq!(
                footer(Outcome::Done, 1, Some(11_234), Some(0.0234)).0,
                "  ✓ done in 12s · 1 tool · 11.2k tokens · $0.02"
            );
            assert_eq!(
                footer(Outcome::Stopped, 0, None, None).0,
                "  ■ stopped after 12s"
            );
            assert_eq!(
                footer(Outcome::Failed, 0, None, None),
                ("  ✗ failed after 12s".to_owned(), Some(RED))
            );
        });
        // Nothing known: the time alone.
        assert_eq!(
            footer(Outcome::Done, 0, None, None).0,
            "  ✓ terminé en 12 s"
        );
        // The activity read after the turn completes its footer.
        let mut transcript = Transcript::default();
        transcript.end_turn(Outcome::Done, Duration::from_secs(1), None, None);
        transcript.lines(80, false);
        transcript.update_footer(Some(950), Some(0.5));
        assert_eq!(
            rows(&transcript, 80, false),
            ["  ✓ terminé en 1 s · 950 jetons · 0,50 $"]
        );
    }

    #[test]
    fn durations_read_in_either_language() {
        let half = Duration::from_millis(400);
        assert_eq!(duration(half, true), "0,4 s");
        assert_eq!(duration(Duration::from_secs(64), false), "1 min 04 s");
        with(Lang::En, || {
            assert_eq!(duration(half, true), "0.4s");
            assert_eq!(duration(half, false), "0s");
            assert_eq!(duration(Duration::from_secs(12), true), "12s");
            assert_eq!(duration(Duration::from_secs(64), false), "1m 04s");
            assert_eq!(compact(1_260_000), "1.3M");
        });
    }
}
