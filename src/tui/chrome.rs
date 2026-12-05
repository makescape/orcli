//! Terminal-side settings and effects.
use std::io::{self, Write};
use std::time::Duration;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    pub alerts: Option<Alerts>,
    pub terminal_title: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Alerts {
    Desktop,
    Bell,
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Alert {
    Done,
    Failed,
    Permission,
    Question,
    Plan,
}

pub fn unfocused(focus: Option<bool>, turn: Option<Duration>) -> bool {
    match focus {
        Some(focused) => !focused,
        None => turn.is_some_and(|elapsed| elapsed >= Duration::from_secs(5)),
    }
}

pub fn safe_text(text: &str) -> String {
    text.chars()
        .filter(|ch| !ch.is_control())
        .take(120)
        .collect()
}

#[derive(Default)]
pub struct TabTitle {
    current: Option<String>,
}

impl TabTitle {
    pub fn update(&mut self, title: Option<&str>, waiting: bool) {
        let next = tab_title(title, waiting);
        if self.current.as_ref() == Some(&next) {
            return;
        }
        let mut out = io::stdout().lock();
        if self.current.is_none() {
            // Save both the icon and window title before the first change.
            let _ = out.write_all(b"\x1b[22;0t");
        }
        let _ = write!(out, "\x1b]0;{next}\x1b\\");
        let _ = out.flush();
        self.current = Some(next);
    }

    pub fn restore(&mut self) {
        if self.current.take().is_some() {
            let mut out = io::stdout().lock();
            let _ = out.write_all(b"\x1b[23;0t");
            let _ = out.flush();
        }
    }
}

impl Drop for TabTitle {
    fn drop(&mut self) {
        self.restore();
    }
}

fn tab_title(title: Option<&str>, waiting: bool) -> String {
    let prefix = if waiting { "! " } else { "" };
    match title.map(safe_text).filter(|title| !title.is_empty()) {
        Some(title) => format!("{prefix}termorcli · {title}"),
        None => format!("{prefix}termorcli"),
    }
}

pub fn write_alert(
    out: &mut impl Write,
    setting: Option<Alerts>,
    title: &str,
    alert: Alert,
) -> io::Result<()> {
    match setting.unwrap_or(Alerts::Desktop) {
        Alerts::Off => return Ok(()),
        Alerts::Bell => out.write_all(b"\x07")?,
        Alerts::Desktop => {
            let title = if title.is_empty() { "termorcli" } else { title };
            let message = match alert {
                Alert::Done => tr!("Turn complete", "Tour terminé"),
                Alert::Failed => tr!("Turn failed", "Échec du tour"),
                Alert::Permission => tr!("Permission requested", "Permission demandée"),
                Alert::Question => tr!("Answer requested", "Réponse demandée"),
                Alert::Plan => tr!("Plan ready for a decision", "Plan prêt pour une décision"),
            };
            if matches!(
                std::env::var("TERM_PROGRAM").as_deref(),
                Ok("WezTerm" | "foot")
            ) || std::env::var_os("VTE_VERSION").is_some()
            {
                // Semicolons separate title and message in OSC 777.
                let title = title.replace(';', " ");
                write!(out, "\x07\x1b]777;notify;{title};{message}\x1b\\")?;
            } else {
                write!(out, "\x07\x1b]9;{title}: {message}\x1b\\")?;
            }
        }
    }
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focus_events_take_precedence_over_the_turn_duration() {
        let short = Some(Duration::from_secs(1));
        let long = Some(Duration::from_secs(5));
        assert!(!unfocused(Some(true), long));
        assert!(unfocused(Some(false), short));
        assert!(!unfocused(None, short));
        assert!(unfocused(None, long));
    }

    #[test]
    fn bell_only_and_off_emit_no_notification_sequence() {
        let mut bytes = Vec::new();
        write_alert(&mut bytes, Some(Alerts::Off), "hello", Alert::Done).unwrap();
        assert!(bytes.is_empty());
        write_alert(&mut bytes, Some(Alerts::Bell), "hello", Alert::Done).unwrap();
        assert_eq!(bytes, b"\x07");
    }

    #[test]
    fn tab_title_marks_an_answer_and_strips_terminal_commands() {
        assert_eq!(tab_title(None, false), "termorcli");
        assert_eq!(tab_title(Some("a\x07b\x1b"), true), "! termorcli · ab");
    }
}
