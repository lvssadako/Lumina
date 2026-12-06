//! The inline markdown of a message: `**bold**`, `*italic*` or `_italic_`,
//! `__underline__`, `~~strikethrough~~`, `` `code` `` and triple-backtick blocks.
//!
//! The text of a message is somebody else's input, so the parser is bounded
//! instead of clever: only the first [`MAX_CHARS`] characters are read, nesting
//! goes [`MAX_DEPTH`] deep at most, and the work is capped at [`BUDGET`] steps,
//! after which the rest is plain text. Whatever it cannot make sense of is plain
//! text too: markup that is never closed, or a `*` next to a space, is written as
//! typed. The output is runs of text with a style, which the window draws; it
//! never contains anything but the characters of the input (less the markers).
//!
//! Spoilers, quotes, lists and headings are not read: they stay as typed.

/// How a run of text is drawn. The five are independent of each other (bold
/// italic underlined code is possible), so they are flags, not a state machine.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub(crate) struct Style {
    pub(crate) bold: bool,
    pub(crate) italic: bool,
    pub(crate) underline: bool,
    pub(crate) strike: bool,
    pub(crate) code: bool,
}

/// A piece of text in one style.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Run {
    pub(crate) text: String,
    pub(crate) style: Style,
}

/// How much of a message is read for markup. Discord's own limit is 4000
/// characters for a subscriber; the rest is shown as typed.
pub(crate) const MAX_CHARS: usize = 4000;

/// How deep markup nests (bold in italic in underline...).
const MAX_DEPTH: usize = 6;

/// How much work the parser may do on one message, in characters looked at.
const BUDGET: usize = 100_000;

/// Reads `text` for markup.
pub(crate) fn parse(text: &str) -> Vec<Run> {
    let chars: Vec<char> = text.chars().collect();
    let split = chars.len().min(MAX_CHARS);
    let mut parser = Parser {
        chars: &chars[..split],
        budget: BUDGET,
        runs: Vec::new(),
    };
    parser.inline(0, split, Style::default(), 0);
    let mut runs = parser.runs;
    // What was past the limit is shown as typed.
    if split < chars.len() {
        push(
            &mut runs,
            &chars[split..].iter().collect::<String>(),
            Style::default(),
        );
    }
    runs
}

/// Adds text to the runs, joining it to the last one if the style is the same.
fn push(runs: &mut Vec<Run>, text: &str, style: Style) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = runs.last_mut()
        && last.style == style
    {
        last.text.push_str(text);
        return;
    }
    runs.push(Run {
        text: text.to_owned(),
        style,
    });
}

struct Parser<'a> {
    chars: &'a [char],
    budget: usize,
    runs: Vec<Run>,
}

