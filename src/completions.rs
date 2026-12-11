//! The CLI words suggested by shell completion, with their argument kinds.
use std::fmt::Write;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Command,
    Flag,
    Value,
    Path,
}

use Kind::{Command, Flag, Path, Value};

const WORDS: &[(&str, Kind)] = &[
    ("resume", Command),
    ("status", Command),
    ("doctor", Command),
    ("call", Command),
    ("review", Command),
    ("sessions", Command),
    ("task", Command),
    ("mcp", Command),
    ("completions", Command),
    ("check-package", Command),
    ("harness", Command),
    ("upgrade", Command),
    ("update", Command),
    ("help", Command),
    ("--engine", Value),
    ("--model", Value),
    ("--effort", Value),
    ("--mode", Value),
    ("--yolo", Flag),
    ("--dangerously-bypass-approvals-and-sandbox", Flag),
    ("--continue", Flag),
    ("-c", Flag),
    ("--session", Value),
    ("-s", Value),
    ("--all", Flag),
    ("--placement", Value),
    ("--workers", Flag),
    ("--harness", Path),
    ("--data", Path),
    ("--ssh", Value),
    ("--lang", Value),
    ("--profile", Value),
    ("-p", Flag),
    ("--print", Flag),
    ("--ephemeral", Flag),
    ("--json", Flag),
    ("--json-stream", Flag),
    ("--output-schema", Path),
    ("--base", Value),
    ("--commit", Value),
    ("--uncommitted", Flag),
    ("--timeout", Value),
    ("-o", Path),
    ("--output", Path),
    ("--force", Flag),
    ("--debug", Flag),
    ("--url", Value),
    ("--header", Value),
    ("--env", Value),
    ("--source", Value),
    ("--version", Flag),
    ("--help", Flag),
    ("-h", Flag),
];

const SHELLS: &[&str] = &["bash", "zsh", "fish", "powershell"];

pub fn takes_value(flag: &str) -> bool {
    WORDS
        .iter()
        .any(|(word, kind)| *word == flag && matches!(kind, Path | Value))
}

pub fn script(shell: &str) -> Result<String, String> {
    let words = WORDS.iter().map(|(word, _)| *word).collect::<Vec<_>>();
    let of_kind = |kind| {
        WORDS
            .iter()
            .filter_map(move |(word, entry)| (*entry == kind).then_some(*word))
            .collect::<Vec<_>>()
    };
    let paths = of_kind(Path).join("|");
    let values = of_kind(Value).join("|");
    let shells = SHELLS.join(" ");
    let candidates = words.join(" ");
    Ok(match shell {
        "bash" => format!(
            r#"_orcli() {{
    local cur="${{COMP_WORDS[COMP_CWORD]}}"
    local prev="${{COMP_WORDS[COMP_CWORD-1]}}"
    COMPREPLY=()
    case "$prev" in
        completions) COMPREPLY=( $(compgen -W '{shells}' -- "$cur") ) ;;
        --harness) COMPREPLY=( $(compgen -W 'bash' -- "$cur") ); compopt -o default ;;
        {paths}) compopt -o default ;;
        {values}) ;;
        *) COMPREPLY=( $(compgen -W '{candidates}' -- "$cur") ) ;;
    esac
}}
complete -F _orcli orcli
"#
        ),
        "zsh" => format!(
            r#"#compdef orcli
_orcli() {{
    case "${{words[CURRENT-1]}}" in
        completions) compadd -- {shells} ;;
        --harness) compadd -- bash; _files ;;
        {paths}) _files ;;
        {values}) ;;
        *) compadd -- {candidates} ;;
    esac
}}
if [[ "$funcstack[1]" == _orcli ]]; then
    _orcli "$@"
else
    compdef _orcli orcli
fi
"#
        ),
        "fish" => {
            let commands = of_kind(Command).join(" ");
            let mut script = String::new();
            for (word, kind) in WORDS {
                if *kind == Command {
                    let _ = writeln!(
                        script,
                        "complete -c orcli -f -n 'not __fish_seen_subcommand_from {commands}' -a {word}"
                    );
                    continue;
                }
                let argument = match kind {
                    Flag => "",
                    Value => " -r -f",
                    Path if *word == "--harness" => " -r -F -a bash",
                    Path => " -r -F",
                    Command => unreachable!(),
                };
                let (flag, name) = match word.strip_prefix("--") {
                    Some(name) => ("-l", name),
                    None => ("-s", &word[1..]),
                };
                let _ = writeln!(script, "complete -c orcli {flag} {name}{argument}");
            }
            let _ = writeln!(
                script,
                "complete -c orcli -f -n '__fish_seen_subcommand_from completions' -a '{shells}'"
            );
            script
        }
        "powershell" => {
            let candidates = format!("'{}'", words.join("', '"));
            let shells = format!("'{}'", SHELLS.join("', '"));
            format!(
                r#"Register-ArgumentCompleter -Native -CommandName orcli -ScriptBlock {{
    param($wordToComplete, $commandAst, $cursorPosition)
    $previous = $commandAst.CommandElements |
        Where-Object {{ $_.Extent.EndOffset -le ($cursorPosition - $wordToComplete.Length) }} |
        Select-Object -Last 1
    $candidates = if ($previous.Extent.Text -eq 'completions') {{
        {shells}
    }} elseif ($previous.Extent.Text -eq '--harness') {{
        'bash'
    }} else {{
        {candidates}
    }}
    foreach ($candidate in $candidates) {{
        if ($candidate.StartsWith($wordToComplete, [System.StringComparison]::OrdinalIgnoreCase)) {{
            [System.Management.Automation.CompletionResult]::new(
                $candidate, $candidate, 'ParameterValue', $candidate)
        }}
    }}
}}
"#
            )
        }
        _ => return Err(crate::unknown("completions", shell, SHELLS)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{with, Lang};

    #[test]
    fn every_option_in_both_help_texts_is_in_the_completion_table() {
        for lang in [Lang::En, Lang::Fr] {
            for line in with(lang, crate::usage)
                .lines()
                .filter(|line| line.starts_with("  "))
            {
                let column: String = line.chars().take(25).collect();
                for flag in column
                    .split_whitespace()
                    .filter(|word| word.starts_with('-'))
                {
                    let flag = flag.trim_end_matches(',');
                    assert!(
                        WORDS
                            .iter()
                            .any(|(word, kind)| *word == flag && *kind != Command),
                        "{flag} is missing from completions"
                    );
                }
            }
        }
    }
}
