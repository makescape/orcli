//! `orcli harness update`: installs the newest harness package published on the releases of
//! `makescape/orcharness` that speaks this orcli's RPC protocol, then makes it the active one.
//!
//! A release carries per target `orcharness-kernel-<target>.tar.gz`, its `harness.json` as
//! `orcharness-kernel-<target>.json` and a `SHA256SUMS` (the harness's `scripts-release.ts`). The
//! manifests are read first, so only the archive chosen is downloaded. The archive is checked
//! against `SHA256SUMS`, every file it unpacks against `harness.json`, and the package is read as
//! `check-package` reads it before `harness/current` changes: any refusal leaves the installation
//! as it was. `curl` and `tar` do the network and the unpacking, as the installers do.
use crate::install;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::Command;

/// The release list of the harness repository; `ORCLI_HARNESS_RELEASES` replaces it (tests,
/// mirrors). Any address `curl` reads, `file://` included.
pub(crate) const RELEASES: &str =
    "https://api.github.com/repos/makescape/orcharness/releases?per_page=30";

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    version: String,
    #[serde(default)]
    rpc_protocol: serde_json::Value,
    files: std::collections::BTreeMap<String, Pinned>,
}

#[derive(Deserialize)]
struct Pinned {
    sha256: String,
}

/// The target triple of the packages this build of orcli runs.
pub(crate) fn target() -> Result<&'static str, String> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Ok("x86_64-unknown-linux-gnu"),
        ("macos", "aarch64") => Ok("aarch64-apple-darwin"),
        ("windows", "x86_64") => Ok("x86_64-pc-windows-msvc"),
        (os, arch) => Err(trf!(
            "no harness package is published for {os} {arch}",
            "aucun paquet harness n’est publié pour {os} {arch}"
        )),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(crate) fn sha256(path: &Path) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(hex(&Sha256::digest(&bytes)))
}

pub(crate) fn fetch(url: &str, to: &Path) -> Result<(), String> {
    let status = Command::new("curl")
        .args(["-fsSL", "--retry", "2", "-o"])
        .arg(to)
        .arg(url)
        .status()
        .map_err(|e| trf!("curl not found ({e})", "curl introuvable ({e})"))?;
    match status.success() {
        true => Ok(()),
        false => Err(trf!(
            "cannot download {url}",
            "impossible de télécharger {url}"
        )),
    }
}

/// `(major, minor, patch)` of a stable tag `vX.Y.Z`; None for any other tag.
fn stable(tag: &str) -> Option<(u64, u64, u64)> {
    let mut parts = tag.strip_prefix('v')?.split('.');
    let mut next = || parts.next()?.parse::<u64>().ok();
    let version = (next()?, next()?, next()?);
    parts.next().is_none().then_some(version)
}

/// What `SHA256SUMS` says of `name`.
pub(crate) fn listed(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (digest, file) = line.split_once(' ')?;
        (file.trim_start_matches([' ', '*']) == name).then(|| digest.to_owned())
    })
}

/// Installs the newest compatible package in `home` and returns what to tell the user.
pub fn update(home: &Path) -> Result<String, String> {
    let source = std::env::var("ORCLI_HARNESS_RELEASES").unwrap_or_else(|_| RELEASES.into());
    update_from(home, &source, target()?)
}

/// The newest release of `source` whose package for `target` speaks this orcli's protocol,
/// its manifest downloaded into `work`.
struct Choice {
    tag: String,
    manifest: Manifest,
    manifest_path: PathBuf,
    archive_url: String,
    sums_url: String,
}

