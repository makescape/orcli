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
use super::find::{Cells, Hit, Matcher};
use super::markdown::{self, Link, MEASURE};
use super::theme::{
    self, Family, BLUE, FAINT, GREEN, HINT, LINK, MUTED, PLAN, RED, STRONG, TEXT, YELLOW,
};
use super::wrap::{pad, truncate, width as text_width, wrap};
use crate::i18n::{self, Lang};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::collections::{HashSet, VecDeque};
use std::ops::Range;
use std::time::{Duration, Instant};

/// Lines of a reasoning shown below its row while the model reasons.
const THINKING_LINES: usize = 3;
/// Lines of a tool's input, error or reasoning shown once expanded: a transcript stays
/// scrollable whatever a tool printed.
const EXPANDED: usize = 200;
/// Lines retained in the preview of a tool's output, split between its start and end.
const OUTPUT_ROWS: usize = 20;
/// Rows of what a web step brought back shown once expanded: a page is long, and the
/// answer says what was read in it.
const WEB_ROWS: usize = 12;
/// The same number of dots in every frame: frames of 3 and 4 dots read as a blink.
pub const SPINNER: [&str; 8] = ["⣾", "⣽", "⣻", "⢿", "⡿", "⣟", "⣯", "⣷"];

/// A step of a sub-agent, as the harness journals it (`agent.started`, `.cell`, `.output`,
/// `.message`, `.finished`).
#[derive(Debug, Clone, PartialEq)]
pub struct AgentStep {
    /// The sub-agent's id: the steps of one agent share it.
    pub id: String,
    pub step: String,
    pub turn: Option<u64>,
    /// Its title, or the declared agent's name.
    pub name: String,
    pub engine: String,
    /// What the step says, as the harness projected it.
    pub text: String,
    /// `Some(false)`: a finished agent that failed.
    pub ok: Option<bool>,
}

/// One task of the list an engine keeps for itself (Claude Code's `TodoWrite`).
#[derive(Debug, Clone, PartialEq)]
pub struct Todo {
    pub text: String,
    /// What it says while the task is under way (`Running the tests`).
    pub doing: String,
    pub state: TodoState,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TodoState {
    Pending,
    Doing,
    Done,
}

/// Claude Code's call that sets its task list.
const TODO_WRITE: &str = "TodoWrite";
const USER_SHELL: &str = "user_shell";

/// The task list a `TodoWrite` call sets, empty for any other call.
fn todos_of(name: &str, input: &Value) -> Vec<Todo> {
    if name != TODO_WRITE {
        return Vec::new();
    }
    let text = |todo: &Value, key: &str| todo[key].as_str().unwrap_or_default().to_owned();
    input["todos"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|todo| Todo {
            text: text(todo, "content"),
            doing: text(todo, "activeForm"),
            state: match todo["status"].as_str() {
                Some("completed") => TodoState::Done,
                Some("in_progress") => TodoState::Doing,
                _ => TodoState::Pending,
            },
        })
        .filter(|todo| !todo.text.is_empty())
        .collect()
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
    /// The task list it sets (`TodoWrite`), drawn as a list rather than as its input.
    pub todos: Vec<Todo>,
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
    /// The plan a turn proposes, as the harness sets it apart from the model's other text.
    Plan(String),
    Tool(Tool),
    /// Steps of sub-agents that no `delegate` call of the turn holds.
    Agents(Vec<AgentStep>),
    /// Something the harness says about the turn (refusal, limit, failed turn).
    Notice(String),
    Compacted {
        seq: Option<i64>,
        summary: String,
        before: Option<u64>,
        after: Option<u64>,
    },
    /// A call termorcli made that the harness refused.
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

fn separated(previous: Option<&Item>, item: &Item) -> bool {
    match previous {
        None | Some(Item::Head(_)) => false,
        Some(before) => !(before.is_step() && item.is_step()),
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
    full_output: bool,
    search_revision: usize,
    english: bool,
    palette: theme::Palette,
    shown: Option<usize>,
    len: u64,
    more: u64,
    flags: u64,
    /// What moves with time: the spinner's frame, the seconds of a reasoning.
    clock: u64,
}

/// An item's lines, what in them leads to a page, and what they were drawn from.
struct Drawn {
    key: Key,
    lines: Vec<Line<'static>>,
    links: Vec<Link>,
    more_output: Option<usize>,
    hits: Vec<Hit>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Item(usize),
    Output(usize),
    Exploration(usize),
}

#[derive(Default)]
pub struct Window {
    pub lines: Vec<Line<'static>>,
    pub actions: Vec<Option<Action>>,
    pub links: Vec<Link>,
    /// The last visible opened step whose output can still expand.
    pub more_output: Option<usize>,
}

/// A row within an item, including the blank row that may precede it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Anchor {
    item: usize,
    row: usize,
}

#[derive(Debug, Default)]
pub struct Rows {
    items: Vec<ItemRows>,
    pub total: usize,
}

#[derive(Debug)]
struct ItemRows {
    range: Range<usize>,
    blank: bool,
    exploration: Option<Exploration>,
    hidden_by: Option<usize>,
}

impl Rows {
    pub fn anchor(&self, row: usize) -> Option<Anchor> {
        let item = self.items.partition_point(|item| item.range.end <= row);
        Some(Anchor {
            item,
            row: row - self.items.get(item)?.range.start,
        })
    }

    pub fn row(&self, anchor: Anchor) -> Option<usize> {
        let item = self.items.get(anchor.item)?;
        if let Some(group) = item.hidden_by {
            let head = &self.items[group];
            return Some(head.range.start + usize::from(head.blank));
        }
        let range = &item.range;
        Some(range.start + anchor.row.min(range.len().saturating_sub(1)))
    }
}

#[derive(Default)]
pub struct Transcript {
    pub items: Vec<Item>,
    reveals: Vec<Reveal>,
    /// The last frame that revealed text.
    stepped: Option<Instant>,
    /// Each item's lines, as last drawn.
    cache: RefCell<Vec<Option<Drawn>>>,
    /// Content revisions, independent of wrapping, expansion and spinner frames.
    revisions: Vec<usize>,
    pub revision: usize,
    search_revision: usize,
    needle: String,
    /// The skills and agents a `$name` of a message names, drawn in blue.
    mentions: Vec<String>,
    /// The header of the turn that started, drawn before its first item.
    head: Option<Head>,
    /// The engine of the turn: the word of its reasoning, its web steps.
    family: Family,
    /// Where the turn running started in `items`.
    turn_from: usize,
    /// The first user entry of the active turn repeats the prompt the composer shows.
    pub live_user_turn: Option<u64>,
    /// The items clicked open, or closed when all are expanded.
    toggled: HashSet<usize>,
    exploration_toggled: HashSet<usize>,
    full_output: HashSet<usize>,
    /// The spinner's frame of the next drawing.
    tick: Cell<usize>,
    /// The task list the engine last set (`TodoWrite`), for the sidebar.
    pub todos: Vec<Todo>,
    /// The last rate limit the engine reported (`seven_day: allowed_warning`): the sidebar
    /// says it, not the conversation.
    pub limit: Option<String>,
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
pub(crate) fn target_of(input: &Value) -> String {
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

/// The Python string that starts `text`, its escapes read, when it is closed.
fn literal(text: &str) -> Option<String> {
    let mut chars = text.chars();
    let quote = chars.next().filter(|ch| matches!(ch, '\'' | '"'))?;
    let mut value = String::new();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => match chars.next()? {
                'n' | 't' | 'r' => value.push(' '),
                other => value.push(other),
            },
            ch if ch == quote => return Some(value),
            ch => value.push(ch),
        }
    }
    None
}

/// Every value of the field `key` in `text`, a result printed by Python (`'key': '…'`) or
/// written as JSON (`"key": "…"`), in the order they come.
fn field_values(text: &str, key: &str) -> Vec<String> {
    let mut found: Vec<(usize, String)> = Vec::new();
    for quote in ['\'', '"'] {
        let named = format!("{quote}{key}{quote}:");
        for (at, _) in text.match_indices(&named) {
            let value = text[at + named.len()..].trim_start();
            if let Some(value) = literal(value) {
                found.push((at, value));
            }
        }
    }
    found.sort_by_key(|(at, _)| *at);
    found.into_iter().map(|(_, value)| value).collect()
}

/// The results of a web search, as `(title, address)`, read from what it printed; none
/// when they do not pair.
fn search_results(output: &str) -> Vec<(String, String)> {
    let titles = field_values(output, "title");
    let urls = field_values(output, "url");
    match titles.len() == urls.len() {
        true => titles.into_iter().zip(urls).collect(),
        false => Vec::new(),
    }
}

/// The host of an address, without `www.`.
fn host_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let end = rest
        .find(['/', '\'', '"', ')', ',', ' ', '?', '#'])
        .unwrap_or(rest.len());
    rest[..end].trim_start_matches("www.")
}

/// The addresses written in `code`.
fn addresses(code: &str) -> Vec<&str> {
    code.match_indices("http")
        .map(|(at, _)| &code[at..])
        .filter(|rest| rest.starts_with("http://") || rest.starts_with("https://"))
        .collect()
}

/// What a call that runs code does on the web, read from its code: a search
/// (`web_search`) and what it looks for, or the pages it fetches (`fetch`) and their
/// hosts. The step is then named for it rather than `run_code` and its first line.
fn web_call(code: &str) -> Option<(&'static str, String)> {
    if let Some((_, after)) = code.split_once("web_search(") {
        return literal(after.trim_start()).map(|query| ("web_search", query));
    }
    if !code.contains(".fetch(") {
        return None;
    }
    let mut hosts: Vec<&str> = Vec::new();
    for host in addresses(code).into_iter().map(host_of) {
        if !host.is_empty() && !hosts.contains(&host) {
            hosts.push(host);
        }
    }
    (!hosts.is_empty()).then(|| ("fetch", hosts.join(", ")))
}

/// A change of permission mode in termorcli's words; `restarted`: it also says that the
/// kernel restarted and where.
fn mode_line(mode: &str, restarted: bool) -> String {
    match (restarted, mode) {
        (false, _) => trf!("mode {mode}", "mode {mode}"),
        (true, "yolo") => trf!(
            "mode {mode}: the Python kernel restarted outside the sandbox, its variables are gone",
            "mode {mode} : le noyau Python a redémarré hors sandbox, ses variables sont perdues"
        ),
        (true, _) => trf!(
            "mode {mode}: the Python kernel restarted in the sandbox, its variables are gone",
            "mode {mode} : le noyau Python a redémarré dans le sandbox, ses variables sont perdues"
        ),
    }
}

/// The harness's notice of a missed prompt cache (`Cache du prompt manqué : 12 616 jetons
/// renvoyés sans cache (début du contexte modifié)`) in the language of the interface.
/// `None`: a text that no longer reads so, shown as received.
fn cache_miss(said: &str) -> Option<String> {
    let rest = said.strip_prefix("Cache du prompt manqué : ")?;
    let (tokens, rest) = rest.split_once(" jetons renvoyés sans cache (")?;
    let cause = rest.strip_suffix(')')?;
    let digits: String = tokens.chars().filter(char::is_ascii_digit).collect();
    let tokens = super::activity::count(digits.parse().ok()?);
    let cause = match (cause, cause.strip_suffix(" min sans requête")) {
        ("changement de modèle", _) => tr!("the model changed", "changement de modèle").to_owned(),
        ("début du contexte modifié", _) => tr!(
            "the start of the context changed",
            "début du contexte modifié"
        )
        .to_owned(),
        (_, Some(minutes)) => trf!(
            "{minutes} min without a request",
            "{minutes} min sans requête"
        ),
        _ => return None,
    };
    Some(trf!(
        "Prompt cache missed: {tokens} tokens sent again without the cache ({cause})",
        "Cache du prompt manqué : {tokens} jetons renvoyés sans cache ({cause})"
    ))
}

/// What a call that runs code is for, when its code calls a helper of the harness that
/// says it: the web ([`web_call`]), a skill loaded, a file written, a search of the files.
/// The step is named for it, with what it acts on.
fn code_call(code: &str) -> Option<(&'static str, String)> {
    if let Some(web) = web_call(code) {
        return Some(web);
    }
    let helpers = [
        ("termorcharness.write_file(", "write_file"),
        ("termorcharness.skill(", "skill"),
        ("termorcharness.grep(", "grep"),
    ];
    helpers.into_iter().find_map(|(call, name)| {
        let (_, after) = code.split_once(call)?;
        literal(after.trim_start()).map(|argument| (name, argument))
    })
}

/// The line that says most of what a cell does: the comment it opens with, else its first
/// statement, past its imports and past the text of a long string. A command it runs is
/// shown as typed in a shell.
fn code_line(code: &str) -> String {
    let mut first = None;
    // The quotes that close the long string being skipped.
    let mut text: Option<&str> = None;
    for line in code.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if let Some(closing) = text {
            if line.contains(closing) {
                text = None;
            }
            continue;
        }
        if let Some(comment) = line.strip_prefix('#') {
            match comment.trim() {
                "" => continue,
                comment => return comment.to_owned(),
            }
        }
        first.get_or_insert(line);
        if line.starts_with("import ") || line.starts_with("from ") {
            continue;
        }
        text = ["\"\"\"", "'''"]
            .into_iter()
            .find(|quotes| line.matches(quotes).count() == 1);
        if text.is_none() {
            return command(line).unwrap_or_else(|| line.to_owned());
        }
    }
    first.unwrap_or_default().to_owned()
}

