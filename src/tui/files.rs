//! The files and folders of the session's folder, for `@`: what git tracks or would track
//! (its ignored files left out), else a walk of the folder that skips hidden folders and
//! build output. A name that is not UTF-8 is left out: written back as text, it would name
//! another file.
use std::cmp::Reverse;
use std::path::Path;
use std::process::{Command, Stdio};

/// Paths listed at most, files and folders together: a larger folder is cut.
const MOST: usize = 20_000;
/// Folders a walk does not enter: build output and dependencies.
const SKIPPED: &[&str] = &[
    "node_modules",
    "target",
    "dist",
    "build",
    "__pycache__",
    "venv",
];

pub struct PathMatch {
    pub rank: (bool, bool, Reverse<usize>, usize),
    pub letters: Vec<usize>,
}

/// Match inside a completed folder, preferring the basename when it fits the query.
pub fn fuzzy(path: &str, filter: &str, folder: &str) -> Option<PathMatch> {
    let relative = path.strip_prefix(folder)?;
    if relative.is_empty() {
        return None;
    }
    let query = filter.strip_prefix(folder)?;
    if query.is_empty() && !folder.is_empty() && relative.trim_end_matches('/').contains('/') {
        return None;
    }
    let basename = relative
        .trim_end_matches('/')
        .rfind('/')
        .map_or(0, |at| at + 1);
    let (offset, (mut letters, starts)) = match subsequence(&relative[basename..], query) {
        Some(found) => (basename, found),
        None => (0, subsequence(relative, query)?),
    };
    for at in &mut letters {
        *at += folder.len() + offset;
    }
    let exact = relative.len() == query.len() && letters.len() == relative.chars().count();
    Some(PathMatch {
        rank: (
            !exact,
            offset != basename,
            Reverse(starts),
            path.chars().count(),
        ),
        letters,
    })
}

/// Match each letter as early as possible at a word start, within the latest feasible
/// position of that letter. The backward pass leaves enough room for every later letter.
fn subsequence(path: &str, query: &str) -> Option<(Vec<usize>, usize)> {
    let same = |left: char, right: char| left.to_lowercase().eq(right.to_lowercase());
    let mut reverse = path.char_indices().rev();
    let limits = query
        .chars()
        .rev()
        .map(|wanted| reverse.find(|&(_, ch)| same(ch, wanted)).map(|(at, _)| at))
        .collect::<Option<Vec<_>>>()?;

    let mut letters = Vec::with_capacity(limits.len());
    let mut from = 0;
    let mut starts = 0;
    for (wanted, last) in query.chars().zip(limits.into_iter().rev()) {
        let mut candidates = path[from..]
            .char_indices()
            .map(|(at, ch)| (at + from, ch))
            .take_while(|&(at, _)| at <= last)
            .filter(|&(_, ch)| same(ch, wanted));
        let word_start = |(at, ch): (usize, char)| {
            path[..at].chars().next_back().is_none_or(|before| {
                !before.is_alphanumeric() || (before.is_lowercase() && ch.is_uppercase())
            })
        };
        let first = candidates.next()?;
        let (at, ch) = if word_start(first) {
            first
        } else {
            candidates
                .find(|&letter| word_start(letter))
                .unwrap_or(first)
        };
        starts += usize::from(word_start((at, ch)));
        letters.push(at);
        from = at + ch.len_utf8();
    }
    Some((letters, starts))
}

/// The relative paths of `folder`, `/` between their parts; a folder's ends with `/`.
/// In the order of their names, `MOST` at most.
pub fn paths(folder: &Path) -> Vec<String> {
    paths_within(folder, MOST)
}

fn paths_within(folder: &Path, most: usize) -> Vec<String> {
    let mut all = match tracked(folder, most) {
        Some(files) => {
            let mut all = Vec::new();
            for file in files {
                let parts: Vec<&str> = file.split('/').collect();
                for end in 1..parts.len() {
                    all.push(format!("{}/", parts[..end].join("/")));
                }
                all.push(file);
            }
            all
        }
        None => walked(folder, most),
    };
    all.sort();
    all.dedup();
    all.truncate(most);
    all
}

