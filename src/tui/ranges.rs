//! Inclusive, one-based file ranges in a composer mention.
use serde_json::Value;

pub struct FileRange {
    pub path: String,
    start: usize,
    end: usize,
}

pub fn mentions(mut text: &str) -> Result<Vec<FileRange>, String> {
    let mut ranges = Vec::new();
    loop {
        text = text.trim_start();
        if text.is_empty() {
            return Ok(ranges);
        }
        let word_end = text.find(char::is_whitespace).unwrap_or(text.len());
        let mut next = word_end;
        let named = text.strip_prefix('@').and_then(|after| {
            if after.starts_with('"') {
                let mut chars = serde_json::Deserializer::from_str(after).into_iter::<String>();
                let path = chars.next()?.ok()?;
                let tail = &after[chars.byte_offset()..];
                let tail_end = tail.find(char::is_whitespace).unwrap_or(tail.len());
                next = 1 + chars.byte_offset() + tail_end;
                let lines = tail[..tail_end].strip_prefix('#')?;
                Some((path, lines))
            } else {
                let (path, lines) = after[..word_end - 1].rsplit_once('#')?;
                Some((path.to_owned(), lines))
            }
        });
        if let Some((path, lines)) = named {
            let (start, end) = lines.split_once('-').unwrap_or((lines, lines));
            let number = |value: &str| {
                value
                    .bytes()
                    .all(|byte| byte.is_ascii_digit())
                    .then(|| value.parse::<usize>().ok())
                    .flatten()
            };
            match (number(start), number(end)) {
                (Some(start), Some(end)) if !path.is_empty() && start > 0 && end >= start => {
                    ranges.push(FileRange { path, start, end });
                }
                _ => {
                    return Err(trf!(
                        "Invalid line range: {path}#{lines}. Use #10 or #10-20.",
                        "Plage de lignes invalide : {path}#{lines}. Utilise #10 ou #10-20."
                    ))
                }
            }
        }
        text = &text[next..];
    }
}

impl FileRange {
    pub fn block(&self, file: Value) -> Result<String, String> {
        let path = &self.path;
        let (start, end) = (self.start, self.end);
        if file["binary"] == true {
            return Err(trf!("Binary file: {path}", "Fichier binaire : {path}"));
        }
        let Some(content) = file["content"].as_str() else {
            return Err(trf!(
                "Unreadable file: {path}",
                "Fichier illisible : {path}"
            ));
        };
        let lines = content.lines();
        // A truncated preview with no newline can be a partial first line.
        if (file["truncated"] == true && !content.contains('\n')) || lines.clone().count() < end {
            return Err(trf!(
                "Lines {start}-{end} are unavailable in {path}",
                "Les lignes {start}-{end} sont indisponibles dans {path}"
            ));
        }
        let content = lines
            .skip(start - 1)
            .take(end - start + 1)
            .collect::<Vec<_>>()
            .join("\n");
        let longest = content
            .split(|ch| ch != '`')
            .map(str::len)
            .max()
            .unwrap_or_default();
        let fence = "`".repeat((longest + 1).max(3));
        let name = serde_json::to_string(path).expect("a string serializes as JSON");
        let label = trf!(
            "File {name}, lines {start}-{end}",
            "Fichier {name}, lignes {start}-{end}"
        );
        Ok(format!("{label}\n{fence}\n{content}\n{fence}"))
    }
}
