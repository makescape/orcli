//! Where termorcli lives on the machine and which `termorcharnessd` it starts: a program given
//! on the command line, or the active package of `<home>/harness`.
//!
//! A package is checked against its manifest when it is installed (not written yet); here
//! the manifest is only read, and a package of another RPC protocol is refused.
use serde::Deserialize;
use std::path::{Component, Path, PathBuf};

/// The harness to start, and the build its package announces.
#[derive(Debug, PartialEq)]
pub struct Harness {
    pub program: PathBuf,
    pub version: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    version: String,
    /// Read as it is: an older package has none, and is refused saying so.
    #[serde(default)]
    rpc_protocol: serde_json::Value,
    launch: Launch,
}

#[derive(Deserialize)]
struct Launch {
    program: String,
}

/// What the user edits by hand (`config.json`, `commands/`): `~/.termorcli` on every system, as
/// Claude Code has `~/.claude` and Codex `~/.codex`. `TERMORCLI_HOME` replaces it too, so that
/// one variable moves a whole installation.
pub fn user() -> Result<PathBuf, String> {
    let var = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    if let Some(home) = var("TERMORCLI_HOME") {
        return Ok(home.into());
    }
    var(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(|home| PathBuf::from(home).join(".termorcli"))
        .ok_or_else(|| {
            tr!(
                "termorcli folder not found: set TERMORCLI_HOME",
                "dossier de termorcli introuvable : définis TERMORCLI_HOME"
            )
            .to_owned()
        })
}

/// termorcli's own folder: `TERMORCLI_HOME`, else the user's application data.
pub fn home() -> Result<PathBuf, String> {
    let var = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    if let Some(home) = var("TERMORCLI_HOME") {
        return Ok(home.into());
    }
    let base = if cfg!(windows) {
        var("LOCALAPPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        var("HOME").map(|home| PathBuf::from(home).join("Library/Application Support"))
    } else {
        var("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| var("HOME").map(|home| PathBuf::from(home).join(".local/share")))
    };
    base.map(|base| base.join("termorcli")).ok_or_else(|| {
        tr!(
            "termorcli folder not found: set TERMORCLI_HOME",
            "dossier de termorcli introuvable : définis TERMORCLI_HOME"
        )
        .to_owned()
    })
}

/// A single plain name or a relative path that stays inside its folder.
fn stays_inside(path: &Path) -> bool {
    path.components().next().is_some()
        && path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

/// Why termorcli refuses `harness`, which speaks RPC protocol `theirs` (`Err`: it did not
/// say, and why): both versions, and which side to update. The package manifest, the
/// installer and the running daemon say it the same way.
pub fn protocol_refused(harness: &str, theirs: Result<u64, String>) -> String {
    let ours = termorcharness_rpc::PROTOCOL_VERSION;
    let cli = env!("CARGO_PKG_VERSION");
    match theirs {
        Ok(theirs) if theirs > u64::from(ours) => trf!(
            "{harness} speaks RPC protocol {theirs}, this termorcli ({cli}) speaks {ours}: \
             update termorcli to a version of protocol {theirs}",
            "{harness} parle le protocole RPC {theirs}, ce termorcli ({cli}) le {ours} : \
             mets termorcli à jour vers une version du protocole {theirs}"
        ),
        Ok(theirs) => trf!(
            "{harness} speaks RPC protocol {theirs}, this termorcli ({cli}) speaks {ours}: \
             install a harness package of protocol {ours}",
            "{harness} parle le protocole RPC {theirs}, ce termorcli ({cli}) le {ours} : \
             installe un paquet harness du protocole {ours}"
        ),
        Err(why) => trf!(
            "{harness} did not say which RPC protocol it speaks ({why}), this termorcli ({cli}) \
             speaks {ours}: install a harness package of protocol {ours}",
            "{harness} n’a pas dit quel protocole RPC il parle ({why}), ce termorcli ({cli}) \
             parle le {ours} : installe un paquet harness du protocole {ours}"
        ),
    }
}

/// The RPC protocol `whose` (`harness.json`, `harness_status`) announces in `value`, or
/// why there is none to compare.
pub fn announced(value: &serde_json::Value, whose: &str) -> Result<u64, String> {
    match value {
        serde_json::Value::Null => Err(trf!(
            "{whose} has no rpcProtocol",
            "{whose} n’a pas de rpcProtocol"
        )),
        value => value.as_u64().ok_or_else(|| {
            tr!(
                "its rpcProtocol is not a number",
                "son rpcProtocol n’est pas un nombre"
            )
            .to_owned()
        }),
    }
}

/// The active package of `home`: `harness/current` names its folder.
pub fn installed(home: &Path) -> Result<Harness, String> {
    let root = home.join("harness");
    let current = std::fs::read_to_string(root.join("current")).map_err(|_| {
        let root = root.display();
        trf!(
            "no harness installed in {root}: give --harness <termorcharnessd>",
            "aucun harness installé dans {root} : donne --harness <termorcharnessd>"
        )
    })?;
    let name = Path::new(current.trim());
    if !stays_inside(name) || name.components().count() != 1 {
        let pointer = root.join("current");
        let pointer = pointer.display();
        return Err(trf!(
            "{pointer}: invalid package name",
            "{pointer} : nom de paquet invalide"
        ));
    }
    package(&root.join(name))
}

/// The package in `package`, read from its manifest; refused when it speaks another RPC
/// protocol. The installers ask it of a package before it becomes the active one
/// (`termorcli check-package`).
pub fn package(package: &Path) -> Result<Harness, String> {
    let manifest = package.join("harness.json");
    let shown = manifest.display();
    let text = std::fs::read(&manifest).map_err(|e| trf!("{shown}: {e}", "{shown} : {e}"))?;
    let Manifest {
        version,
        rpc_protocol,
        launch,
    } = serde_json::from_slice(&text).map_err(|e| trf!("{shown}: {e}", "{shown} : {e}"))?;
    let theirs = announced(&rpc_protocol, "harness.json");
    if theirs != Ok(u64::from(termorcharness_rpc::PROTOCOL_VERSION)) {
        let harness = trf!(
            "the harness package {version}",
            "le paquet harness {version}"
        );
        return Err(protocol_refused(&harness, theirs));
    }
    let program = Path::new(&launch.program);
    if !stays_inside(program) {
        return Err(trf!(
            "{shown}: program outside the package",
            "{shown} : programme hors du paquet"
        ));
    }
    Ok(Harness {
        program: package.join(program),
        version: Some(version),
    })
}

/// The version of the package `program` belongs to: a folder above it whose manifest
/// launches that very program. None for a program given by hand outside a package.
#[cfg_attr(not(unix), allow(dead_code))]
pub fn version_of(program: &Path) -> Option<String> {
    program
        .ancestors()
        .skip(1)
        .find_map(|folder| package(folder).ok().filter(|h| h.program == program))
        .and_then(|harness| harness.version)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{self, Lang};

    fn package(home: &Path, protocol: u32, program: &str) {
        let folder = home.join("harness/0.2.3+abc1234-test");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(home.join("harness/current"), "0.2.3+abc1234-test\n").unwrap();
        let manifest = serde_json::json!({
            "format": 1,
            "version": "0.2.3+abc1234",
            "rpcProtocol": protocol,
            "launch": { "protocol": 1, "program": program, "args": ["--stdio"] },
        });
        std::fs::write(folder.join("harness.json"), manifest.to_string()).unwrap();
    }

    #[test]
    fn the_active_package_gives_its_program_and_version() {
        let home = tempfile::tempdir().unwrap();
        package(
            home.path(),
            termorcharness_rpc::PROTOCOL_VERSION,
            "bin/termorcharnessd",
        );
        assert_eq!(
            installed(home.path()),
            Ok(Harness {
                program: home
                    .path()
                    .join("harness/0.2.3+abc1234-test")
                    .join("bin/termorcharnessd"),
                version: Some("0.2.3+abc1234".into()),
            })
        );
    }

    /// The shared daemon is compared with the package of the program termorcli would start.
    #[test]
    fn a_program_knows_its_package_version_and_one_given_by_hand_none() {
        let home = tempfile::tempdir().unwrap();
        package(
            home.path(),
            termorcharness_rpc::PROTOCOL_VERSION,
            "bin/termorcharnessd",
        );
        let folder = home.path().join("harness/0.2.3+abc1234-test");
        assert_eq!(
            version_of(&folder.join("bin/termorcharnessd")),
            Some("0.2.3+abc1234".into())
        );
        assert_eq!(version_of(&folder.join("bin/other")), None);
        assert_eq!(version_of(Path::new("/usr/bin/termorcharnessd")), None);
    }

    #[test]
    fn a_package_of_protocol_2_is_accepted_and_one_of_protocol_1_refused() {
        assert_eq!(termorcharness_rpc::PROTOCOL_VERSION, 2);
        let home = tempfile::tempdir().unwrap();
        package(home.path(), 2, "bin/termorcharnessd");
        assert!(installed(home.path()).is_ok());
        package(home.path(), 1, "bin/termorcharnessd");
        let cli = env!("CARGO_PKG_VERSION");
        assert_eq!(
            installed(home.path()),
            Err(format!(
                "le paquet harness 0.2.3+abc1234 parle le protocole RPC 1, ce termorcli ({cli}) \
                 le 2 : installe un paquet harness du protocole 2"
            ))
        );
        assert_eq!(
            i18n::with(Lang::En, || installed(home.path())),
            Err(format!(
                "the harness package 0.2.3+abc1234 speaks RPC protocol 1, this termorcli ({cli}) \
                 speaks 2: install a harness package of protocol 2"
            ))
        );
    }

    #[test]
    fn a_package_without_rpc_protocol_is_refused_naming_the_expected_one() {
        let home = tempfile::tempdir().unwrap();
        package(home.path(), 2, "bin/termorcharnessd");
        let manifest = home.path().join("harness/0.2.3+abc1234-test/harness.json");
        let mut text: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&manifest).unwrap()).unwrap();
        text.as_object_mut().unwrap().remove("rpcProtocol");
        std::fs::write(&manifest, text.to_string()).unwrap();
        let cli = env!("CARGO_PKG_VERSION");
        assert_eq!(
            installed(home.path()),
            Err(format!(
                "le paquet harness 0.2.3+abc1234 n’a pas dit quel protocole RPC il parle \
                 (harness.json n’a pas de rpcProtocol), ce termorcli ({cli}) parle le 2 : \
                 installe un paquet harness du protocole 2"
            ))
        );
        let english = i18n::with(Lang::En, || installed(home.path())).unwrap_err();
        assert!(
            english.contains("(harness.json has no rpcProtocol)")
                && english.ends_with("install a harness package of protocol 2"),
            "{english}"
        );
    }

    #[test]
    fn a_package_of_a_newer_protocol_asks_to_update_termorcli() {
        let home = tempfile::tempdir().unwrap();
        package(home.path(), 3, "bin/termorcharnessd");
        let error = i18n::with(Lang::En, || installed(home.path())).unwrap_err();
        assert!(
            error.ends_with("speaks 2: update termorcli to a version of protocol 3"),
            "{error}"
        );
    }

    #[test]
    fn a_program_outside_the_package_is_refused() {
        let home = tempfile::tempdir().unwrap();
        package(
            home.path(),
            termorcharness_rpc::PROTOCOL_VERSION,
            "../../elsewhere",
        );
        assert!(installed(home.path())
            .unwrap_err()
            .contains("hors du paquet"));
    }

    #[test]
    fn a_pointer_outside_the_harness_folder_is_refused() {
        let home = tempfile::tempdir().unwrap();
        package(
            home.path(),
            termorcharness_rpc::PROTOCOL_VERSION,
            "bin/termorcharnessd",
        );
        std::fs::write(home.path().join("harness/current"), "../data").unwrap();
        assert!(installed(home.path()).unwrap_err().contains("invalide"));
    }

    #[test]
    fn no_package_says_how_to_run_one() {
        let home = tempfile::tempdir().unwrap();
        assert!(installed(home.path()).unwrap_err().contains("--harness"));
    }
}
