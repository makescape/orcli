//! The colours and styles of the interface. A background is never set without its
//! foreground, so a light terminal stays readable.
use ratatui::style::{Color, Modifier, Style};

pub const ACCENT: Color = Color::Rgb(232, 163, 61);
pub const TEXT: Color = Color::Rgb(226, 226, 222);
pub const MUTED: Color = Color::Rgb(138, 142, 150);
pub const FAINT: Color = Color::Rgb(88, 92, 100);
pub const SURFACE: Color = Color::Rgb(30, 32, 37);
pub const GREEN: Color = Color::Rgb(126, 190, 120);
pub const RED: Color = Color::Rgb(224, 108, 108);
pub const BLUE: Color = Color::Rgb(122, 172, 224);
/// A session waiting for the user's answer; a context window filling up.
pub const YELLOW: Color = Color::Rgb(229, 192, 123);
/// OpenCode's colour.
pub const VIOLET: Color = Color::Rgb(180, 142, 222);
/// The background of a chip of the input (an image, a `$name`), under `BLUE`.
pub const CHIP: Color = Color::Rgb(38, 50, 70);
/// The background of text selected with the mouse.
pub const SELECTION: Color = Color::Rgb(58, 74, 102);

pub fn fg(color: Color) -> Style {
    Style::new().fg(color)
}

pub fn bold(color: Color) -> Style {
    fg(color).add_modifier(Modifier::BOLD)
}

/// Text on the raised surface of the input box, a user message or a dialog.
pub fn on_surface(color: Color) -> Style {
    Style::new().fg(color).bg(SURFACE)
}

/// The selected row of a list or the chosen answer of a card.
pub fn selected() -> Style {
    Style::new()
        .fg(Color::Rgb(24, 24, 24))
        .bg(ACCENT)
        .add_modifier(Modifier::BOLD)
}

/// The family of an engine, read from its id or its name: its colour and the word for
/// what its model does before it answers.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Family {
    Codex,
    Claude,
    /// Grok, xAI, OpenRouter: their web steps stand out.
    Grok,
    OpenCode,
    #[default]
    Other,
}

impl Family {
    pub fn of(id: &str, name: &str) -> Self {
        let both = format!("{id} {name}").to_ascii_lowercase();
        let has = |words: &[&str]| words.iter().any(|word| both.contains(word));
        if has(&["opencode"]) {
            Self::OpenCode
        } else if has(&["codex", "openai", "gpt"]) {
            Self::Codex
        } else if has(&["claude", "anthropic"]) {
            Self::Claude
        } else if has(&["grok", "xai", "openrouter"]) {
            Self::Grok
        } else {
            Self::Other
        }
    }

    pub fn color(self) -> Color {
        match self {
            Self::Codex => GREEN,
            Self::Claude | Self::Other => ACCENT,
            Self::Grok => BLUE,
            Self::OpenCode => VIOLET,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_engine_s_family_is_read_from_its_id_or_its_name() {
        assert_eq!(Family::of("codex", "Codex"), Family::Codex);
        assert_eq!(Family::of("claude", "Claude Code"), Family::Claude);
        assert_eq!(Family::of("x", "Grok 5"), Family::Grok);
        assert_eq!(Family::of("openrouter", ""), Family::Grok);
        assert_eq!(Family::of("opencode", "OpenCode"), Family::OpenCode);
        assert_eq!(Family::of("mystery", ""), Family::Other);
        assert_eq!(Family::Codex.color(), GREEN);
        assert_eq!(Family::Claude.color(), ACCENT);
        assert_eq!(Family::Grok.color(), BLUE);
        assert_eq!(Family::OpenCode.color(), VIOLET);
        assert_eq!(Family::Other.color(), ACCENT);
    }
}
