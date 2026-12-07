//! `scripts/install.sh` run without a terminal, with a fake `cargo` that puts this build of
//! termorcli and a stand-in daemon where the script looks for them: a harness of another
//! RPC protocol is refused before anything installed changes. Unix only: `install.ps1`
//! follows the same steps on Windows.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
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
    install_with(root, home, harness, extra, &[])
}

fn install_with(
    root: &Path,
    home: &Path,
    harness: &Path,
    extra: &[&str],
    env: &[(&str, &str)],
) -> Output {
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
        .envs(env.iter().copied())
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

/// A termorcli checkout with its script, an empty home and a termorcharness checkout, as
/// `(root, home, checkout)` under `dir`, and the `cargo` the script will find.
fn fixture(dir: &Path) -> (PathBuf, PathBuf, PathBuf) {
    let root = dir.join("termorcli");
    let home = dir.join("home");
    let checkout = dir.join("termorcharness");
    std::fs::create_dir_all(root.join("scripts")).unwrap();
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/install.sh"),
        root.join("scripts/install.sh"),
    )
    .unwrap();
    // `cargo build` puts this termorcli, or a daemon whose `--rpc-protocol` prints the
    // protocol of the checkout's lib.rs (FAKE_DAEMON_PROTOCOL instead; `1`: a daemon older
    // than the flag, which refuses it; `mute`: one that never answers).
    executable(
        &root.join("fake-bin/cargo"),
        r#"#!/bin/sh
case " $* " in *" --release "*) flavor=release ;; *) flavor=debug ;; esac
mkdir -p target/$flavor
case " $* " in
  *" termorcharnessd "*)
    protocol=$(sed -n 's/.*PROTOCOL_VERSION: u32 = \([0-9]*\);.*/\1/p' host/termorcharness-rpc/src/lib.rs)
    protocol=${FAKE_DAEMON_PROTOCOL:-$protocol}
    if [ "$protocol" = mute ]; then
      body='exec sleep 60'
    elif [ "$protocol" = 1 ]; then
      body='echo "termorcharnessd : option inconnue : $1" >&2
exit 1'
    else
      body="[ \"\$1\" = --rpc-protocol ] && { echo $protocol; exit 0; }
exit 3"
    fi
    printf '#!/bin/sh\n%s\n' "$body" > target/$flavor/termorcharnessd
    chmod 755 target/$flavor/termorcharnessd ;;
  *) cp "$FAKE_TERMORCLI" target/$flavor/termorcli ;;
esac
"#,
    );
    (root, home, checkout)
}

#[test]
fn a_harness_of_another_protocol_is_refused_before_the_installed_pair_changes() {
    let dir = tempfile::tempdir().unwrap();
    let (root, home, checkout) = fixture(dir.path());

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

    // A fresh manifest beside a stale daemon (protocol 1), then a daemon that never answers:
    // check-package starts the daemon, so both are refused, the installed pair kept.
    harness(&checkout, "0.2.7", 2);
    for (daemon, said) in [
        ("1", "il ne répond pas à --rpc-protocol"),
        ("mute", "il n’a pas répondu à --rpc-protocol"),
    ] {
        let refused = install_with(
            &root,
            &home,
            &checkout,
            &[],
            &[("FAKE_DAEMON_PROTOCOL", daemon)],
        );
        let stderr = String::from_utf8_lossy(&refused.stderr);
        assert!(!refused.status.success(), "{daemon}: {stderr}");
        assert!(stderr.contains(said), "{daemon}: {stderr}");
        assert_eq!(read(&home.join("harness/current")), "0.2.5+inconnu-local\n");
        assert_eq!(read(&home.join("bin/termorcli")), "previous termorcli");
        assert_eq!(
            entries(&home.join("harness")),
            ["0.2.5+inconnu-local", "current"]
        );
    }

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
    // The checks wrote nothing: the install's home holds its two folders, nothing else.
    assert_eq!(entries(&home), ["bin", "harness"]);
}

/// The new termorcli cannot be written (its folder refuses it) after the new harness was
/// accepted: the pair installed before stays whole, its harness still the active one.
#[test]
fn a_termorcli_that_cannot_be_copied_leaves_the_installed_pair() {
    let dir = tempfile::tempdir().unwrap();
    let (root, home, checkout) = fixture(dir.path());
    harness(&checkout, "0.2.5", 2);
    let first = install(&root, &home, &checkout, &[]);
    assert!(first.status.success(), "{first:?}");
    std::fs::write(home.join("bin/termorcli"), "previous termorcli").unwrap();

    let bin = home.join("bin");
    let mode = |mode| std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(mode));
    harness(&checkout, "0.2.6", 2);
    mode(0o555).unwrap();
    let failed = install(&root, &home, &checkout, &[]);
    mode(0o755).unwrap();
    assert!(!failed.status.success(), "{failed:?}");
    assert_eq!(read(&home.join("harness/current")), "0.2.5+inconnu-local\n");
    assert_eq!(read(&home.join("bin/termorcli")), "previous termorcli");
    assert_eq!(
        entries(&home.join("harness")),
        ["0.2.5+inconnu-local", "current"]
    );
    assert_eq!(entries(&bin), ["termorcli"]);

    // Once it can be written, the same install switches the pair and drops the older package.
    let second = install(&root, &home, &checkout, &[]);
    assert!(second.status.success(), "{second:?}");
    assert_eq!(read(&home.join("harness/current")), "0.2.6+inconnu-local\n");
    assert_ne!(read(&home.join("bin/termorcli")), "previous termorcli");
    assert_eq!(
        entries(&home.join("harness")),
        ["0.2.6+inconnu-local", "current"]
    );
    assert_eq!(entries(&bin), ["termorcli"]);
}

/// The scripts speak English unless `TERMORCLI_LANG` is `fr`, as termorcli does: an error
/// and the help of each, in both languages.
#[test]
fn the_scripts_speak_english_by_default_and_french_when_asked() {
    let scripts = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts");
    let run = |script: &str, arg: &str, lang: Option<&str>| {
        let mut command = Command::new("bash");
        command
            .arg(scripts.join(script))
            .arg(arg)
            .env_remove("TERMORCLI_LANG");
        if let Some(lang) = lang {
            command.env("TERMORCLI_LANG", lang);
        }
        let output = command.stdin(Stdio::null()).output().unwrap();
        let said = [output.stdout, output.stderr].concat();
        (output.status.success(), String::from_utf8(said).unwrap())
    };
    for script in ["install.sh", "uninstall.sh"] {
        let (ok, english) = run(script, "--nope", None);
        assert!(
            !ok && english.starts_with("error: unknown option: --nope (see --help)"),
            "{english}"
        );
        let (ok, french) = run(script, "--nope", Some("fr"));
        assert!(
            !ok && french.starts_with("erreur : option inconnue : --nope (voir --help)"),
            "{french}"
        );
        let (ok, english) = run(script, "--help", Some("en"));
        assert!(
            ok && english.contains("--home <dir>") && !english.contains("dossier"),
            "{english}"
        );
        let (ok, french) = run(script, "--help", Some("fr"));
        assert!(ok && french.contains("--home <dossier>"), "{french}");
    }
}
