//! Terminal styling: colour, glyphs, and small layout helpers.
//!
//! Everything here degrades gracefully. When stdout is not a terminal (pipes,
//! files, the test harness) colour is dropped and glyphs fall back to ASCII, so
//! machine-readable output stays stable. `NO_COLOR` and `--no-color` also turn
//! colour off.

use std::io::IsTerminal;

use crate::task::Status;

const BOLD: &str = "1";
const DIM: &str = "2";
const RED: &str = "31";
const GREEN: &str = "32";
const YELLOW: &str = "33";
const CYAN: &str = "36";
const BLUE: &str = "94";

/// Box-drawing characters for the current mode.
#[derive(Debug, Clone, Copy)]
pub struct Border {
    pub top_left: &'static str,
    pub top_right: &'static str,
    pub bottom_left: &'static str,
    pub bottom_right: &'static str,
    pub horizontal: &'static str,
    pub vertical: &'static str,
    pub tee_down: &'static str,
    pub tee_up: &'static str,
    pub tee_right: &'static str,
    pub tee_left: &'static str,
}

/// Decides how output is decorated.
#[derive(Debug, Clone, Copy)]
pub struct Ui {
    color: bool,
    unicode: bool,
}

impl Ui {
    /// Build a UI with explicit settings (used by tests).
    pub const fn new(color: bool, unicode: bool) -> Self {
        Ui { color, unicode }
    }

    /// Plain ASCII, no colour.
    pub const fn plain() -> Self {
        Ui {
            color: false,
            unicode: false,
        }
    }

    /// Inspect stdout: colour and glyphs only when it is a terminal.
    pub fn detect() -> Self {
        Self::from_terminal(std::io::stdout().is_terminal())
    }

    /// Inspect stderr, for error messages.
    pub fn detect_stderr() -> Self {
        Self::from_terminal(std::io::stderr().is_terminal())
    }

    fn from_terminal(terminal: bool) -> Self {
        let no_color = std::env::var_os("NO_COLOR").is_some();
        Ui {
            color: terminal && !no_color,
            unicode: terminal,
        }
    }

    /// Wrap `text` in the given SGR codes, or return it untouched.
    fn styled(&self, text: &str, codes: &[&str]) -> String {
        if !self.color || codes.is_empty() {
            return text.to_string();
        }
        format!("\x1b[{}m{text}\x1b[0m", codes.join(";"))
    }

    /// Bold text, for headings and titles.
    pub fn bold(&self, text: &str) -> String {
        self.styled(text, &[BOLD])
    }

    /// Dim text, for metadata.
    pub fn dim(&self, text: &str) -> String {
        self.styled(text, &[DIM])
    }

    /// Bold cyan, for section and list headings.
    pub fn bold_cyan(&self, text: &str) -> String {
        self.styled(text, &[BOLD, CYAN])
    }

    /// Bold bright blue, for the app name and accents.
    pub fn accent(&self, text: &str) -> String {
        self.styled(text, &[BOLD, BLUE])
    }

    /// Bold yellow, for the open-tasks panel title.
    pub fn bold_yellow(&self, text: &str) -> String {
        self.styled(text, &[BOLD, YELLOW])
    }

    /// Bold green, for the done-tasks panel title.
    pub fn bold_green(&self, text: &str) -> String {
        self.styled(text, &[BOLD, GREEN])
    }

    /// Bold red, for the `error:` prefix.
    pub fn red_bold(&self, text: &str) -> String {
        self.styled(text, &[BOLD, RED])
    }

    /// Success marker: `✔` on a terminal, `+` otherwise.
    pub fn ok(&self) -> String {
        self.styled(if self.unicode { "✔" } else { "+" }, &[GREEN])
    }

    /// Destructive marker: `✖` on a terminal, `x` otherwise.
    pub fn bad(&self) -> String {
        self.styled(if self.unicode { "✖" } else { "x" }, &[RED])
    }

