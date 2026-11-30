//! codecli: a terminal client of the codeharness daemon.
//!
//! - [`install`]: codecli's folder and the harness package it starts
//! - [`daemon`]: `codeharnessd --stdio` as a child, its life and its log
//! - [`client`]: the JSON lines of the RPC
mod client;
mod daemon;
mod install;

use serde_json::Value;
use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "\
codecli <commande> [options]

  status                 Démarre le harness et affiche sa version, sa sandbox et son protocole RPC

Options
  --harness <chemin>     codeharnessd à lancer au lieu du paquet installé (aussi CODECLI_HARNESS)
  --data <dossier>       Dossier de données (défaut : <dossier de codecli>/data)
  --json                 status : réponse brute de harness_status
  --version              Version de codecli";

#[derive(Debug, Default, PartialEq)]
struct Options {
    harness: Option<PathBuf>,
    data: Option<PathBuf>,
    json: bool,
    positional: Vec<String>,
}

fn parse(args: impl IntoIterator<Item = String>) -> Result<Options, String> {
    let mut options = Options::default();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg} attend une valeur"));
        match arg.as_str() {
            "--harness" => options.harness = Some(value()?.into()),
            "--data" => options.data = Some(value()?.into()),
            "--json" => options.json = true,
            flag if flag.starts_with("--") => return Err(format!("option inconnue : {flag}")),
            _ => options.positional.push(arg),
        }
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

fn status(options: &Options) -> Result<(), String> {
    let harness = harness(options)?;
    let data = match &options.data {
        Some(data) => data.clone(),
        None => install::home()?.join("data"),
    };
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

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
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
        ["status"] => status(&options),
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
        let args = ["status", "--json", "--data", "d", "--harness", "h"].map(String::from);
        assert_eq!(
            parse(args),
            Ok(Options {
                harness: Some("h".into()),
                data: Some("d".into()),
                json: true,
                positional: vec!["status".into()],
            })
        );
    }

    #[test]
    fn an_unknown_option_or_a_missing_value_is_an_error() {
        assert!(parse(["--nope".to_owned()]).is_err());
        assert!(parse(["--data".to_owned()]).is_err());
    }
}
