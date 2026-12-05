//! The files and folders of the session's folder, for `@`: what git tracks or would track
//! (its ignored files left out), else a walk of the folder that skips hidden folders and
//! build output.
use std::path::Path;
use std::process::{Command, Stdio};

/// Paths listed at most: a larger repository is cut, its first paths kept.
const MOST: usize = 20_000;
/// How deep the walk goes in a folder that is not a git repository.
const DEPTH: usize = 6;
/// Folders a walk does not enter: build output and dependencies.
const SKIPPED: &[&str] = &[
    "node_modules",
    "target",
    "dist",
    "build",
    "__pycache__",
    "venv",
];

/// The relative paths of `folder`, `/` between their parts; a folder's ends with `/`.
/// Folders first at each level, then in the order of their names.
pub fn paths(folder: &Path) -> Vec<String> {
    let files = tracked(folder).unwrap_or_else(|| walked(folder));
    let mut all: Vec<String> = Vec::new();
    for file in files.iter().take(MOST) {
        let mut parent = String::new();
        for part in file
            .split('/')
            .collect::<Vec<_>>()
            .split_last()
            .map_or(&[][..], |(_, dirs)| dirs)
        {
            parent.push_str(part);
            parent.push('/');
            all.push(parent.clone());
        }
        all.push(file.clone());
    }
    all.sort();
    all.dedup();
    all
}

/// What `git ls-files` lists: the files tracked and those not ignored. `None` outside a
/// repository, or without git.
fn tracked(folder: &Path) -> Option<Vec<String>> {
    let output = Command::new("git")
        .arg("-C")
        .arg(folder)
        .args([
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
            "-z",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|output| output.status.success())?;
    let text = String::from_utf8_lossy(&output.stdout);
    Some(
        text.split('\0')
            .filter(|path| !path.is_empty())
            .map(str::to_owned)
            .collect(),
    )
}

/// The files under `folder`, `DEPTH` levels at most, hidden folders and `SKIPPED` left out.
fn walked(folder: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut pending = vec![(folder.to_path_buf(), String::new(), 0)];
    while let Some((dir, prefix, depth)) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = format!("{prefix}{name}");
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                let hidden = name.starts_with('.') || SKIPPED.contains(&name.as_str());
                if !hidden && depth + 1 < DEPTH {
                    pending.push((entry.path(), format!("{path}/"), depth + 1));
                }
            } else {
                found.push(path);
            }
            if found.len() >= MOST {
                return found;
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_lists_its_files_and_folders_but_not_what_it_builds() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("src/tui")).unwrap();
        std::fs::create_dir_all(root.join("target/debug")).unwrap();
        std::fs::create_dir_all(root.join(".git-not")).unwrap();
        std::fs::write(root.join("src/tui/app.rs"), "").unwrap();
        std::fs::write(root.join("README.md"), "").unwrap();
        std::fs::write(root.join("target/debug/x"), "").unwrap();
        std::fs::write(root.join(".git-not/y"), "").unwrap();
        assert_eq!(
            paths(root),
            ["README.md", "src/", "src/tui/", "src/tui/app.rs"]
        );
    }
}
