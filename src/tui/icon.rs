//! termorcli's bot, drawn in the terminal from `assets/bot-pixel.svg`: a 16 × 16 pixel grid
//! of `<rect>`s, two pixels a cell with `▀` (its top in the foreground, its bottom in the
//! background). The SVG is the one source: change the drawing there.
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

const SVG: &str = include_str!("../../assets/bot-pixel.svg");
pub const SIZE: usize = 16;
/// Terminal rows the icon takes: two pixels a row.
pub const ROWS: u16 = (SIZE / 2) as u16;

type Grid = [[Option<Color>; SIZE]; SIZE];

/// The value of `name="…"` in a tag.
fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let start = tag.find(&format!(" {name}=\""))? + name.len() + 3;
    let length = tag[start..].find('"')?;
    Some(&tag[start..start + length])
}

/// `#RRGGBB`, or `#RGB`.
fn color(text: &str) -> Option<Color> {
    let hex = text.trim().strip_prefix('#')?;
    let digits: Vec<u8> = match hex.len() {
        6 => (0..3)
            .map(|at| u8::from_str_radix(&hex[at * 2..at * 2 + 2], 16).ok())
            .collect::<Option<_>>()?,
        3 => hex
            .chars()
            .map(|digit| {
                u8::from_str_radix(&digit.to_string(), 16)
                    .ok()
                    .map(|v| v * 17)
            })
            .collect::<Option<_>>()?,
        _ => return None,
    };
    Some(Color::Rgb(digits[0], digits[1], digits[2]))
}

/// The pixels of an SVG made of 1 × 1 `<rect>`s; a rect out of the grid is left out.
pub fn grid(svg: &str) -> Grid {
    let mut grid = [[None; SIZE]; SIZE];
    for tag in svg.split("<rect").skip(1) {
        let tag = format!(" {}", tag.split('>').next().unwrap_or_default());
        let number =
            |name| attribute(&tag, name).and_then(|value| value.trim().parse::<f32>().ok());
        let (Some(x), Some(y)) = (number("x"), number("y")) else {
            continue;
        };
        let (width, height) = (
            number("width").unwrap_or(1.0),
            number("height").unwrap_or(1.0),
        );
        let Some(fill) = attribute(&tag, "fill").and_then(color) else {
            continue;
        };
        let (columns, rows) = (
            x as usize..(x + width) as usize,
            y as usize..(y + height) as usize,
        );
        for pixels in grid.iter_mut().take(rows.end).skip(rows.start) {
            for pixel in pixels.iter_mut().take(columns.end).skip(columns.start) {
                *pixel = Some(fill);
            }
        }
    }
    grid
}

/// The icon as [`ROWS`] lines of [`SIZE`] cells; an empty pixel shows the terminal.
pub fn lines() -> Vec<Line<'static>> {
    let grid = grid(SVG);
    (0..SIZE)
        .step_by(2)
        .map(|row| {
            let spans = (0..SIZE).map(|column| {
                let (top, bottom) = (grid[row][column], grid[row + 1][column]);
                match (top, bottom) {
                    (None, None) => Span::raw(" "),
                    (Some(top), None) => Span::styled("▀", Style::new().fg(top)),
                    (None, Some(bottom)) => Span::styled("▄", Style::new().fg(bottom)),
                    (Some(top), Some(bottom)) => Span::styled("▀", Style::new().fg(top).bg(bottom)),
                }
            });
            Line::from(spans.collect::<Vec<_>>())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rects_become_pixels_two_a_row() {
        let svg = r##"<svg viewBox="0 0 16 16"><rect x="1" y="0" width="1" height="1" fill="#E8A33D"/>
            <rect y="1" x="1" width="2" height="1" fill="#fff"/><rect x="20" y="0" fill="#000"/></svg>"##;
        let grid = grid(svg);
        assert_eq!(grid[0][1], Some(Color::Rgb(232, 163, 61)));
        assert_eq!(grid[1][1], Some(Color::Rgb(255, 255, 255)));
        assert_eq!(grid[1][2], Some(Color::Rgb(255, 255, 255)));
        assert_eq!(grid[0][0], None);
    }

    #[test]
    fn the_bot_of_the_assets_is_drawn_whole() {
        let grid = grid(SVG);
        let pixels = grid
            .iter()
            .flatten()
            .filter(|pixel| pixel.is_some())
            .count();
        assert!(pixels > 40, "only {pixels} pixels in assets/bot-pixel.svg");
        let lines = lines();
        assert_eq!(lines.len(), usize::from(ROWS));
        assert!(lines.iter().all(|line| line.width() == SIZE));
    }
}