/// `$ git log -3` for a line that runs a command given as words or as one text.
fn command(line: &str) -> Option<String> {
    let calls = [
        "subprocess.run(",
        "subprocess.check_output(",
        "subprocess.check_call(",
        "os.system(",
    ];
    let (_, after) = calls.into_iter().find_map(|call| line.split_once(call))?;
    let after = after.trim_start();
    let words = match after.strip_prefix('[') {
        None => literal(after)?,
        // A word that is not a text (a variable) is shown as written.
        Some(list) => list
            .split(']')
            .next()?
            .split(',')
            .map(str::trim)
            .filter(|word| !word.is_empty())
            .map(|word| literal(word).unwrap_or_else(|| word.to_owned()))
            .collect::<Vec<_>>()
            .join(" "),
    };
    (!words.is_empty()).then(|| format!("$ {words}"))
}

/// What a web step brought back, in a few words beside its time: `6 results`, `2 pages`.
fn web_note(tool: &Tool) -> String {
    let count = |n: usize, one: &str, many: &str| match n {
        0 => String::new(),
        1 => format!("1 {one}"),
        n => format!("{n} {many}"),
    };
    match (tool.status.as_deref(), tool.name.as_str()) {
        (Some("ok"), "web_search") => count(
            search_results(&tool.output).len(),
            tr!("result", "résultat"),
            tr!("results", "résultats"),
        ),
        (Some("ok"), "fetch") => count(addresses(&tool.input).len(), "page", "pages"),
        _ => String::new(),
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
    List,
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
        } else if has(&["list"]) {
            Self::List
        } else if has(&["read", "view", "open", "cat"]) {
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
            Self::Read | Self::List => "▤",
            Self::Run => "⌘",
            Self::Other => "•",
        }
    }
}

#[derive(Debug, Default)]
struct Exploration {
    reads: usize,
    searches: usize,
    listings: usize,
    open: bool,
}

impl Exploration {
    fn count(&mut self, item: &Item) -> bool {
        let Item::Tool(tool) = item else {
            return false;
        };
        if tool.status.as_deref() != Some("ok") {
            return false;
        }
        match Kind::of(&tool.name) {
            Kind::Read => self.reads += 1,
            Kind::Search => self.searches += 1,
            Kind::List => self.listings += 1,
            _ => return false,
        }
        true
    }

    fn line(&self, width: usize) -> Line<'static> {
        let counts = [
            (self.reads, tr!("read", "lecture"), tr!("reads", "lectures")),
            (
                self.searches,
                tr!("search", "recherche"),
                tr!("searches", "recherches"),
            ),
            (
                self.listings,
                tr!("listing", "listage"),
                tr!("listings", "listages"),
            ),
        ];
        let counts = counts
            .into_iter()
            .filter(|(count, _, _)| *count != 0)
            .map(|(count, one, many)| format!("{count} {}", if count == 1 { one } else { many }))
            .collect::<Vec<_>>()
            .join(", ");
        let name = tr!("explored", "exploration");
        let arrow = if self.open { "▾" } else { "▸" };
        Line::styled(
            truncate(&format!("  {arrow} {name} · {counts}"), width),
            theme::fg(MUTED),
        )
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

