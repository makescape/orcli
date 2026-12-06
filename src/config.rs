//! The file's defaults and the selected profile, before explicit command-line options.
use crate::{
    i18n, install,
    tui::{chrome, keymap, theme},
    EFFORTS, MODES,
};
use serde_json::{Map, Value};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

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
