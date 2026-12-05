//! The binary as a shell runs it: its output read through a pipe that closes early, and
//! an argument that is not UTF-8. Unix only: both are built from Unix pipes and bytes.
#![cfg(unix)]

use std::process::{Command, Stdio};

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
