//! The session, quota windows and historical usage shown by /status.
use super::{activity, app::App, sessions};
use serde_json::Value;
use std::collections::BTreeMap;

pub const SLOT_MS: i64 = 15 * 60_000;
pub const DAY_MS: i64 = 24 * 60 * 60_000;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StatusRead {
    Account,
    Usage,
    Journal,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct StatusReport {
    pub id: u64,
    pub pending: usize,
    pub account: Value,
    pub usage: Value,
    pub journal: Value,
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value[key].as_str().filter(|text| !text.is_empty())
}

fn section(lines: &mut Vec<String>, title: &str, rows: Vec<String>) {
    if !rows.is_empty() {
        if !lines.is_empty() {
            lines.push(String::new());
        }
        lines.push(title.to_owned());
        lines.extend(rows);
    }
}

fn named_rows<const N: usize>(entries: [(&str, Option<String>); N]) -> Vec<String> {
    entries
        .into_iter()
        .filter_map(|(label, value)| Some(format!("  {label}  {}", value?)))
        .collect()
}

fn reset(at: i64, now: i64) -> String {
    if at <= now {
        let ago = sessions::ago(at, now);
        return trf!("reset {ago}", "réinitialisé {ago}");
    }
    let minutes = at.saturating_sub(now).saturating_add(59_999) / 60_000;
    let (hours, minutes) = (minutes / 60, minutes % 60);
    if hours == 0 {
        trf!(
            "reset in {minutes} min",
            "réinitialisation dans {minutes} min"
        )
    } else {
        trf!(
            "reset in {hours} h {minutes:02} min",
            "réinitialisation dans {hours} h {minutes:02} min"
        )
    }
}

fn account_rows(account: &Value, limit: Option<&str>, now: i64) -> Vec<String> {
    let identity = |field| text(account, field).map(str::to_owned);
    let mut rows = named_rows([
        (
            tr!("Account", "Compte"),
            identity("email").or_else(|| identity("account")),
        ),
        (
            tr!("Organization", "Organisation"),
            identity("organization"),
        ),
        (tr!("Plan", "Abonnement"), identity("plan")),
        (
            tr!("Latest limit notice", "Dernier avis de quota"),
            limit.map(str::to_owned),
        ),
    ]);
    if let Some(note) = identity("note") {
        rows.push(format!("  {note}"));
    }
    let mut windows = Vec::new();
    for window in account["windows"].as_array().into_iter().flatten() {
        let Some(name) = text(window, "limit").or_else(|| text(window, "id")) else {
            continue;
        };
        let at = window["resetsAtMs"].as_i64();
        let left = window["used"]
            .as_f64()
            .filter(|_| at.is_none_or(|at| at > now))
            .map(|used| {
                let left = (100.0 - used).clamp(0.0, 100.0);
                trf!("{left:.0}% left", "{left:.0} % restants")
            });
        let details = [left, at.map(|at| reset(at, now))]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>();
        if !details.is_empty() {
            windows.push(format!("  {name}  {}", details.join(" · ")));
        }
    }
    if !windows.is_empty() && account["live"] == false {
        if let Some(observed) = account["observedAtMs"].as_i64() {
            let ago = sessions::ago(observed, now);
            rows.push(trf!("  Quotas observed {ago}", "  Quotas relevés {ago}"));
        }
    }
    rows.extend(windows);
    rows
}

fn usage_rows(usage: &Value, days: i64) -> Vec<String> {
    let Some(until) = usage["untilMs"].as_i64() else {
        return Vec::new();
    };
    let from = until.saturating_sub(days * DAY_MS);
    let mut totals: BTreeMap<(&str, Option<&str>), (u64, u64)> = BTreeMap::new();
    for bucket in usage["buckets"].as_array().into_iter().flatten() {
        let (Some(slot), Some(provider), Some(input), Some(output)) = (
            bucket["slotStartMs"].as_i64(),
            text(bucket, "provider"),
            bucket["input"].as_u64(),
            bucket["output"].as_u64(),
        ) else {
            continue;
        };
        if !(from..until).contains(&slot) {
            continue;
        }
        // The daemon separates cached prompt tokens from the uncached input.
        let Some(input) = ["cacheRead", "cacheWrite", "cacheWriteLong"]
            .into_iter()
            .try_fold(input, |input, field| {
                bucket[field]
                    .as_u64()
                    .map(|cached| input.saturating_add(cached))
            })
        else {
            continue;
        };
        let model = text(bucket, "model");
        for key in [(provider, None)]
            .into_iter()
            .chain(model.map(|model| (provider, Some(model))))
        {
            let total = totals.entry(key).or_default();
            total.0 = total.0.saturating_add(input);
            total.1 = total.1.saturating_add(output);
        }
    }
    totals
        .into_iter()
        .map(|((provider, model), (input, output))| {
            let (input, output) = (activity::count(input), activity::count(output));
            let label =
                model.map_or_else(|| format!("  {provider}"), |model| format!("    {model}"));
            trf!(
                "{label}  {input} input tokens · {output} output tokens",
                "{label}  {input} jetons entrants · {output} jetons sortants"
            )
        })
        .collect()
}

impl StatusReport {
    pub fn lines(&self, app: &App, now: i64) -> Vec<String> {
        let [model, effort, speed] = app.status_selection(&self.journal);
        let placement = match app.settings.placement.as_deref() {
            Some("worktree") => Some(tr!("isolated worktree", "worktree isolé")),
            Some("folder") => Some(tr!("in the folder itself", "dans le dossier lui-même")),
            other => other,
        };
        let mode = if app.settings.mode == "full" {
            "yolo"
        } else {
            &app.settings.mode
        };
        let mut lines = Vec::new();
        section(
            &mut lines,
            tr!("Session", "Session"),
            named_rows([
                (
                    tr!("Engine", "Moteur"),
                    app.settings.engine.as_ref().map(|_| app.engine_name()),
                ),
                (tr!("Model", "Modèle"), model),
                (tr!("Effort", "Effort"), effort),
                (tr!("Speed", "Vitesse"), speed),
                (tr!("Mode", "Mode"), Some(mode.to_owned())),
                (
                    tr!("Folder", "Dossier"),
                    Some(app.settings.folder.display().to_string()),
                ),
                (
                    tr!("Placement", "Emplacement"),
                    placement.map(str::to_owned),
                ),
            ]),
        );
        section(
            &mut lines,
            tr!("Context", "Contexte"),
            named_rows([
                (
                    tr!("Tokens", "Jetons"),
                    app.activity.tokens.map(activity::count),
                ),
                (
                    tr!("Used", "Utilisé"),
                    app.activity
                        .percent()
                        .map(|used| trf!("{used}%", "{used} %")),
                ),
                (
                    tr!("Capacity", "Capacité"),
                    app.activity.window.map(activity::count),
                ),
            ]),
        );
        let limit = app.transcript.limit.as_deref();
        section(
            &mut lines,
            tr!("Account and quotas", "Compte et quotas"),
            account_rows(&self.account, limit, now),
        );
        for (days, title) in [
            (
                1,
                tr!("Usage · last 24 hours", "Usage · dernières 24 heures"),
            ),
            (7, tr!("Usage · last 7 days", "Usage · 7 derniers jours")),
            (30, tr!("Usage · last 30 days", "Usage · 30 derniers jours")),
        ] {
            section(&mut lines, title, usage_rows(&self.usage, days));
        }
        if self.pending > 0 {
            lines.push(String::new());
            lines.push(tr!("asking the harness…", "interrogation du harness…").to_owned());
        }
        lines
    }
}
