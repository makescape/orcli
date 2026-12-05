//! What opens over the session: a list to pick from (commands, engines, models, modes,
//! languages, skills and agents), a sign-in to a provider, the diagnosis and the help. A
//! permission card is not one of them: it takes the place of the input.
use super::files;
use super::reports::CommandReport;
use super::status::StatusReport;
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PickerKind {
    Command,
    Engine,
    Model,
    /// The reasoning effort of the model, after it or with `/effort`.
    Effort,
    Speed,
    Mode,
    /// A past session to resume (`termorcli resume`).
    Session,
    Fork,
    Agents,
    /// The language of the interface.
    Lang,
    /// A skill or an agent to name in the message (`$`).
    Skill,
    /// A file or a folder of the session's folder to name in the message (`@`).
    File,
    /// What to copy from the last answer (`/copy`).
    Copy,
    /// The provider to sign in to (`/login`).
    Login,
    Review,
    ReviewBase,
    ReviewCommit,
    ReviewCustom,
}

/// The request's drafts and the current question (or the review after the last one).
#[derive(Debug, Default)]
pub struct Asking {
    pub at: usize,
    drafts: Vec<AnswerDraft>,
    pub confirm_blanks: bool,
    pub review_scroll: usize,
}

impl Asking {
    pub fn draft(&self, at: usize) -> Option<&AnswerDraft> {
        self.drafts.get(at)
    }

    pub fn draft_mut(&mut self) -> &mut AnswerDraft {
        if self.at >= self.drafts.len() {
            self.drafts.resize_with(self.at + 1, AnswerDraft::default);
        }
        &mut self.drafts[self.at]
    }
}

#[derive(Debug, Default)]
pub struct AnswerDraft {
    /// The first option is highlighted initially, but it takes an action to choose it.
    pub selected: Option<usize>,
    pub checked: Vec<usize>,
    pub other: String,
}

pub fn question_list(request: &Value) -> &[Value] {
    request["questions"].as_array().map_or(&[], Vec::as_slice)
}

