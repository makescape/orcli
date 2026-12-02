//! `termorcli doctor` and `/doctor`: what the harness answers about itself and about each
//! engine, read in one go, and for each engine whether a session can run on it or the
//! first thing that stops it. Read-only calls; what the harness says is shown as received.
use serde_json::{json, Map, Value};

/// One answer of the harness in a report: `{"ok": …}`, or `{"error": …}` as it said it,
/// so that a call that fails never hides the others.
fn entry(answer: Result<Value, String>) -> Value {
    match answer {
        Ok(value) => json!({ "ok": value }),
        Err(error) => json!({ "error": error }),
    }
}

fn list(entry: &Value) -> &[Value] {
    entry["ok"].as_array().map(Vec::as_slice).unwrap_or(&[])
}

/// The instances that borrow the sign-in of the engine's own CLI (`claude-cli`,
/// `codex-cli`): seen by the harness, though a session of termorcli does not run on them.
fn cli_instances<'a>(instances: &'a [Value], engine: &str) -> Vec<&'a str> {
    instances
        .iter()
        .filter(|instance| {
            instance["driver"] == engine
                && instance["auth"] == "subscription"
                && instance["borrowed"] == true
        })
        .filter_map(|instance| instance["id"].as_str())
        .collect()
}

/// The instance holding a ready API key for `engine`: what an engine billed to the API
/// runs on, as the session picks it.
fn key_instance<'a>(instances: &'a [Value], engine: &str) -> Option<&'a str> {
    instances
        .iter()
        .find(|instance| {
            instance["driver"] == engine
                && instance["auth"] == "api-key"
                && instance["availability"]["state"] == "ready"
        })
        .and_then(|instance| instance["id"].as_str())
}

/// Everything the diagnosis reads, as one object of raw answers: `version`, `status`,
/// `engines`, `instances`, then by engine id `accounts` (`own`, and `cli` by instance)
/// and `models`. `call` is one RPC call on a daemon that is running.
pub fn collect(call: &dyn Fn(&str, Value) -> Result<Value, String>) -> Value {
    let version = entry(call("server_version", Value::Null));
    let status = entry(call("harness_status", Value::Null));
    let engines = entry(call("harness_engines", Value::Null));
    let instances = entry(call("harness_provider_instances", Value::Null));
    let (mut accounts, mut models) = (Map::new(), Map::new());
    for engine in list(&engines) {
        let Some(id) = engine["id"].as_str() else {
            continue;
        };
        if let (true, Some(provider)) = (engine["accounts"] == true, engine["provider"].as_str()) {
            let own = entry(call("harness_account", json!({ "provider": provider })));
            let mut cli = Map::new();
            for instance in cli_instances(list(&instances), id) {
                let params = json!({ "provider": provider, "instance": instance });
                cli.insert(instance.to_owned(), entry(call("harness_account", params)));
            }
            accounts.insert(id.to_owned(), json!({ "own": own, "cli": cli }));
        }
        // An engine that is off has no models to ask for.
        if engine["enabled"] != false {
            let mut params = json!({ "engine": id });
            if let (true, Some(instance)) =
                (engine["api"] == true, key_instance(list(&instances), id))
            {
                params["instance"] = json!(instance);
            }
            models.insert(id.to_owned(), entry(call("harness_models", params)));
        }
    }
    json!({
        "version": version,
        "status": status,
        "engines": engines,
        "instances": instances,
        "accounts": accounts,
        "models": models,
    })
}

/// Whether a session can run on an engine, or the first check that fails.
#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    Usable,
    /// Turned off, or not installed, on this machine.
    Off,
    /// Billed to the API, and no key kept.
    NoKey,
    /// Its account is not signed in; `cli` names the instance of its own CLI that is.
    SignedOut {
        cli: Option<String>,
    },
    /// The harness could not say whether its account is signed in.
    AccountUnknown(String),
    /// The engine's own program is not ready, in the harness's word for its state.
    Runtime(String),
    /// Its models were refused, as the harness said it.
    Models(String),
}

