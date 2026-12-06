//! Bloub (github.com/jeremy-prt/bloub, MIT) in its `orbit` state, drawn in the terminal from
//! `assets/bloub-orbit.bin`: frames of a 32 × 32 pixel grid, two pixels a cell with `▀` (its
//! top in the foreground, its bottom in the background). `tools/bloub/render.ts` makes the
//! file from Bloub's own engine: change the script, not the frames.
use super::theme::{self, Palette};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use std::time::Duration;

const FRAMES_DATA: &[u8] = include_bytes!("../../assets/bloub-orbit.bin");
pub const SIZE: usize = 32;
/// Terminal rows the icon takes: two pixels a row.
pub const ROWS: u16 = (SIZE / 2) as u16;
const FRAMES: usize = 60;
/// The time a frame shows: 20 a second, as Bloub's GIF export.
pub const FRAME: Duration = Duration::from_millis(50);
/// The frame shown with reduced motion: the ball, its eyes and its rings.
const STILL: usize = 54;

/// The pixel at `x`, `y` of a frame: a big-endian RGB565 value, 0 where the terminal shows.
/// The frames of the dark palette come first, then those of the light one.
fn pixel(palette: Palette, frame: usize, x: usize, y: usize) -> Option<Color> {
    let set = match palette {
        Palette::Dark => 0,
        Palette::Light => 1,
    };
    let at = (((set * FRAMES + frame) * SIZE + y) * SIZE + x) * 2;
    let value = u16::from_be_bytes([FRAMES_DATA[at], FRAMES_DATA[at + 1]]);
    if value == 0 {
        return None;
    }
    // Each channel widened back to 8 bits, its high bits repeated in the low ones.
    let (r, g, b) = (value >> 11, (value >> 5) & 0x3f, value & 0x1f);
    Some(Color::Rgb(
        (r << 3 | r >> 2) as u8,
        (g << 2 | g >> 4) as u8,
        (b << 3 | b >> 2) as u8,
    ))
}

/// The frame due now, `since` the epoch: the loop runs on the clock, so no state keeps it.
fn frame_at(since: Duration, moving: bool) -> usize {
    match moving {
        true => (since.as_millis() / FRAME.as_millis()) as usize % FRAMES,
        false => STILL,
    }
}

/// Bloub as [`ROWS`] lines of [`SIZE`] cells, in the current palette: the frame due now, or
/// the still one when `moving` is false.
pub fn lines(moving: bool) -> Vec<Line<'static>> {
    let since = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    lines_of(theme::current(), frame_at(since, moving))
}

fn lines_of(palette: Palette, frame: usize) -> Vec<Line<'static>> {
    // Bloub's own colours: not theme tokens, so they are set as they are.
    (0..SIZE)
        .step_by(2)
        .map(|row| {
            let spans = (0..SIZE).map(|column| {
                let top = pixel(palette, frame, column, row);
                let bottom = pixel(palette, frame, column, row + 1);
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
    fn the_file_holds_every_frame_of_both_palettes() {
        assert_eq!(FRAMES_DATA.len(), 2 * FRAMES * SIZE * SIZE * 2);
        for palette in [Palette::Dark, Palette::Light] {
            for frame in [0, STILL, FRAMES - 1] {
                let lines = lines_of(palette, frame);
                assert_eq!(lines.len(), usize::from(ROWS));
                assert!(lines.iter().all(|line| line.width() == SIZE));
            }
        }
    }

    /// The body is cream on a dark terminal and ink on a light one, and its eyes are holes.
    #[test]
    fn the_still_bloub_has_its_body_and_its_eyes() {
        let pixels = |palette| {
            (0..SIZE * SIZE)
                .filter_map(|at| pixel(palette, STILL, at % SIZE, at / SIZE))
                .collect::<Vec<_>>()
        };
        let cream = Color::Rgb(255, 251, 255);
        let ink = Color::Rgb(8, 8, 8);
        let count = |pixels: &[Color], colour| pixels.iter().filter(|p| **p == colour).count();
        assert!(count(&pixels(Palette::Dark), cream) > 200);
        assert!(count(&pixels(Palette::Light), ink) > 200);
        // Down the middle of the body, at least one pixel is an eye: empty.
        let center = SIZE / 2;
        assert!((center - 6..center + 6)
            .flat_map(|y| (center - 4..center + 8).map(move |x| (x, y)))
            .any(|(x, y)| pixel(Palette::Dark, STILL, x, y).is_none()));
    }

    #[test]
    fn the_loop_follows_the_clock_and_reduced_motion_stands_still() {
        assert_eq!(frame_at(Duration::from_millis(0), true), 0);
        assert_eq!(frame_at(Duration::from_millis(149), true), 2);
        assert_eq!(frame_at(FRAME * 61, true), 1);
        assert_eq!(frame_at(FRAME * 7, false), STILL);
    }
}
