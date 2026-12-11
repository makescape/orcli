//! The file's defaults and the selected profile, before explicit command-line options.
use crate::{
    i18n, install,
    tui::{chrome, keymap, theme},
    EFFORTS, MODES,
};
use serde::Deserialize;
use serde_json::{Map, Value};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

const PROJECT_SYSTEM_FILE: &str = ".orcli/system.json";

#[derive(Debug, Deserialize, PartialEq, Eq, Clone)]
#[serde(deny_unknown_fields)]
pub struct ProjectSystem {
    id: String,
    digest: String,
}

impl ProjectSystem {
    pub fn require_support(status: &Value) -> Result<(), String> {
        if status["systemDigestProtocol"].as_u64() == Some(1) {
            return Ok(());
        }
        Err(trf!(
            "{PROJECT_SYSTEM_FILE} requires a harness that supports exact system digests",
            "{PROJECT_SYSTEM_FILE} exige un harness qui prend en charge les empreintes exactes des systèmes"
        ))
    }

    pub fn put(&self, params: &mut Value) {
        params["system"] = Value::String(self.id.clone());
        params["systemDigest"] = Value::String(self.digest.clone());
    }
}

/// Read from the current Git worktree, or from the working folder outside Git.
pub fn project_system(folder: &Path) -> Result<Option<ProjectSystem>, String> {
    let root = crate::review::worktree_root(folder).unwrap_or_else(|_| folder.to_owned());
    let path = root.join(PROJECT_SYSTEM_FILE);
    let failed = |error: std::io::Error| invalid(&path, "$", &error.to_string());
    match std::fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => {
            return Err(invalid(
                &path,
                "$",
                tr!("expected a regular file", "fichier ordinaire attendu"),
            ));
        }
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(failed(error)),
    }
    let text = std::fs::read_to_string(&path).map_err(failed)?;
    let system: ProjectSystem =
        serde_json::from_str(&text).map_err(|error| invalid(&path, "$", &error.to_string()))?;
    if system.id.trim().is_empty() {
        return Err(invalid(
            &path,
            "id",
            tr!("expected a package ID", "identifiant de paquet attendu"),
        ));
    }
    if system.digest.len() != 64
        || !system
            .digest
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(invalid(
            &path,
            "digest",
            tr!(
                "expected the full SHA-256 digest in lowercase hexadecimal",
                "empreinte SHA-256 complète en hexadécimal minuscule attendue"
            ),
        ));
    }
    Ok(Some(system))
}

#[derive(Default)]
pub struct Defaults {
    pub engine: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub mode: Option<String>,
    pub lang: Option<i18n::Lang>,
    pub chrome: chrome::Settings,
}

pub fn path() -> Result<PathBuf, String> {
    Ok(install::user()?.join("config.json"))
}

