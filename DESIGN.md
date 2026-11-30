# codecli design

codecli is a full-screen terminal interface (ratatui). It reads like a calm instrument panel: a dark
terminal, one warm accent, text that says where things stand. This file is the reference for the
interface; `src/tui/theme.rs`, `src/tui/view.rs` and `assets/` implement it.

## Principles

- **One accent.** Orange marks what can be acted on or what is ours: the input bar, the selected row, the
  engine's name, the bot's antenna. Everything else is text, muted text or faint text.
- **Red means risk or failure, nothing else.** An error, a refused folder, a failed tool, and the
  `⏵⏵ bypass permissions on` line of `--yolo`.
- **Nothing moves without a reason.** The screen is redrawn when something changes. Time alone redraws
  it only while a turn runs (spinner, seconds) or while a footer message waits, at 250 ms. The cursor
  is a steady bar: a blinking one restarts its blink at each frame and flickers.
- **A background is never set without its foreground**, so a light terminal stays readable.
- **Both languages fit.** Every label exists in English (default) and French; layouts leave room for
  the longer of the two and truncate with `…` rather than wrap a label.
- **Same on Windows, Linux and macOS.** Only Unicode that the default fonts of the three systems draw:
  box drawing, block elements (`▌ ▀ ▄ ━`), braille for the spinner, `◆ ◇ ✗ · › ⏵`.

## Colours

| Token     | Hex       | Use                                                         |
|-----------|-----------|-------------------------------------------------------------|
| `ACCENT`  | `#E8A33D` | input bar, selected row (as background), engine, headings of cards, the bot's antenna and mouth |
| `TEXT`    | `#E2E2DE` | messages, values, the bot's eyes                            |
| `MUTED`   | `#8A8E96` | labels, hints, key help, the bot's frame                    |
| `FAINT`   | `#585C64` | placeholders, folder line, separators, counters             |
| `SURFACE` | `#1E2025` | raised panels: the input, a card, a dialog, a user message, the bot's face |
| `GREEN`   | `#7EBE78` | a tool that succeeded, an added file                        |
| `RED`     | `#E06C6C` | errors, failed tools, deleted files, `--yolo`               |
| `BLUE`    | `#7AACE0` | code inside an answer, `[Image #N]` placeholders            |
| `SELECTION` | `#3A4A66` | background of text selected with the mouse                |

The terminal's own background is the canvas (`#0B0B0B` in the brand pictures).

## Layout

- **Opening screen**: one block centred vertically and horizontally: the bot (16 × 8 cells), the name
  `▌codecli` and its tagline, the input (at most 78 columns), the key hints, then the folder and where
  the task will work. A folder the harness refuses replaces that last line, in red. The bot is left
  out when the terminal is too low for the whole block.
- **Session**: the conversation on the left, a status line, then the input or a permission card in its
  place. From 110 columns, a 40-column sidebar: the session (folder, engine, model, mode, place, state),
  its activity, the files it changed, and the harness build at the bottom.
- **Footer**: one row. The folder (or a message that goes after 5 s) on the left, the main keys on
  the right.
- **Resume** (`codecli resume`): a screen of its own, nothing behind it. Title, the filters (this folder
  or all, by last message or by creation), the search line, the sessions (how long ago, title, folder
  when all are shown), a separator, the keys and `n / N`.
- **Dialogs** (commands, engine, model then its effort, mode, language, help): a box a fifth of the way down, as wide
  as 66 columns, with a filter line and at most 12 rows.

## Components

- **Input**: a `SURFACE` panel with a thick `ACCENT` bar on its left; the placeholder in `FAINT`;
  below the text, the engine in `ACCENT`, the model in `MUTED` and its reasoning effort right of it in
  `TEXT` (`GPT-6.2-Sol · high`), then the mode in `MUTED` or the red bypass line. It grows with the
  text up to 8 rows.
- **Image placeholder**: a pasted image path becomes `[Image #N]` in `BLUE`, followed by one space.
  It is one block: Backspace or Delete removes it whole, the cursor crosses it whole, and the others
  are numbered again from 1. As in Codex, a left click selects it (drawn reversed: `SURFACE` on
  `BLUE`), and Backspace, Delete or typed text then replaces it; a click elsewhere in the input puts
  the cursor there. No underline and no link: Windows Terminal underlines every OSC 8 link. Thumbnails
  were tried (Kitty, Sixel) and left out: they did not render reliably in Windows Terminal.
- **Mouse**, as in OpenCode: codecli captures it and selects text itself. A drag highlights text on
  `SELECTION` (`#3A4A66`), in the input or in the conversation, from the cell pressed to the cell
  released, and the release copies it to the clipboard (OSC 52), with `copied` in the footer. In the
  input, the selection then goes with Backspace or Delete, or is replaced by typed text; a placeholder
  it touches is taken whole. A key, a click elsewhere or the wheel forgets it. The wheel scrolls the
  conversation three rows a turn; in a list, it moves the selection. The terminal's own selection
  stays at hand with shift held.
- **User message**: a `SURFACE` row with an `ACCENT` `▌`.
- **Tool**: `◇ name  running` in `ACCENT`, then `◆ name  ok` in `GREEN` or `◆ name  error` in `RED`; its
  code after `│`, its output after `╎`, six lines until `ctrl+o` expands them.
- **Permission card**: replaces the input; `Permission requested` in bold `ACCENT`, the tool and its
  summary, its code, then the answers as buttons, the chosen one in the selected style.
- **Selected row**: dark text on an `ACCENT` background, bold.
- **Spinner**: braille frames of the same density (`⣾⣽⣻⢿⡿⣟⣯⣷`; frames of 3 and 4 dots read as a
  blink) in `ACCENT`, one per 250 ms tick, with the engine's name and the seconds of the turn in
  `MUTED`. Each frame is one synchronized update (mode 2026), so the cursor never shows on its way.

## Icon

The bot was designed with Codex's image generation (a friendly robot head: rounded square, two eyes,
an antenna with a dot, the terminal prompt `>_` as its mouth), then drawn as vectors:

- `assets/bot.svg`: the icon, 64 × 64, flat shapes in the palette above, transparent background.
- `assets/bot-pixel.svg`: the same bot on a 16 × 16 grid of 1 × 1 `<rect>`s. codecli embeds this file
  and draws it on the opening screen with `▀`/`▄`, two pixels a cell (`src/tui/icon.rs`). It is the one
  source of that drawing: change the SVG, not the code. Keep it to the palette, integer coordinates and
  no background rects.