    /// The last reply from a completed turn, or an answer already in the session history.
    pub fn last_answer(&self, running: bool) -> Option<&str> {
        let end = if running {
            self.turn_from
        } else {
            self.items.len()
        };
        let mut finished = true;
        for item in self.items[..end].iter().rev() {
            match item {
                Item::Footer(footer) => finished = footer.outcome == Outcome::Done,
                Item::User(_) => finished = true,
                Item::Assistant { text, live: false } if finished && !text.trim().is_empty() => {
                    return Some(text);
                }
                _ => {}
            }
        }
        None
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
            Item::Assistant { .. }
                | Item::Reasoning(_)
                | Item::Plan(_)
                | Item::Tool(_)
                | Item::Agents(_)
        );
        if content {
            if let Some(head) = self.head.take() {
                self.items.push(Item::Head(head));
            }
        }
        self.items.push(item);
        self.mark_activity(self.items.len() - 1);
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
        for at in from..self.items.len() {
            self.mark_activity(at);
        }
        self.turn_from = from + later.turn_from;
        (self.head, self.family) = (later.head, later.family);
        self.live_user_turn = later.live_user_turn;
    }

    /// A turn starts: its header comes before what the model does first.
    pub fn begin_turn(&mut self, head: Head) {
        self.family = head.family;
        self.head = Some(head);
        self.turn_from = self.items.len();
        self.live_user_turn = None;
    }

    pub fn turn_has_plan(&self) -> bool {
        self.items[self.turn_from..]
            .iter()
            .any(|item| matches!(item, Item::Plan(text) if !text.trim().is_empty()))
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
        self.mark_activity(self.items.len() - 1);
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
        let shell = matches!(self.items.get(at), Some(Item::Tool(tool)) if tool.name == USER_SHELL);
        (expanded || shell) != self.toggled.contains(&at)
    }

    /// A click on the row of a reasoning or of a step: it opens, or closes.
    pub fn toggle(&mut self, at: usize) {
        if !self.toggled.remove(&at) {
            self.toggled.insert(at);
        }
    }

    pub fn act(&mut self, action: Action) {
        match action {
            Action::Item(at) => self.toggle(at),
            Action::Output(at) => {
                self.full_output.insert(at);
            }
            Action::Exploration(at) => {
                if !self.exploration_toggled.remove(&at) {
                    self.exploration_toggled.insert(at);
                }
            }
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

    pub fn show_pending(&mut self) {
        for reveal in std::mem::take(&mut self.reveals) {
            self.mark_activity(reveal.at);
        }
        self.stepped = None;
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
            self.mark_activity(reveal.at);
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
        self.mark_activity(at);
    }

    fn mark_activity(&mut self, at: usize) {
        self.revision += 1;
        self.revisions.resize(self.items.len(), 0);
        self.revisions[at] = self.revision;
    }

    pub fn activity_below(&self, rows: &Rows, bottom: usize, since: usize) -> bool {
        let first = rows.items.partition_point(|item| item.range.end <= bottom);
        self.revisions
            .iter()
            .skip(first)
            .any(|&revision| revision > since)
    }

    pub fn set_search(&mut self, query: &str) {
        let needle = if query.trim().is_empty() {
            String::new()
        } else {
            query.to_uppercase()
        };
        if self.needle != needle {
            self.needle = needle;
            self.search_revision += 1;
        }
    }

    pub fn hits(&self, rows: &Rows) -> Vec<Hit> {
        let cache = self.cache.borrow();
        let mut hits = Vec::new();
        for (item, drawn) in rows.items.iter().zip(cache.iter()) {
            let Some(drawn) = drawn else { continue };
            let start = item.range.start + usize::from(item.blank);
            hits.extend(drawn.hits.iter().map(|hit| {
                hit.iter()
                    .map(|part| Cells {
                        row: start + part.row,
                        columns: part.columns.clone(),
                    })
                    .collect()
            }));
        }
        hits
    }

    /// The item at `at` changed in place: its text shows whole, its lines are drawn again.
    fn changed(&mut self, at: usize) {
        self.reveals.retain(|reveal| reveal.at != at);
        self.forget_lines(at);
    }

    /// Entries the journal committed: a message replaces the text streamed for it, a
    /// tool result completes its call.
    #[cfg(test)]
    pub fn entries(&mut self, entries: &Value) {
        self.live_entries(entries, false, true);
    }

    pub fn live_entries(&mut self, entries: &Value, steering: bool, codex_checklist: bool) {
        let now = Instant::now();
        for entry in entries.as_array().into_iter().flatten() {
            if steering {
                self.live_user_entry(entry, now);
            }
            let role = entry["role"].as_str().unwrap_or_default();
            for block in entry["content"].as_array().into_iter().flatten() {
                let id = match block["type"].as_str() {
                    Some("tool_use") if block["name"] == TODO_WRITE => block["id"].as_str(),
                    Some("tool_result") => block["toolUseId"].as_str(),
                    _ => None,
                };
                if codex_checklist || !id.is_some_and(|id| id.starts_with("codex-todo-")) {
                    self.block(role, block, entry, now);
                }
            }
        }
    }

    pub fn live_user_entry(&mut self, entry: &Value, now: Instant) {
        if entry["role"] != "user" {
            return;
        }
        let Some(turn) = entry["turn"].as_u64() else {
            return;
        };
        for block in entry["content"].as_array().into_iter().flatten() {
            if let Some(text) = block["text"].as_str().filter(|_| block["type"] == "text") {
                if self.live_user_turn.replace(turn) == Some(turn) {
                    self.add(Item::User(text.trim_end().to_owned()), now);
                }
            }
        }
    }

    /// The conversation of a past session as `harness_transcript` gives it: the user's
    /// messages too, which a live session shows from the moment they are sent. Each turn
    /// is headed by `head`, when it is known.
    pub fn history(&mut self, entries: &Value, head: Option<Head>) {
        let now = Instant::now();
        let mut last_turn = None;
        for entry in entries.as_array().into_iter().flatten() {
            let role = entry["role"].as_str().unwrap_or_default();
            for block in entry["content"].as_array().into_iter().flatten() {
                match (role, block["type"].as_str(), block["text"].as_str()) {
                    ("user", Some("text"), Some(text)) => {
                        // The list of attached files is the harness's, not the user's words.
                        let said = text.split("\n\nFiles attached by the user").next();
                        self.push(Item::User(said.unwrap_or_default().trim_end().to_owned()));
                        let turn = entry["turn"].as_u64();
                        if turn.is_none() || turn != last_turn {
                            if let Some(head) = &head {
                                self.begin_turn(head.clone());
                            }
                        }
                        last_turn = turn;
                    }
                    _ => self.block(role, block, entry, now),
                }
            }
        }
        self.settle();
    }

    fn block(&mut self, role: &str, block: &Value, entry: &Value, now: Instant) {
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
            // The plan was previewed as the text being written: it takes its place.
            ("plan", _) => {
                let live = |item: &Item| matches!(item, Item::Assistant { live: true, .. });
                match self.items.iter().rposition(live) {
                    Some(at) => {
                        self.items[at] = Item::Plan(text("text"));
                        self.changed(at);
                    }
                    None => self.add(Item::Plan(text("text")), now),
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
                let command = input["command"].as_str().filter(|_| name == USER_SHELL);
                let web = self.family == Family::Grok && Kind::of(&name) == Kind::Web;
                let language = if command.is_some() {
                    "sh"
                } else {
                    input_language(&name, input)
                };
                // Code that searches the web, fetches pages or calls one helper of the
                // harness is a step named for it; any other code says its telling line.
                let code = input["code"].as_str();
                // What the model says the cell does comes before what its code lets guess;
                // a web step keeps its name, which its count of results goes with.
                let title = input["title"].as_str().map(str::trim).unwrap_or_default();
                let (name, target) = match (code.and_then(code_call), title) {
                    (Some((web @ ("web_search" | "fetch"), target)), _) => (web.to_owned(), target),
                    (Some((name, target)), "") => (name.to_owned(), target),
                    (None, "") => (name, code.map_or_else(|| target_of(input), code_line)),
                    (_, title) => (name, title.to_owned()),
                };
                let todos = todos_of(&name, input);
                self.add(
                    Item::Tool(Tool {
                        id: text("id"),
                        language,
                        target,
                        input: command.map_or_else(|| input_text(input), str::to_owned),
                        name,
                        status: None,
                        output: String::new(),
                        error: None,
                        started: Some(now),
                        took: None,
                        agents: Vec::new(),
                        web,
                        todos,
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
                                todos: Vec::new(),
                            }),
                            now,
                        );
                        self.items.len() - 1
                    }
                };
                if let Item::Tool(tool) = &mut self.items[at] {
                    // A task list the engine set, and only once it took it: a refused one,
                    // an empty one included, is no list of the session.
                    if tool.name == TODO_WRITE && text("status") == "ok" {
                        self.todos = tool.todos.clone();
                    }
                    tool.status = Some(text("status"));
                    tool.output = text("output");
                    tool.error = block["error"].as_str().map(str::to_owned);
                    tool.took = tool
                        .started
                        .map(|started| now.saturating_duration_since(started));
                }
                self.changed(at);
            }
            ("notice", _) if text("kind").ends_with(".rate_limit") => {
                let said = text("text");
                self.limit = Some(said.strip_prefix("rate limit ").unwrap_or(&said).to_owned());
            }
            // The harness names the mode by its id (`permission mode: full, kernel
            // restarted`): said here in termorcli's words, `full` being `yolo`.
            ("notice", _) if text("kind") == "task.mode_changed" => {
                let said = text("text");
                let rest = said.strip_prefix("permission mode: ").unwrap_or(&said);
                let (mode, restarted) = match rest.strip_suffix(", kernel restarted") {
                    Some(mode) => (mode, true),
                    None => (rest, false),
                };
                let mode = match mode {
                    "full" => "yolo",
                    mode => mode,
                };
                // Why the kernel restarted is for a diagnosis (`--debug`), not for every session.
                let debug = crate::trace::active().is_some();
                let line = mode_line(mode, restarted && debug);
                self.add(Item::Info(line), now);
            }
            // The harness says it in French: said here in the language of the interface.
            ("notice", _) if text("kind") == "cache.miss" => {
                let said = text("text");
                self.add(Item::Notice(cache_miss(&said).unwrap_or(said)), now);
            }
            ("notice", _)
                if matches!(
                    block["kind"].as_str(),
                    Some(
                        "runtime.compacted" | "engine.claude.compacted" | "engine.codex.compacted"
                    )
                ) =>
            {
                let summary = if block["kind"] == "runtime.compacted" {
                    String::new()
                } else {
                    text("text")
                };
                self.add(
                    Item::Compacted {
                        seq: entry["seq"].as_i64(),
                        summary,
                        before: None,
                        after: None,
                    },
                    now,
                );
            }
            ("notice", _) if block["kind"] == "runtime.compaction_started" => {}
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
                    turn: entry["turn"].as_u64(),
                    name,
                    engine: text("engine"),
                    text: said.trim().to_owned(),
                    ok: block["ok"].as_bool(),
                };
                self.agent(step, now);
            }
            _ => {}
        }
    }

    pub fn update_compactions(&mut self, events: &Value) {
        let payloads: std::collections::HashMap<_, _> = events
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|event| Some((event["seq"].as_i64()?, &event["payload"])))
            .collect();
        let mut changed = Vec::new();
        for (index, item) in self.items.iter_mut().enumerate() {
            let Item::Compacted {
                seq: Some(seq),
                summary,
                before,
                after,
            } = item
            else {
                continue;
            };
            let Some(payload) = payloads.get(seq) else {
                continue;
            };
            if let Some(text) = payload["summary"].as_str() {
                *summary = text.to_owned();
            }
            *before = payload["preTokens"].as_u64();
            *after = payload["postTokens"].as_u64();
            changed.push(index);
        }
        for index in changed {
            self.forget_lines(index);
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

    pub fn agent_steps(&self) -> impl Iterator<Item = &AgentStep> {
        self.items.iter().flat_map(|item| {
            match item {
                Item::Tool(tool) => tool.agents.as_slice(),
                Item::Agents(steps) => steps.as_slice(),
                _ => &[],
            }
            .iter()
        })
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
            Item::User(text)
            | Item::Notice(text)
            | Item::Error(text)
            | Item::Info(text)
            | Item::Plan(text) => (text.len() as u64, 0, 0, 0),
            Item::Compacted {
                summary,
                before,
                after,
                ..
            } => (
                summary.len() as u64,
                before.unwrap_or(0),
                after.unwrap_or(0),
                0,
            ),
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
            full_output: self.full_output.contains(&at),
            search_revision: match self.items[at] {
                Item::User(_) | Item::Assistant { .. } => self.search_revision,
                _ => 0,
            },
            english: i18n::lang() == Lang::En,
            palette: theme::current(),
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
            if slot.as_ref().is_some_and(|drawn| drawn.key == key) {
                continue;
            }
            let mut lines = Vec::new();
            // A step leaves room for the guide of the tree it hangs in.
            let guide = match self.items[at].is_step() {
                true => GUIDE,
                false => 0,
            };
            let look = Look {
                width: width.max(8 + guide) - guide,
                open: key.open,
                full_output: key.full_output,
                tick,
                mentions: &self.mentions,
            };
            let mut links = Vec::new();
            let mut search = Matcher {
                needle: &self.needle,
                hits: Vec::new(),
            };
            let matcher = (!search.needle.is_empty()).then_some(&mut search);
            let more_output = item_lines(
                &self.items[at],
                key.shown,
                &look,
                &mut lines,
                &mut links,
                matcher,
            );
            *slot = Some(Drawn {
                key,
                lines,
                links,
                more_output,
                hits: search.hits,
            });
        }
    }

    /// Each item's extent, including its leading blank and any exploration summary.
    pub fn rows(&self, width: usize, expanded: bool) -> Rows {
        self.draw_items(width, expanded);
        let mut rows = Rows::default();
        let cache = self.cache.borrow();
        let mut group_end = 0;
        let mut collapsed = None;
        for (at, item) in self.items.iter().enumerate() {
            let start = rows.total;
            let previous = at.checked_sub(1).map(|before| &self.items[before]);
            let blank = separated(previous, item);
            let mut exploration = None;
            let mut hidden_by = collapsed;
            if at >= group_end {
                collapsed = None;
                hidden_by = None;
                let mut run = Exploration::default();
                let len = self.items[at..]
                    .iter()
                    .take_while(|item| run.count(item))
                    .count();
                if len >= 3 {
                    group_end = at + len;
                    run.open = expanded != self.exploration_toggled.contains(&at);
                    collapsed = (!run.open).then_some(at);
                    exploration = Some(run);
                }
            }
            if hidden_by.is_none() {
                rows.total += usize::from(blank) + usize::from(exploration.is_some());
                if collapsed.is_none() {
                    rows.total += cache[at].as_ref().map_or(0, |drawn| drawn.lines.len());
                }
            }
            rows.items.push(ItemRows {
                range: start..rows.total,
                blank,
                exploration,
                hidden_by,
            });
        }
        rows
    }

    /// The visible rows with their click actions and links. The guide between adjacent
    /// steps replaces each step's first two columns.
    pub fn window(&self, rows: &Rows, first: usize, take: usize) -> Window {
        let mut window = Window::default();
        let cache = self.cache.borrow();
        let start = rows.items.partition_point(|item| item.range.end <= first);
        let end = first.saturating_add(take);
        for (at, item) in rows.items.iter().enumerate().skip(start) {
            if item.range.start >= end {
                break;
            }
            if item.range.is_empty() {
                continue;
            }
            let Some(drawn) = &cache[at] else {
                continue;
            };
            let mut body = item.range.start;
            if item.blank {
                if body >= first {
                    window.lines.push(Line::default());
                    window.actions.push(None);
                }
                body += 1;
            }
            if let Some(group) = &item.exploration {
                if (first..end).contains(&body) {
                    window.lines.push(group.line(drawn.key.width));
                    window.actions.push(Some(Action::Exploration(at)));
                }
                body += 1;
                if !group.open {
                    continue;
                }
            }
            let step = self.items[at].is_step();
            let opens = step
                || matches!(&self.items[at], Item::Reasoning(r) if !r.thinking())
                || matches!(&self.items[at], Item::Compacted { .. });
            let last = !self.items.get(at + 1).is_some_and(Item::is_step);
            let shift = if step { GUIDE } else { 0 };
            let from = first.saturating_sub(body);
            let to = end.saturating_sub(body).min(drawn.lines.len());
            if from < to && drawn.more_output.is_some() {
                window.more_output = Some(at);
            }
            for (row, line) in drawn.lines.iter().enumerate().take(to).skip(from) {
                let action = if opens && row == 0 {
                    Some(Action::Item(at))
                } else if drawn.more_output == Some(row) {
                    Some(Action::Output(at))
                } else {
                    None
                };
                let here = drawn.links.iter().filter(|link| link.row == row);
                window.links.extend(here.map(|link| Link {
                    row: body + row - first,
                    from: link.from + shift,
                    to: link.to + shift,
                    ..link.clone()
                }));
                let line = if step {
                    let guide = match (row == 0, last) {
                        (true, false) => "├─ ",
                        (true, true) => "└─ ",
                        (false, false) => "│  ",
                        (false, true) => "   ",
                    };
                    guided(line, guide)
                } else {
                    line.clone()
                };
                window.lines.push(line);
                window.actions.push(action);
            }
        }
        window
    }

    /// Every item as lines `width` columns wide.
    #[cfg(test)]
    pub fn lines(&self, width: usize, expanded: bool) -> Vec<Line<'static>> {
        self.window(&self.rows(width, expanded), 0, usize::MAX)
            .lines
    }
}

