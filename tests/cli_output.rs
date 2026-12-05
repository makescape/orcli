//! The binary as a shell runs it. Unix only: these tests use Unix pipes and bytes,
//! and a shell script that stands for the daemon.
#![cfg(unix)]

use std::process::{Command, Stdio};
use std::{os::unix::fs::PermissionsExt, path::Path};

fn print_cli(dir: &Path) -> Command {
    let daemon = dir.join("harness");
    let protocol = termorcharness_rpc::PROTOCOL_VERSION;
    let script = format!("#!/bin/sh\nprotocol={protocol}\n")
        + r#"
while IFS= read -r line; do
    id=${line#*'"id":'}
    id=${id%%,*}
    case "$line" in
        *'"method":"harness_status"'*) result="{\"rpcProtocol\":$protocol}" ;;
        *'"method":"subscribe"'*) result='{}' ;;
        *'"method":"harness_engines"'*) result='[{"id":"test","accounts":false}]' ;;
        *'"method":"harness_folder_kind"'*) result='{"kind":"folder"}' ;;
        *'"method":"harness_provider_instances"'*) result='[]' ;;
        *'"method":"harness_journal"'*) result='[]' ;;
        *'"method":"harness_start"'*)
            task=${line#*'"taskId":"'}
            task=${task%%'"'*}
            printf '%s\n' "$line" > start.json
            printf '{"event":{"type":"status","taskId":"%s","state":"running"}}\n' "$task"
            printf '{"event":{"type":"delta","taskId":"%s","kind":"text","text":"bonjour\\n"}}\n' "$task"
            printf '{"event":{"type":"entries","taskId":"%s","entries":[{"role":"assistant","content":[{"type":"text","text":"bonjour\\n"},{"type":"tool_use","id":"step","name":"read","input":{"path":"README.md"}}]}]}}\n' "$task"
            printf '{"event":{"type":"question","question":{"id":"q","taskId":"%s","questions":[{"id":"a","question":"Continuer ?"}]}}}\n' "$task"
            case "$line" in
                *'"consigne":"two messages"'*) two_messages=yes ;;
                *) two_messages=no ;;
            esac
            result='{}'
            ;;
        *'"method":"harness_answer_question"'*'"answers":{}'*'"questionId":"q"'*)
            printf '{"event":{"type":"entries","taskId":"%s","entries":[{"role":"tool","content":[{"type":"tool_result","toolUseId":"step","status":"ok"}]}]}}\n' "$task"
            if [ "$two_messages" = yes ]; then
                printf '{"event":{"type":"delta","taskId":"%s","text":"réponse finale"}}\n' "$task"
                printf '{"event":{"type":"entries","taskId":"%s","entries":[{"role":"assistant","content":[{"type":"text","text":"réponse "},{"type":"text","text":"finale"}]}]}}\n' "$task"
            fi
            printf '{"event":{"type":"status","taskId":"%s","state":"idle"}}\n' "$task"
            result='{}'
            ;;
        *) exit 1 ;;
    esac
    printf '{"id":%s,"result":%s}\n' "$id" "$result"
done
"#;
    std::fs::write(&daemon, script).unwrap();
    std::fs::set_permissions(&daemon, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut cli = Command::new(env!("CARGO_BIN_EXE_termorcli"));
    cli.current_dir(dir)
        .env("TERMORCLI_HOME", dir)
        .env("TERMORCLI_LANG", "en")
        .env_remove("TERMORCLI_PROFILE")
        .args(["-p", "--harness"])
        .arg(daemon);
    cli
}

