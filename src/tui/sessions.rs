//! Past sessions, read from the harness's journal as a desktop window reads them: each
//! `task.created` names a task, its folder and the instance it ran on; its first
//! `turn.started` gives its title. A past task is closed: a message resumes it.
use serde_json::Value;
use std::path::{Path, PathBuf};

/// Events read from the journal for each list (the harness caps one read at 500).
pub const JOURNAL_LIMIT: u32 = 500;

/// Which past session `termorcli resume` opens.
#[derive(Debug, Clone, PartialEq)]
pub enum Resume {
    /// A list to pick from: this folder's sessions, or all of them.
    Pick { all: bool },
    /// The most recent one, of this folder or of all.
    Last { all: bool },
    /// The one of this id, wherever it ran.
    Id(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Past {
    pub id: String,
    pub repo: PathBuf,
    /// `task.created` names the instance; its engine when it names one.
    pub engine: String,
    /// The journal names the engine itself; otherwise `engine` is the instance's id,
    /// whatever it is (`claude-cli`, or `claude` for a default instance).
    pub engine_named: bool,
    pub instance: Option<String>,
    pub account: Option<String>,
    /// `folder` when the task worked in the folder itself, else `worktree`.
    pub placement: String,
    /// Its last message, else its creation.
    pub at_ms: i64,
    pub created_ms: i64,
    pub title: String,
    pub turns: usize,
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value[key].as_str().filter(|text| !text.is_empty())
}

/// The first line of a message, without the list of files the harness adds to it.
pub fn first_line(consigne: &str) -> String {
    let message = consigne
        .split("\n\nFiles attached by the user")
        .next()
        .unwrap_or_default();
    message.lines().next().unwrap_or_default().trim().to_owned()
}

pub struct ForkPoint {
    pub checkpoint: String,
    pub turn: Option<u64>,
    pub prompt: Option<String>,
}

/// Checkpoints are journaled after a turn. A restore or rebase can move the latest one.
pub fn fork_points(events: &Value) -> Vec<ForkPoint> {
    let rows = events.as_array().map(Vec::as_slice).unwrap_or_default();
    let prompts: std::collections::HashMap<_, _> = rows
        .iter()
        .filter(|event| event["kind"] == "turn.started")
        .filter_map(|event| {
            Some((
                event["turn"].as_u64()?,
                text(&event["payload"], "consigne")?,
            ))
        })
        .collect();
    let mut points = Vec::<ForkPoint>::new();
    for event in rows {
        let payload = &event["payload"];
        let (checkpoint, turn) = match event["kind"].as_str() {
            Some("checkpoint.created") => (text(payload, "commit"), event["turn"].as_u64()),
            Some("checkpoint.restored" | "task.rebased") if points.is_empty() => {
                (text(payload, "commit"), None)
            }
            _ => continue,
        };
        let Some(checkpoint) = checkpoint else {
            continue;
        };
        if points
            .iter()
            .any(|point| point.turn == turn && turn.is_some())
        {
            continue;
        }
        points.push(ForkPoint {
            checkpoint: turn.map_or_else(|| checkpoint.to_owned(), |turn| turn.to_string()),
            turn,
            prompt: turn.and_then(|turn| prompts.get(&turn)).map(|prompt| {
                prompt
                    .split("\n\nFiles attached by the user")
                    .next()
                    .unwrap_or_default()
                    .to_owned()
            }),
        });
    }
    points
}

/// The transcript carries longer prompts than the journal's event view.
pub fn fill_fork_prompts(points: &mut [ForkPoint], entries: &Value) {
    let prompts: std::collections::HashMap<_, _> = entries
        .as_array()
        .into_iter()
        .flatten()
        .filter(|entry| entry["role"] == "user")
        .filter_map(|entry| {
            let turn = entry["turn"].as_u64()?;
            let prompt = entry["content"]
                .as_array()?
                .iter()
                .find(|block| block["type"] == "text")
                .and_then(|block| text(block, "text"))?;
            Some((turn, prompt))
        })
        .collect();
    for point in points.iter_mut().filter(|point| point.prompt.is_none()) {
        point.prompt = point
            .turn
            .and_then(|turn| prompts.get(&turn))
            .map(|prompt| {
                prompt
                    .split("\n\nFiles attached by the user")
                    .next()
                    .unwrap_or_default()
                    .to_owned()
            });
    }
}

/// The sessions of the journal, the most recent first. `created`: the `task.created`
/// events; `turns`: the `turn.started` ones. A worker's task is its coordinator's, not
/// a session of its own.
pub fn read(created: &Value, turns: &Value) -> Vec<Past> {
    let turns = turns.as_array().map(Vec::as_slice).unwrap_or_default();
    let mut sessions: Vec<Past> = Vec::new();
    for event in created.as_array().into_iter().flatten() {
        let payload = &event["payload"];
        let (Some(id), Some(repo)) = (text(event, "taskId"), text(payload, "repo")) else {
            continue;
        };
        if !payload["worker"].is_null() || sessions.iter().any(|past| past.id == id) {
            continue;
        }
        let instance = text(payload, "instance");
        let Some(engine) = text(payload, "engine").or(instance) else {
            continue;
        };
        let mine: Vec<&Value> = turns.iter().filter(|turn| turn["taskId"] == id).collect();
        // The journal answers the newest first: the task's first message is its last here.
        let title = mine
            .iter()
            .filter_map(|turn| text(&turn["payload"], "consigne"))
            .next_back()
            .map(first_line)
            .unwrap_or_default();
        let last_turn = mine.first().and_then(|turn| turn["tsMs"].as_i64());
        sessions.push(Past {
            id: id.to_owned(),
            repo: PathBuf::from(repo),
            engine: engine.to_owned(),
            engine_named: text(payload, "engine").is_some(),
            instance: instance.map(str::to_owned),
            account: text(payload, "account").map(str::to_owned),
            placement: match payload["inPlace"].as_bool() {
                Some(true) => "folder",
                _ => "worktree",
            }
            .to_owned(),
            at_ms: last_turn.or(event["tsMs"].as_i64()).unwrap_or(0),
            created_ms: event["tsMs"].as_i64().unwrap_or(0),
            title,
            turns: mine.len(),
        });
    }
    sessions.sort_by_key(|past| std::cmp::Reverse(past.at_ms));
    sessions
}

/// The folder's own name, as a list shows it.
pub fn folder_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// Whether two folders are the same, as the system compares them.
pub fn same_folder(a: &Path, b: &Path) -> bool {
    let canonical = |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let (a, b) = (canonical(a), canonical(b));
    match cfg!(windows) {
        true => a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase(),
        false => a == b,
    }
}

/// How long ago `at_ms` was, from `now_ms`, in a few words.
pub fn ago(at_ms: i64, now_ms: i64) -> String {
    let minutes = (now_ms - at_ms).max(0) / 60_000;
    match minutes {
        0 => tr!("just now", "à l’instant").to_owned(),
        1..=59 => trf!("{minutes} min ago", "il y a {minutes} min"),
        60..=1439 => {
            let hours = minutes / 60;
            trf!("{hours} h ago", "il y a {hours} h")
        }
        _ => {
            let days = minutes / 1440;
            trf!("{days} d ago", "il y a {days} j")
        }
    }
}

/// The time now, in milliseconds since the epoch.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn created(id: &str, repo: &str, ts: i64) -> Value {
        json!({ "kind": "task.created", "taskId": id, "tsMs": ts,
            "payload": { "repo": repo, "instance": "codex", "account": "default", "inPlace": true, "worker": null } })
    }

