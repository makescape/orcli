//! The colours and styles of the interface. A background is never set without its
//! foreground, so a light terminal stays readable.
use ratatui::style::{Color, Modifier, Style};
use std::cell::Cell;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Palette {
    #[default]
    Dark,
    Light,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Preference {
    Auto,
    Dark,
    Light,
}

thread_local! {
    static PALETTE: Cell<Palette> = const { Cell::new(Palette::Dark) };
}

pub fn current() -> Palette {
    PALETTE.get()
}

pub fn with<R>(palette: Palette, draw: impl FnOnce() -> R) -> R {
    struct Restore(Palette);
    impl Drop for Restore {
        fn drop(&mut self) {
            PALETTE.set(self.0);
        }
    }
    let _restore = Restore(PALETTE.replace(palette));
    draw()
}

// Each semantic colour has a dark and a light value. The dark colour is the token used
// by renderers and by the pixel art. Colours read from syntax themes are already resolved.
macro_rules! palette {
    ($($name:ident: ($dr:literal, $dg:literal, $db:literal), ($lr:literal, $lg:literal, $lb:literal);)*) => {
        $(pub const $name: Color = Color::Rgb($dr, $dg, $db);)*

        pub fn color(token: Color) -> Color {
            match current() {
                Palette::Dark => token,
                Palette::Light => match token {
                    $($name => Color::Rgb($lr, $lg, $lb),)*
                    other => other,
                },
            }
        }
    };
}

palette! {
    ACCENT:    (232, 163,  61), (153,  79,   7);
    TEXT:      (226, 226, 222), ( 34,  39,  49);
    MUTED:     (138, 142, 150), ( 83,  89, 101);
    FAINT:     ( 88,  92, 100), (105, 110, 123);
    SURFACE:   ( 30,  32,  37), (236, 238, 242);
    GREEN:     (126, 190, 120), ( 41, 104,  51);
    RED:      (224, 108, 108), (163,  40,  48);
    BLUE:     (122, 172, 224), ( 34,  88, 150);
    YELLOW:   (229, 192, 123), (117,  86,   9);
    VIOLET:   (180, 142, 222), (104,  62, 157);
    SELECTION: ( 58,  74, 102), (203, 218, 241);
    SELECTED:  ( 24,  24,  24), (255, 255, 255);
    CANVAS:    ( 11,  11,  11), (249, 249, 247);
    SNOW:      (255, 255, 255), (129, 141, 153);
    DIFF_ADDED: ( 38,  51,  42), (218, 237, 220);
    DIFF_REMOVED: ( 59,  41,  46), (250, 222, 225);
}

pub fn fg(token: Color) -> Style {
    Style::new().fg(color(token))
}

pub fn terminal_fg(token: Color) -> String {
    match color(token) {
        Color::Rgb(red, green, blue) => format!("\x1b[38;2;{red};{green};{blue}m"),
        _ => String::new(),
    }
}

pub fn bold(color: Color) -> Style {
    fg(color).add_modifier(Modifier::BOLD)
}

/// Text on the raised surface of the input box, a user message or a dialog.
pub fn on_surface(token: Color) -> Style {
    fg(token).bg(color(SURFACE))
}

/// The selected row of a list or the chosen answer of a card.
pub fn selected() -> Style {
    fg(SELECTED).bg(color(ACCENT)).add_modifier(Modifier::BOLD)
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
