//! codecli: a terminal client of the codeharness daemon.
//!
//! - [`install`]: codecli's folder and the harness package it starts
//! - [`daemon`]: `codeharnessd --stdio` as a child, its life and its log
//! - [`client`]: the JSON lines of the RPC
//! - [`tui`]: the interactive session, full screen in the terminal
mod client;
mod daemon;
mod install;
mod tui;

use serde_json::Value;
use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "\
codecli [options]            Ouvre une session interactive dans le dossier courant
codecli resume [id]          Reprend une session passée : la liste de ce dossier, ou celle-ci
codecli <commande> [options]

  status                 Démarre le harness et affiche sa version, sa sandbox et son protocole RPC
  call <méthode> [JSON]  Un appel RPC brut, réponse JSON sur la sortie standard
  help, --help, -h       Cette aide

Session
  --engine <id>          Moteur (défaut : le premier que le harness annonce)
  --model <id>           Modèle (défaut : celui du moteur)
  --mode <mode>          Permissions : ask (défaut), auto, plan ou full
  --yolo                 Ni carte ni sandbox (mode full), avec tes droits : à tes risques
  --last                 resume : la plus récente, sans liste
  --all                  resume : les sessions de tous les dossiers
  --placement <lieu>     worktree ou folder (défaut : ce que le harness dit du dossier)

Options
  --harness <chemin>     codeharnessd à lancer au lieu du paquet installé (aussi CODECLI_HARNESS)
  --data <dossier>       Dossier de données (défaut : <dossier de codecli>/data)
  --json                 status : réponse brute de harness_status
  --version              Version de codecli";

#[derive(Debug, Default, PartialEq)]
struct Options {
    harness: Option<PathBuf>,
    data: Option<PathBuf>,
    engine: Option<String>,
    model: Option<String>,
    mode: Option<String>,
    placement: Option<String>,
    yolo: bool,
    last: bool,
    all: bool,
    json: bool,
    positional: Vec<String>,
}

fn one_of(option: &str, value: String, allowed: &[&str]) -> Result<Option<String>, String> {
    match allowed.contains(&value.as_str()) {
        true => Ok(Some(value)),
        false => Err(format!(
            "{option} : {value} inconnu ({})",
            allowed.join(", ")
        )),
    }
}

fn parse(args: impl IntoIterator<Item = String>) -> Result<Options, String> {
    let mut options = Options::default();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg} attend une valeur"));
        match arg.as_str() {
            "--harness" => options.harness = Some(value()?.into()),
            "--data" => options.data = Some(value()?.into()),
            "--engine" => options.engine = Some(value()?),
            "--model" => options.model = Some(value()?),
            "--mode" => options.mode = one_of(&arg, value()?, &["ask", "auto", "plan", "full"])?,
            "--placement" => options.placement = one_of(&arg, value()?, &["worktree", "folder"])?,
            // As Codex names it, too.
            "--yolo" | "--dangerously-bypass-approvals-and-sandbox" => options.yolo = true,
            "--last" => options.last = true,
            "--all" => options.all = true,
            "--json" => options.json = true,
            flag if flag.starts_with("--") => return Err(format!("option inconnue : {flag}")),
            _ => options.positional.push(arg),
        }
    }
    if options.yolo && options.mode.as_deref().is_some_and(|mode| mode != "full") {
        return Err("--yolo est le mode full : il ne va pas avec un autre --mode".to_owned());
    }
    Ok(options)
}

/// The harness of this command: `--harness`, `CODECLI_HARNESS`, else the installed package.
fn harness(options: &Options) -> Result<install::Harness, String> {
    let given = options.harness.clone().or_else(|| {
        std::env::var_os("CODECLI_HARNESS")
            .filter(|path| !path.is_empty())
            .map(PathBuf::from)
    });
    match given {
        Some(program) => Ok(install::Harness {
            program,
            version: None,
        }),
        None => install::installed(&install::home()?),
    }
}

fn data_dir(options: &Options) -> Result<PathBuf, String> {
    match &options.data {
        Some(data) => Ok(data.clone()),
        None => Ok(install::home()?.join("data")),
    }
}