/// The verdict on `engine` (one of `report["engines"]`), from the answers of `report`.
pub fn verdict(engine: &Value, report: &Value) -> Verdict {
    let id = engine["id"].as_str().unwrap_or_default();
    if engine["enabled"] == false {
        return Verdict::Off;
    }
    if engine["api"] == true && key_instance(list(&report["instances"]), id).is_none() {
        return Verdict::NoKey;
    }
    let account = &report["accounts"][id];
    if engine["api"] != true && account.is_object() {
        if let Some(error) = account["own"]["error"].as_str() {
            return Verdict::AccountUnknown(error.to_owned());
        }
        let own = &account["own"]["ok"];
        if own["connected"] != true {
            // The sign-in of its CLI holds its account only where the harness lists that
            // instance ready: one it says it cannot run (Claude's under the sandbox on
            // Windows and Linux) leaves the same account free to sign in here.
            let ready = |instance: &str| {
                list(&report["instances"]).iter().any(|listed| {
                    listed["id"] == instance && listed["availability"]["state"] == "ready"
                })
            };
            let cli = account["cli"].as_object().and_then(|instances| {
                instances
                    .iter()
                    .find(|(instance, answer)| answer["ok"]["connected"] == true && ready(instance))
                    .map(|(instance, _)| instance.clone())
            });
            return Verdict::SignedOut { cli };
        }
        if let Some(state) = own["runtime"]["state"]
            .as_str()
            .filter(|state| *state != "ready")
        {
            return Verdict::Runtime(state.to_owned());
        }
    }
    match report["models"][id]["error"].as_str() {
        Some(error) => Verdict::Models(error.to_owned()),
        None => Verdict::Usable,
    }
}

impl Verdict {
    /// The line that ends an engine's block.
    pub fn text(&self) -> String {
        match self {
            Self::Usable => tr!("usable", "utilisable").to_owned(),
            Self::Off => tr!(
                "not usable: off or not installed on this machine",
                "inutilisable : désactivé ou non installé sur cette machine"
            )
            .to_owned(),
            Self::NoKey => tr!(
                "not usable: no API key kept: /login",
                "inutilisable : aucune clé d’API enregistrée : /connexion"
            )
            .to_owned(),
            Self::SignedOut { cli: None } => tr!(
                "not usable: not signed in: /login",
                "inutilisable : non connecté : /connexion"
            )
            .to_owned(),
            Self::SignedOut { cli: Some(cli) } => trf!(
                "not usable: no account of termorcli's own is signed in: /login. Its CLI is \
                 signed in ({cli}), but a session of termorcli does not run on that sign-in, and \
                 the harness lists an account once: sign in to another account than its CLI’s",
                "inutilisable : aucun compte propre à termorcli n’est connecté : /connexion. Son \
                 CLI est connecté ({cli}), mais une session de termorcli ne tourne pas sur cette \
                 connexion, et le harness ne liste un compte qu’une fois : connecte un autre \
                 compte que celui de son CLI"
            ),
            Self::AccountUnknown(error) => trf!(
                "unknown: the harness did not say whether it is signed in: {error}",
                "inconnu : le harness n’a pas dit s’il est connecté : {error}"
            ),
            Self::Runtime(state) => trf!(
                "not usable: its own program is not ready ({state})",
                "inutilisable : son propre programme n’est pas prêt ({state})"
            ),
            Self::Models(error) => trf!(
                "not usable: its models are refused: {error}",
                "inutilisable : ses modèles sont refusés : {error}"
            ),
        }
    }
}

/// The mark that starts a verdict line: the interface colours the line by it.
pub const VERDICT: &str = "→ ";