/// What `git ls-files` lists: the files tracked and those not ignored. `None` outside a
/// repository, or without git.
fn tracked(folder: &Path, most: usize) -> Option<Vec<String>> {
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
    Some(
        output
            .stdout
            .split(|byte| *byte == 0)
            .filter_map(|path| std::str::from_utf8(path).ok())
            .filter(|path| !path.is_empty())
            .take(most)
            .map(str::to_owned)
            .collect(),
    )
}

/// The files and folders under `folder`, an empty folder included, hidden folders and
/// `SKIPPED` left out, until `most` are found.
fn walked(folder: &Path, most: usize) -> Vec<String> {
    let mut found = Vec::new();
    let mut pending = vec![(folder.to_path_buf(), String::new())];
    while let Some((dir, prefix)) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                if name.starts_with('.') || SKIPPED.contains(&name.as_str()) {
                    continue;
                }
                let path = format!("{prefix}{name}/");
                found.push(path.clone());
                pending.push((entry.path(), path));
            } else {
                found.push(format!("{prefix}{name}"));
            }
            if found.len() >= most {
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
    fn fuzzy_paths_rank_basename_word_start_and_length_and_return_matching_bytes() {
        let parent = fuzzy("src/tui/app.rs", "tapp", "").unwrap();
        let basename = fuzzy("other/tab_app.rs", "tapp", "").unwrap();
        assert_eq!(parent.letters, [4, 8, 9, 10]);
        assert!(basename.rank < parent.rank);
        let start = fuzzy("foo/dupa_app.rs", "APP", "").unwrap();
        let middle = fuzzy("foo/dupaapp.rs", "APP", "").unwrap();
        assert_eq!(start.letters, [9, 10, 11]);
        assert!(start.rank < middle.rank);
        let long = fuzzy("long/folder/dupa_app.rs", "app", "").unwrap();
        assert!(start.rank < long.rank);
        assert!(fuzzy("src/tui/app.rs", "appa", "").is_none());
    }

    #[test]
    fn a_folder_lists_its_files_and_folders_but_not_what_it_builds() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("src/tui")).unwrap();
        std::fs::create_dir_all(root.join("target/debug")).unwrap();
        std::fs::create_dir_all(root.join(".hidden")).unwrap();
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::create_dir_all(root.join("a/b/c/d/e/f")).unwrap();
        std::fs::write(root.join("src/tui/app.rs"), "").unwrap();
        std::fs::write(root.join("README.md"), "").unwrap();
        std::fs::write(root.join("target/debug/x"), "").unwrap();
        std::fs::write(root.join(".hidden/y"), "").unwrap();
        std::fs::write(root.join("a/b/c/d/e/f/deep.txt"), "").unwrap();
        let listed = paths(root);
        // An empty folder is there, and a file however deep.
        assert!(listed.contains(&"docs/".to_owned()), "{listed:#?}");
        assert!(listed.contains(&"a/b/c/d/e/f/deep.txt".to_owned()));
        assert!(listed.contains(&"src/tui/app.rs".to_owned()));
        assert!(!listed
            .iter()
            .any(|path| path.starts_with("target") || path.starts_with(".")));
    }

    /// Folders count in the limit as files do: 30 folders of one file each are 60 paths,
    /// cut at the limit of 50 whether git lists them or a walk does.
    #[test]
    fn the_limit_counts_folders_too() {
        let dir = tempfile::tempdir().unwrap();
        for at in 0..30 {
            std::fs::create_dir_all(dir.path().join(format!("d{at}"))).unwrap();
            std::fs::write(dir.path().join(format!("d{at}/f")), "").unwrap();
        }
        assert_eq!(paths_within(dir.path(), 50).len(), 50);
        let git = Command::new("git")
            .arg("init")
            .arg("-q")
            .arg(dir.path())
            .status();
        if git.is_ok_and(|status| status.success()) {
            assert_eq!(paths_within(dir.path(), 50).len(), 50);
        }
    }

    /// A name that is not UTF-8 is left out rather than written as another name.
    #[cfg(unix)]
    #[test]
    fn a_name_that_is_not_utf8_is_left_out() {
        use std::os::unix::ffi::OsStrExt;
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(std::ffi::OsStr::from_bytes(b"bad\xff.txt")),
            "",
        )
        .unwrap();
        std::fs::write(dir.path().join("good.txt"), "").unwrap();
        assert_eq!(paths(dir.path()), ["good.txt"]);
    }
}
