//! The markdown of a message, as much as Discord's chat uses: inline `**bold**`,
//! `*italic*` or `_italic_`, `__underline__`, `~~strikethrough~~`, `||spoiler||`,
//! `` `code` ``, triple-backtick blocks and web addresses, and by lines `> quote`,
//! `>>> quote to the end`, `# heading` (up to three `#`), `-# small`, `- item`
//! and `1. item`.
//!
//! The text of a message is somebody else's input, so the parser is bounded
//! instead of clever: only the first [`MAX_CHARS`] characters are read, there are
//! at most [`MAX_BLOCKS`] blocks, nesting goes [`MAX_DEPTH`] deep at most, and
//! the work is capped at [`BUDGET`] steps, after which the rest is plain text.
//! Whatever it cannot make sense of is plain text too: markup that is never
//! closed, or a `*` next to a space, is written as typed. The output is blocks of
//! runs of text with a style, which the window draws; it never contains anything
//! but the characters of the input (less the markers).
//!
//! A web address becomes a link only if it starts with `http://` or `https://`;
//! no other kind of address is ever a link, and `[words](address)`, which would
//! let words hide where a link goes, is left as typed.

/// How a run of text is drawn. These are independent of each other (bold italic
/// underlined is possible), so they are flags, not a state machine.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub(crate) struct Style {
    pub(crate) bold: bool,
    pub(crate) italic: bool,
    pub(crate) underline: bool,
    pub(crate) strike: bool,
    pub(crate) code: bool,
    /// Hidden until the reader asks.
    pub(crate) spoiler: bool,
}

/// A piece of text in one style.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Run {
    pub(crate) text: String,
    pub(crate) style: Style,
    /// Where it leads, if it is a link: always an `http` or `https` address.
    pub(crate) link: Option<String>,
}

/// What a block of a message is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Ordinary lines.
    Text,
    /// Quoted lines.
    Quote,
    /// A heading of level 1 (largest) to 3.
    Heading(u8),
    /// `-# small print`.
    Small,
    /// An item of a list: how far in, and its number if the list is numbered.
    Item { depth: u8, number: Option<u32> },
}

/// A part of a message that is drawn as one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Block {
    pub(crate) kind: Kind,
    pub(crate) runs: Vec<Run>,
}

/// The most blocks that are read; what follows is shown as typed.
pub(crate) const MAX_BLOCKS: usize = 100;

/// The longest web address that is a link.
const MAX_URL: usize = 2000;

/// How far in a list item goes.
const MAX_LIST_DEPTH: usize = 3;

/// How much of a message is read for markup. Discord's own limit is 4000
/// characters for a subscriber; the rest is shown as typed.
pub(crate) const MAX_CHARS: usize = 4000;

/// How deep markup nests (bold in italic in underline...).
const MAX_DEPTH: usize = 6;

/// How much work the parser may do on one message, in characters looked at.
const BUDGET: usize = 100_000;

/// Reads `text` for inline markup and links.
pub(crate) fn runs(text: &str) -> Vec<Run> {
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
    linked(runs)
}

