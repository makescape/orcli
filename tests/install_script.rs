//! `scripts/install.sh` run without a terminal, with a fake `cargo` that puts this build of
//! termorcli and a stand-in daemon where the script looks for them: a harness of another
//! RPC protocol is refused before anything installed changes. Unix only: `install.ps1`
//! follows the same steps on Windows.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

fn executable(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A termorcharness checkout as the script reads it: its version and its RPC protocol.
fn harness(dir: &Path, version: &str, protocol: u32) {
    let rpc = dir.join("host/termorcharness-rpc/src");
    std::fs::create_dir_all(&rpc).unwrap();
    std::fs::write(
        dir.join("Cargo.toml"),
        format!("[workspace.package]\nversion = \"{version}\"\n"),
    )
    .unwrap();
    std::fs::write(
        rpc.join("lib.rs"),
        format!("pub const PROTOCOL_VERSION: u32 = {protocol};\n"),
    )
    .unwrap();
}

fn install(root: &Path, home: &Path, harness: &Path, extra: &[&str]) -> Output {
    let path = format!(
        "{}:{}",
        root.join("fake-bin").display(),
        std::env::var("PATH").unwrap_or_default()
    );
    Command::new("bash")
        .arg(root.join("scripts/install.sh"))
        .arg("--harness")
        .arg(harness)
        .arg("--home")
        .arg(home)
        .arg("--no-link")
        .args(extra)
        .env("PATH", path)
        .env("HOME", root)
        .env("TERMORCLI_LANG", "fr")
        .env("FAKE_TERMORCLI", env!("CARGO_BIN_EXE_termorcli"))
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

/// What the harness folder holds, the staging folder included if one was left.
fn entries(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn a_harness_of_another_protocol_is_refused_before_the_installed_pair_changes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("termorcli");
    let home = dir.path().join("home");
    let checkout = dir.path().join("termorcharness");
    std::fs::create_dir_all(root.join("scripts")).unwrap();
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/install.sh"),
        root.join("scripts/install.sh"),
    )
    .unwrap();
    executable(
        &root.join("fake-bin/cargo"),
        "#!/bin/sh\n\
         case \" $* \" in *\" --release \"*) flavor=release ;; *) flavor=debug ;; esac\n\
         mkdir -p target/$flavor\n\
         case \" $* \" in\n\
           *\" termorcharnessd \"*) printf '#!/bin/sh\\n' > target/$flavor/termorcharnessd; chmod 755 target/$flavor/termorcharnessd ;;\n\
           *) cp \"$FAKE_TERMORCLI\" target/$flavor/termorcli ;;\n\
         esac\n",
    );

    // A pair of the same protocol: installed.
    harness(&checkout, "0.2.5", 2);
    let first = install(&root, &home, &checkout, &[]);
    assert!(first.status.success(), "{first:?}");
    assert_eq!(read(&home.join("harness/current")), "0.2.5+inconnu-local\n");
    let manifest = read(&home.join("harness/0.2.5+inconnu-local/harness.json"));
    assert!(manifest.contains("\"rpcProtocol\": 2"), "{manifest}");
    assert!(home
        .join("harness/0.2.5+inconnu-local/bin/termorcharnessd")
        .is_file());
    // Stands for the termorcli installed before: a refusal must leave it.
    std::fs::write(home.join("bin/termorcli"), "previous termorcli").unwrap();

    // A harness of protocol 1: refused, nothing installed changes, nothing left behind.
    harness(&checkout, "0.2.6", 1);
    let refused = install(&root, &home, &checkout, &[]);
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(!refused.status.success());
    assert!(
        stderr.contains("parle le protocole RPC 1, ce termorcli")
            && stderr.contains("l'installation précédente reste en place"),
        "{stderr}"
    );
    assert_eq!(read(&home.join("harness/current")), "0.2.5+inconnu-local\n");
    assert_eq!(read(&home.join("bin/termorcli")), "previous termorcli");
    assert_eq!(
        entries(&home.join("harness")),
        ["0.2.5+inconnu-local", "current"]
    );

    // termorcli alone, while the installed harness speaks protocol 1: refused as well.
    let active = home.join("harness/0.2.5+inconnu-local/harness.json");
    std::fs::write(
        &active,
        manifest.replace("\"rpcProtocol\": 2", "\"rpcProtocol\": 1"),
    )
    .unwrap();
    let alone = install(&root, &home, &checkout, &["--skip-harness"]);
    let stderr = String::from_utf8_lossy(&alone.stderr);
    assert!(!alone.status.success());
    assert!(
        stderr.contains("harness installé refusé par ce termorcli"),
        "{stderr}"
    );
    assert_eq!(read(&home.join("bin/termorcli")), "previous termorcli");

    // The same, with the installed harness of its protocol: termorcli is replaced.
    std::fs::write(&active, &manifest).unwrap();
    let accepted = install(&root, &home, &checkout, &["--skip-harness"]);
    assert!(accepted.status.success(), "{accepted:?}");
    assert_ne!(read(&home.join("bin/termorcli")), "previous termorcli");
}