fn text(value: &Value) -> String {
    match value {
        Value::Null => tr!("unknown", "inconnu").to_owned(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// What an answer says in one line: `shown` of its value, or its error as received.
fn said(entry: &Value, shown: impl Fn(&Value) -> String) -> String {
    match entry["error"].as_str() {
        Some(error) => trf!("error: {error}", "erreur : {error}"),
        None => shown(&entry["ok"]),
    }
}

/// An account in one line: signed in or not, then its plan and its email as received.
fn account_line(account: &Value) -> String {
    let state = match account["connected"].as_bool() {
        Some(true) => tr!("signed in", "connecté"),
        Some(false) => tr!("not signed in", "non connecté"),
        None => tr!("unknown", "inconnu"),
    };
    let mut parts = vec![state.to_owned()];
    parts.extend(
        [&account["plan"], &account["email"], &account["error"]]
            .into_iter()
            .filter_map(|value| value.as_str().map(str::to_owned)),
    );
    parts.join(" · ")
}

fn runtime_line(runtime: &Value) -> String {
    let state = text(&runtime["state"]);
    let (expected, found) = (text(&runtime["expected"]), text(&runtime["found"]));
    let mut line = trf!(
        "{state} (expected {expected}, found {found})",
        "{state} (attendu {expected}, trouvé {found})"
    );
    if let Some(install) = runtime["installCommand"].as_str() {
        line.push_str(&format!(" · {install}"));
    }
    line
}

/// The report as text, in the language of the interface: `head` rows first (what only
/// the caller knows: the program, the data folder, the trace), then the harness, then
/// one block per engine ending with its verdict.
pub fn render(report: &Value, head: &[(String, String)]) -> Vec<String> {
    // Every label padded to the same column, in either language.
    let row = |label: &str, value: String| {
        let pad = 15usize.saturating_sub(label.chars().count());
        format!("{label}{}{value}", " ".repeat(pad))
    };
    let indented = |label: &str, value: String| format!("  {}", row(label, value));
    let mut lines = vec![row("termorcli", env!("CARGO_PKG_VERSION").to_owned())];
    lines.push(row("harness", said(&report["version"], text)));
    lines.extend(head.iter().map(|(label, value)| row(label, value.clone())));
    let status = &report["status"];
    lines.push(row(
        "sandbox",
        said(status, |status| text(&status["sandbox"])),
    ));
    let ours = termorcharness_rpc::PROTOCOL_VERSION;
    lines.push(row(
        tr!("protocol", "protocole"),
        said(status, |status| {
            let theirs = text(&status["rpcProtocol"]);
            trf!(
                "{theirs} (termorcli: {ours})",
                "{theirs} (termorcli : {ours})"
            )
        }),
    ));
    if let Some(error) = report["engines"]["error"].as_str() {
        lines.push(row(
            tr!("engines", "moteurs"),
            trf!("error: {error}", "erreur : {error}"),
        ));
    } else if list(&report["engines"]).is_empty() {
        lines.push(row(
            tr!("engines", "moteurs"),
            tr!(
                "the harness announced none",
                "le harness n’en annonce aucun"
            )
            .to_owned(),
        ));
    }
    if let Some(error) = report["instances"]["error"].as_str() {
        lines.push(row("instances", trf!("error: {error}", "erreur : {error}")));
    }
    for engine in list(&report["engines"]) {
        let id = engine["id"].as_str().unwrap_or_default();
        let name = engine["name"].as_str().unwrap_or(id);
        lines.push(String::new());
        lines.push(format!("{name} ({id})"));
        lines.push(indented(
            tr!("enabled", "activé"),
            match engine["enabled"] == false {
                true => tr!("no", "non"),
                false => tr!("yes", "oui"),
            }
            .to_owned(),
        ));
        // Why the harness lists it off here (OpenCode on Windows), as it said it.
        if let Some(reason) = engine["unavailable"].as_str() {
            lines.push(indented(
                tr!("unavailable", "indisponible"),
                reason.to_owned(),
            ));
        }
        let account = &report["accounts"][id];
        if account.is_object() {
            lines.push(indented(
                tr!("account", "compte"),
                said(&account["own"], account_line),
            ));
            for (instance, answer) in account["cli"].as_object().into_iter().flatten() {
                let line = said(answer, account_line);
                lines.push(indented(
                    tr!("CLI account", "compte du CLI"),
                    format!("{instance}: {line}"),
                ));
            }
            if account["own"]["ok"]["runtime"].is_object() {
                lines.push(indented(
                    tr!("program", "programme"),
                    runtime_line(&account["own"]["ok"]["runtime"]),
                ));
            }
        }
        let instances: Vec<String> = list(&report["instances"])
            .iter()
            .filter(|instance| instance["driver"] == id)
            .map(|instance| {
                format!(
                    "{} {} {}",
                    text(&instance["id"]),
                    text(&instance["auth"]),
                    text(&instance["availability"]["state"])
                )
            })
            .collect();
        if !instances.is_empty() {
            lines.push(indented("instances", instances.join(", ")));
        }
        if !report["models"][id].is_null() {
            lines.push(indented(
                tr!("models", "modèles"),
                said(&report["models"][id], |models| {
                    models.as_array().map_or(0, Vec::len).to_string()
                }),
            ));
        }
        lines.push(format!("  {VERDICT}{}", verdict(engine, report).text()));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{with, Lang};

    /// A harness as the real one answered on Windows: Codex on the sign-in of its CLI,
    /// Claude with no account of its own, OpenRouter with no key, OpenCode unavailable here.
    fn harness(method: &str, params: Value) -> Result<Value, String> {
        let runtime = json!({ "state": "ready", "expected": "2.1.319", "found": "2.1.332",
            "installCommand": null });
        match (
            method,
            params["provider"].as_str(),
            params["instance"].as_str(),
        ) {
            ("server_version", ..) => Ok(json!("0.2.4+3d0eb48")),
            ("harness_status", ..) => Ok(json!({ "sandbox": "appcontainer", "rpcProtocol": 2 })),
            ("harness_engines", ..) => Ok(json!([
                { "id": "codex", "name": "Codex", "accounts": true, "provider": "chatgpt" },
                { "id": "claude", "name": "Claude Code", "accounts": true, "provider": "claude" },
                { "id": "openrouter", "name": "OpenRouter", "accounts": false, "api": true,
                  "enabled": true },
                { "id": "opencode", "name": "OpenCode", "accounts": false, "enabled": false,
                  "unavailable": "OpenCode indisponible sur cette machine : boucle locale refusée" },
            ])),
            ("harness_provider_instances", ..) => Ok(json!([
                { "id": "codex-cli", "driver": "codex", "auth": "subscription", "borrowed": true,
                  "availability": { "state": "ready" } },
                { "id": "claude-cli", "driver": "claude", "auth": "subscription",
                  "borrowed": true, "availability": { "state": "ready" } },
                { "id": "claude", "driver": "claude", "auth": "subscription", "borrowed": false,
                  "availability": { "state": "ready" } },
            ])),
            ("harness_account", Some("chatgpt"), _) => Ok(json!({ "connected": true,
                "borrowed": true, "plan": "pro", "email": "a@b.c", "runtime": runtime })),
            ("harness_account", Some("claude"), Some("claude-cli")) => Ok(json!({
                "connected": true, "borrowed": true, "plan": "max", "runtime": runtime })),
            ("harness_account", Some("claude"), None) => {
                Ok(json!({ "connected": false, "borrowed": false, "runtime": runtime }))
            }
            ("harness_models", ..) if params["engine"] == "openrouter" => {
                Err("clé d’API absente".into())
            }
            ("harness_models", ..) => Ok(json!([{ "id": "default" }, { "id": "opus" }])),
            _ => Err(format!("méthode inconnue : {method}")),
        }
    }

    fn engine<'a>(report: &'a Value, id: &str) -> &'a Value {
        list(&report["engines"])
            .iter()
            .find(|engine| engine["id"] == id)
            .unwrap()
    }

    #[test]
    fn each_engine_gets_the_first_check_that_fails() {
        let report = collect(&harness);
        let of = |id: &str| verdict(engine(&report, id), &report);
        assert_eq!(of("codex"), Verdict::Usable);
        assert_eq!(
            of("claude"),
            Verdict::SignedOut {
                cli: Some("claude-cli".into())
            }
        );
        assert_eq!(of("openrouter"), Verdict::NoKey);
        assert_eq!(of("opencode"), Verdict::Off);
        // An engine that is off is asked for no models.
        assert!(report["models"]["opencode"].is_null());
        assert_eq!(report["models"]["openrouter"]["error"], "clé d’API absente");
    }

    #[test]
    fn the_checks_come_in_order_and_an_unknown_account_is_said_unknown() {
        let mut report = collect(&harness);
        let claude = engine(&report, "claude").clone();
        // A CLI sign-in the harness lists as one it cannot run holds no account: /login.
        report["instances"]["ok"][1]["availability"] =
            json!({ "state": "unavailable", "reason": "pas sous le sandbox" });
        assert_eq!(verdict(&claude, &report), Verdict::SignedOut { cli: None });
        let lines = render(&report, &[]);
        assert!(lines
            .iter()
            .any(|line| line == "  → inutilisable : non connecté : /connexion"));
        assert!(lines
            .iter()
            .any(|line| line.contains("claude-cli subscription unavailable")));
        report["accounts"]["claude"]["cli"] = json!({});
        assert_eq!(verdict(&claude, &report), Verdict::SignedOut { cli: None });
        report["accounts"]["claude"]["own"]["ok"]["connected"] = json!(true);
        report["accounts"]["claude"]["own"]["ok"]["runtime"]["state"] = json!("missing");
        assert_eq!(
            verdict(&claude, &report),
            Verdict::Runtime("missing".into())
        );
        report["accounts"]["claude"]["own"]["ok"]["runtime"]["state"] = json!("ready");
        report["models"]["claude"] = json!({ "error": "quota atteint" });
        assert_eq!(
            verdict(&claude, &report),
            Verdict::Models("quota atteint".into())
        );
        report["accounts"]["claude"]["own"] = json!({ "error": "délai dépassé" });
        assert_eq!(
            verdict(&claude, &report),
            Verdict::AccountUnknown("délai dépassé".into())
        );
    }

    #[test]
    fn the_report_reads_in_both_languages_with_what_the_harness_said_as_received() {
        let report = collect(&harness);
        let head = [("données".to_owned(), "/d".to_owned())];
        let french = render(&report, &head).join("\n");
        assert!(french.starts_with(&format!(
            "termorcli      {}\nharness        0.2.4+3d0eb48\ndonnées        /d\n\
             sandbox        appcontainer\nprotocole      2 (termorcli : 2)\n",
            env!("CARGO_PKG_VERSION")
        )));
        assert!(french.contains(
            "\nClaude Code (claude)\n  activé         oui\n  compte         non connecté\n  \
             compte du CLI  claude-cli: connecté · max\n  programme      ready (attendu \
             2.1.319, trouvé 2.1.332)\n  instances      claude-cli subscription ready, claude \
             subscription ready\n  modèles        2\n  → inutilisable : aucun compte propre à \
             termorcli n’est connecté : /connexion. Son CLI est connecté (claude-cli)"
        ));
        assert!(french.contains("  compte         connecté · pro · a@b.c\n"));
        assert!(french.contains("  modèles        erreur : clé d’API absente\n"));
        assert!(french.contains(
            "OpenCode (opencode)\n  activé         non\n  indisponible   OpenCode indisponible \
             sur cette machine : boucle locale refusée\n  → inutilisable"
        ));
        assert!(french.contains("  → utilisable\n"));
        let english = with(Lang::En, || render(&report, &[])).join("\n");
        assert!(english.contains("  unavailable    OpenCode indisponible sur cette machine"));
        assert!(english.contains("  account        not signed in\n"));
        assert!(english.contains("  CLI account    claude-cli: signed in · max\n"));
        assert!(
            english.contains("  → not usable: no account of termorcli's own is signed in: /login")
        );
        assert!(english.contains("  models         error: clé d’API absente\n"));
        assert!(!english.contains("compte") && !english.contains("inutilisable"));
    }

    #[test]
    fn a_harness_that_answers_nothing_still_gives_a_report() {
        let report = collect(&|_, _| Err("connexion perdue".into()));
        assert_eq!(report["version"]["error"], "connexion perdue");
        let lines = render(&report, &[]);
        assert_eq!(lines[1], "harness        erreur : connexion perdue");
        assert!(lines
            .iter()
            .any(|line| line == "moteurs        erreur : connexion perdue"));
    }
}