impl AnswerDraft {
    pub fn answer<'a>(&'a self, question: &'a Value) -> Vec<&'a str> {
        let options = question["options"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        let selected = self.selected.unwrap_or_default().min(options.len());
        let multi = question["multiSelect"] == true;
        let mut answer: Vec<_> = options
            .iter()
            .enumerate()
            .filter(|(at, _)| {
                if multi {
                    self.checked.contains(at)
                } else {
                    self.selected.is_some() && *at == selected
                }
            })
            .filter_map(|(_, option)| option["label"].as_str())
            .collect();
        let other = self.other.trim();
        if (multi || selected == options.len()) && !other.is_empty() {
            answer.push(other);
        }
        answer
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    pub id: String,
    pub label: String,
    pub hint: String,
    pub favorite: bool,
}

impl Choice {
    pub fn new(id: &str, label: &str, hint: &str) -> Self {
        Self {
            id: id.to_owned(),
            label: label.to_owned(),
            hint: hint.to_owned(),
            favorite: false,
        }
    }
}

pub struct Picker {
    pub kind: PickerKind,
    pub title: &'static str,
    pub filter: String,
    /// Path already completed by Tab in a file menu, including its trailing slash.
    pub file_folder: String,
    pub choices: Vec<Choice>,
    pub selected: usize,
    /// What the list says when it has no choice at all; `None`: "no result".
    pub empty: Option<&'static str>,
    /// Opened from the palette: leaving it goes back there instead of closing.
    pub back: bool,
    /// Opened by a character typed in the message (`/`, `$`, `@`): a menu above the input,
    /// where that character and what follows it stay as they filter the list.
    pub inline: bool,
}

impl Picker {
    pub fn new(kind: PickerKind, title: &'static str, choices: Vec<Choice>) -> Self {
        Self {
            kind,
            title,
            filter: String::new(),
            file_folder: String::new(),
            choices,
            selected: 0,
            empty: None,
            back: false,
            inline: false,
        }
    }

    /// The choices the filter keeps: those whose label, id or hint contains it, whatever
    /// the case. A command's hint is its slash name: `/nouveau` typed whole finds it, and
    /// a name typed exactly comes first (`mode` before `modele`). A command is also found
    /// by its slash name of the other language (`nouveau` in English).
    pub fn visible(&self) -> Vec<&Choice> {
        if self.kind == PickerKind::File {
            let mut kept = self
                .choices
                .iter()
                .filter_map(|choice| {
                    let matched = files::fuzzy(&choice.id, &self.filter, &self.file_folder)?;
                    Some((choice, matched.rank))
                })
                .collect::<Vec<_>>();
            if self.filter != self.file_folder {
                kept.sort_by_key(|(_, rank)| *rank);
            }
            return kept.into_iter().map(|(choice, _)| choice).collect();
        }
        let wanted = self.filter.to_lowercase();
        let named = match self.kind {
            PickerKind::Command if !wanted.is_empty() => command_of(&wanted),
            _ => None,
        };
        let mut kept: Vec<&Choice> = self
            .choices
            .iter()
            .filter(|choice| {
                named == Some(choice.id.as_str())
                    || [&choice.label, &choice.id, &choice.hint]
                        .iter()
                        .any(|text| text.to_lowercase().contains(&wanted))
            })
            .collect();
        if !wanted.is_empty() {
            // A name typed whole first, then the names that start with what is typed, then
            // the rest (a word of a description).
            let name = |text: &str| text.trim_start_matches('/').to_lowercase();
            let rank = |choice: &&Choice| {
                let names = [name(&choice.id), name(&choice.label), name(&choice.hint)];
                if named == Some(choice.id.as_str()) || names.contains(&wanted) {
                    0
                } else if names[..2].iter().any(|name| name.starts_with(&wanted)) {
                    1
                } else {
                    2
                }
            };
            kept.sort_by_key(|choice| {
                (
                    self.kind == PickerKind::Model && !choice.favorite,
                    rank(choice),
                )
            });
        }
        kept
    }

    pub fn type_char(&mut self, ch: char) {
        self.filter.push(ch);
        self.selected = 0;
    }

    pub fn erase(&mut self) {
        self.filter.pop();
        if !self.filter.starts_with(&self.file_folder) {
            let parent = self.filter.rfind('/').map_or(0, |at| at + 1);
            self.file_folder.truncate(parent);
        }
        self.selected = 0;
    }

    pub fn step(&mut self, down: bool) {
        let count = self.visible().len();
        if count > 0 {
            self.selected = match down {
                true => (self.selected + 1) % count,
                false => (self.selected + count - 1) % count,
            };
        }
    }

    /// One row further, stopping at the ends instead of going round.
    pub fn step_within(&mut self, down: bool) {
        let count = self.visible().len();
        self.selected = match down {
            true => (self.selected + 1).min(count.saturating_sub(1)),
            false => self.selected.saturating_sub(1),
        };
    }

    pub fn chosen(&self) -> Option<Choice> {
        self.visible()
            .get(self.selected)
            .map(|choice| (*choice).clone())
    }
}

pub enum Dialog {
    Picker(Picker),
    SignIn(SignIn),
    Report(Report),
    Diff(super::diff::Viewer),
    Agent {
        id: String,
        picker: Picker,
        offset: Option<usize>,
    },
    Rename {
        task: String,
        input: super::editor::Editor,
        picker: Option<Picker>,
        error: Option<String>,
    },
    Help,
}

/// A report opened by `/doctor` or `/status`, with its current scroll position.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Report {
    /// The raw answers (`doctor::collect`); `None` while the harness is asked.
    pub answers: Option<Value>,
    pub status: Option<StatusReport>,
    pub command: Option<CommandReport>,
    /// Lines scrolled off the top; the view stops it at the end of the text.
    pub scroll: usize,
}

/// How a provider signs in from the app.
#[derive(Debug, Clone, PartialEq)]
pub enum SignInKind {
    /// Its own page in the browser (Claude, ChatGPT), opened by the harness on this
    /// machine; Claude may then give a code to paste here.
    Browser { provider: String },
    /// An API key, kept by the harness in its vault (OpenRouter).
    ApiKey {
        endpoint: String,
        endpoint_name: String,
    },
}

/// A sign-in in progress: what it waits for, what is typed, what went wrong.
#[derive(Debug, Clone, PartialEq)]
pub struct SignIn {
    pub engine: String,
    pub name: String,
    pub kind: SignInKind,
    /// The page of the sign-in, once the harness has it: to open by hand when no
    /// browser opened.
    pub url: Option<String>,
    /// The code (browser) or the key (API key) typed or pasted; a key is never shown.
    pub input: String,
    /// Why the last step failed, as the harness said it.
    pub error: Option<String>,
    /// A key is being saved: Enter waits for the answer.
    pub saving: bool,
    /// A sign-in by device code (ChatGPT on Linux): the page to open on any device and
    /// the code to type there, while the harness gives them (`harness_login_device_code`).
    pub device: Option<DeviceCode>,
    /// A device code was shown, then went: ChatGPT accepted it, the sign-in ends.
    pub device_done: bool,
    /// Which sign-in this box is (`App::sign_ins`): a device code asked for another one
    /// is not this one's.
    pub attempt: u32,
    /// The sign-in ended (`harness_login` answered): nothing more is asked for it.
    pub ended: bool,
    /// ChatGPT signs in by device code here (Linux) as far as is known: until its code
    /// comes, the box says it waits, not that a page opens in the browser.
    pub device_expected: bool,
}

/// The page and the code of a sign-in by device code.
#[derive(Debug, Clone, PartialEq)]
pub struct DeviceCode {
    pub url: String,
    pub code: String,
}

impl SignIn {
    pub fn new(engine: &str, name: &str, kind: SignInKind) -> Self {
        Self {
            engine: engine.to_owned(),
            name: name.to_owned(),
            kind,
            url: None,
            input: String::new(),
            error: None,
            saving: false,
            device: None,
            device_done: false,
            attempt: 0,
            ended: false,
            device_expected: false,
        }
    }