    fn turn(id: &str, ts: i64, consigne: &str) -> Value {
        json!({ "kind": "turn.started", "taskId": id, "tsMs": ts, "payload": { "consigne": consigne } })
    }

    #[test]
    fn sessions_come_newest_first_titled_by_their_first_message() {
        let created = json!([
            created("b", "/projets/b", 20),
            created("a", "/projets/a", 10),
            { "kind": "task.created", "taskId": "w", "tsMs": 30,
              "payload": { "repo": "/projets/a", "instance": "codex", "worker": { "of": "a" } } },
            { "kind": "task.created", "taskId": "x", "tsMs": 40, "payload": { "instance": "codex" } },
        ]);
        let turns = json!([
            turn("a", 50, "deuxième"),
            turn("b", 25, "salut\nsuite"),
            turn(
                "a",
                15,
                "[Image #1] regarde\n\nFiles attached by the user, in the task folder:\n- x.png"
            ),
        ]);
        let sessions = read(&created, &turns);
        let ids: Vec<&str> = sessions.iter().map(|past| past.id.as_str()).collect();
        assert_eq!(ids, ["a", "b"]);
        assert_eq!(sessions[0].title, "[Image #1] regarde");
        assert_eq!((sessions[0].turns, sessions[0].at_ms), (2, 50));
        assert_eq!(sessions[1].title, "salut");
        assert_eq!(
            (sessions[1].engine.as_str(), sessions[1].placement.as_str()),
            ("codex", "folder")
        );
    }

    #[test]
    fn time_is_said_in_a_few_words() {
        assert_eq!(ago(0, 30_000), "à l’instant");
        assert_eq!(ago(0, 5 * 60_000), "il y a 5 min");
        assert_eq!(ago(0, 3 * 3_600_000), "il y a 3 h");
        assert_eq!(ago(0, 49 * 3_600_000), "il y a 2 j");
        let english =
            |minutes: i64| crate::i18n::with(crate::i18n::Lang::En, || ago(0, minutes * 60_000));
        assert_eq!(english(0), "just now");
        assert_eq!(english(5), "5 min ago");
        assert_eq!(english(3 * 60), "3 h ago");
        assert_eq!(english(49 * 60), "2 d ago");
    }

    #[test]
    fn a_folder_is_the_same_whatever_its_spelling_on_windows() {
        let dir = tempfile::tempdir().unwrap();
        assert!(same_folder(dir.path(), &dir.path().join(".")));
        if cfg!(windows) {
            let upper = PathBuf::from(dir.path().to_string_lossy().to_uppercase());
            assert!(same_folder(dir.path(), &upper));
        }
        assert!(!same_folder(dir.path(), &dir.path().join("autre")));
    }
}