pub fn load(path: &Path, profile: Option<&str>) -> Result<Defaults, String> {
    let file: Value = match std::fs::read_to_string(path) {
        Ok(text) => {
            serde_json::from_str(&text).map_err(|error| invalid(path, "$", &error.to_string()))?
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Value::Object(Map::new()),
        Err(error) => return Err(invalid(path, "$", &error.to_string())),
    };
    let root = object(&file, path, "$")?;
    let defaults = read_layer(root, path, None)?;

    let mut selected = None;
    if let Some(profiles) = root.get("profiles") {
        for (name, value) in object(profiles, path, "profiles")? {
            let key = format!("profiles.{name}");
            let layer = read_layer(object(value, path, &key)?, path, Some(name))?;
            if profile == Some(name.as_str()) {
                selected = Some(layer);
            }
        }
    }

    let defaults = match (profile, selected) {
        (None, _) => Ok(defaults),
        (_, Some(layer)) => Ok(Defaults {
            engine: layer.engine.or(defaults.engine),
            model: layer.model.or(defaults.model),
            effort: layer.effort.or(defaults.effort),
            mode: layer.mode.or(defaults.mode),
            lang: layer.lang.or(defaults.lang),
            chrome: chrome::Settings {
                alerts: layer.chrome.alerts.or(defaults.chrome.alerts),
                terminal_title: layer
                    .chrome
                    .terminal_title
                    .or(defaults.chrome.terminal_title),
                theme: layer.chrome.theme.or(defaults.chrome.theme),
                reduced_motion: layer
                    .chrome
                    .reduced_motion
                    .or(defaults.chrome.reduced_motion),
                mouse: layer.chrome.mouse.or(defaults.chrome.mouse),
                queue_during_turn: layer
                    .chrome
                    .queue_during_turn
                    .or(defaults.chrome.queue_during_turn),
                timestamps: layer.chrome.timestamps.or(defaults.chrome.timestamps),
                density: layer.chrome.density.or(defaults.chrome.density),
                snap_prompt_to_top: layer
                    .chrome
                    .snap_prompt_to_top
                    .or(defaults.chrome.snap_prompt_to_top),
                update: layer.chrome.update.or(defaults.chrome.update),
                keys: defaults
                    .chrome
                    .keys
                    .into_iter()
                    .chain(layer.chrome.keys)
                    .collect(),
            },
        }),
        (Some(name), None) => Err(invalid(
            path,
            &format!("profiles.{name}"),
            tr!("unknown profile", "profil inconnu"),
        )),
    }?;
    keymap::Keys::new(&defaults.chrome.keys)
        .validate(false)
        .map_err(|why| invalid(path, "keys", &why))?;
    Ok(defaults)
}

/// Sets `key` to `value` at the top of the file at `path`, keeping its other keys (in the
/// order `serde_json` writes them: alphabetical). A file that does not parse is left as it
/// is and the error says why; nothing is written when the value is already there. The new
/// text replaces the old one in one rename, so an interrupted write leaves the old file.
pub fn set(path: &Path, key: &str, value: Value) -> Result<(), String> {
    let mut file: Value = match std::fs::read_to_string(path) {
        Ok(text) => {
            serde_json::from_str(&text).map_err(|error| invalid(path, "$", &error.to_string()))?
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Value::Object(Map::new()),
        Err(error) => return Err(invalid(path, "$", &error.to_string())),
    };
    let Some(root) = file.as_object_mut() else {
        return Err(invalid(
            path,
            "$",
            tr!("expected an object", "objet attendu"),
        ));
    };
    if root.get(key) == Some(&value) {
        return Ok(());
    }
    root.insert(key.to_owned(), value);
    let mut text = serde_json::to_string_pretty(&file).expect("a JSON value serializes");
    text.push('\n');
    let failed = |error: std::io::Error| invalid(path, key, &error.to_string());
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).map_err(failed)?;
    }
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let fresh = path.with_extension(format!("json.{}.{unique}", std::process::id()));
    std::fs::write(&fresh, text).map_err(failed)?;
    std::fs::rename(&fresh, path).map_err(|error| {
        let _ = std::fs::remove_file(&fresh);
        failed(error)
    })
}

fn object<'a>(value: &'a Value, path: &Path, key: &str) -> Result<&'a Map<String, Value>, String> {
    value
        .as_object()
        .ok_or_else(|| invalid(path, key, tr!("expected an object", "objet attendu")))
}

