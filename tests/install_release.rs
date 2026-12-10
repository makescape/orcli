//! `scripts/install-release.sh` against a release on disk (`TERMORCLI_RELEASE_URL`) and a harness
//! release list on disk (`TERMORCLI_HARNESS_RELEASES`): a harness it cannot install leaves the
//! installed termorcli as it was.
#![cfg(target_os = "linux")]

use std::path::Path;
use std::process::Command;

/// A termorcli release of this build in `dir`: its archive and SHA256SUMS.
fn release(dir: &Path) {
    let app = dir.join("app/termorcli-test");
    std::fs::create_dir_all(&app).unwrap();
    std::fs::copy(env!("CARGO_BIN_EXE_termorcli"), app.join("termorcli")).unwrap();
    let archive = "termorcli-x86_64-unknown-linux-gnu.tar.gz";
    let made = Command::new("tar")
        .arg("-czf")
        .arg(dir.join(archive))
        .arg("-C")
        .arg(dir.join("app"))
        .arg("termorcli-test")
        .status()
        .unwrap();
    assert!(made.success());
    let sums = Command::new("sha256sum")
        .arg(archive)
        .current_dir(dir)
        .output()
        .unwrap();
    std::fs::write(dir.join("SHA256SUMS"), sums.stdout).unwrap();
}

#[test]
fn a_harness_that_cannot_be_installed_keeps_the_installed_termorcli() {
    let dir = tempfile::tempdir().unwrap();
    release(dir.path());
    std::fs::write(dir.path().join("releases.json"), "[]").unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir_all(home.join("bin")).unwrap();
    std::fs::write(home.join("bin/termorcli"), "previous termorcli").unwrap();
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/install-release.sh");
    let run = Command::new("bash")
        .arg(script)
        .arg("--home")
        .arg(&home)
        .arg("--no-link")
        .env(
            "TERMORCLI_RELEASE_URL",
            format!("file://{}", dir.path().display()),
        )
        .env(
            "TERMORCLI_HARNESS_RELEASES",
            format!("file://{}", dir.path().join("releases.json").display()),
        )
        .env("TERMORCLI_LANG", "en")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(!run.status.success(), "{stderr}");
    assert!(
        stderr.contains("no harness package is published"),
        "{stderr}"
    );
    assert_eq!(
        std::fs::read_to_string(home.join("bin/termorcli")).unwrap(),
        "previous termorcli"
    );
    assert!(!home.join("harness/current").exists());
}