#[test]
fn an_answer_file_preserves_stdout_and_a_write_failure_exits_after_the_turn() {
    let dir = tempfile::tempdir().unwrap();
    let output = print_cli(dir.path())
        .args(["-o", "answer.txt", "two messages"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output.stderr);
    assert_eq!(output.stdout, "bonjour\nréponse finale\n".as_bytes());
    assert_eq!(
        std::fs::read(dir.path().join("answer.txt")).unwrap(),
        "réponse finale".as_bytes()
    );

    let output = print_cli(dir.path())
        .args(["--output", "absent/answer.txt", "Salut"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert_eq!(output.stdout, b"bonjour\n");
    assert!(String::from_utf8_lossy(&output.stderr)
        .contains("could not write the answer to absent/answer.txt"));
}

#[test]
fn piped_input_is_context_for_a_prompt_and_a_prompt_on_its_own() {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    for (args, expected) in [
        (
            &["review this"][..],
            "review this\n\n<stdin>\n+ new line\n</stdin>",
        ),
        (&[][..], "+ new line"),
    ] {
        let mut cli = print_cli(dir.path())
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        cli.stdin
            .take()
            .unwrap()
            .write_all(b"+ new line\n")
            .unwrap();
        let output = cli.wait_with_output().unwrap();
        assert!(output.status.success(), "{:?}", output.stderr);
        let start = std::fs::read(dir.path().join("start.json")).unwrap();
        let start: serde_json::Value = serde_json::from_slice(&start).unwrap();
        assert_eq!(start["params"]["consigne"], expected);
    }
}

#[test]
fn json_stream_writes_only_live_json_lines_and_the_same_result_as_json() {
    use serde_json::{json, Value};
    let dir = tempfile::tempdir().unwrap();
    let output = print_cli(dir.path())
        .args(["--json-stream", "Salut"])
        .output()
        .unwrap();
    let lines = String::from_utf8(output.stdout).unwrap();
    assert!(output.status.success(), "{:?}", output.stderr);
    let events: Vec<Value> = lines
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(events.len(), 5);
    assert_eq!(events[0], json!({ "type": "text", "text": "bonjour\n" }));
    assert_eq!(
        events[1],
        json!({ "type": "tool", "id": "step", "name": "read", "target": "README.md", "status": "running" })
    );
    assert_eq!(events[2]["type"], "question");
    assert_eq!(events[2]["status"], "skipped");
    assert_eq!(
        events[2]["question"]["questions"][0]["question"],
        "Continuer ?"
    );
    assert_eq!(
        events[3],
        json!({ "type": "tool", "id": "step", "name": "read", "target": "README.md", "status": "ok" })
    );
    assert_eq!(events[4]["type"], "result");
    assert_eq!(events[4]["result"], "bonjour\n");
    let output = print_cli(dir.path())
        .args(["--json", "Salut"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output.stderr);
    let final_object: Value = serde_json::from_slice(&output.stdout).unwrap();
    let mut streamed = events[4].as_object().unwrap().clone();
    streamed.remove("type");
    streamed.insert("durationMs".into(), final_object["durationMs"].clone());
    streamed.insert("taskId".into(), final_object["taskId"].clone());
    assert_eq!(Value::Object(streamed), final_object);
}

/// `termorcli --help | head -0`: the pipe is gone before the usage is written, and
/// termorcli ends quietly rather than with a panic.
#[test]
fn a_pipe_closed_early_ends_termorcli_quietly() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_termorcli"))
        .arg("--help")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    let output = child.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(!said.contains("panicked"), "{said}");
    assert!(output.status.success(), "{:?}", output.status);
}

/// An argument that is not UTF-8 is refused by name, with the usage's exit code.
#[test]
fn an_argument_that_is_not_utf8_is_refused_without_a_panic() {
    use std::os::unix::ffi::OsStrExt;
    let output = Command::new(env!("CARGO_BIN_EXE_termorcli"))
        .arg(std::ffi::OsStr::from_bytes(b"r\xffx"))
        .env("TERMORCLI_LANG", "en")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(!said.contains("panicked"), "{said}");
    assert!(said.contains("is not valid UTF-8"), "{said}");
    assert_eq!(output.status.code(), Some(2));
}