fn read_layer(
    layer: &Map<String, Value>,
    path: &Path,
    profile: Option<&str>,
) -> Result<Defaults, String> {
    let mut defaults = Defaults::default();
    for (name, value) in layer {
        if name == "profiles" && profile.is_none() {
            continue;
        }
        let key = profile.map_or_else(
            || name.clone(),
            |profile| format!("profiles.{profile}.{name}"),
        );
        let text = || {
            value
                .as_str()
                .ok_or_else(|| invalid(path, &key, tr!("expected a string", "chaîne attendue")))
        };
        let choice = |allowed: &[&str]| {
            let value = text()?;
            if allowed.contains(&value) {
                return Ok(value.to_owned());
            }
            let allowed = allowed.join(", ");
            let why = trf!("expected one of {allowed}", "valeurs attendues : {allowed}");
            Err(invalid(path, &key, &why))
        };
        match name.as_str() {
            "engine" => defaults.engine = Some(text()?.to_owned()),
            "model" => defaults.model = Some(text()?.to_owned()),
            "effort" => defaults.effort = Some(choice(&EFFORTS)?),
            "mode" if value.as_str() == Some("ask") => defaults.mode = Some("auto".into()),
            "mode" => defaults.mode = Some(choice(&MODES)?),
            "alerts" => {
                defaults.chrome.alerts = match choice(&["desktop", "bell", "off"])?.as_str() {
                    "desktop" => Some(chrome::Alerts::Desktop),
                    "bell" => Some(chrome::Alerts::Bell),
                    _ => Some(chrome::Alerts::Off),
                };
            }
            "terminal_title" => defaults.chrome.terminal_title = Some(boolean(value, path, &key)?),
            "theme" => {
                defaults.chrome.theme = Some(match choice(&["auto", "dark", "light"])?.as_str() {
                    "dark" => theme::Preference::Dark,
                    "light" => theme::Preference::Light,
                    _ => theme::Preference::Auto,
                });
            }
            "reduced_motion" => defaults.chrome.reduced_motion = Some(boolean(value, path, &key)?),
            "mouse" => defaults.chrome.mouse = Some(boolean(value, path, &key)?),
            "queue_during_turn" => {
                defaults.chrome.queue_during_turn = Some(boolean(value, path, &key)?)
            }
            "timestamps" => defaults.chrome.timestamps = Some(boolean(value, path, &key)?),
            "density" => {
                let ids = chrome::Density::ALL.map(chrome::Density::id);
                defaults.chrome.density = chrome::Density::of(&choice(&ids)?);
            }
            "snap_prompt_to_top" => {
                defaults.chrome.snap_prompt_to_top = Some(boolean(value, path, &key)?)
            }
            "keys" => {
                for (action, value) in object(value, path, &key)? {
                    let name = format!("{key}.{action}");
                    let chord = value.as_str().ok_or_else(|| {
                        invalid(path, &name, tr!("expected a string", "chaîne attendue"))
                    })?;
                    let binding = keymap::override_key(action, chord)
                        .map_err(|why| invalid(path, &name, why))?;
                    defaults.chrome.keys.insert(action.to_owned(), binding);
                }
            }
            "update" => {
                defaults.chrome.update =
                    crate::upgrade::Policy::of(&choice(&crate::upgrade::Policy::NAMES)?);
            }
            "lang" => {
                defaults.lang = Some(i18n::parse(text()?).ok_or_else(|| {
                    invalid(
                        path,
                        &key,
                        tr!("expected en or fr", "langue attendue : en ou fr"),
                    )
                })?);
            }
            _ => return Err(invalid(path, &key, tr!("unknown key", "clé inconnue"))),
        }
    }
    Ok(defaults)
}

fn boolean(value: &Value, path: &Path, key: &str) -> Result<bool, String> {
    value
        .as_bool()
        .ok_or_else(|| invalid(path, key, tr!("expected a boolean", "booléen attendu")))
}