/// The columns of the thinking orb.
const ORB_COLUMNS: usize = 4;

/// The columns a step's guide adds: `├─ ` in place of the step's own two-column indent.
const GUIDE: usize = 3;

/// `line` of a step behind its guide in the tree, in `FAINT`: the guide takes the place of
/// the line's two-column indent, then pushes it `GUIDE` columns right.
fn guided(line: &Line<'static>, guide: &'static str) -> Line<'static> {
    let mut spans = vec![Span::styled(format!("  {guide}"), theme::fg(FAINT))];
    let mut rest = line.spans.iter().cloned();
    if let Some(first) = rest.next() {
        let content = first
            .content
            .strip_prefix("  ")
            .unwrap_or(&first.content)
            .to_owned();
        if !content.is_empty() {
            spans.push(Span::styled(content, first.style));
        }
    }
    spans.extend(rest);
    Line::from(spans).style(line.style)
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
    full_output: bool,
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

/// The user's message, its placeholders and mentions in blue.
fn bubble(
    text: &str,
    look: &Look,
    lines: &mut Vec<Line<'static>>,
    mut search: Option<&mut Matcher<'_>>,
) {
    // On the left, as the thread always read: the accent bar, the message on the surface
    // across the reading column.
    let room = look.width.min(MEASURE + 3).saturating_sub(3);
    for raw in text.split('\n') {
        let wrapped = wrap(raw, room);
        if let Some(search) = search.as_deref_mut() {
            let start = lines.len();
            search.record(
                &raw.trim_end_matches('\r').replace('\t', "    "),
                wrapped.iter().enumerate().map(|(row, part)| {
                    let body = part.trim_start_matches(' ');
                    (start + row, 2 + part.len() - body.len(), body)
                }),
            );
        }
        for row in wrapped {
            let mut spans = vec![Span::styled("▌ ", theme::on_surface(TEXT))];
            spans.extend(super::paste::spans(
                &pad(&row, room + 1),
                theme::on_surface(STRONG),
                theme::on_surface(BLUE),
                look.mentions,
            ));
            lines.push(Line::from(spans));
        }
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
        // The orb turns at the left of the label and of the first line of what it thinks;
        // the other lines keep its indent.
        let orb = super::orb::rows(look.tick, ORB_COLUMNS, 2);
        let color = theme::fg(reasoning.family.color());
        let beside = |at: usize| match orb.get(at) {
            Some(row) => Span::styled(format!("  {row}  "), color),
            None => Span::raw(" ".repeat(ORB_COLUMNS + 4)),
        };
        lines.push(Line::from(vec![
            beside(0),
            Span::styled(
                format!("{label} {}", duration(seconds, false)),
                theme::fg(MUTED),
            ),
        ]));
        let wrapped = wrap(text.trim_end(), look.width.saturating_sub(ORB_COLUMNS + 6));
        let wrapped: Vec<&String> = wrapped.iter().filter(|line| !line.is_empty()).collect();
        let from = wrapped.len().saturating_sub(THINKING_LINES);
        for (at, line) in wrapped[from..].iter().enumerate() {
            lines.push(Line::from(vec![
                beside(at + 1),
                Span::styled("│ ", theme::fg(FAINT)),
                Span::styled((*line).clone(), style),
            ]));
        }
        if wrapped.len() == from {
            lines.push(Line::from(beside(1)));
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
        (true, _) => (look.spinner(), TEXT),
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
    tail: &str,
    width: usize,
) -> Line<'static> {
    let took = tail.to_owned();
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

/// What a step says at the right edge: what it brought back, then its time
/// (`6 results · 20s`).
fn step_tail(note: &str, took: Option<Duration>) -> String {
    let took = took.map(|took| duration(took, true)).unwrap_or_default();
    match (note.is_empty(), took.is_empty()) {
        (false, false) => format!("{note} · {took}"),
        _ => format!("{note}{took}"),
    }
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
            "",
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
pub fn agent_step_label(step: &AgentStep) -> &str {
    match step.step.as_str() {
        "started" => tr!("started", "démarré"),
        "cell" => tr!("cell", "cellule"),
        "output" => tr!("output", "sortie"),
        "message" => tr!("message", "message"),
        "finished" => tr!("finished", "terminé"),
        other => other,
    }
}

pub fn step_said(step: &AgentStep) -> String {
    let what = agent_step_label(step);
    match step.text.lines().next() {
        None => what.to_owned(),
        Some(text) => format!("{what}: {}", text.trim()),
    }
}

pub fn agent_state(finished: Option<&AgentStep>) -> &'static str {
    match finished.map(|step| step.ok) {
        Some(Some(false)) => tr!("failed", "en échec"),
        Some(_) => tr!("done", "terminé"),
        None => tr!("running", "en cours"),
    }
}

/// The results of a web search under its step: each one's rank, title and host.
fn result_rows(
    found: &[(String, String)],
    from: usize,
    width: usize,
    lines: &mut Vec<Line<'static>>,
    links: &mut Vec<Link>,
) {
    for (at, (title, url)) in found.iter().enumerate() {
        let host = host_of(url);
        let rank = format!("      {:>2} ", from + at + 1);
        let room = width.saturating_sub(text_width(&rank) + text_width(host) + 2);
        let row = Line::from(vec![
            Span::styled(rank.clone(), theme::fg(FAINT)),
            Span::styled(truncate(title.trim(), room.max(8)), theme::fg(TEXT)),
            Span::styled(format!("  {host}"), theme::fg(LINK)),
        ]);
        // Its title and its host lead to the page.
        if url.starts_with("http://") || url.starts_with("https://") {
            links.push(Link {
                row: lines.len(),
                from: text_width(&rank),
                to: row.width(),
                url: url.clone(),
            });
        }
        lines.push(row);
    }
}

/// `text` on a panel under a step, at most `limit` of its lines.
fn tool_panel(
    label: &str,
    language: &str,
    text: &str,
    plain: ratatui::style::Color,
    width: usize,
    limit: usize,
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
    let shown = &rows[..rows.len().min(limit)];
    super::code::panel(label, language, shown, width, 4, plain, lines);
    if rows.len() > shown.len() {
        let left = rows.len() - shown.len();
        lines.push(Line::styled(
            trf!("    … {left} more line(s)", "    … {left} ligne(s) de plus"),
            theme::fg(FAINT),
        ));
    }
}

fn output_gap(hidden: usize, width: usize, lines: &mut Vec<Line<'static>>) -> usize {
    let row = lines.len();
    let label = match hidden {
        1 => tr!("    … 1 line hidden", "    … 1 ligne masquée").to_owned(),
        _ => trf!(
            "    … {hidden} lines hidden",
            "    … {hidden} lignes masquées"
        ),
    };
    lines.push(Line::styled(truncate(&label, width), theme::fg(HINT)));
    row
}

fn output_panel(
    rows: &[&str],
    width: usize,
    limit: usize,
    full: bool,
    lines: &mut Vec<Line<'static>>,
) -> Option<usize> {
    if rows.is_empty() {
        return None;
    }
    let label = tr!("output", "sortie");
    if full || rows.len() <= limit {
        super::code::panel(label, "", rows, width, 4, TEXT, lines);
        return None;
    }
    let half = limit / 2;
    super::code::panel(label, "", &rows[..half], width, 4, TEXT, lines);
    lines.pop(); // The gap takes the place of the first panel's closing margin.
    let gap = output_gap(rows.len() - limit, width, lines);
    let tail = lines.len();
    super::code::panel("", "", &rows[rows.len() - half..], width, 4, TEXT, lines);
    lines.remove(tail); // The panel has its label above the first line.
    Some(gap)
}

fn tool_lines(
    tool: &Tool,
    look: &Look,
    lines: &mut Vec<Line<'static>>,
    links: &mut Vec<Link>,
) -> Option<usize> {
    // A task list: `tasks 1/3`, named in the language of the moment.
    let todo_list = tool.name == TODO_WRITE;
    let kind = match todo_list {
        true => Kind::Other,
        false => Kind::of(&tool.name),
    };
    let (name, target) = match todo_list {
        true => {
            let done = tool
                .todos
                .iter()
                .filter(|todo| todo.state == TodoState::Done);
            let count = format!("{}/{}", done.count(), tool.todos.len());
            (tr!("tasks", "tâches"), count)
        }
        false if tool.name == USER_SHELL => (tr!("Shell", "Shell"), tool.target.clone()),
        false => (tool.name.as_str(), tool.target.clone()),
    };
    let (icon_style, name_style) = match tool.web {
        true => (theme::bold(BLUE), theme::bold(BLUE)),
        false => (theme::fg(MUTED), theme::bold(STRONG)),
    };
    let running = tool.status.is_none();
    let ok = matches!(tool.status.as_deref(), None | Some("ok"));
    lines.push(step_row(
        2,
        mark(running, ok, look),
        Some((kind.icon(), icon_style)),
        (name, name_style),
        &target,
        &step_tail(&web_note(tool), tool.took),
        look.width,
    ));
    agent_rows(&tool.agents, 6, look, lines);
    // A task list is shown as such, open or not: its input says nothing more.
    // A refused one still says why below its tasks.
    if todo_list {
        lines.extend(tool.todos.iter().map(|todo| todo_row(todo, 6, look.width)));
        if ok {
            return None;
        }
    } else if look.open {
        let width = look.width;
        let error = |lines: &mut Vec<Line<'static>>| {
            if let Some(error) = &tool.error {
                tool_panel(
                    tr!("error", "erreur"),
                    "",
                    error,
                    RED,
                    width,
                    EXPANDED,
                    lines,
                );
            }
        };
        // A web search keeps the clickable results, with the printed output available
        // when it is too long to show in full.
        let found = match tool.name.as_str() {
            "web_search" => search_results(&tool.output),
            _ => Vec::new(),
        };
        if !found.is_empty() && !look.full_output {
            let more = if found.len() > WEB_ROWS {
                let half = WEB_ROWS / 2;
                let tail = found.len() - half;
                result_rows(&found[..half], 0, width, lines, links);
                let gap = output_gap(found.len() - WEB_ROWS, width, lines);
                result_rows(&found[tail..], tail, width, lines, links);
                Some(gap)
            } else {
                result_rows(&found, 0, width, lines, links);
                let output: Vec<_> = tool.output.lines().collect();
                if output.len() > OUTPUT_ROWS {
                    output_panel(&output, width.min(MEASURE + 6), OUTPUT_ROWS, false, lines)
                } else {
                    None
                }
            };
            error(lines);
            return more;
        }
        let label = match tool.language {
            "" | "json" => tr!("input", "entrée"),
            language => language,
        };
        tool_panel(
            label,
            tool.language,
            &tool.input,
            TEXT,
            width,
            EXPANDED,
            lines,
        );
        let more = match kind {
            Kind::Web if !look.full_output && !tool.output.trim().is_empty() => {
                let column = width.min(MEASURE + 6);
                let wrapped = wrap(tool.output.trim_end(), column.saturating_sub(6).max(1));
                let rows: Vec<_> = wrapped.iter().map(String::as_str).collect();
                output_panel(&rows, column, WEB_ROWS, false, lines)
            }
            _ => {
                let column = if kind == Kind::Web {
                    width.min(MEASURE + 6)
                } else {
                    width
                };
                let rows: Vec<_> = tool.output.lines().collect();
                output_panel(&rows, column, OUTPUT_ROWS, look.full_output, lines)
            }
        };
        if !found.is_empty() {
            result_rows(&found, 0, width, lines, links);
        }
        error(lines);
        return more;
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
    None
}

/// A task of a list, `indent` columns in: `✓` done in `GREEN` and its text `FAINT` crossed
/// out, `▸` under way in `STRONG` with what it says while running in bold, `○` to do in
/// `MUTED`.
pub fn todo_row(todo: &Todo, indent: usize, width: usize) -> Line<'static> {
    let room = width.saturating_sub(indent + 2);
    let (mark, mark_style, text, style) = match todo.state {
        TodoState::Done => (
            "✓",
            theme::fg(GREEN),
            &todo.text,
            theme::fg(FAINT).add_modifier(Modifier::CROSSED_OUT),
        ),
        TodoState::Doing => (
            "▸",
            theme::fg(STRONG),
            match todo.doing.is_empty() {
                true => &todo.text,
                false => &todo.doing,
            },
            theme::bold(TEXT),
        ),
        TodoState::Pending => ("○", theme::fg(MUTED), &todo.text, theme::fg(MUTED)),
    };
    Line::from(vec![
        Span::raw(" ".repeat(indent)),
        Span::styled(format!("{mark} "), mark_style),
        Span::styled(truncate(text, room), style),
    ])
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
fn item_lines(
    item: &Item,
    shown: Option<usize>,
    look: &Look,
    lines: &mut Vec<Line<'static>>,
    links: &mut Vec<Link>,
    search: Option<&mut Matcher<'_>>,
) -> Option<usize> {
    let width = look.width;
    let part = |text: &str| -> String {
        let end = shown.unwrap_or(text.len()).min(text.len());
        text[..end].to_owned()
    };
    match item {
        Item::User(text) => bubble(text, look, lines, search),
        Item::Head(head) => lines.push(head_line(head, width)),
        Item::Assistant { text, .. } => links.extend(markdown::answer_with_find(
            &part(text),
            width,
            lines,
            search,
        )),
        Item::Reasoning(reasoning) => {
            reasoning_lines(reasoning, &part(&reasoning.text), look, lines)
        }
        Item::Plan(text) => {
            let title = tr!("Plan", "Plan");
            let rule = |text: &str| {
                let rest = width.saturating_sub(text.chars().count() + 2);
                format!("  {text}{}", "─".repeat(rest))
            };
            lines.push(Line::styled(rule(&format!("{title} ")), theme::bold(PLAN)));
            links.extend(markdown::answer(text, width, lines));
            lines.push(Line::styled(rule(""), theme::fg(FAINT)));
        }
        Item::Tool(tool) => return tool_lines(tool, look, lines, links),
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
                "",
                width,
            ));
            agent_rows(steps, 6, look, lines);
        }
        Item::Notice(text) => excerpt(text, "  ! ", width, EXPANDED, theme::fg(YELLOW), lines),
        Item::Compacted {
            summary,
            before,
            after,
            ..
        } => {
            let mark = if look.open { '▾' } else { '▸' };
            let title = tr!("context compacted", "contexte compacté");
            let counts = match (before, after) {
                (Some(before), Some(after)) => trf!(
                    " · {before} → {after} tokens",
                    " · {before} → {after} jetons"
                ),
                (Some(before), None) => {
                    trf!(" · {before} tokens before", " · {before} jetons avant")
                }
                (None, Some(after)) => trf!(" · {after} tokens after", " · {after} jetons après"),
                (None, None) => String::new(),
            };
            lines.push(Line::styled(
                truncate(&format!("  {mark} {title}{counts}"), width),
                theme::fg(MUTED),
            ));
            if look.open {
                let text = if summary.is_empty() {
                    tr!("summary unavailable", "résumé indisponible")
                } else {
                    summary
                };
                excerpt(text, "    ", width, usize::MAX, theme::fg(MUTED), lines);
            }
        }
        Item::Error(text) => excerpt(text, "  ✗ ", width, EXPANDED, theme::fg(RED), lines),
        Item::Info(text) => excerpt(text, "  · ", width, EXPANDED, theme::fg(MUTED), lines),
        Item::Footer(footer) => lines.push(footer_line(footer)),
    }
    None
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
        assert_eq!(transcript.rows(40, false).total, 99);
        assert_eq!(
            plain(&transcript.window(&transcript.rows(40, false), 96, 10).lines),
            ["  · ligne 48", "", "  · ligne 49"]
        );
        // A tool's result changes its lines, kept until then.
        transcript.entries(&json!([{ "role": "assistant", "content": [
            { "type": "tool_use", "id": "t1", "name": "run_code", "input": null },
        ] }]));
        assert_eq!(
            plain(&transcript.window(&transcript.rows(40, false), 100, 5).lines),
            ["  └─ ⣾ ⌘ run_code"]
        );
        // The spinner turns with the ticks.
        transcript.set_tick(1);
        assert_eq!(
            plain(&transcript.window(&transcript.rows(40, false), 100, 5).lines),
            ["  └─ ⣽ ⌘ run_code"]
        );
        transcript.entries(&json!([{ "role": "tool", "content": [
            { "type": "tool_result", "toolUseId": "t1", "status": "ok", "output": "" },
        ] }]));
        let done = plain(&transcript.window(&transcript.rows(40, false), 100, 5).lines);
        assert!(done[0].starts_with("  └─ ✓ ⌘ run_code "), "{done:?}");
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
        assert!(collapsed[0].starts_with("  └─ ✓ ⌘ run_code  print(1)"));
        // A click on its row opens it: its code, highlighted as Python, then its output.
        let window = transcript.window(&transcript.rows(40, false), 0, 10);
        assert_eq!(window.actions, [Some(Action::Item(0))]);
        transcript.toggle(0);
        let open = rows(&transcript, 40, false);
        assert_eq!(
            open[1..],
            [
                "        python",
                "",
                "        print(1)",
                "        print(2)",
                "",
                "        sortie",
                "        1",
                "        2",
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
        // A tree: each step on a branch, the last one closing it, what a step says
        // hanging from its branch; no blank row between them.
        assert!(
            shown[0].starts_with("  ├─ ✓ ▤ Read  src/main.rs"),
            "{shown:#?}"
        );
        assert!(shown[1].starts_with("  ├─ ✗ ⌕ Grep  fn main"));
        assert_eq!(shown[2], "  │    ╰ motif invalide");
        assert!(shown[3].starts_with("  ├─ ⣾ ◍ WebFetch  https://x.dev"));
        assert!(shown[4].starts_with("  ├─ ⣾ ✎ apply_patch"));
        assert_eq!(shown[5], "  └─ ⣾ • mystery");
        assert_eq!(colour_of(&lines[0], "├─"), Some(FAINT));
        assert_eq!(colour_of(&lines[0], "✓"), Some(GREEN));
        assert_eq!(colour_of(&lines[1], "✗"), Some(RED));
        assert_eq!(colour_of(&lines[2], "motif"), Some(RED));
        assert_eq!(colour_of(&lines[3], "⣾"), Some(TEXT));
        // Text after the steps closes the tree: the last step is on `└─`.
        transcript.push(Item::Assistant {
            text: "Voilà.".into(),
            live: false,
        });
        let shown = rows(&transcript, 60, false);
        assert_eq!(shown[5..], ["  └─ ⣾ • mystery", "", "  Voilà."]);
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
        // A cell says what it does: its comment, else its first statement past the imports
        // and a long text, a command as in a shell; a helper of the harness names the step.
        let lines = [
            (
                "import os, subprocess\nprint(os.listdir('.'))",
                "print(os.listdir('.'))",
            ),
            ("# Lire la config\nimport os\nprint(1)", "Lire la config"),
            ("d = r\"\"\"\n.--.\n'--'\n\"\"\"\ncheck(d)", "check(d)"),
            (
                "import subprocess\nr = subprocess.run(['git', 'log', '--oneline', n], text=True)",
                "$ git log --oneline n",
            ),
            ("os.system('cargo test')", "$ cargo test"),
            ("import os", "import os"),
            ("", ""),
        ];
        for (code, line) in lines {
            assert_eq!(code_line(code), line, "{code}");
        }
        let calls = [
            (
                "s = termorcharness.skill(\"operator-diagrams\"); print(s)",
                "skill",
                "operator-diagrams",
            ),
            (
                "termorcharness.write_file('src/main.rs', text)",
                "write_file",
                "src/main.rs",
            ),
            (
                "print(termorcharness.grep('fn main', 'src'))",
                "grep",
                "fn main",
            ),
            (
                "termorcharness.web_search('rust tui')",
                "web_search",
                "rust tui",
            ),
        ];
        for (code, name, target) in calls {
            assert_eq!(code_call(code), Some((name, target.to_owned())), "{code}");
        }
        assert_eq!(code_call("termorcharness.skill(name)"), None);
        // The title the model gives a cell is what its row says; a web step keeps its name.
        let mut transcript = Transcript::default();
        transcript.entries(&json!([{ "role": "assistant", "content": [
            { "type": "tool_use", "id": "a", "name": "run_code",
              "input": { "title": "Lire la config", "code": "import os\nprint(1)" } },
            { "type": "tool_use", "id": "b", "name": "run_code",
              "input": { "title": "Chercher", "code": "termorcharness.web_search('rust tui')" } },
            { "type": "tool_use", "id": "c", "name": "run_code",
              "input": { "title": " ", "code": "termorcharness.skill('x')" } },
        ] }]));
        let said: Vec<(&str, &str)> = transcript
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Tool(tool) => Some((tool.name.as_str(), tool.target.as_str())),
                _ => None,
            })
            .collect();
        assert_eq!(
            said,
            [
                ("run_code", "Lire la config"),
                ("web_search", "rust tui"),
                ("skill", "x")
            ]
        );
        assert_eq!(input_language("shell", &json!({ "code": "ls" })), "sh");
        assert_eq!(input_language("Read", &json!({ "file_path": "a" })), "json");
    }

    /// Claude Code's `TodoWrite` is its task list: a step that shows the list itself, each
    /// task by its state, and the last list is kept for the sidebar.
    /// The harness says a change of mode by the mode's id; termorcli says `yolo` for
    /// `full`, and why the kernel restarted, as information rather than a warning.
    #[test]
    fn a_change_of_mode_says_yolo_and_why_the_kernel_restarted() {
        let mut transcript = Transcript::default();
        transcript.entries(&json!([{ "role": "system", "content": [
            { "type": "notice", "kind": "task.mode_changed",
              "text": "permission mode: full, kernel restarted" },
            { "type": "notice", "kind": "task.mode_changed", "text": "permission mode: plan" },
        ] }]));
        assert_eq!(
            transcript.items,
            [
                // Without `--debug`, the restart of the kernel is not said.
                Item::Info("mode yolo".into()),
                Item::Info("mode plan".into()),
            ]
        );
        assert_eq!(
            mode_line("yolo", true),
            "mode yolo : le noyau Python a redémarré hors sandbox, ses variables sont perdues"
        );
        assert!(mode_line("plan", true).ends_with("dans le sandbox, ses variables sont perdues"));
        // A missed cache is said in the language of the interface; an unknown text stays.
        let missed = "Cache du prompt manqué : 12\u{202f}616 jetons renvoyés sans cache (début du contexte modifié)";
        let idle = "Cache du prompt manqué : 900 jetons renvoyés sans cache (7 min sans requête)";
        crate::i18n::with(crate::i18n::Lang::En, || {
            assert_eq!(
                cache_miss(missed).unwrap(),
                "Prompt cache missed: 12,616 tokens sent again without the cache (the start of the context changed)"
            );
            assert!(cache_miss(idle)
                .unwrap()
                .ends_with("(7 min without a request)"));
        });
        assert!(cache_miss(idle).unwrap().ends_with("(7 min sans requête)"));
        assert_eq!(cache_miss("Cache du prompt : autre chose"), None);
        transcript.entries(&json!([{ "role": "system", "content": [
            { "type": "notice", "kind": "cache.miss", "text": "autre chose" },
            { "type": "notice", "kind": "cache.miss", "text": idle },
        ] }]));
        assert_eq!(
            transcript.items[2..],
            [
                Item::Notice("autre chose".into()),
                Item::Notice(idle.into()),
            ]
        );
    }

    #[test]
    fn a_task_list_shows_each_task_by_its_state() {
        let mut transcript = Transcript::default();
        transcript.entries(&json!([{ "role": "assistant", "content": [
            { "type": "tool_use", "id": "t", "name": "TodoWrite", "input": { "todos": [
                { "content": "Lire le code", "activeForm": "Lecture du code", "status": "completed" },
                { "content": "Écrire le test", "activeForm": "Écriture du test", "status": "in_progress" },
                { "content": "Lancer les vérifications", "activeForm": "Vérifications", "status": "pending" },
            ] } },
        ] }]));
        // Not the session's list until the engine took it.
        assert!(transcript.todos.is_empty());
        transcript.entries(&json!([{ "role": "tool", "content": [
            { "type": "tool_result", "toolUseId": "t", "status": "ok", "output": "" },
        ] }]));
        let shown = rows(&transcript, 60, false);
        assert!(shown[0].starts_with("  └─ ✓ • tâches  1/3"), "{shown:#?}");
        with(Lang::En, || {
            assert!(rows(&transcript, 60, false)[0].starts_with("  └─ ✓ • tasks  1/3"));
        });
        assert_eq!(
            shown[1..],
            [
                "         ✓ Lire le code",
                "         ▸ Écriture du test",
                "         ○ Lancer les vérifications"
            ]
        );
        let lines = transcript.lines(60, false);
        let done = lines[1].spans.last().unwrap().style;
        assert!(done.add_modifier.contains(Modifier::CROSSED_OUT));
        assert_eq!(colour_of(&lines[2], "▸"), Some(STRONG));
        assert_eq!(transcript.todos.len(), 3);
        assert_eq!(transcript.todos[1].state, TodoState::Doing);
        // Another call leaves the list as it was, and so does a list refused.
        transcript.entries(&json!([{ "role": "assistant", "content": [
            { "type": "tool_use", "id": "r", "name": "run_code", "input": { "code": "1" } },
            { "type": "tool_use", "id": "u", "name": "TodoWrite", "input": { "todos": [] } },
        ] }, { "role": "tool", "content": [
            { "type": "tool_result", "toolUseId": "u", "status": "error", "output": "" },
        ] }]));
        assert_eq!(transcript.todos.len(), 3);
        // The refused one says why.
        transcript.entries(&json!([{ "role": "assistant", "content": [
            { "type": "tool_use", "id": "w", "name": "TodoWrite", "input": { "todos": [] } },
        ] }, { "role": "tool", "content": [
            { "type": "tool_result", "toolUseId": "w", "status": "error", "output": "",
              "error": "liste invalide" },
        ] }]));
        assert!(rows(&transcript, 60, false)
            .iter()
            .any(|row| row.contains("╰ liste invalide")));
        // An empty list taken empties it.
        transcript.entries(&json!([{ "role": "assistant", "content": [
            { "type": "tool_use", "id": "v", "name": "TodoWrite", "input": { "todos": [] } },
        ] }, { "role": "tool", "content": [
            { "type": "tool_result", "toolUseId": "v", "status": "ok", "output": "" },
        ] }]));
        assert!(transcript.todos.is_empty());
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
        assert_eq!(colour_of(&lines[2], "run_code"), Some(STRONG));
    }

    #[test]
    fn a_turn_s_header_names_its_engine_in_the_engine_s_colour() {
        for (family, engine, colour) in [
            (Family::Codex, "Codex", GREEN),
            (Family::Claude, "Claude Code", theme::ORANGE),
            (Family::Grok, "Grok", BLUE),
            (Family::OpenCode, "OpenCode", theme::VIOLET),
            (Family::Other, "Autre", theme::ORANGE),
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
        // While it reasons: the orb turning beside the seconds and the first of its last
        // three lines, behind a rule.
        let orb = crate::tui::orb::rows(0, ORB_COLUMNS, 2);
        let live = rows(&transcript, 40, false);
        assert_eq!(live[0], "  ◆ Claude Code · GPT-6.2-Sol · high");
        assert!(
            live[1].starts_with(&format!("  {}  Réflexion… ", orb[0])),
            "{live:#?}"
        );
        assert_eq!(
            live[2..],
            [
                format!("  {}  │ deux", orb[1]),
                "        │ trois".into(),
                "        │ quatre".into()
            ]
        );
        let lines = transcript.lines(40, false);
        assert_eq!(colour_of(&lines[1], &orb[0]), Some(theme::ORANGE));
        // A frame later the orb turned.
        transcript.set_tick(3);
        assert_ne!(rows(&transcript, 40, false)[1], live[1]);
        transcript.set_tick(0);
        let italic = lines[2].spans[2].style;
        assert_eq!(italic.fg, Some(MUTED));
        assert!(italic.add_modifier.contains(Modifier::ITALIC));
        // Its row is not one a click opens while it runs.
        assert_eq!(
            transcript.window(&transcript.rows(40, false), 0, 9).actions,
            [None; 5]
        );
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
        assert_eq!(
            transcript.window(&transcript.rows(40, false), 0, 9).actions[1],
            Some(Action::Item(1))
        );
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
        assert!(rows(&transcript, 40, false)[1].contains("  Raisonnement… "));
        with(Lang::En, || {
            assert!(rows(&transcript, 40, false)[1].contains("  Reasoning… 0s"));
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
        assert!(
            shown[2].starts_with("  └─ ⣾ ⑂ delegate  Revue"),
            "{shown:#?}"
        );
        assert_eq!(shown[3], "         ⣾ Revue  cellule: print(1)");
        assert_eq!(shown[4], "         ⣾ Tests  démarré: Lance");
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
        assert_eq!(shown[3], "         ✓ Revue  terminé: RAS");
        assert_eq!(shown[4], "         ✗ Tests  terminé: Tests");
        assert_eq!(colour_of(&lines[4], "✗"), Some(RED));
        // Opened: every step of each agent.
        transcript.toggle(1);
        let open = rows(&transcript, 60, false);
        assert_eq!(
            open[3..7],
            [
                "         ✓ Revue  terminé: RAS",
                "           · démarré: Relis tout",
                "           · cellule: print(1)",
                "           · terminé: RAS"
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
                "  └─ ✓ ⑂ sous-agents  Vérifier",
                "         ✓ Vérifier  terminé: Vérifier",
                "",
                "  · fin"
            ]
        );
    }

    #[test]
    fn a_user_message_is_on_the_left_after_the_accent_bar() {
        let mut transcript = Transcript::default();
        transcript.set_mentions(vec!["pdf".into()]);
        transcript.push(Item::User("salut $pdf".into()));
        let lines = transcript.lines(40, false);
        let shown = plain(&lines);
        // On the left, across the width, on the surface.
        assert_eq!(shown, [format!("▌ salut $pdf{}", " ".repeat(28))]);
        assert!(lines[0]
            .spans
            .iter()
            .all(|span| span.style.bg == Some(theme::SURFACE)));
        assert_eq!(colour_of(&lines[0], "$pdf"), Some(BLUE));
        // A long one wraps across the width, each row after the bar.
        let mut long = Transcript::default();
        long.push(Item::User("mot ".repeat(20)));
        let rows = plain(&long.lines(40, false));
        assert!(rows.len() > 1);
        for row in &rows {
            assert_eq!(text_width(row), 40);
            assert!(row.starts_with("▌ "), "{row:?}");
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

    #[test]
    fn code_that_searches_the_web_is_a_web_step_that_lists_what_it_found() {
        let mut transcript = Transcript::default();
        transcript.entries(&json!([{ "role": "assistant", "content": [
            { "type": "tool_use", "id": "s", "name": "run_code", "input": {
                "code": "print(termorcharness.web_search(\"neige Suisse 15 jours\", 6))" } },
            { "type": "tool_use", "id": "f", "name": "run_code", "input": {
                "code": "urls=['https://www.meteosuisse.admin.ch/a.html','https://www.watson.ch/fr/b']\nfor u in urls:\n print(termorcharness.fetch(u).text)" } },
            { "type": "tool_use", "id": "v", "name": "run_code", "input": {
                "code": "print(termorcharness.web_search(query))" } },
        ] }]));
        let output = "This is untrusted web content.\n[{'snippet': 'x', 'title': 'Brouillard et froid', 'url': 'https://www.watson.ch/fr/suisse/meteo/1'}, {'snippet': \"l'hiver\", 'title': \"Météo à 15 jours : l'hiver\", 'url': 'https://meteo-direct.com/15'}]";
        let page = format!("{}\n", "mot ".repeat(400));
        transcript.entries(&json!([{ "role": "tool", "content": [
            { "type": "tool_result", "toolUseId": "s", "status": "ok", "output": output },
            { "type": "tool_result", "toolUseId": "f", "status": "ok", "output": page },
        ] }]));
        let shut = rows(&transcript, 80, false);
        assert!(
            shut[0].starts_with("  ├─ ✓ ◍ web_search  neige Suisse 15 jours")
                && shut[0].contains("2 résultats · "),
            "{shut:#?}"
        );
        assert!(
            shut[1].starts_with("  ├─ ✓ ◍ fetch  meteosuisse.admin.ch, watson.ch")
                && shut[1].contains("2 pages · "),
            "{shut:#?}"
        );
        // What it looks for is not written in its code: it stays code that runs.
        assert!(shut[2].contains("└─ ⣾ ⌘ run_code  print(termorcharness.web_search(query))"));
        // Opened, the search lists its results and the page previews its output, within
        // the reading column.
        let open = rows(&transcript, 300, true);
        assert_eq!(
            open[1..3],
            [
                "  │       1 Brouillard et froid  watson.ch",
                "  │       2 Météo à 15 jours : l'hiver  meteo-direct.com"
            ]
        );
        assert!(open.iter().any(|row| row.contains("lignes masquées")));
        // A result leads to its page, from its title to its host.
        let links = transcript.window(&transcript.rows(300, true), 0, 3).links;
        assert_eq!(
            links,
            [
                Link {
                    row: 1,
                    from: 12,
                    to: 42,
                    url: "https://www.watson.ch/fr/suisse/meteo/1".into()
                },
                Link {
                    row: 2,
                    from: 12,
                    to: 56,
                    url: "https://meteo-direct.com/15".into()
                }
            ]
        );
        let fetched = open.iter().position(|row| row.contains("◍ fetch")).unwrap();
        let output = open
            .iter()
            .position(|row| row.trim_start_matches([' ', '│']) == "sortie")
            .unwrap();
        // Within the reading column, behind the guide of the tree.
        assert!(open[output..]
            .iter()
            .take_while(|row| !row.contains("run_code"))
            .all(|row| text_width(row) <= MEASURE + 6 + GUIDE));
        assert!(output > fetched && open.len() < 40, "{open:#?}");
        with(Lang::En, || {
            assert!(rows(&transcript, 80, false)[0].contains("2 results · "));
        });
    }

    #[test]
    fn a_message_and_an_answer_stay_within_the_reading_column() {
        let mut transcript = Transcript::default();
        transcript.push(Item::User("mot ".repeat(100)));
        transcript.push(Item::Assistant {
            text: "**mot** ".repeat(100),
            live: false,
        });
        let wide = rows(&transcript, 300, false);
        assert!(wide.len() > 6);
        assert!(wide.iter().all(|row| text_width(row) <= MEASURE + 3));
        assert!(wide.iter().all(|row| !row.contains('*')));
    }
}