impl Parser<'_> {
    fn literal(&mut self, from: usize, to: usize, style: Style) {
        let text: String = self.chars[from..to].iter().collect();
        push(&mut self.runs, &text, style);
    }

    /// Reads `chars[from..to]` in `style`.
    fn inline(&mut self, from: usize, to: usize, style: Style, depth: usize) {
        let mut i = from;
        let mut plain_from = from;
        while i < to {
            if self.budget == 0 || depth >= MAX_DEPTH {
                break;
            }
            self.budget -= 1;
            let c = self.chars[i];
            if c == '\\' && i + 1 < to && self.chars[i + 1].is_ascii_punctuation() {
                // The next character is itself, whatever it would have meant.
                self.literal(plain_from, i, style);
                self.literal(i + 1, i + 2, style);
                i += 2;
                plain_from = i;
            } else if c == '`' {
                if let Some((next, code)) = self.code(i, to) {
                    self.literal(plain_from, i, style);
                    let style = Style {
                        code: true,
                        ..style
                    };
                    push(&mut self.runs, &code, style);
                    i = next;
                    plain_from = i;
                } else {
                    // Backticks that never close are just backticks.
                    i += self.run_of(i, to);
                }
            } else if matches!(c, '*' | '_' | '~') {
                if let Some((open, close, marks)) = self.emphasis(i, to) {
                    // What came before the marker is plain.
                    self.literal(plain_from, i, style);
                    let inner = Style {
                        bold: style.bold || marks.bold,
                        italic: style.italic || marks.italic,
                        underline: style.underline || marks.underline,
                        strike: style.strike || marks.strike,
                        code: style.code,
                    };
                    self.inline(open, close, inner, depth + 1);
                    i = close + (open - i);
                    plain_from = i;
                } else {
                    i += self.run_of(i, to);
                }
            } else {
                i += 1;
            }
        }
        self.literal(plain_from, to, style);
    }

    /// How many of the same character start at `at`, up to the end.
    fn run_of(&self, at: usize, to: usize) -> usize {
        let c = self.chars[at];
        self.chars[at..to].iter().take_while(|&&x| x == c).count()
    }

    /// A code span or block that opens at `at`: where it ends and its text.
    fn code(&mut self, at: usize, to: usize) -> Option<(usize, String)> {
        let run = self.run_of(at, to);
        let open = at + run;
        let mut j = open;
        while j < to {
            self.budget = self.budget.checked_sub(1)?;
            if self.chars[j] == '`' {
                let closing = self.run_of(j, to);
                if closing == run {
                    let inside: String = self.chars[open..j].iter().collect();
                    return Some((j + closing, tidy(&inside, run)));
                }
                j += closing;
            } else {
                j += 1;
            }
        }
        None
    }

    /// Emphasis that opens at `at`, if there is a closing marker for it: where
    /// its text starts and ends, and what the markers ask for.
    fn emphasis(&mut self, at: usize, to: usize) -> Option<(usize, usize, Style)> {
        let c = self.chars[at];
        let run = self.run_of(at, to).min(3);
        let marks = flags(c, run)?;
        let open = at + run;
        // The text has to start with something that is not a space.
        let first = *self.chars.get(open).filter(|_| open < to)?;
        if first.is_whitespace() {
            return None;
        }
        // `_` inside a word (snake_case) is not markup.
        if c == '_' && run == 1 && at > 0 && self.chars[at - 1].is_alphanumeric() {
            return None;
        }
        let close = self.closer(c, run, open, to)?;
        Some((open, close, marks))
    }

    /// Where the marker of `run` characters `c` that closes one opened before
    /// `from` is: not after a space, and for a single `_` not inside a word.
    fn closer(&mut self, c: char, run: usize, from: usize, to: usize) -> Option<usize> {
        let mut j = from;
        while j < to {
            self.budget = self.budget.checked_sub(1)?;
            let here = self.chars[j];
            if here == '`' {
                // What is inside code is not markup: skip it whole.
                let ticks = self.run_of(j, to);
                j = (j + ticks..to)
                    .find(|&k| self.chars[k] == '`' && self.run_of(k, to) == ticks)
                    .map_or(j + ticks, |k| k + ticks);
                continue;
            }
            if here == '\\' {
                j += 2;
                continue;
            }
            if here == c {
                let length = self.run_of(j, to);
                let after = self.chars.get(j + length).filter(|_| j + length < to);
                let spaced = j == from || self.chars[j - 1].is_whitespace();
                let inside_word =
                    c == '_' && run == 1 && after.is_some_and(|a| a.is_alphanumeric());
                if length.min(3) == run && !spaced && !inside_word && j > from {
                    return Some(j);
                }
                j += length;
                continue;
            }
            j += 1;
        }
        None
    }
}

/// What a marker of `run` characters `c` asks for, if it is markup.
fn flags(c: char, run: usize) -> Option<Style> {
    let none = Style::default();
    match (c, run) {
        ('*' | '_', 1) => Some(Style {
            italic: true,
            ..none
        }),
        ('*', 2) => Some(Style { bold: true, ..none }),
        ('*', 3) => Some(Style {
            bold: true,
            italic: true,
            ..none
        }),
        ('_', 2) => Some(Style {
            underline: true,
            ..none
        }),
        ('_', 3) => Some(Style {
            underline: true,
            italic: true,
            ..none
        }),
        ('~', 2) => Some(Style {
            strike: true,
            ..none
        }),
        _ => None,
    }
}