    /// The provider of a sign-in in the browser, as the harness names it.
    pub fn provider(&self) -> Option<&str> {
        match &self.kind {
            SignInKind::Browser { provider } => Some(provider),
            SignInKind::ApiKey { .. } => None,
        }
    }
}

/// The commands of the palette, as `(id, label, hint)`, in this order: the session, what
/// the next turn runs with, what the message may name, then the rest. The hint is the
/// slash name in the language of the interface, or the key of a command that has one.
pub fn commands() -> Vec<(&'static str, &'static str, &'static str)> {
    vec![
        (
            "new",
            tr!("New session", "Nouvelle session"),
            tr!("/new", "/nouveau"),
        ),
        (
            "resume",
            tr!("Resume a session", "Reprendre une session"),
            tr!("/resume", "/reprendre"),
        ),
        (
            "fork",
            tr!("Fork session", "Bifurquer la session"),
            tr!("/fork", "/bifurquer"),
        ),
        (
            "rename",
            tr!("Rename session", "Renommer la session"),
            tr!("/rename", "/renommer"),
        ),
        (
            "diff",
            tr!("Show task changes", "Voir les changements de la tâche"),
            "/diff",
        ),
        (
            "engine",
            tr!("Change engine", "Changer de moteur"),
            tr!("/engine", "/moteur"),
        ),
        (
            "model",
            tr!("Change model", "Changer de modèle"),
            tr!("/model", "/modele"),
        ),
        (
            "effort",
            tr!("Reasoning effort", "Effort de raisonnement"),
            "/effort",
        ),
        ("speed", tr!("Speed", "Vitesse"), tr!("/speed", "/vitesse")),
        (
            "mode",
            tr!("Permission mode", "Mode de permissions"),
            "/mode",
        ),
        (
            "plan",
            tr!("Plan / build", "Plan / construction"),
            tr!("shift+tab", "maj+tab"),
        ),
        (
            "skills",
            tr!("Skills & agents", "Compétences et agents"),
            "$",
        ),
        (
            "agents",
            tr!("Session sub-agents", "Sous-agents de la session"),
            "/agents",
        ),
        (
            "init",
            tr!(
                "Write project instructions",
                "Écrire les consignes du projet"
            ),
            "/init",
        ),
        (
            "review",
            tr!("Review changes", "Examiner les changements"),
            tr!("/review", "/revue"),
        ),
        (
            "apply",
            tr!(
                "Apply the changes to the folder",
                "Appliquer les changements au dossier"
            ),
            tr!("/apply", "/appliquer"),
        ),
        (
            "details",
            tr!("Expand or collapse tools", "Déplier ou replier les outils"),
            "ctrl+o",
        ),
        (
            "find",
            tr!("Find in session", "Chercher dans la session"),
            tr!("/find", "/chercher"),
        ),
        (
            "copy",
            tr!("Copy the last answer", "Copier la dernière réponse"),
            tr!("/copy", "/copier"),
        ),
        (
            "export",
            tr!("Export the session", "Exporter la session"),
            tr!("/export", "/exporter"),
        ),
        (
            "login",
            tr!("Sign in to a provider", "Se connecter à un fournisseur"),
            tr!("/login", "/connexion"),
        ),
        ("lang", "Language / Langue", tr!("/lang", "/langue")),
        (
            "doctor",
            tr!(
                "Diagnose the engines and the harness",
                "Diagnostiquer les moteurs et le harness"
            ),
            tr!("/doctor", "/diagnostic"),
        ),
        (
            "status",
            tr!("Session status", "État de la session"),
            tr!("/status", "/etat"),
        ),
        ("mcp", tr!("MCP servers", "Serveurs MCP"), "/mcp"),
        (
            "ps",
            tr!("Background jobs", "Tâches en arrière-plan"),
            tr!("/ps", "/taches"),
        ),
        (
            "editor",
            tr!("Open draft in editor", "Ouvrir le brouillon dans l’éditeur"),
            tr!("/editor", "/editeur"),
        ),
        (
            "help",
            tr!("Help and shortcuts", "Aide et raccourcis"),
            tr!("/help", "/aide"),
        ),
        ("quit", tr!("Quit", "Quitter"), tr!("/quit", "/quitter")),
    ]
}

/// The commands as the menu a typed `/` opens lists them: `(id, slash name, what it does)`.
/// A command the palette shows with its key is named by its id here.
pub fn slash_commands() -> Vec<(&'static str, String, &'static str)> {
    commands()
        .into_iter()
        .map(|(id, label, hint)| match hint.starts_with('/') {
            true => (id, hint.to_owned(), label),
            false => (id, format!("/{id}"), label),
        })
        .collect()
}

/// Every name a slash line may give a command, whatever the language of the interface:
/// its id (the English name) and its French name.
const SLASH_NAMES: &[(&str, &[&str])] = &[
    ("new", &["new", "nouveau"]),
    ("resume", &["resume", "reprendre"]),
    ("fork", &["fork", "bifurquer"]),
    ("rename", &["rename", "renommer"]),
    ("diff", &["diff"]),
    ("engine", &["engine", "moteur"]),
    ("login", &["login", "connexion", "signin"]),
    ("model", &["model", "modele", "modèle"]),
    ("effort", &["effort"]),
    ("speed", &["speed", "vitesse"]),
    ("mode", &["mode"]),
    ("plan", &["plan", "build", "construction"]),
    ("skills", &["skills", "competences", "compétences"]),
    ("agents", &["agents"]),
    ("init", &["init"]),
    ("review", &["review", "revue"]),
    ("apply", &["apply", "appliquer"]),
    ("details", &["details", "détails"]),
    ("find", &["find", "chercher"]),
    ("copy", &["copy", "copier"]),
    ("export", &["export", "exporter"]),
    ("lang", &["lang", "langue", "language"]),
    ("doctor", &["doctor", "diagnostic", "debug"]),
    ("status", &["status", "etat", "état"]),
    ("mcp", &["mcp"]),
    ("ps", &["ps", "taches", "tâches"]),
    ("editor", &["editor", "editeur", "éditeur"]),
    ("help", &["help", "aide"]),
    ("quit", &["quit", "quitter"]),
];

/// The permission modes, as `(id, name shown, what it does)`. The daemon's `full` is
/// shown as `yolo`, the name of the flag that asks for it.
pub fn modes() -> Vec<(&'static str, &'static str, &'static str)> {
    vec![
        (
            "ask",
            "ask",
            tr!(
                "Ask before running code",
                "Demande avant d’exécuter du code"
            ),
        ),
        (
            "auto",
            "auto",
            tr!(
                "Run without asking, always in the sandbox",
                "Exécute sans demander, toujours en sandbox"
            ),
        ),
        (
            "plan",
            "plan",
            tr!(
                "Read and plan, change nothing",
                "Lit et planifie, ne modifie rien"
            ),
        ),
        (
            "full",
            "yolo",
            tr!("Kernel out of sandbox", "Noyau hors sandbox"),
        ),
    ]
}

/// What follows a plan, as `(id, label, hint)`: the mode that builds it, or `plan` to keep
/// planning.
pub fn plan_choices() -> Vec<(&'static str, &'static str, &'static str)> {
    vec![
        (
            "ask",
            tr!("build · ask", "construire · ask"),
            tr!(
                "Accept the plan, ask before running code",
                "Accepte le plan, demande avant d’exécuter du code"
            ),
        ),
        (
            "auto",
            tr!("build · auto", "construire · auto"),
            tr!(
                "Accept the plan, run without asking, in the sandbox",
                "Accepte le plan, exécute sans demander, en sandbox"
            ),
        ),
        (
            "full",
            tr!("build · yolo", "construire · yolo"),
            tr!(
                "Accept the plan, kernel out of sandbox",
                "Accepte le plan, noyau hors sandbox"
            ),
        ),
        (
            "plan",
            tr!("keep planning", "affiner le plan"),
            tr!(
                "Stay in plan mode and type what to change",
                "Reste en mode plan et écris ce qu’il faut changer"
            ),
        ),
    ]
}

/// The keys the help lists, as `(keys, what they do)`.
pub fn help() -> Vec<(&'static str, &'static str)> {
    vec![
        (
            tr!("enter", "entrée"),
            tr!("send, or queue during a turn", "envoyer, ou mettre en file"),
        ),
        (
            tr!("ctrl+enter", "ctrl+entrée"),
            tr!(
                "interrupt the turn and send now",
                "interrompre le tour et envoyer"
            ),
        ),
        (
            tr!("↑ on an empty input", "↑ dans une saisie vide"),
            tr!(
                "edit the last queued message",
                "modifier le dernier en file"
            ),
        ),
        (
            tr!("paste an image path", "coller un chemin d’image"),
            tr!(
                "adds it to the message as [Image #N]",
                "l’ajoute au message en [Image #N]"
            ),
        ),
        (
            tr!(
                "shift+enter, alt+enter, ctrl+j",
                "maj+entrée, alt+entrée, ctrl+j"
            ),
            tr!("new line", "nouvelle ligne"),
        ),
        (
            tr!("esc", "échap"),
            tr!("interrupt the current turn", "interrompre le tour en cours"),
        ),
        (
            tr!("ctrl+p or /", "ctrl+p ou /"),
            tr!("commands", "commandes"),
        ),
        (
            tr!("shift+tab, /plan", "maj+tab, /plan"),
            tr!(
                "plan mode, or back to build",
                "mode plan, ou retour à la construction"
            ),
        ),
        (
            tr!("$ at the start of a word", "$ en début de mot"),
            tr!(
                "name a skill or an agent",
                "nommer une compétence ou un agent"
            ),
        ),
        (
            tr!("@ at the start of a word", "@ en début de mot"),
            tr!("name a file or a folder", "nommer un fichier ou un dossier"),
        ),
        (
            "ctrl+o",
            tr!("expand or collapse tools", "déplier ou replier les outils"),
        ),
        (
            tr!("ctrl+shift+o", "ctrl+maj+o"),
            tr!(
                "show the full tool output",
                "afficher toute la sortie de l’outil"
            ),
        ),
        (
            tr!("pgup, pgdn", "pg préc, pg suiv"),
            tr!("scroll the conversation", "défiler la conversation"),
        ),
        (
            tr!("ctrl+end", "ctrl+fin"),
            tr!("follow the conversation", "suivre la conversation"),
        ),
        (
            tr!("F3, /find", "F3, /chercher"),
            tr!("find in session", "chercher dans la session"),
        ),
        (
            tr!("up, down", "haut, bas"),
            tr!(
                "move in the draft or history",
                "se déplacer dans la saisie ou l’historique"
            ),
        ),
        (
            tr!("ctrl+z, ctrl+shift+z, alt+z", "ctrl+z, ctrl+maj+z, alt+z"),
            tr!("undo or redo draft edits", "annuler ou rétablir la saisie"),
        ),
        (
            "ctrl+k, ctrl+y",
            tr!(
                "cut to line end, paste it back",
                "couper jusqu’à la fin de ligne, recoller"
            ),
        ),
        (
            "ctrl+r",
            tr!("search message history", "chercher dans l’historique"),
        ),
        (
            "ctrl+t",
            tr!("cycle reasoning effort", "changer d’effort de raisonnement"),
        ),
        (
            tr!("ctrl+g or /editor", "ctrl+g ou /editeur"),
            tr!(
                "open the draft in an editor",
                "ouvrir le brouillon dans un éditeur"
            ),
        ),
        (
            "ctrl+c",
            tr!(
                "interrupt, clear the input, then twice to quit",
                "interrompre, effacer la saisie, puis deux fois pour quitter"
            ),
        ),
    ]
}

/// The command a line typed with a slash names, by its id or one of its slash names, in
/// either language.
pub fn command_of(line: &str) -> Option<&'static str> {
    let name = line.trim().trim_start_matches('/').to_lowercase();
    SLASH_NAMES
        .iter()
        .find(|(_, names)| names.contains(&name.as_str()))
        .map(|(id, _)| *id)
}

