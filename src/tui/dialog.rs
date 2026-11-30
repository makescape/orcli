//! What opens over the session: a list to pick from (commands, engines, models, modes)
//! and the help. A permission card is not one of them: it takes the place of the input.
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PickerKind {
    Command,
    Engine,
    Model,
    Mode,
    /// A past session to resume (`codecli resume`).
    Session,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    pub id: String,
    pub label: String,
    pub hint: String,
}

impl Choice {
    pub fn new(id: &str, label: &str, hint: &str) -> Self {
        Self {
            id: id.to_owned(),
            label: label.to_owned(),
            hint: hint.to_owned(),
        }
    }
}

pub struct Picker {
    pub kind: PickerKind,
    pub title: &'static str,
    pub filter: String,
    pub choices: Vec<Choice>,
    pub selected: usize,
}

impl Picker {
    pub fn new(kind: PickerKind, title: &'static str, choices: Vec<Choice>) -> Self {
        Self {
            kind,
            title,
            filter: String::new(),
            choices,
            selected: 0,
        }
    }

    /// The choices the filter keeps: those whose label, id or hint contains it, whatever
    /// the case. A command's hint is its slash name: `/nouveau` typed whole finds it, and
    /// a name typed exactly comes first (`mode` before `modele`).
    pub fn visible(&self) -> Vec<&Choice> {
        let wanted = self.filter.to_lowercase();
        let mut kept: Vec<&Choice> = self
            .choices
            .iter()
            .filter(|choice| {
                [&choice.label, &choice.id, &choice.hint]
                    .iter()
                    .any(|text| text.to_lowercase().contains(&wanted))
            })
            .collect();
        if !wanted.is_empty() {
            let exact = |choice: &&Choice| {
                choice.id.to_lowercase() == wanted
                    || choice.hint.trim_start_matches('/').to_lowercase() == wanted
            };
            kept.sort_by_key(|choice| !exact(choice));
        }
        kept
    }

    pub fn type_char(&mut self, ch: char) {
        self.filter.push(ch);
        self.selected = 0;
    }

    pub fn erase(&mut self) {
        self.filter.pop();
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
    Help,
}

pub const COMMANDS: &[(&str, &str, &str)] = &[
    ("new", "Nouvelle session", "/nouveau"),
    ("engine", "Changer de moteur", "/moteur"),
    ("model", "Changer de modèle", "/modele"),
    ("mode", "Mode de permissions", "/mode"),
    ("resume", "Reprendre une session", "/reprendre"),
    (
        "apply",
        "Appliquer les changements au dossier",
        "/appliquer",
    ),
    ("details", "Déplier ou replier les outils", "ctrl+o"),
    ("help", "Aide et raccourcis", "/aide"),
    ("quit", "Quitter", "/quitter"),
];

pub const MODES: &[(&str, &str)] = &[
    ("ask", "Demande avant d’exécuter du code"),
    ("auto", "Exécute sans demander, toujours en sandbox"),
    ("plan", "Lit et planifie, ne modifie rien"),
    ("full", "Sans carte ni sandbox, avec tes droits (--yolo)"),
];

pub const HELP: &[(&str, &str)] = &[
    ("entrée", "envoyer le message"),
    (
        "coller un chemin d’image",
        "l’ajoute au message en [Image #N]",
    ),
    ("maj+entrée, alt+entrée, ctrl+j", "nouvelle ligne"),
    ("échap", "interrompre le tour en cours"),
    ("ctrl+p ou /", "commandes"),
    ("ctrl+o", "déplier ou replier les outils"),
    ("pg préc, pg suiv", "défiler la conversation"),
    ("haut, bas", "messages précédents"),
    ("ctrl+c", "interrompre, effacer la saisie, puis quitter"),
];

/// The command a line typed with a slash names, by its hint or its id.
pub fn command_of(line: &str) -> Option<&'static str> {
    let name = line.trim().trim_start_matches('/');
    COMMANDS
        .iter()
        .find(|(id, _, hint)| *id == name || hint.trim_start_matches('/') == name)
        .map(|(id, _, _)| *id)
}

/// The answers a card offers, as `(label, key, decision, scope)`: the turn and the task
/// only for a card that may be grouped.
pub fn card_answers(card: &Value) -> Vec<(&'static str, char, &'static str, &'static str)> {
    let mut answers = vec![("Autoriser", 'o', "allow", "once")];
    if card["groupable"].as_bool().unwrap_or(false) {
        answers.push(("Tout le tour", 't', "allow", "turn"));
        answers.push(("Toute la tâche", 'T', "allow", "task"));
    }
    answers.push(("Refuser", 'n', "deny", "once"));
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
    }
}