fn invalid(path: &Path, key: &str, why: &str) -> String {
    let path = path.display();
    trf!("{path}: {key}: {why}", "{path} : {key} : {why}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_system_requires_both_fields_when_the_declaration_exists() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(project_system(dir.path()), Ok(None));
        let path = dir.path().join(PROJECT_SYSTEM_FILE);
        std::fs::create_dir(path.parent().unwrap()).unwrap();
        for invalid in [
            r#"{"id":"example"}"#,
            r#"{"id":"","digest":"abc"}"#,
            r#"{"id":"example","digest":"abc"}"#,
        ] {
            std::fs::write(&path, invalid).unwrap();
            let error = project_system(dir.path()).unwrap_err();
            assert!(error.contains("system.json"), "{error}");
        }
    }

    #[test]
    fn the_update_setting_takes_opencode_s_three_values() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.json");
        std::fs::write(&path, r#"{ "update": "auto" }"#).unwrap();
        let policy = load(&path, None).unwrap().chrome.update;
        assert_eq!(policy, Some(crate::upgrade::Policy::Auto));
        std::fs::write(&path, r#"{ "update": "sometimes" }"#).unwrap();
        let Err(error) = crate::i18n::with(crate::i18n::Lang::En, || load(&path, None)) else {
            panic!("an unknown update policy was accepted");
        };
        assert!(
            error.contains("update") && error.contains("notify, auto, disable"),
            "{error}"
        );
    }

    #[test]
    fn timestamps_are_a_switch_of_the_file_and_of_a_profile() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.json");
        std::fs::write(
            &path,
            r#"{ "timestamps": false, "profiles": { "times": { "timestamps": true } } }"#,
        )
        .unwrap();
        assert_eq!(load(&path, None).unwrap().chrome.timestamps, Some(false));
        assert_eq!(
            load(&path, Some("times")).unwrap().chrome.timestamps,
            Some(true)
        );
        std::fs::write(&path, r#"{ "timestamps": "oui" }"#).unwrap();
        let Err(error) = load(&path, None) else {
            panic!("a timestamps that is no boolean was accepted");
        };
        assert!(error.contains("timestamps"), "{error}");
    }

    #[test]
    fn density_and_snapping_are_read_and_density_is_written_keeping_the_rest() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.json");
        std::fs::write(
            &path,
            r#"{ "theme": "dark", "snap_prompt_to_top": false, "keys": { "commands": "f2" } }"#,
        )
        .unwrap();
        let read = load(&path, None).unwrap().chrome;
        assert_eq!(read.density, None);
        assert_eq!(read.snap_prompt_to_top, Some(false));
        set(&path, "density", Value::from("compact")).unwrap();
        let read = load(&path, None).unwrap().chrome;
        assert_eq!(read.density, Some(chrome::Density::Compact));
        assert_eq!(read.theme, Some(theme::Preference::Dark));
        assert_eq!(read.keys.len(), 1);
        // A file that does not parse is left alone, and the error names it.
        std::fs::write(&path, "{ oops").unwrap();
        let error = set(&path, "density", Value::from("detailed")).unwrap_err();
        assert!(error.contains("config.json"), "{error}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ oops");
        // A missing file is created with the one key.
        let fresh = directory.path().join("new").join("config.json");
        set(&fresh, "density", Value::from("detailed")).unwrap();
        assert_eq!(
            load(&fresh, None).unwrap().chrome.density,
            Some(chrome::Density::Detailed)
        );
        std::fs::write(&path, r#"{ "density": "dense" }"#).unwrap();
        let Err(error) = load(&path, None) else {
            panic!("an unknown density was accepted");
        };
        assert!(
            error.contains("density") && error.contains("compact"),
            "{error}"
        );
    }

    #[test]
    fn profiles_can_move_a_binding_between_actions_and_conflicts_name_both() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.json");
        std::fs::write(
            &path,
            r#"{
            "keys": {"commands": "F2"},
            "profiles": {
                "moved": {"keys": {"commands": "", "find": "F2"}},
                "conflict": {"keys": {"find": "f2"}}
            }
        }"#,
        )
        .unwrap();
        let moved = keymap::Keys::new(&load(&path, Some("moved")).unwrap().chrome.keys);
        assert_eq!(moved.label(keymap::Action::Commands), None);
        assert_eq!(moved.label(keymap::Action::Find).as_deref(), Some("F2"));
        let Err(conflict) = load(&path, Some("conflict")) else {
            panic!("the same key was accepted for both actions");
        };
        assert!(conflict.contains("commands") && conflict.contains("find"));
    }
}