pub fn slash_parts(line: &str) -> (&str, Option<&str>) {
    match line.split_once(char::is_whitespace) {
        Some((name, args)) => (name, Some(args.trim_start())),
        None => (line, None),
    }
}

pub fn value_kind(id: &str) -> Option<PickerKind> {
    Some(match id {
        "engine" => PickerKind::Engine,
        "model" => PickerKind::Model,
        "effort" => PickerKind::Effort,
        "mode" => PickerKind::Mode,
        "lang" => PickerKind::Lang,
        _ => return None,
    })
}

/// The answers a card offers, as `(label, key, decision, scope)`: the turn and the task
/// only for a card that may be grouped.
pub fn card_answers(card: &Value) -> Vec<(&'static str, char, &'static str, &'static str)> {
    let mut answers = vec![(tr!("Allow", "Autoriser"), tr!('y', 'o'), "allow", "once")];
    if card["groupable"].as_bool().unwrap_or(false) {
        answers.push((tr!("Whole turn", "Tout le tour"), 't', "allow", "turn"));
        answers.push((tr!("Whole task", "Toute la tâche"), 'T', "allow", "task"));
    }
    answers.push((tr!("Deny", "Refuser"), 'n', "deny", "once"));
    answers
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn picker() -> Picker {
        Picker::new(
            PickerKind::Engine,
            "Moteur",
            vec![
                Choice::new("codex", "Codex", ""),
                Choice::new("claude", "Claude Code", ""),
                Choice::new("openrouter", "OpenRouter", ""),
            ],
        )
    }

    #[test]
    fn the_filter_narrows_the_list_and_the_selection_wraps_around() {
        let mut picker = picker();
        picker.step(false);
        assert_eq!(picker.chosen().unwrap().id, "openrouter");
        picker.type_char('C');
        picker.type_char('o');
        let visible: Vec<&str> = picker.visible().iter().map(|c| c.id.as_str()).collect();
        assert_eq!(visible, ["codex", "claude"]);
        picker.step(true);
        assert_eq!(picker.chosen().unwrap().id, "claude");
        picker.type_char('z');
        assert_eq!(picker.chosen(), None);
        picker.erase();
        assert_eq!(picker.chosen().unwrap().id, "codex");
    }

    #[test]
    fn a_card_reaches_the_turn_or_the_task_only_when_it_may_be_grouped() {
        let scopes = |card: Value| -> Vec<&str> {
            card_answers(&card).iter().map(|answer| answer.3).collect()
        };
        assert_eq!(
            scopes(json!({ "groupable": true })),
            ["once", "turn", "task", "once"]
        );
        assert_eq!(scopes(json!({})), ["once", "once"]);
    }

    #[test]
    fn a_slash_line_names_its_command() {
        assert_eq!(command_of("/appliquer"), Some("apply"));
        assert_eq!(command_of("/new"), Some("new"));
        assert_eq!(command_of("/details"), Some("details"));
        assert_eq!(command_of("/tmp/fichier"), None);
        assert_eq!(command_of("/langue"), Some("lang"));
        assert_eq!(command_of("/connexion"), Some("login"));
        assert_eq!(command_of("/login"), Some("login"));
    }

    #[test]
    fn every_command_answers_to_its_names_in_both_languages() {
        use crate::i18n::{with, Lang};
        for lang in [Lang::En, Lang::Fr] {
            with(lang, || {
                for (id, _, hint) in commands() {
                    if hint.starts_with('/') {
                        assert_eq!(command_of(hint), Some(id), "{hint}");
                    }
                    assert_eq!(command_of(id), Some(id));
                }
                for (alias, id) in [
                    ("/new", "new"),
                    ("/nouveau", "new"),
                    ("/resume", "resume"),
                    ("/reprendre", "resume"),
                    ("/fork", "fork"),
                    ("/bifurquer", "fork"),
                    ("/rename", "rename"),
                    ("/renommer", "rename"),
                    ("/diff", "diff"),
                    ("/apply", "apply"),
                    ("/appliquer", "apply"),
                    ("/model", "model"),
                    ("/modele", "model"),
                    ("/engine", "engine"),
                    ("/moteur", "engine"),
                    ("/help", "help"),
                    ("/aide", "help"),
                    ("/quit", "quit"),
                    ("/quitter", "quit"),
                    ("/mode", "mode"),
                    ("/speed", "speed"),
                    ("/vitesse", "speed"),
                    ("/details", "details"),
                    ("/lang", "lang"),
                    ("/doctor", "doctor"),
                    ("/diagnostic", "doctor"),
                    ("/status", "status"),
                    ("/etat", "status"),
                    ("/état", "status"),
                    ("/langue", "lang"),
                    ("/plan", "plan"),
                    ("/skills", "skills"),
                    ("/agents", "agents"),
                    ("/competences", "skills"),
                    ("/compétences", "skills"),
                    ("/init", "init"),
                    ("/review", "review"),
                    ("/revue", "review"),
                    ("/export", "export"),
                    ("/exporter", "export"),
                    ("/mcp", "mcp"),
                    ("/ps", "ps"),
                    ("/taches", "ps"),
                    ("/tâches", "ps"),
                ] {
                    assert_eq!(command_of(alias), Some(id), "{alias}");
                }
            });
        }
        let hints = |lang| with(lang, || commands().iter().map(|c| c.2).collect::<Vec<_>>());
        assert!(hints(Lang::En).contains(&"/new") && !hints(Lang::En).contains(&"/nouveau"));
        assert!(hints(Lang::Fr).contains(&"/nouveau"));
    }

    #[test]
    fn the_palette_goes_from_the_session_to_the_turn_then_the_rest() {
        let ids: Vec<&str> = commands().iter().map(|command| command.0).collect();
        assert_eq!(
            ids,
            [
                "new", "resume", "fork", "rename", "diff", "engine", "model", "effort", "speed",
                "mode", "plan", "skills", "agents", "init", "review", "apply", "details", "find",
                "copy", "export", "login", "lang", "doctor", "status", "mcp", "ps", "editor",
                "help", "quit"
            ]
        );
        let hint = |lang, id| {
            crate::i18n::with(lang, || {
                commands()
                    .into_iter()
                    .find(|command| command.0 == id)
                    .map(|command| command.2)
            })
        };
        assert_eq!(hint(crate::i18n::Lang::En, "plan"), Some("shift+tab"));
        assert_eq!(hint(crate::i18n::Lang::Fr, "skills"), Some("$"));
    }
}