fn choose(source: &str, target: &str, work: &Path) -> Result<Choice, String> {
    let ours = u64::from(orcharness_rpc::PROTOCOL_VERSION);
    let list = work.join("releases.json");
    fetch(source, &list)?;
    let text = std::fs::read(&list).map_err(|e| e.to_string())?;
    let mut releases: Vec<Release> = serde_json::from_slice(&text)
        .map_err(|e| trf!("{source}: unreadable ({e})", "{source} : illisible ({e})"))?;
    releases.retain(|release| !release.draft && !release.prerelease);
    releases.retain(|release| stable(&release.tag_name).is_some());
    releases.sort_by_key(|release| std::cmp::Reverse(stable(&release.tag_name)));

    let archive_name = format!("orcharness-kernel-{target}.tar.gz");
    let manifest_name = format!("orcharness-kernel-{target}.json");
    let asset = |release: &Release, name: &str| {
        release
            .assets
            .iter()
            .find(|asset| asset.name == name)
            .map(|asset| asset.browser_download_url.clone())
    };
    let mut newest_protocol = None;
    let mut chosen = None;
    for release in &releases {
        let (Some(manifest_url), Some(archive_url), Some(sums_url)) = (
            asset(release, &manifest_name),
            asset(release, &archive_name),
            asset(release, "SHA256SUMS"),
        ) else {
            continue;
        };
        let path = work.join(format!("{}.json", release.tag_name));
        fetch(&manifest_url, &path)?;
        let text = std::fs::read(&path).map_err(|e| e.to_string())?;
        let manifest: Manifest = serde_json::from_slice(&text)
            .map_err(|e| trf!("{manifest_url}: {e}", "{manifest_url} : {e}"))?;
        let theirs = install::announced(&manifest.rpc_protocol, &manifest_name);
        newest_protocol.get_or_insert(theirs.clone());
        if theirs == Ok(ours) {
            chosen = Some((release, manifest, path, archive_url, sums_url));
            break;
        }
    }
    let Some((release, manifest, manifest_path, archive_url, sums_url)) = chosen else {
        return Err(match newest_protocol {
            Some(theirs) => install::protocol_refused(
                &trf!(
                    "the newest harness package published for {target}",
                    "le dernier paquet harness publié pour {target}"
                ),
                theirs,
            ),
            None => trf!(
                "no harness package is published for {target} in {source}",
                "aucun paquet harness n’est publié pour {target} dans {source}"
            ),
        });
    };
    Ok(Choice {
        tag: release.tag_name.clone(),
        manifest,
        manifest_path,
        archive_url,
        sums_url,
    })
}

/// The build of a newer compatible harness than the active one, read without downloading it.
pub(crate) fn newer(home: &Path, source: &str, target: &str) -> Result<Option<String>, String> {
    let root = home.join("harness");
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let work = Staging(root.join(format!(".check.{}", std::process::id())));
    std::fs::create_dir_all(&work.0).map_err(|e| e.to_string())?;
    let build = choose(source, target, &work.0)?.manifest.version;
    let current = std::fs::read_to_string(root.join("current")).unwrap_or_default();
    Ok((current.trim() != build).then_some(build))
}

