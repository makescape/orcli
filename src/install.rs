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

/// A new folder for `check-package` to start a daemon in: `<home>/checks/<pid>-<random>`,
/// created by this call alone (never an existing one, `0700` on Unix), so that nothing
/// planted there (a link to real data) is used. `<home>/checks` itself must be a folder,
/// not a link. Nothing else in it is ever removed: a folder an interrupted check left
/// stays, safe to delete by hand.
pub fn check_folder(home: &Path) -> Result<PathBuf, String> {
    use std::hash::{BuildHasher, Hasher};
    let checks = home.join("checks");
    std::fs::create_dir_all(&checks).map_err(|e| failed(&checks, e))?;
    if !real_folder(&checks) {
        let checks = checks.display();
        return Err(trf!(
            "{checks} is not a folder (a link?): remove it",
            "{checks} n’est pas un dossier (un lien ?) : supprime-le"
        ));
    }
    let mut random = std::collections::hash_map::RandomState::new().build_hasher();
    random.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos()),
    );
    let folder = checks.join(format!("{}-{:016x}", std::process::id(), random.finish()));
    new_private_folder(&folder)?;
    Ok(folder)
}

/// `folder`, created now and readable by its owner alone on Unix; refused when anything
/// already has that name.
fn new_private_folder(folder: &Path) -> Result<(), String> {
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(folder).map_err(|e| failed(folder, e))
}

/// Removes the folder `check_folder` gave this run, by that path alone: refused when it is
/// no longer a real folder (a link put in its place). A failure names the folder.
pub fn remove_check_folder(folder: &Path) -> Result<(), String> {
    let shown = folder.display();
    if !real_folder(folder) {
        return Err(trf!(
            "{shown} is no longer a folder (a link?): left as it is",
            "{shown} n’est plus un dossier (un lien ?) : laissé tel quel"
        ));
    }
    std::fs::remove_dir_all(folder).map_err(|e| {
        trf!(
            "{shown} could not be removed: {e}",
            "{shown} n’a pas pu être supprimé : {e}"
        )
    })
}

/// A folder itself, not a link (nor a Windows junction) to one.
fn real_folder(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|kind| {
        #[cfg(windows)]
        let link = std::os::windows::fs::FileTypeExt::is_symlink_dir(&kind.file_type());
        #[cfg(not(windows))]
        let link = false;
        kind.is_dir() && !kind.file_type().is_symlink() && !link
    })
}

fn failed(path: &Path, e: std::io::Error) -> String {
    let path = path.display();
    trf!("{path}: {e}", "{path} : {e}")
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
    fn a_check_folder_is_new_private_and_empty() {
        let home = tempfile::tempdir().unwrap();
        let first = check_folder(home.path()).unwrap();
        let second = check_folder(home.path()).unwrap();
        assert_ne!(first, second);
        assert_eq!(first.parent(), Some(home.path().join("checks").as_path()));
        assert_eq!(std::fs::read_dir(&first).unwrap().count(), 0);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&first).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }
    }

    #[test]
    fn a_name_already_taken_is_refused() {
        let home = tempfile::tempdir().unwrap();
        let taken = home.path().join("12-0123456789abcdef");
        std::fs::create_dir(&taken).unwrap();
        std::fs::write(taken.join("journal"), "réel").unwrap();
        assert!(new_private_folder(&taken).is_err());
        assert_eq!(std::fs::read_dir(&taken).unwrap().count(), 1);
    }

    #[test]
    fn a_check_removes_its_own_folder_and_nothing_else() {
        let home = tempfile::tempdir().unwrap();
        let checks = home.path().join("checks");
        std::fs::create_dir_all(checks.join("left-by-ctrl-c")).unwrap();
        let folder = check_folder(home.path()).unwrap();
        std::fs::create_dir_all(folder.join("data")).unwrap();
        std::fs::write(folder.join("data/termorcharnessd.log"), "").unwrap();
        remove_check_folder(&folder).unwrap();
        assert!(!folder.exists());
        // A folder of another run stays: nothing else in checks/ is ever removed.
        assert!(checks.join("left-by-ctrl-c").is_dir());
    }

    #[cfg(unix)]
    #[test]
    fn a_check_folder_that_cannot_be_removed_is_reported() {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir().unwrap();
        // Its folder swapped for a link to real data: refused, the data left alone.
        let data = home.path().join("data");
        std::fs::create_dir(&data).unwrap();
        std::fs::write(data.join("journal"), "réel").unwrap();
        let folder = check_folder(home.path()).unwrap();
        std::fs::remove_dir(&folder).unwrap();
        std::os::unix::fs::symlink(&data, &folder).unwrap();
        let error = remove_check_folder(&folder).unwrap_err();
        assert!(
            error.ends_with("n’est plus un dossier (un lien ?) : laissé tel quel"),
            "{error}"
        );
        assert!(data.join("journal").is_file());
        // A file it cannot remove: the failure names the folder.
        let folder = check_folder(home.path()).unwrap();
        let locked = folder.join("data");
        std::fs::create_dir(&locked).unwrap();
        std::fs::write(locked.join("termorcharnessd.log"), "").unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o500)).unwrap();
        let removed = remove_check_folder(&folder);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
        if removed.is_ok() {
            // As root, permissions do not hold the file: nothing to test here.
            eprintln!("skipped: the read-only folder did not hold its file (root?)");
            return;
        }
        let error = removed.unwrap_err();
        let shown = folder.display().to_string();
        assert!(
            error.starts_with(&shown) && error.contains("n’a pas pu être supprimé"),
            "{error}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_checks_link_is_refused_and_what_it_points_to_left_alone() {
        let home = tempfile::tempdir().unwrap();
        let data = home.path().join("data");
        std::fs::create_dir(&data).unwrap();
        std::fs::write(data.join("journal"), "réel").unwrap();
        std::os::unix::fs::symlink(&data, home.path().join("checks")).unwrap();
        let error = check_folder(home.path()).unwrap_err();
        assert!(
            error.contains("n’est pas un dossier (un lien ?)"),
            "{error}"
        );
        assert_eq!(std::fs::read_dir(&data).unwrap().count(), 1);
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
