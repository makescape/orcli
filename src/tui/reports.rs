use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Mcp,
    Jobs,
}

impl Kind {
    pub fn title(self) -> &'static str {
        match self {
            Self::Mcp => tr!("MCP servers", "Serveurs MCP"),
            Self::Jobs => tr!("Background jobs", "Tâches en arrière-plan"),
        }
    }

    pub fn events(self) -> &'static [&'static str] {
        match self {
            Self::Mcp => &["mcp.servers", "mcp.status", "host.result"],
            Self::Jobs => &["kernel.job_started", "kernel.job_finished"],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Read {
    Catalog,
    Project,
    Journal,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CommandReport {
    pub id: u64,
    pub kind: Kind,
    pub pending: usize,
    /// The session's engine: the listing rows another engine would get are left out
    /// ([`crate::mcp::for_engine`]); while it is not resolved, none of
    /// the agents' own rows.
    pub engine: Option<String>,
    catalog: Value,
    project: Value,
    journal: Value,
    errors: Vec<String>,
}

fn rows(value: &Value) -> std::slice::Iter<'_, Value> {
    value.as_array().map_or(&[][..], Vec::as_slice).iter()
}

impl CommandReport {
    pub fn new(id: u64, kind: Kind, pending: usize) -> Self {
        Self {
            id,
            kind,
            pending,
            engine: None,
            catalog: Value::Null,
            project: Value::Null,
            journal: Value::Null,
            errors: Vec::new(),
        }
    }

    pub fn received(&mut self, read: Read, result: Result<Value, String>) {
        self.pending -= 1;
        match (read, result) {
            (Read::Catalog, Ok(catalog)) => self.catalog = catalog,
            (Read::Project, Ok(project)) => self.project = project,
            (Read::Journal, Ok(journal)) => self.journal = journal,
            (_, Err(error)) => self.errors.push(error),
        }
    }

    pub fn lines(&self) -> Vec<String> {
        if self.pending != 0 {
            return vec![tr!("asking the harness…", "interrogation du harness…").into()];
        }
        let mut lines = self.errors.clone();
        if let Some(error) = self.catalog["error"].as_str() {
            lines.push(error.to_owned());
        }
        lines.extend(match self.kind {
            Kind::Mcp => self.mcp_lines(),
            Kind::Jobs => self.job_lines(),
        });
        if lines.is_empty() {
            lines.push(
                match self.kind {
                    Kind::Mcp => tr!(
                        "no MCP server for this folder",
                        "aucun serveur MCP pour ce dossier"
                    ),
                    Kind::Jobs => tr!(
                        "no background jobs in this session",
                        "aucune tâche en arrière-plan dans cette session"
                    ),
                }
                .into(),
            );
        }
        lines
    }

    fn mcp_lines(&self) -> Vec<String> {
        let mut servers = BTreeMap::<&str, (&str, String, BTreeSet<&str>)>::new();
        let project = rows(&self.catalog["projects"]).find(|project| {
            project["project"].is_string() && project["project"] == self.project["project"]
        });
        // One agent's rows at most: of a name both agents declare, only the engine's.
        let agents = crate::mcp::Agents::Of(self.engine.as_deref().unwrap_or_default());
        let user =
            rows(&self.catalog["servers"]).filter(|server| crate::mcp::for_engine(server, agents));
        for server in user.chain(
            project
                .into_iter()
                .flat_map(|project| rows(&project["servers"])),
        ) {
            let Some(name) = server["name"].as_str() else {
                continue;
            };
            let source = server["source"].as_str().unwrap_or_default();
            let state = match server {
                server if server["disabled"] == true => tr!("disabled", "désactivé"),
                server if server["error"].is_string() || rows(&server["missing"]).len() != 0 => {
                    tr!("unavailable", "indisponible")
                }
                server if server["trusted"] == false => tr!("not trusted", "non approuvé"),
                _ => tr!("configured", "configuré"),
            }
            .to_owned();
            let tools = tool_names(&server["tools"]);
            if server["trusted"] == false {
                servers.entry(name).or_insert((source, state, tools));
            } else {
                servers.insert(name, (source, state, tools));
            }
        }
        let events = rows(&self.journal);
        if let Some(report) = events.clone().find(|event| event["kind"] == "mcp.servers") {
            let payload = &report["payload"];
            for server in rows(&payload["skipped"]) {
                if let Some(name) = server["name"].as_str().filter(|name| !name.is_empty()) {
                    if let Some((_, state, _)) = servers.get_mut(name) {
                        if *state == tr!("configured", "configuré") {
                            *state = tr!("unavailable", "indisponible").to_owned();
                        }
                    } else {
                        servers.insert(
                            name,
                            (
                                server["source"].as_str().unwrap_or_default(),
                                tr!("unavailable", "indisponible").to_owned(),
                                BTreeSet::new(),
                            ),
                        );
                    }
                }
            }
            for server in rows(&payload["servers"]) {
                if let Some(name) = server["name"].as_str() {
                    let row = servers.entry(name).or_default();
                    row.0 = server["source"].as_str().unwrap_or_default();
                    row.1 = tr!("available to this session", "disponible dans cette session")
                        .to_owned();
                    row.2.extend(tool_names(&server["tools"]));
                }
            }
        }
        // The journal is newest first. Show the latest listing and runtime state of each server:
        // its newest `mcp.status`, unless a newer `mcp.servers` listing carries its status.
        let mut listed = BTreeSet::new();
        let mut stated = BTreeSet::new();
        let mut listing_seen = false;
        for event in events {
            let payload = &event["payload"];
            if event["kind"] == "mcp.status" {
                if let Some(row) = payload["server"]
                    .as_str()
                    .filter(|name| stated.insert(*name))
                    .and_then(|name| servers.get_mut(name))
                {
                    row.1 = status_text(payload);
                }
            }
            if event["kind"] == "mcp.servers" && !std::mem::replace(&mut listing_seen, true) {
                for server in rows(&payload["servers"]) {
                    if let Some(row) = server["name"]
                        .as_str()
                        .filter(|name| {
                            server["status"]["status"].is_string() && stated.insert(*name)
                        })
                        .and_then(|name| servers.get_mut(name))
                    {
                        row.1 = status_text(&server["status"]);
                    }
                }
            }
            if event["kind"] == "host.result"
                && payload["method"] == "mcp.tools"
                && payload["ok"] == true
            {
                if let Some(result) = payload["result"].as_object() {
                    for (name, tools) in result {
                        if let Some(row) = servers
                            .get_mut(name.as_str())
                            .filter(|_| listed.insert(name))
                        {
                            row.2 = tool_names(tools);
                        }
                    }
                }
            }
        }
        let mut lines = Vec::new();
        for (name, (source, state, tools)) in servers {
            let source = if source == "user" {
                tr!("user", "utilisateur")
            } else {
                source
            };
            lines.push(if source.is_empty() {
                format!("{name} · {state}")
            } else {
                format!("{name} · {state} · {source}")
            });
            if !tools.is_empty() {
                let tools = tools.into_iter().collect::<Vec<_>>().join(", ");
                lines.push(trf!("  Tools: {tools}", "  Outils : {tools}"));
            }
        }
        lines
    }

    fn job_lines(&self) -> Vec<String> {
        let mut jobs = BTreeMap::<&str, (i64, &str, &str, Option<&str>)>::new();
        for event in rows(&self.journal).rev() {
            let payload = &event["payload"];
            let Some(id) = payload["id"].as_str() else {
                continue;
            };
            let job = jobs.entry(id).or_default();
            job.0 = event["seq"].as_i64().unwrap_or_default();
            if let Some(command) = payload["command"].as_str() {
                job.1 = command.lines().next().unwrap_or_default();
            }
            if let Some(status) = payload["status"].as_str() {
                job.2 = status;
            }
            if let Some(line) = payload["lastLine"].as_str().or_else(|| {
                payload["output"]
                    .as_str()
                    .and_then(|output| output.lines().last())
            }) {
                job.3 = Some(line);
            }
        }
        let mut jobs: Vec<_> = jobs.into_iter().collect();
        jobs.sort_by_key(|(_, (seq, _, _, _))| std::cmp::Reverse(*seq));
        let mut lines = Vec::new();
        for (id, (_, command, state, output)) in jobs {
            let state = match state {
                "" | "running" => tr!("running", "en cours"),
                "succeeded" => tr!("succeeded", "réussi"),
                "failed" => tr!("failed", "échoué"),
                "timed_out" => tr!("timed out", "délai dépassé"),
                "interrupted" => tr!("interrupted", "interrompu"),
                "cpu_limit" => tr!("CPU limit", "limite CPU"),
                "memory_limit" => tr!("memory limit", "limite mémoire"),
                state => state,
            };
            let command = if command.is_empty() { id } else { command };
            lines.push(format!("{command} · {state}"));
            if let Some(output) = output.filter(|line| !line.is_empty()) {
                lines.push(format!("  {output}"));
            }
        }
        lines
    }
}

/// A server's runtime status (an `mcp.status` payload, or a server's `status` in `mcp.servers`),
/// in the user's words.
fn status_text(status: &Value) -> String {
    match status["status"].as_str().unwrap_or_default() {
        "connected" => tr!("connected", "connecté").to_owned(),
        "pending" => match status["retryInMs"].as_u64() {
            Some(ms) => {
                let seconds = ms.div_ceil(1000);
                trf!(
                    "connecting, next try in {seconds} s",
                    "connexion en cours, nouvel essai dans {seconds} s"
                )
            }
            // Not tried yet: the next call connects it.
            None => tr!("not connected yet", "pas encore connecté").to_owned(),
        },
        "disabled" => tr!("disabled for this session", "désactivé dans cette session").to_owned(),
        "failed" => match status["error"].as_str().filter(|error| !error.is_empty()) {
            Some(error) => trf!("failed: {error}", "échec : {error}"),
            None => tr!("failed", "échec").to_owned(),
        },
        "needs_auth" => tr!("sign-in needed", "connexion requise").to_owned(),
        status => status.to_owned(),
    }
}

fn tool_names(tools: &Value) -> BTreeSet<&str> {
    rows(tools)
        .filter_map(|tool| tool.as_str().or_else(|| tool["name"].as_str()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn mcp_combines_the_folders_declarations_with_journaled_tool_names() {
        let mut report = CommandReport::new(1, Kind::Mcp, 3);
        report.received(Read::Catalog, Ok(json!({
            "servers": [{ "name": "disabled", "source": "user", "disabled": true }],
            "projects": [
                { "project": "one", "servers": [{ "name": "docs", "source": ".mcp.json", "trusted": true }] },
                { "project": "two", "servers": [{ "name": "unrelated" }] }
            ]
        })));
        report.received(Read::Project, Ok(json!({ "project": "one" })));
        report.received(Read::Journal, Ok(json!([
            { "kind": "host.result", "payload": { "method": "mcp.tools", "ok": true,
                "result": { "docs": [{ "name": "search", "inputSchema": "omitted" }] } } },
            { "kind": "mcp.servers", "payload": { "servers": [{ "name": "docs", "source": ".mcp.json" }] } }
        ])));
        assert_eq!(
            report.lines(),
            [
                "disabled · désactivé · utilisateur",
                "docs · disponible dans cette session · .mcp.json",
                "  Outils : search",
            ]
        );
    }

    #[test]
    fn mcp_shows_the_newest_status_of_each_server() {
        let mut report = CommandReport::new(1, Kind::Mcp, 1);
        let status = |server: &str, payload: Value| {
            let mut payload = payload;
            payload["server"] = json!(server);
            json!({ "kind": "mcp.status", "payload": payload })
        };
        report.received(
            Read::Journal,
            Ok(json!([
                status("a", json!({ "status": "connected" })),
                status("b", json!({ "status": "pending", "retryInMs": 4000 })),
                status("c", json!({ "status": "disabled" })),
                status("d", json!({ "status": "failed", "error": "spawn npx ENOENT" })),
                status("e", json!({ "status": "needs_auth", "error": "401" })),
                { "kind": "mcp.servers", "payload": { "servers": [
                    { "name": "a", "status": { "status": "pending" } }, { "name": "b" }, { "name": "c" },
                    { "name": "d" }, { "name": "e" }, { "name": "f", "status": { "status": "failed", "error": "unreachable" } }
                ] } },
                status("a", json!({ "status": "failed", "error": "older" })),
                status("f", json!({ "status": "connected" }))
            ])),
        );
        assert_eq!(
            report.lines(),
            [
                "a · connecté",
                "b · connexion en cours, nouvel essai dans 4 s",
                "c · désactivé dans cette session",
                "d · échec : spawn npx ENOENT",
                "e · connexion requise",
                "f · échec : unreachable",
            ]
        );
        assert_eq!(
            crate::i18n::with(crate::i18n::Lang::En, || report.lines())[..5],
            [
                "a · connected",
                "b · connecting, next try in 4 s",
                "c · disabled for this session",
                "d · failed: spawn npx ENOENT",
                "e · sign-in needed",
            ]
        );
    }

    /// Of a name Claude's and Codex's files both declare, the report shows the session
    /// engine's row only, its state and its source, never merged with the other's; an
    /// agent's row of the other engine is left out; `pending` is a server not tried yet.
    #[test]
    fn mcp_shows_the_engine_row_of_a_name_two_agents_declare() {
        let catalog = json!({ "servers": [
            { "name": "encephalon", "source": "claude" },
            { "name": "encephalon", "source": "codex", "error": "unreadable" },
            { "name": "expo", "source": "codex", "disabled": true },
            { "name": "opentrack", "source": "opencode" },
        ] });
        let report = |engine: &str, journal: Value| {
            let mut report = CommandReport::new(1, Kind::Mcp, 3);
            report.engine = Some(engine.to_owned());
            report.received(Read::Catalog, Ok(catalog.clone()));
            report.received(Read::Project, Ok(json!({})));
            report.received(Read::Journal, Ok(journal));
            report.lines()
        };
        assert_eq!(
            report("claude", json!([])),
            [
                "encephalon · configuré · claude",
                "opentrack · configuré · opencode"
            ]
        );
        assert_eq!(
            report("codex", json!([])),
            [
                "encephalon · indisponible · codex",
                "expo · désactivé · codex",
                "opentrack · configuré · opencode"
            ]
        );
        let pending = json!([{ "kind": "mcp.status",
            "payload": { "server": "encephalon", "status": "pending" } }]);
        assert_eq!(
            report("claude", pending.clone())[0],
            "encephalon · pas encore connecté · claude"
        );
        let english = crate::i18n::with(crate::i18n::Lang::En, || report("claude", pending));
        assert_eq!(english[0], "encephalon · not connected yet · claude");
        // An engine not resolved yet: no agent's own rows, never both agents' at once.
        assert_eq!(report("", json!([])), ["opentrack · configuré · opencode"]);
    }

    #[test]
    fn jobs_join_completion_to_the_command_and_keep_the_last_available_line() {
        let mut report = CommandReport::new(1, Kind::Jobs, 1);
        report.received(Read::Journal, Ok(json!([
            { "seq": 5, "kind": "kernel.job_finished", "payload": { "id": "job-1", "status": "succeeded", "output": "one\ntwo\n" } },
            { "seq": 3, "kind": "kernel.job_started", "payload": { "id": "job-2", "command": "git status" } },
            { "seq": 2, "kind": "kernel.job_started", "payload": { "id": "job-1", "command": "cargo test" } }
        ])));
        assert_eq!(
            report.lines(),
            ["cargo test · réussi", "  two", "git status · en cours"]
        );
    }
}