    /// Status marker glyph without styling: `○` / `[ ]` and `✔` / `[x]`.
    pub fn state_plain(&self, status: Status) -> &'static str {
        match (status, self.unicode) {
            (Status::Todo, true) => "○",
            (Status::Todo, false) => "[ ]",
            (Status::Done, true) => "✔",
            (Status::Done, false) => "[x]",
        }
    }

    /// Status marker: open is yellow, done is green.
    pub fn state(&self, status: Status) -> String {
        let code = match status {
            Status::Todo => YELLOW,
            Status::Done => GREEN,
        };
        self.styled(self.state_plain(status), &[code])
    }

    /// Separator between footer hints: `·` on a terminal, `|` otherwise.
    pub fn dot_plain(&self) -> &'static str {
        if self.unicode { "·" } else { "|" }
    }

    /// Box-drawing characters, rounded on a terminal and `+`/`-`/`|` in ASCII.
    pub fn border(&self) -> Border {
        if self.unicode {
            Border {
                top_left: "╭",
                top_right: "╮",
                bottom_left: "╰",
                bottom_right: "╯",
                horizontal: "─",
                vertical: "│",
                tee_down: "┬",
                tee_up: "┴",
                tee_right: "├",
                tee_left: "┤",
            }
        } else {
            Border {
                top_left: "+",
                top_right: "+",
                bottom_left: "+",
                bottom_right: "+",
                horizontal: "-",
                vertical: "|",
                tee_down: "+",
                tee_up: "+",
                tee_right: "+",
                tee_left: "+",
            }
        }
    }

    /// The ellipsis used when a title is shortened.
    pub fn ellipsis(&self) -> &'static str {
        if self.unicode { "…" } else { "..." }
    }

    /// A `width`-cell progress bar filled to `filled`, without styling.
    pub fn bar_plain(&self, filled: usize, width: usize) -> String {
        let (full, empty) = if self.unicode {
            ("█", "░")
        } else {
            ("#", "-")
        };
        let filled = filled.min(width);
        format!("{}{}", full.repeat(filled), empty.repeat(width - filled))
    }

    /// A `width`-cell progress bar filled to `filled`.
    pub fn bar(&self, filled: usize, width: usize) -> String {
        let (full, empty) = if self.unicode {
            ("█", "░")
        } else {
            ("#", "-")
        };
        let filled = filled.min(width);
        format!(
            "{}{}",
            self.styled(&full.repeat(filled), &[GREEN]),
            self.styled(&empty.repeat(width - filled), &[DIM])
        )
    }
}

/// Replace control characters so user text cannot inject terminal escapes or
/// break the layout. Storage is untouched; only rendering is cleaned.
pub fn clean(text: &str) -> String {
    text.chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_neutralises_control_characters() {
        assert_eq!(clean("ok\u{1b}[31mred"), "ok [31mred");
        assert_eq!(clean("two\nlines"), "two lines");
        assert_eq!(clean("bell\u{7}"), "bell ");
        assert_eq!(clean("plain"), "plain");
    }

    #[test]
    fn plain_output_has_no_escape_codes() {
        let ui = Ui::plain();
        assert_eq!(ui.bold("x"), "x");
        assert_eq!(ui.dim("x"), "x");
        assert_eq!(ui.ok(), "+");
        assert_eq!(ui.bad(), "x");
        assert_eq!(ui.state(Status::Todo), "[ ]");
        assert_eq!(ui.state(Status::Done), "[x]");
        assert!(!ui.bar(1, 4).contains('\u{1b}'));
    }

    #[test]
    fn terminal_output_uses_colour_and_glyphs() {
        let ui = Ui::new(true, true);
        assert!(ui.bold("x").contains("\u{1b}[1m"));
        assert!(ui.state(Status::Todo).contains('○'));
        assert!(ui.state(Status::Done).contains('✔'));
        assert_eq!(ui.ellipsis(), "…");
    }

    #[test]
    fn bars_always_fill_the_requested_width() {
        let ui = Ui::plain();
        assert_eq!(ui.bar(0, 4), "----");
        assert_eq!(ui.bar(4, 4), "####");
        assert_eq!(ui.bar(9, 4), "####");
        assert_eq!(ui.bar_plain(2, 4), "##--");
        assert!(!ui.bar_plain(2, 4).contains('\u{1b}'));
    }

    #[test]
    fn borders_fall_back_to_ascii() {
        let plain = Ui::plain().border();
        assert_eq!(plain.top_left, "+");
        assert_eq!(plain.horizontal, "-");
        assert_eq!(plain.vertical, "|");

        let fancy = Ui::new(true, true).border();
        assert_eq!(fancy.top_left, "╭");
        assert_eq!(fancy.horizontal, "─");
    }

    #[test]
    fn plain_state_glyphs_match_the_styled_ones() {
        let plain = Ui::plain();
        assert_eq!(plain.state_plain(Status::Todo), "[ ]");
        assert_eq!(plain.state_plain(Status::Done), "[x]");

        let fancy = Ui::new(true, true);
        assert_eq!(fancy.state_plain(Status::Todo), "○");
        assert_eq!(fancy.state_plain(Status::Done), "✔");
    }
}