/// The text of a code span or block as it is shown: a block loses the name of
/// the language on its first line and the line breaks around it, a span one space
/// of padding on each side.
fn tidy(inside: &str, ticks: usize) -> String {
    if ticks >= 3 {
        let body = match inside.split_once('\n') {
            Some((first, rest))
                if !first.is_empty()
                    && first.chars().all(|c| {
                        c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '#' | '_')
                    }) =>
            {
                rest
            }
            _ => inside,
        };
        return body.trim_matches('\n').to_owned();
    }
    match inside.strip_prefix(' ').and_then(|s| s.strip_suffix(' ')) {
        Some(padded) if !padded.is_empty() => padded.to_owned(),
        _ => inside.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: Style = Style {
        bold: false,
        italic: false,
        underline: false,
        strike: false,
        code: false,
    };

    fn run(text: &str, style: Style) -> Run {
        Run {
            text: text.to_owned(),
            style,
        }
    }

    fn plain(text: &str) -> Run {
        run(text, PLAIN)
    }

    const BOLD: Style = Style {
        bold: true,
        ..PLAIN
    };
    const ITALIC: Style = Style {
        italic: true,
        ..PLAIN
    };
    const CODE: Style = Style {
        code: true,
        ..PLAIN
    };

    /// The text of all the runs, joined.
    fn text(runs: &[Run]) -> String {
        runs.iter().map(|r| r.text.as_str()).collect()
    }

    #[test]
    fn plain_text_is_one_run() {
        assert_eq!(parse(""), []);
        assert_eq!(parse("hello there"), [plain("hello there")]);
        assert_eq!(parse("a < b > c & d"), [plain("a < b > c & d")]);
    }

    #[test]
    fn each_kind_of_emphasis_is_read() {
        assert_eq!(
            parse("a **b** c"),
            [plain("a "), run("b", BOLD), plain(" c")]
        );
        assert_eq!(
            parse("a *b* c"),
            [plain("a "), run("b", ITALIC), plain(" c")]
        );
        assert_eq!(
            parse("a _b_ c"),
            [plain("a "), run("b", ITALIC), plain(" c")]
        );
        assert_eq!(
            parse("__b__"),
            [run(
                "b",
                Style {
                    underline: true,
                    ..PLAIN
                }
            )]
        );
        assert_eq!(
            parse("~~b~~"),
            [run(
                "b",
                Style {
                    strike: true,
                    ..PLAIN
                }
            )]
        );
        assert_eq!(
            parse("***b***"),
            [run(
                "b",
                Style {
                    bold: true,
                    italic: true,
                    ..PLAIN
                }
            )]
        );
    }

    #[test]
    fn emphasis_nests() {
        assert_eq!(
            parse("**bold *and italic* bold**"),
            [
                run("bold ", BOLD),
                run(
                    "and italic",
                    Style {
                        bold: true,
                        italic: true,
                        ..PLAIN
                    }
                ),
                run(" bold", BOLD)
            ]
        );
    }

    #[test]
    fn code_is_literal_inside() {
        assert_eq!(
            parse("run `a *b* _c_` now"),
            [plain("run "), run("a *b* _c_", CODE), plain(" now")]
        );
        assert_eq!(parse("``a ` b``"), [run("a ` b", CODE)]);
        assert_eq!(parse("` padded `"), [run("padded", CODE)]);
        // A marker inside code does not close one outside it.
        assert_eq!(
            parse("*a `*` b*"),
            [
                run("a ", ITALIC),
                run(
                    "*",
                    Style {
                        code: true,
                        italic: true,
                        ..PLAIN
                    }
                ),
                run(" b", ITALIC)
            ]
        );
    }

    #[test]
    fn a_block_loses_its_language_and_its_line_breaks() {
        assert_eq!(
            parse("```rust\nfn main() {}\n```"),
            [run("fn main() {}", CODE)]
        );
        assert_eq!(parse("```\nplain\n```"), [run("plain", CODE)]);
        assert_eq!(parse("```a b\nc```"), [run("a b\nc", CODE)]);
        assert_eq!(
            parse("before ```x``` after"),
            [plain("before "), run("x", CODE), plain(" after")]
        );
    }

    #[test]
    fn what_is_not_closed_or_not_markup_stays_as_typed() {
        for text in [
            "**never closed",
            "*never closed",
            "`never closed",
            "```never closed",
            "2 * 3 * 4",
            "a * b",
            "* item",
            "snake_case_name",
            "my_var and other_var",
            "~single~",
            "~~ spaced ~~",
            "** spaced **",
            "**",
            "*",
            "_",
            "`",
            "~~",
            "a**",
            "**a *b",
            "x_",
        ] {
            let runs = parse(text);
            assert_eq!(runs, [plain(text)], "{text}");
        }
    }

    #[test]
    fn a_backslash_makes_a_marker_a_letter() {
        assert_eq!(parse(r"\*not italic\*"), [plain("*not italic*")]);
        // The escaped star is a letter; what is left, `*bold**`, does not match up.
        assert_eq!(parse(r"\**bold**"), [plain("**bold**")]);
        assert_eq!(parse(r"a \\ b"), [plain(r"a \ b")]);
        // A backslash before a letter is a backslash.
        assert_eq!(parse(r"C:\temp"), [plain(r"C:\temp")]);
    }

    #[test]
    fn a_word_with_underscores_is_not_italic_but_a_phrase_is() {
        assert_eq!(parse("a_b_c"), [plain("a_b_c")]);
        assert_eq!(parse("_a_b_"), [run("a_b", ITALIC)]);
    }

    #[test]
    fn the_characters_are_never_invented_or_lost_but_the_markers() {
        for typed in [
            "**a** and *b* and `c` and ~~d~~ and __e__",
            "é *ünï* 😀 **ça**",
            "***a** b*",
            "**a *b** c*",
            "*a **b* c**",
        ] {
            let shown = text(&parse(typed));
            // Only marker characters are missing.
            let mut rest = shown.chars().peekable();
            for c in typed.chars() {
                if rest.peek() == Some(&c) {
                    rest.next();
                } else {
                    assert!(matches!(c, '*' | '_' | '~' | '`'), "{typed}: lost {c:?}");
                }
            }
            assert_eq!(rest.next(), None, "{typed}: invented text");
        }
    }

    #[test]
    fn the_work_is_bounded_whatever_the_text() {
        // Thousands of openers, none of which close.
        let openers = "*a ".repeat(MAX_CHARS);
        assert_eq!(text(&parse(&openers)), openers);
        // Runs of backticks that are all of different lengths: none closes.
        let mut ticks = String::new();
        for n in 1..80 {
            ticks.push_str(&"`".repeat(n));
            ticks.push(' ');
        }
        assert_eq!(text(&parse(&ticks)), ticks);
        let nested = "*a **b __c ~~d ".repeat(500);
        assert_eq!(text(&parse(&nested)), nested);
        // Closing markers that never fit.
        let stars = format!("*{}", "a* ".repeat(MAX_CHARS));
        let _ = parse(&stars);
        // A very long text is cut for reading, and the rest comes back as typed.
        let long = format!("**a**{}", "b".repeat(MAX_CHARS * 3));
        let runs = parse(&long);
        assert_eq!(runs[0], run("a", BOLD));
        assert_eq!(text(&runs).chars().count(), 1 + MAX_CHARS * 3);
    }

    #[test]
    fn nesting_goes_only_so_deep() {
        let deep = format!("{}x{}", "*_".repeat(20), "_*".repeat(20));
        let runs = parse(&deep);
        assert_ne!(text(&runs), "");
    }
}