/// Adds text to the runs, joining it to the last one if the style is the same.
fn push(runs: &mut Vec<Run>, text: &str, style: Style) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = runs.last_mut()
        && last.style == style
        && last.link.is_none()
    {
        last.text.push_str(text);
        return;
    }
    runs.push(Run {
        text: text.to_owned(),
        style,
        link: None,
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
            } else if c == 'h' {
                // A web address is not markup, whatever it holds.
                i = url_end(self.chars, i, to).unwrap_or(i + 1);
            } else if matches!(c, '*' | '_' | '~' | '|') {
                if let Some((open, close, marks)) = self.emphasis(i, to) {
                    // What came before the marker is plain.
                    self.literal(plain_from, i, style);
                    let inner = Style {
                        bold: style.bold || marks.bold,
                        italic: style.italic || marks.italic,
                        underline: style.underline || marks.underline,
                        strike: style.strike || marks.strike,
                        code: style.code,
                        spoiler: style.spoiler || marks.spoiler,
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
        if first.is_whitespace() && c != '|' {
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
            if here == 'h'
                && let Some(end) = url_end(self.chars, j, to)
            {
                j = end;
                continue;
            }
            if here == c {
                let length = self.run_of(j, to);
                let after = self.chars.get(j + length).filter(|_| j + length < to);
                let spaced = j == from || (c != '|' && self.chars[j - 1].is_whitespace());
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

/// Where the web address that starts at `at` ends, if one does: `http://` or
/// `https://` at the start of a word, and then up to a space, or a `<`, `>`,
/// `"` or backtick. Punctuation that closes the sentence, or a bracket that
/// nothing opened in the address, is not part of it. Addresses longer than
/// [`MAX_URL`] are not links.
fn url_end(chars: &[char], at: usize, to: usize) -> Option<usize> {
    if at > 0 && chars[at - 1].is_alphanumeric() {
        return None;
    }
    let starts = |scheme: &str| {
        scheme
            .chars()
            .enumerate()
            .all(|(n, c)| at + n < to && chars[at + n] == c)
    };
    let scheme = if starts("https://") {
        8
    } else if starts("http://") {
        7
    } else {
        return None;
    };
    let start = at + scheme;
    let mut end = start;
    while end < to
        && !chars[end].is_whitespace()
        && !chars[end].is_control()
        && !matches!(chars[end], '<' | '>' | '"' | '`')
    {
        end += 1;
    }
    while end > start {
        let last = chars[end - 1];
        let opener = match last {
            ')' => Some('('),
            ']' => Some('['),
            _ => None,
        };
        if matches!(
            last,
            '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '*' | '_' | '~' | '|'
        ) {
            end -= 1;
        } else if let Some(opener) = opener {
            let inside = &chars[start..end];
            let closing = inside.iter().filter(|&&c| c == last).count();
            let opening = inside.iter().filter(|&&c| c == opener).count();
            if closing > opening {
                end -= 1;
            } else {
                break;
            }
        } else {
            break;
        }
    }
    let has_host = chars[start..end].iter().any(|c| c.is_alphanumeric());
    (has_host && end - at <= MAX_URL).then_some(end)
}

/// Whether `address` is one that [`runs`] could have made a link of: nothing
/// else is ever opened in the user's browser from a message.
pub(crate) fn is_web_address(address: &str) -> bool {
    let chars: Vec<char> = address.chars().collect();
    url_end(&chars, 0, chars.len()) == Some(chars.len())
}

/// Splits the web addresses out of the runs, as links.
fn linked(runs: Vec<Run>) -> Vec<Run> {
    let mut out = Vec::with_capacity(runs.len());
    for run in runs {
        // Code is shown as it is, and what is a link already stays one.
        if run.style.code || run.link.is_some() || !run.text.contains("http") {
            out.push(run);
            continue;
        }
        let chars: Vec<char> = run.text.chars().collect();
        let (mut from, mut i) = (0, 0);
        while i < chars.len() {
            let found = if chars[i] == 'h' {
                url_end(&chars, i, chars.len())
            } else {
                None
            };
            let Some(end) = found else {
                i += 1;
                continue;
            };
            if from < i {
                out.push(Run {
                    text: chars[from..i].iter().collect(),
                    style: run.style,
                    link: None,
                });
            }
            let address: String = chars[i..end].iter().collect();
            out.push(Run {
                text: address.clone(),
                style: run.style,
                link: Some(address),
            });
            i = end;
            from = end;
        }
        if from < chars.len() {
            out.push(Run {
                text: chars[from..].iter().collect(),
                style: run.style,
                link: None,
            });
        }
    }
    out
}

/// Reads a whole message: its blocks, each with its runs.
pub(crate) fn blocks(text: &str) -> Vec<Block> {
    // The part past the limit is shown as typed, in a block of its own.
    let cut = text
        .char_indices()
        .nth(MAX_CHARS)
        .map_or(text.len(), |(at, _)| at);
    let (read, past) = text.split_at(cut);
    let lines = lines(read);

    let mut out: Vec<Block> = Vec::new();
    let mut paragraph: Vec<&str> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i].strip_suffix('\r').unwrap_or(lines[i]);
        if out.len() >= MAX_BLOCKS {
            // Too many: the rest is not read.
            flush(&mut out, &mut paragraph);
            let rest = lines[i..].join("\n");
            out.push(plain_block(&format!("{rest}{past}")));
            return out;
        }
        if line.trim().is_empty() {
            flush(&mut out, &mut paragraph);
            i += 1;
        } else if let Some(first) = line
            .strip_prefix(">>> ")
            .or_else(|| line.strip_prefix(">>>"))
        {
            // A quote to the end of the message.
            flush(&mut out, &mut paragraph);
            let mut quoted = vec![first];
            quoted.extend(&lines[i + 1..]);
            out.push(block(Kind::Quote, &quoted.join("\n")));
            i = lines.len();
        } else if quoted(line).is_some() {
            flush(&mut out, &mut paragraph);
            let mut quote = Vec::new();
            while let Some(inside) = lines
                .get(i)
                .and_then(|line| quoted(line.strip_suffix('\r').unwrap_or(line)))
            {
                quote.push(inside);
                i += 1;
            }
            out.push(block(Kind::Quote, &quote.join("\n")));
        } else if let Some((level, words)) = heading(line) {
            flush(&mut out, &mut paragraph);
            let mut heading = block(Kind::Heading(level), words);
            for run in &mut heading.runs {
                run.style.bold = true;
            }
            out.push(heading);
            i += 1;
        } else if let Some(words) = line.strip_prefix("-# ").filter(|w| !w.trim().is_empty()) {
            flush(&mut out, &mut paragraph);
            out.push(block(Kind::Small, words));
            i += 1;
        } else if let Some((kind, words)) = item(line) {
            flush(&mut out, &mut paragraph);
            out.push(block(kind, words));
            i += 1;
        } else {
            paragraph.push(line);
            i += 1;
        }
    }
    flush(&mut out, &mut paragraph);
    if !past.is_empty() {
        out.push(plain_block(past));
    }
    out
}

/// A block of `kind` with the markup of `text` read.
fn block(kind: Kind, text: &str) -> Block {
    Block {
        kind,
        runs: runs(text),
    }
}

/// A block of ordinary text that is shown exactly as typed.
fn plain_block(text: &str) -> Block {
    Block {
        kind: Kind::Text,
        runs: vec![Run {
            text: text.to_owned(),
            style: Style::default(),
            link: None,
        }],
    }
}

/// Ends the paragraph being collected, if there is one.
fn flush(out: &mut Vec<Block>, paragraph: &mut Vec<&str>) {
    if !paragraph.is_empty() {
        out.push(block(Kind::Text, &paragraph.join("\n")));
        paragraph.clear();
    }
}

/// The lines of `text`, except that a code block that spans lines stays one
/// line, so that what is in it is not taken for quotes or headings.
fn lines(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut offset = 0;
    let mut open = false;
    for physical in text.split('\n') {
        let end = offset + physical.len();
        if physical.matches("```").count() % 2 == 1 {
            open = !open;
        }
        if !open {
            out.push(&text[start..end]);
            start = end + 1;
        }
        offset = end + 1;
    }
    if open {
        // A block that never ends is not one: the lines are just lines.
        return text.split('\n').collect();
    }
    out
}

/// What a line quotes, if it starts with `> `.
fn quoted(line: &str) -> Option<&str> {
    line.strip_prefix("> ")
        .or_else(|| line.strip_prefix('>').filter(|rest| rest.is_empty()))
}

/// The level and words of a heading line: one to three `#`, a space, and words.
fn heading(line: &str) -> Option<(u8, &str)> {
    let hashes = line.chars().take_while(|&c| c == '#').count();
    if !(1..=3).contains(&hashes) {
        return None;
    }
    let words = line[hashes..].strip_prefix(' ')?;
    (!words.trim().is_empty()).then_some((u8::try_from(hashes).ok()?, words))
}

/// The kind and words of a list item line: `- words`, `* words` or `1. words`,
/// moved in by two spaces for each level.
fn item(line: &str) -> Option<(Kind, &str)> {
    let spaces = line.chars().take_while(|&c| c == ' ').count();
    let rest = &line[spaces..];
    let depth = u8::try_from((spaces / 2).min(MAX_LIST_DEPTH)).ok()?;
    let (number, words) =
        if let Some(words) = rest.strip_prefix("- ").or_else(|| rest.strip_prefix("* ")) {
            (None, words)
        } else {
            let digits = rest.chars().take_while(char::is_ascii_digit).count();
            let words = rest[digits..].strip_prefix(". ")?;
            if !(1..=9).contains(&digits) {
                return None;
            }
            (Some(rest[..digits].parse::<u32>().ok()?), words)
        };
    (!words.trim().is_empty()).then_some((Kind::Item { depth, number }, words))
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
        ('|', 2) => Some(Style {
            spoiler: true,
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
        spoiler: false,
    };

    fn run(text: &str, style: Style) -> Run {
        Run {
            text: text.to_owned(),
            style,
            link: None,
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
        assert_eq!(runs(""), []);
        assert_eq!(runs("hello there"), [plain("hello there")]);
        assert_eq!(runs("a < b > c & d"), [plain("a < b > c & d")]);
    }

    #[test]
    fn each_kind_of_emphasis_is_read() {
        assert_eq!(
            runs("a **b** c"),
            [plain("a "), run("b", BOLD), plain(" c")]
        );
        assert_eq!(
            runs("a *b* c"),
            [plain("a "), run("b", ITALIC), plain(" c")]
        );
        assert_eq!(
            runs("a _b_ c"),
            [plain("a "), run("b", ITALIC), plain(" c")]
        );
        assert_eq!(
            runs("__b__"),
            [run(
                "b",
                Style {
                    underline: true,
                    ..PLAIN
                }
            )]
        );
        assert_eq!(
            runs("~~b~~"),
            [run(
                "b",
                Style {
                    strike: true,
                    ..PLAIN
                }
            )]
        );
        assert_eq!(
            runs("***b***"),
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
            runs("**bold *and italic* bold**"),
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
            runs("run `a *b* _c_` now"),
            [plain("run "), run("a *b* _c_", CODE), plain(" now")]
        );
        assert_eq!(runs("``a ` b``"), [run("a ` b", CODE)]);
        assert_eq!(runs("` padded `"), [run("padded", CODE)]);
        // A marker inside code does not close one outside it.
        assert_eq!(
            runs("*a `*` b*"),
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
            runs("```rust\nfn main() {}\n```"),
            [run("fn main() {}", CODE)]
        );
        assert_eq!(runs("```\nplain\n```"), [run("plain", CODE)]);
        assert_eq!(runs("```a b\nc```"), [run("a b\nc", CODE)]);
        assert_eq!(
            runs("before ```x``` after"),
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
            let runs = runs(text);
            assert_eq!(runs, [plain(text)], "{text}");
        }
    }

    #[test]
    fn a_backslash_makes_a_marker_a_letter() {
        assert_eq!(runs(r"\*not italic\*"), [plain("*not italic*")]);
        // The escaped star is a letter; what is left, `*bold**`, does not match up.
        assert_eq!(runs(r"\**bold**"), [plain("**bold**")]);
        assert_eq!(runs(r"a \\ b"), [plain(r"a \ b")]);
        // A backslash before a letter is a backslash.
        assert_eq!(runs(r"C:\temp"), [plain(r"C:\temp")]);
    }

    #[test]
    fn a_word_with_underscores_is_not_italic_but_a_phrase_is() {
        assert_eq!(runs("a_b_c"), [plain("a_b_c")]);
        assert_eq!(runs("_a_b_"), [run("a_b", ITALIC)]);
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
            let shown = text(&runs(typed));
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
        assert_eq!(text(&runs(&openers)), openers);
        // Runs of backticks that are all of different lengths: none closes.
        let mut ticks = String::new();
        for n in 1..80 {
            ticks.push_str(&"`".repeat(n));
            ticks.push(' ');
        }
        assert_eq!(text(&runs(&ticks)), ticks);
        let nested = "*a **b __c ~~d ".repeat(500);
        assert_eq!(text(&runs(&nested)), nested);
        // Closing markers that never fit.
        let stars = format!("*{}", "a* ".repeat(MAX_CHARS));
        let _ = runs(&stars);
        // A very long text is cut for reading, and the rest comes back as typed.
        let long = format!("**a**{}", "b".repeat(MAX_CHARS * 3));
        let runs = runs(&long);
        assert_eq!(runs[0], run("a", BOLD));
        assert_eq!(text(&runs).chars().count(), 1 + MAX_CHARS * 3);
    }

    #[test]
    fn nesting_goes_only_so_deep() {
        let deep = format!("{}x{}", "*_".repeat(20), "_*".repeat(20));
        let runs = runs(&deep);
        assert_ne!(text(&runs), "");
    }

    fn link(address: &str) -> Run {
        Run {
            text: address.to_owned(),
            style: PLAIN,
            link: Some(address.to_owned()),
        }
    }

    const SPOILER: Style = Style {
        spoiler: true,
        ..PLAIN
    };

    #[test]
    fn a_spoiler_is_marked_and_a_lone_bar_is_a_bar() {
        assert_eq!(
            runs("a ||b|| c"),
            [plain("a "), run("b", SPOILER), plain(" c")]
        );
        assert_eq!(runs("|| spaced ||"), [run(" spaced ", SPOILER)]);
        assert_eq!(
            runs("||**b**||"),
            [run(
                "b",
                Style {
                    bold: true,
                    spoiler: true,
                    ..PLAIN
                }
            )]
        );
        for text in ["| a | b |", "a || b", "||", "||||", "|", "a | b || c"] {
            assert_eq!(runs(text), [plain(text)], "{text}");
        }
    }

    #[test]
    fn web_addresses_are_links_and_nothing_else_is() {
        assert_eq!(
            runs("see https://example.com/a_b_c now"),
            [
                plain("see "),
                link("https://example.com/a_b_c"),
                plain(" now")
            ]
        );
        assert_eq!(
            runs("(https://example.com/x)."),
            [plain("("), link("https://example.com/x"), plain(").")]
        );
        assert_eq!(
            runs("https://en.wikipedia.org/wiki/Rust_(language), and"),
            [
                link("https://en.wikipedia.org/wiki/Rust_(language)"),
                plain(", and")
            ]
        );
        assert_eq!(
            runs("**https://example.com**"),
            [Run {
                style: BOLD,
                ..link("https://example.com")
            }]
        );
        // The underscores inside an address are not markup; the one after it is.
        assert_eq!(
            runs("_see https://example.com/a_b_"),
            [
                run("see ", ITALIC),
                Run {
                    style: ITALIC,
                    ..link("https://example.com/a_b")
                }
            ]
        );
        for text in [
            "ftp://example.com",
            "javascript:alert(1)",
            "file:///etc/passwd",
            "xhttps://example.com",
            "https://",
            "https://...",
            "www.example.com",
            "mailto:a@example.com",
        ] {
            assert!(runs(text).iter().all(|r| r.link.is_none()), "{text}");
        }
    }

    #[test]
    fn words_cannot_hide_where_a_link_goes() {
        // The address is shown as it is, and is the link, whatever the words.
        assert_eq!(
            runs("[safe](https://evil.example/x)"),
            [plain("[safe]("), link("https://evil.example/x"), plain(")")]
        );
        assert_eq!(
            runs("`https://example.com`"),
            [run("https://example.com", CODE)]
        );
        let long = format!("https://example.com/{}", "a".repeat(MAX_URL));
        assert!(runs(&long).iter().all(|r| r.link.is_none()));
    }

    #[test]
    fn only_what_runs_could_link_is_a_web_address() {
        assert!(is_web_address("https://example.com/path?q=1&r=2#top"));
        assert!(is_web_address("http://localhost:8080"));
        for text in [
            "",
            "https://",
            "javascript:alert(1)",
            "file:///etc/passwd",
            " https://example.com",
            "https://example.com ",
            "https://example.com/a b",
            "https://example.com/\u{0}x",
            "https://example.com\n",
            "https://example.com.",
            "x https://example.com",
        ] {
            assert!(!is_web_address(text), "{text:?}");
        }
    }

    fn kinds(text: &str) -> Vec<Kind> {
        blocks(text).iter().map(|b| b.kind).collect()
    }

    fn words(block: &Block) -> String {
        text(&block.runs)
    }

    #[test]
    fn plain_lines_are_one_text_block_and_blank_lines_end_it() {
        assert_eq!(blocks(""), []);
        assert_eq!(kinds("one\ntwo"), [Kind::Text]);
        assert_eq!(words(&blocks("one\ntwo")[0]), "one\ntwo");
        assert_eq!(kinds("one\n\n\ntwo"), [Kind::Text, Kind::Text]);
        assert_eq!(kinds("\n\n"), []);
    }

    #[test]
    fn quotes_headings_small_print_and_lists_are_told_apart() {
        let all = blocks(
            "# Big\n## Medium\n### Small\n-# fine print\n> quoted\n> twice\ntext\n- a\n* b\n1. c\n  - d",
        );
        let kinds: Vec<Kind> = all.iter().map(|b| b.kind).collect();
        assert_eq!(
            kinds,
            [
                Kind::Heading(1),
                Kind::Heading(2),
                Kind::Heading(3),
                Kind::Small,
                Kind::Quote,
                Kind::Text,
                Kind::Item {
                    depth: 0,
                    number: None
                },
                Kind::Item {
                    depth: 0,
                    number: None
                },
                Kind::Item {
                    depth: 0,
                    number: Some(1)
                },
                Kind::Item {
                    depth: 1,
                    number: None
                },
            ]
        );
        assert_eq!(words(&all[0]), "Big");
        assert!(all[0].runs.iter().all(|r| r.style.bold));
        assert_eq!(words(&all[3]), "fine print");
        assert_eq!(words(&all[4]), "quoted\ntwice");
        assert_eq!(words(&all[9]), "d");
    }

    #[test]
    fn a_quote_to_the_end_takes_the_lines_after_it() {
        let all = blocks("before\n>>> a\nb\n# not a heading");
        assert_eq!(all.len(), 2);
        assert_eq!(all[1].kind, Kind::Quote);
        assert_eq!(words(&all[1]), "a\nb\n# not a heading");
    }

    #[test]
    fn inline_markup_is_read_inside_blocks() {
        let all = blocks("> **bold** quote\n- *item* https://example.com");
        assert_eq!(all[0].runs[0], run("bold", BOLD));
        assert_eq!(all[1].runs[0], run("item", ITALIC));
        assert_eq!(
            all[1].runs.last().and_then(|r| r.link.as_deref()),
            Some("https://example.com")
        );
    }

    #[test]
    fn what_looks_like_a_block_but_is_not_stays_text() {
        for text in [
            "#hashtag",
            "#### four",
            "# ",
            "#",
            "-# ",
            "-#nospace",
            "-",
            "- ",
            "1.",
            "1.5 is a number",
            "1234567890. too long",
            ".. dots",
            "a > b",
            ">no space",
            "2 - 1",
        ] {
            let all = blocks(text);
            assert_eq!(
                all.iter().map(|b| b.kind).collect::<Vec<_>>(),
                [Kind::Text],
                "{text}"
            );
            assert_eq!(words(&all[0]), text, "{text}");
        }
    }

    #[test]
    fn a_code_block_keeps_its_lines_together() {
        let all = blocks("```\n> not a quote\n# not a heading\n- not an item\n```\nafter");
        assert_eq!(all.len(), 1);
        assert_eq!(
            words(&all[0]),
            "> not a quote\n# not a heading\n- not an item\nafter"
        );
        assert_eq!(all[0].runs[0].style, CODE);
        // A block that never ends is not one.
        let open = blocks("```\n> quote");
        assert_eq!(
            open.iter().map(|b| b.kind).collect::<Vec<_>>(),
            [Kind::Text, Kind::Quote]
        );
    }

    #[test]
    fn the_blocks_are_bounded_and_nothing_is_lost() {
        let many = "- x\n".repeat(MAX_CHARS / 4);
        let all = blocks(&many);
        assert_eq!(all.len(), MAX_BLOCKS + 1);
        let last = &all[MAX_BLOCKS];
        assert_eq!(last.kind, Kind::Text);
        assert_eq!(
            last.runs.len(),
            1,
            "what is past the limit is not read for markup"
        );
        // Text past the character limit is kept too, as typed.
        let long = format!("**a** {}", "b".repeat(MAX_CHARS * 2));
        let all = blocks(&long);
        assert_eq!(all[0].runs[0], run("a", BOLD));
        let total: usize = all.iter().map(|b| words(b).chars().count()).sum();
        assert_eq!(total, 1 + 1 + MAX_CHARS * 2);
    }

    #[test]
    fn hostile_text_does_not_get_out_of_hand() {
        for text in [
            "> ".repeat(MAX_CHARS),
            "#".repeat(MAX_CHARS),
            "||".repeat(MAX_CHARS),
            "https://".repeat(MAX_CHARS / 8),
            "(".repeat(MAX_CHARS),
            "\n".repeat(MAX_CHARS),
            "1. ".repeat(MAX_CHARS),
            "http://a.b/*_~|".repeat(MAX_CHARS / 15),
        ] {
            let _ = blocks(&text);
        }
    }
}
