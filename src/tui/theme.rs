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
