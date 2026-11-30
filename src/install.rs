//! Where codecli lives on the machine and which `codeharnessd` it starts: a program given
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
    rpc_protocol: u32,
    launch: Launch,
}

#[derive(Deserialize)]
struct Launch {
    program: String,
}

/// codecli's own folder: `CODECLI_HOME`, else the user's application data.
pub fn home() -> Result<PathBuf, String> {
    let var = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    if let Some(home) = var("CODECLI_HOME") {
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
    base.map(|base| base.join("codecli"))
        .ok_or_else(|| "dossier de codecli introuvable : définis CODECLI_HOME".to_owned())
}

/// A single plain name or a relative path that stays inside its folder.
fn stays_inside(path: &Path) -> bool {
    path.components().next().is_some()
        && path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

/// The active package of `home`: `harness/current` names its folder.
pub fn installed(home: &Path) -> Result<Harness, String> {
    let root = home.join("harness");
    let current = std::fs::read_to_string(root.join("current")).map_err(|_| {
        format!(
            "aucun harness installé dans {} : donne --harness <codeharnessd>",
            root.display()
        )
    })?;
    let name = Path::new(current.trim());
    if !stays_inside(name) || name.components().count() != 1 {
        return Err(format!(
            "{} : nom de paquet invalide",
            root.join("current").display()
        ));
    }
    let package = root.join(name);
    let manifest = package.join("harness.json");
    let text = std::fs::read(&manifest).map_err(|e| format!("{} : {e}", manifest.display()))?;
    let Manifest {
        version,
        rpc_protocol,
        launch,
    } = serde_json::from_slice(&text).map_err(|e| format!("{} : {e}", manifest.display()))?;
    if rpc_protocol != codeharness_rpc::PROTOCOL_VERSION {
        return Err(format!(
            "le harness {version} parle le protocole {rpc_protocol}, codecli le {} : mets l’un des deux à jour",
            codeharness_rpc::PROTOCOL_VERSION
        ));
    }
    let program = Path::new(&launch.program);
    if !stays_inside(program) {
        return Err(format!("{} : programme hors du paquet", manifest.display()));
    }
    Ok(Harness {
        program: package.join(program),
        version: Some(version),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
            codeharness_rpc::PROTOCOL_VERSION,
            "bin/codeharnessd",
        );
        assert_eq!(
            installed(home.path()),
            Ok(Harness {
                program: home
                    .path()
                    .join("harness/0.2.3+abc1234-test")
                    .join("bin/codeharnessd"),
                version: Some("0.2.3+abc1234".into()),
            })
        );
    }

    #[test]
    fn a_package_of_another_protocol_is_refused() {
        let home = tempfile::tempdir().unwrap();
        package(
            home.path(),
            codeharness_rpc::PROTOCOL_VERSION + 1,
            "bin/codeharnessd",
        );
        assert!(installed(home.path()).unwrap_err().contains("protocole"));
    }

    #[test]
    fn a_program_outside_the_package_is_refused() {
        let home = tempfile::tempdir().unwrap();
        package(
            home.path(),
            codeharness_rpc::PROTOCOL_VERSION,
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
            codeharness_rpc::PROTOCOL_VERSION,
            "bin/codeharnessd",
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