/// [`update`] from the release list at `source`, for the packages of `target`.
pub(crate) fn update_from(home: &Path, source: &str, target: &str) -> Result<String, String> {
    let root = home.join("harness");
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let work = Staging(root.join(format!(".download.{}", std::process::id())));
    std::fs::create_dir_all(&work.0).map_err(|e| e.to_string())?;
    let Choice {
        tag,
        manifest,
        manifest_path,
        archive_url,
        sums_url,
    } = choose(source, target, &work.0)?;
    let archive_name = format!("orcharness-kernel-{target}.tar.gz");
    let manifest_name = format!("orcharness-kernel-{target}.json");
    let build = manifest.version.clone();
    let current = std::fs::read_to_string(root.join("current")).unwrap_or_default();
    if current.trim() == build && install::package(&root.join(&build)).is_ok() {
        return Ok(trf!(
            "harness {build} ({}) is already the active one",
            "le harness {build} ({}) est déjà celui en service",
            tag
        ));
    }
    if !install::stays_inside(Path::new(&build)) || Path::new(&build).components().count() != 1 {
        return Err(trf!(
            "invalid harness version: {build}",
            "version du harness invalide : {build}"
        ));
    }

    let sums_path = work.0.join("SHA256SUMS");
    fetch(&sums_url, &sums_path)?;
    let sums = std::fs::read_to_string(&sums_path).map_err(|e| e.to_string())?;
    let archive = work.0.join(&archive_name);
    fetch(&archive_url, &archive)?;
    for (name, path) in [(&archive_name, &archive), (&manifest_name, &manifest_path)] {
        if listed(&sums, name).as_deref() != Some(sha256(path)?.as_str()) {
            return Err(trf!(
                "{name} does not match SHA256SUMS: nothing was changed",
                "{name} ne correspond pas à SHA256SUMS : rien n’a été changé"
            ));
        }
    }

    let staging = Staging(root.join(format!(".staging.{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&staging.0);
    std::fs::create_dir_all(&staging.0).map_err(|e| e.to_string())?;
    let unpacked = Command::new("tar")
        .arg("-xzf")
        .arg(&archive)
        .arg("-C")
        .arg(&staging.0)
        .status()
        .map_err(|e| trf!("tar not found ({e})", "tar introuvable ({e})"))?;
    if !unpacked.success() {
        return Err(trf!(
            "{archive_name}: cannot unpack",
            "{archive_name} : impossible à décompresser"
        ));
    }
    // The manifest in the archive is the one checked above, and pins every file it ships.
    if sha256(&staging.0.join("harness.json"))? != sha256(&manifest_path)? {
        return Err(trf!(
            "{archive_name}: its harness.json is not {manifest_name}",
            "{archive_name} : son harness.json n’est pas {manifest_name}"
        ));
    }
    for (path, pinned) in &manifest.files {
        let file = Path::new(path);
        if !install::stays_inside(file)
            || sha256(&staging.0.join(file)).ok() != Some(pinned.sha256.clone())
        {
            return Err(trf!(
                "harness file {path} does not match its harness.json: nothing was changed",
                "le fichier {path} du harness ne correspond pas à son harness.json : rien n’a été changé"
            ));
        }
    }
    let package = install::package(&staging.0)?;
    crate::daemon::check_program(&package.program, crate::daemon::PROTOCOL_WAIT)?;

    // The same build again (a repair) replaces its folder by two renames, never a half-written one.
    let folder = root.join(&build);
    let replaced = root.join(format!(".replaced.{}", std::process::id()));
    if folder.exists() {
        std::fs::rename(&folder, &replaced).map_err(|e| e.to_string())?;
    }
    std::fs::rename(&staging.0, &folder).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_dir_all(&replaced);
    let pointer = root.join(format!("current.new.{}", std::process::id()));
    std::fs::write(&pointer, format!("{build}\n")).map_err(|e| e.to_string())?;
    std::fs::rename(&pointer, root.join("current")).map_err(|e| e.to_string())?;
    let previous = current.trim();
    // The package just installed and the one it replaces stay (writing the previous name back in
    // `current` returns to it); older ones are no longer reachable.
    for entry in std::fs::read_dir(&root)
        .map_err(|e| e.to_string())?
        .flatten()
    {
        let name = entry.file_name();
        let kept =
            name == build.as_str() || name == previous || name.to_string_lossy().starts_with('.');
        if !kept && entry.path().join("harness.json").is_file() {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
    Ok(match previous.is_empty() {
        true => trf!(
            "harness {build} ({}) installed",
            "harness {build} ({}) installé",
            tag
        ),
        false => trf!(
            "harness {build} ({}) installed; the previous one, {previous}, stays in {}",
            "harness {build} ({}) installé ; le précédent, {previous}, reste dans {}",
            tag,
            root.display()
        ),
    })
}

/// A folder removed when the update stops before it becomes the package's own.
pub(crate) struct Staging(pub(crate) PathBuf);

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(all(test, unix))]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;
    use std::os::unix::fs::PermissionsExt;

    pub(crate) const TARGET: &str = "x86_64-unknown-linux-gnu";

    /// A published package of `build` speaking `protocol`, in `dir/<tag>/`: archive, manifest,
    /// SHA256SUMS, as `scripts-release.ts` uploads them. Returns the release's list entry.
    pub(crate) fn publish(dir: &Path, tag: &str, build: &str, protocol: u32) -> serde_json::Value {
        let package = dir.join(format!("{tag}-package"));
        std::fs::create_dir_all(package.join("bin")).unwrap();
        let program = package.join("bin/orcharness-kerneld");
        std::fs::write(
            &program,
            format!("#!/bin/sh\n[ \"$1\" = --rpc-protocol ] && {{ echo {protocol}; exit 0; }}\nexit 3\n"),
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let manifest = json!({
            "format": 1, "id": "orcharness", "version": build, "target": TARGET,
            "launch": { "protocol": 1, "program": "bin/orcharness-kerneld" },
            "rpcProtocol": protocol,
            "files": { "bin/orcharness-kerneld": { "sha256": sha256(&program).unwrap(), "executable": true } },
        })
        .to_string();
        std::fs::write(package.join("harness.json"), &manifest).unwrap();
        let assets = dir.join(tag);
        std::fs::create_dir_all(&assets).unwrap();
        let archive = assets.join(format!("orcharness-kernel-{TARGET}.tar.gz"));
        let made = Command::new("tar")
            .arg("-czf")
            .arg(&archive)
            .arg("-C")
            .arg(&package)
            .args(["harness.json", "bin/orcharness-kerneld"])
            .status()
            .unwrap();
        assert!(made.success());
        let json = assets.join(format!("orcharness-kernel-{TARGET}.json"));
        std::fs::write(&json, &manifest).unwrap();
        let sums = format!(
            "{}  orcharness-kernel-{TARGET}.json\n{}  orcharness-kernel-{TARGET}.tar.gz\n",
            sha256(&json).unwrap(),
            sha256(&archive).unwrap()
        );
        std::fs::write(assets.join("SHA256SUMS"), sums).unwrap();
        let asset = |name: &str| json!({ "name": name, "browser_download_url": format!("file://{}", assets.join(name).display()) });
        json!({
            "tag_name": tag, "draft": false, "prerelease": false,
            "assets": [
                asset(&format!("orcharness-kernel-{TARGET}.tar.gz")),
                asset(&format!("orcharness-kernel-{TARGET}.json")),
                asset("SHA256SUMS"),
            ],
        })
    }

    pub(crate) fn list(dir: &Path, releases: &[serde_json::Value]) -> String {
        let path = dir.join("releases.json");
        std::fs::write(
            &path,
            serde_json::Value::from(releases.to_vec()).to_string(),
        )
        .unwrap();
        format!("file://{}", path.display())
    }

    fn installed_package(home: &Path, build: &str) {
        let folder = home.join("harness").join(build);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("harness.json"),
            json!({ "version": build, "rpcProtocol": orcharness_rpc::PROTOCOL_VERSION,
                    "launch": { "program": "bin/orcharness-kerneld" } })
            .to_string(),
        )
        .unwrap();
    }

    fn current(home: &Path) -> String {
        std::fs::read_to_string(home.join("harness/current")).unwrap_or_default()
    }

    fn leftovers(home: &Path) -> Vec<String> {
        std::fs::read_dir(home.join("harness"))
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with('.'))
            .collect()
    }

    #[test]
    fn the_newest_release_of_our_protocol_is_installed_and_the_previous_one_kept() {
        let ours = orcharness_rpc::PROTOCOL_VERSION;
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        installed_package(&home, "0.2.0+0000001");
        installed_package(&home, "0.3.0+0000002");
        std::fs::write(home.join("harness/current"), "0.3.0+0000002\n").unwrap();
        let source = list(
            dir.path(),
            &[
                publish(dir.path(), "v0.4.0", "0.4.0+0000004", ours + 1),
                publish(dir.path(), "v0.3.1", "0.3.1+0000003", ours),
                publish(dir.path(), "v0.3.0", "0.3.0+0000002", ours),
            ],
        );
        let said = update_from(&home, &source, TARGET).unwrap();
        assert!(
            said.contains("0.3.1+0000003") && said.contains("0.3.0+0000002"),
            "{said}"
        );
        assert_eq!(current(&home), "0.3.1+0000003\n");
        assert!(install::installed(&home)
            .unwrap()
            .program
            .ends_with("bin/orcharness-kerneld"));
        assert!(home.join("harness/0.3.0+0000002").is_dir());
        assert!(!home.join("harness/0.2.0+0000001").exists());
        assert_eq!(leftovers(&home), Vec::<String>::new());

        let again = i18n::with(i18n::Lang::En, || update_from(&home, &source, TARGET)).unwrap();
        assert!(again.contains("already"), "{again}");
    }

    #[test]
    fn an_archive_that_does_not_match_its_sums_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        installed_package(&home, "0.3.0+0000002");
        std::fs::write(home.join("harness/current"), "0.3.0+0000002\n").unwrap();
        let release = publish(
            dir.path(),
            "v0.3.1",
            "0.3.1+0000003",
            orcharness_rpc::PROTOCOL_VERSION,
        );
        let archive = dir
            .path()
            .join(format!("v0.3.1/orcharness-kernel-{TARGET}.tar.gz"));
        let mut bytes = std::fs::read(&archive).unwrap();
        bytes.push(0);
        std::fs::write(&archive, bytes).unwrap();
        let source = list(dir.path(), &[release]);
        let error = i18n::with(i18n::Lang::En, || update_from(&home, &source, TARGET)).unwrap_err();
        assert!(error.contains("does not match SHA256SUMS"), "{error}");
        assert_eq!(current(&home), "0.3.0+0000002\n");
        assert!(!home.join("harness/0.3.1+0000003").exists());
        assert_eq!(leftovers(&home), Vec::<String>::new());
    }

    #[test]
    fn only_a_newer_protocol_published_asks_to_update_orcli() {
        let ours = orcharness_rpc::PROTOCOL_VERSION;
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let source = list(
            dir.path(),
            &[publish(dir.path(), "v9.0.0", "9.0.0+0000009", ours + 1)],
        );
        let error = i18n::with(i18n::Lang::En, || update_from(&home, &source, TARGET)).unwrap_err();
        assert!(
            error.contains(&format!(
                "update orcli to a version of protocol {}",
                ours + 1
            )),
            "{error}"
        );
        assert_eq!(current(&home), "");
    }

    use crate::i18n;
}
