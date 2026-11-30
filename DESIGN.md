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
  it only while a turn runs (spinner, seconds) or while a footer message waits, at 250 ms, and while
  text received is still being revealed, at about 60 frames a second; an idle screen is never redrawn. The cursor
  is a steady bar: a blinking one restarts its blink at each frame and flickers.
- **A background is never set without its foreground**, so a light terminal stays readable.
- **Both languages fit.** Every label exists in English (default) and French; layouts leave room for
  the longer of the two and truncate with `…` rather than wrap a label.
- **Same on Windows, Linux and macOS.** Only Unicode that the default fonts of the three systems draw:
  box drawing, block elements (`▌ ▀ ▄ ━`), braille for the spinner, `◆ ◇ ✗ · › ⏵ ❚`. Not `⏸`: Windows Terminal draws it as a two-cell emoji over the space after it.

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
| `BLUE`    | `#7AACE0` | code inside an answer, `[Image #N]` placeholders, plan mode |
| `SELECTION` | `#3A4A66` | background of text selected with the mouse                |

The terminal's own background is the canvas (`#0B0B0B` in the brand pictures).

## Layout

- **Opening screen**: one block centred vertically and horizontally: the bot (16 × 8 cells), the name
  `▌codecli` and its tagline, the input (at most 78 columns), the key hints, then the folder and where
  the task will work. A folder the harness refuses replaces that last line, in red. The bot is left
  out when the terminal is too low for the whole block.
- **Session**: the conversation on the left, a status line, then the input or a permission card in its
  place. From 110 columns, a 40-column sidebar: the session (folder, engine, model, mode, place, state),
  its context, the files it changed, and the harness build at the bottom.
- **Sidebar's Context**, as OpenCode shows it, one value a row: `12,345 tokens`, `6% used`,
  `$0.12 spent` (French: `12 345 jetons`, `6 % utilisés`, `0,12 $ dépensés`), then `Tools  4`. The
  value in `TEXT`, its unit or label in `MUTED`, `…` while it is not known. They are read from the
  task's journal when a turn ends and when a past session opens: the tokens of the last request to the
  model (`engine.codex.usage` `tokenUsage.last.totalTokens`, else the last call `budget.usage` counted),
  the share of the model's context window they fill (`modelContextWindow`, or Claude Code's
  `contextWindow`), the task's cost (`budget.usage` `usd`) and its `tool.requested` events.
- **Footer**: one row. The folder (or a message that goes after 5 s) on the left, the main keys on
  the right, `shift+tab plan` first when the row leaves 40 columns for the folder.
- **Resume** (`codecli resume`): a screen of its own, nothing behind it. Title, the filters (this folder
  or all, by last message or by creation), the search line, the sessions (how long ago, title, folder
  when all are shown), a separator, the keys and `n / N`.
- **Dialogs** (commands, engine, model then its effort, mode, language, skills and agents, help): a box a fifth of the way down, as wide
  as 66 columns, with a filter line and at most 12 rows.

## Components

- **Input**: a `SURFACE` panel with a thick `ACCENT` bar on its left; the placeholder in `FAINT`;
  below the text, the engine in `ACCENT`, the model in `MUTED` and its reasoning effort right of it in
  `TEXT` (`GPT-6.2-Sol · high`), then the mode: `mode ask` in `MUTED`, `❚❚ plan mode` in `BLUE`, or the
  red bypass line. Shift+tab switches plan and build (the last other mode, `ask` at first) and the
  footer says which. It grows with the text up to 8 rows.
- **Streaming**: the model's text is revealed at a steady pace, not in the jumps its deltas come in.
  The live item keeps all the text received and shows a part that grows each frame (about 60 a second,
  only while text waits): a share of what waits, so that a steady stream shows about 150 ms after it
  came, at least 80 characters a second, and never more than 250 ms after it came. Characters are
  revealed whole. The committed message, or the end of the turn, shows it whole at once. Each item's
  lines are kept until it changes, so a frame wraps only the text that moved.
- **Palette** (`ctrl+p` or `/`): the session (new, resume), what the next turn runs with (engine,
  model, effort, mode, plan / build), skills and agents, then the rest (apply, tools, language, help,
  quit). Each row's hint is its slash name in the language of the interface, or its key (`shift+tab`,
  `$`, `ctrl+o`). Language opens a choice of `English` and `Français`, the current one selected.
- **Skills and agents** (`$` at the start of the message or after a space): a dialog of the folder's
  skills and declared agents, each named with its kind and description as the hint, filtered by what
  is typed. Enter replaces the `$` by `$name `; Esc leaves the `$` as text. An empty list says why:
  none for this folder, still loading, or (an older harness) that it comes with the first message.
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
- **Code block** of an answer: a neutral panel on `SURFACE` from the indent to the right edge, one
  column of margin each side; its first row names the language in `FAINT`, then the code highlighted
  by its fence's language (syntect, the grammars `bat` uses, theme `base16-ocean.dark`; TypeScript and
  JSX read as JavaScript), then a margin row. An unknown language is plain `TEXT`. A block still being
  written is drawn as far as it goes. `inline code` in prose is `BLUE` on `SURFACE`, without its
  backticks.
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
