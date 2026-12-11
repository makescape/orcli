use std::fmt::Write as _;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::transcript::{Item, Transcript};

#[derive(Debug, Clone, PartialEq)]
pub struct Export {
    pub path: PathBuf,
    json: bool,
    force: bool,
}

impl Export {
    pub fn parse(args: &str, task: &str, folder: &Path) -> Result<Self, &'static str> {
        let mut path = None;
        let mut json = false;
        let mut force = false;
        let mut flags = true;
        for word in super::custom::words(args)? {
            match word.as_str() {
                "--json" if flags => json = true,
                "--force" if flags => force = true,
                "--" if flags => flags = false,
                path_word
                    if !path_word.is_empty()
                        && path.is_none()
                        && !(flags && path_word.starts_with("--")) =>
                {
                    path = Some(word);
                }
                _ => {
                    return Err(tr!(
                        "Usage: /export [--json] [--force] [path]",
                        "Utilisation : /exporter [--json] [--force] [chemin]"
                    ))
                }
            }
        }
        Ok(Self::new(
            task,
            folder,
            path.as_deref().map(Path::new),
            json,
            force,
        ))
    }

    pub fn new(task: &str, folder: &Path, path: Option<&Path>, json: bool, force: bool) -> Self {
        let suffix = if json { "json" } else { "md" };
        Self {
            path: path.map_or_else(
                || folder.join(format!("{task}.{suffix}")),
                |path| folder.join(path),
            ),
            json,
            force,
        }
    }

    pub fn write(&self, entries: &Value) -> io::Result<()> {
        let body = if self.json {
            serde_json::to_string_pretty(entries).map_err(io::Error::other)? + "\n"
        } else {
            markdown(entries)
        };
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(self.force)
            .truncate(self.force)
            .create_new(!self.force)
            .open(&self.path)?;
        file.write_all(body.as_bytes())
    }
}

fn markdown(entries: &Value) -> String {
    let mut transcript = Transcript::default();
    transcript.history(entries, None);
    let mut out = String::new();
    for item in transcript.items {
        match item {
            Item::User(text) => {
                let _ = writeln!(out, "## {}\n\n{text}\n", tr!("User", "Utilisateur"));
            }
            Item::Assistant { text, .. } => {
                let _ = writeln!(out, "## {}\n\n{text}\n", tr!("Assistant", "Assistant"));
            }
            Item::Plan(text) => {
                let _ = writeln!(out, "## {}\n\n{text}\n", tr!("Plan", "Plan"));
            }
            Item::Tool(tool) => {
                let title = if tool.target.is_empty() {
                    tool.name
                } else {
                    format!("{} · {}", tool.name, tool.target)
                };
                let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
                let state = match tool.status.as_deref() {
                    Some("ok") => tr!("done", "terminé"),
                    Some("error") => tr!("failed", "échoué"),
                    Some(state) => state,
                    None => tr!("running", "en cours"),
                };
                let _ = writeln!(out, "- {title} ({state})");
            }
            _ => {}
        }
    }
    out
}