fn status(options: &Options) -> Result<(), String> {
    let harness = harness(options)?;
    let data = data_dir(options)?;
    let daemon = daemon::Daemon::start(&harness.program, &data, |_| {})?;
    let version = daemon.call("server_version", Value::Null)?;
    let status = daemon.call("harness_status", Value::Null)?;
    if options.json {
        println!("{status}");
        return Ok(());
    }
    let text = |value: &Value| match value {
        Value::Null => "inconnu".to_owned(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    println!("codecli      {}", env!("CARGO_PKG_VERSION"));
    println!("harness      {}", text(&version));
    if let Some(announced) = harness
        .version
        .filter(|v| Some(v.as_str()) != version.as_str())
    {
        println!("             le paquet annonce {announced}");
    }
    println!("programme    {}", harness.program.display());
    println!("données      {}", data.display());
    println!("sandbox      {}", text(&status["sandbox"]));
    println!(
        "protocole    {} (codecli : {})",
        text(&status["rpcProtocol"]),
        codeharness_rpc::PROTOCOL_VERSION
    );
    println!(
        "disponible   {}",
        match status["available"].as_bool() {
            Some(true) => "oui",
            Some(false) => "non",
            None => "inconnu",
        }
    );
    Ok(())
}

/// One raw call, for a script or to look at what the harness answers.
fn call(options: &Options, method: &str, params: Option<&str>) -> Result<(), String> {
    let params = match params {
        Some(text) => serde_json::from_str(text).map_err(|e| format!("paramètres : {e}"))?,
        None => Value::Null,
    };
    let daemon = daemon::Daemon::start(&harness(options)?.program, &data_dir(options)?, |_| {})?;
    println!("{}", daemon.call(method, params)?);
    Ok(())
}

fn interactive(options: &Options, resume: Option<tui::Resume>) -> Result<(), String> {
    let folder = std::env::current_dir().map_err(|e| format!("dossier courant : {e}"))?;
    tui::run(
        &harness(options)?.program,
        &data_dir(options)?,
        tui::Settings {
            placement: options.placement.clone(),
            folder,
            engine: options.engine.clone(),
            model: options.model.clone(),
            mode: match options.yolo {
                true => "full".to_owned(),
                false => options.mode.clone().unwrap_or_else(|| "ask".to_owned()),
            },
            resume,
        },
    )
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    if args == ["--version"] {
        println!("codecli {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    let options = match parse(args) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("{error}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let positional: Vec<&str> = options.positional.iter().map(String::as_str).collect();
    let result = match positional.as_slice() {
        [] => interactive(&options, None),
        ["resume"] => interactive(
            &options,
            Some(match options.last {
                true => tui::Resume::Last { all: options.all },
                false => tui::Resume::Pick { all: options.all },
            }),
        ),
        ["resume", id] => interactive(&options, Some(tui::Resume::Id((*id).to_owned()))),
        ["status"] => status(&options),
        ["call", method] => call(&options, method, None),
        ["call", method, params] => call(&options, method, Some(params)),
        ["help"] => {
            println!("{USAGE}");
            Ok(())
        }
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("erreur : {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_and_positionals_are_told_apart() {
        let args = [
            "status",
            "--json",
            "--data",
            "d",
            "--harness",
            "h",
            "--mode",
            "auto",
        ]
        .map(String::from);
        assert_eq!(
            parse(args),
            Ok(Options {
                harness: Some("h".into()),
                data: Some("d".into()),
                mode: Some("auto".into()),
                json: true,
                positional: vec!["status".into()],
                ..Options::default()
            })
        );
    }

    #[test]
    fn yolo_is_the_full_mode_and_resume_takes_its_flags() {
        let options = parse(["resume", "--yolo", "--last", "--all"].map(String::from)).unwrap();
        assert!(options.yolo && options.last && options.all);
        assert_eq!(options.positional, ["resume"]);
        assert!(parse(["--yolo", "--mode", "full"].map(String::from)).is_ok());
        assert!(parse(["--yolo", "--mode", "ask"].map(String::from)).is_err());
        let codex = parse(["--dangerously-bypass-approvals-and-sandbox".to_owned()]).unwrap();
        assert!(codex.yolo);
    }

    #[test]
    fn an_unknown_option_value_or_a_missing_one_is_an_error() {
        assert!(parse(["--nope".to_owned()]).is_err());
        assert!(parse(["--data".to_owned()]).is_err());
        assert!(parse(["--mode", "yolo"].map(String::from)).is_err());
        assert!(parse(["--placement", "cloud"].map(String::from)).is_err());
    }
}
