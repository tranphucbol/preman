//! What may move a terminal (record 155). A control character is printed only when preman marked
//! it: its own colours, and data on its way to a file or another program. Every other one came from
//! a server, a script or a file, and is printed as `\u001b`, so it cannot clear the screen, set the
//! window's title or paint a result.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::io::IsTerminal;
use std::sync::LazyLock;

use preman_errors::PremanError;

/// What an error puts before each entry of a list in its details.
const LIST_INDENT: &str = "  ";

/// Stands before a control character preman means to print. Random in each process and removed as
/// the text is written, so text from elsewhere cannot hold it.
static MARK: LazyLock<String> = LazyLock::new(|| {
    format!(
        "\u{1b}<{:016x}>",
        RandomState::new().build_hasher().finish()
    )
});

fn push_escaped(next: char, shown: &mut String) {
    shown.push_str(&format!("\\u{:04x}", u32::from(next)));
}

/// `text` with every control character but a tab and a line break written as `\u001b`.
pub fn printable(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    let mut rest = text.chars().peekable();
    while let Some(next) = rest.next() {
        let breaks = matches!(next, '\n' | '\t') || (next == '\r' && rest.peek() == Some(&'\n'));
        if next.is_control() && !breaks {
            push_escaped(next, &mut shown);
        } else {
            shown.push(next);
        }
    }
    shown
}

/// [`printable`] for a value with one line to itself, such as a test's name: its line breaks are
/// written as `\n`, so the rest of it cannot pass for a line of preman's own.
pub fn printable_line(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    for next in text.chars() {
        match next {
            '\n' => shown.push_str("\\n"),
            '\r' => shown.push_str("\\r"),
            '\t' => shown.push(next),
            _ if next.is_control() => push_escaped(next, &mut shown),
            _ => shown.push(next),
        }
    }
    shown
}

/// A line preman put together, colours and all, from values that may hold a line break: each break
/// is written as `\n`, so what follows it cannot pass for a line of preman's own.
pub fn one_line(line: &str) -> String {
    line.replace('\r', "\\r").replace('\n', "\\n")
}

/// `lines` under each other, each of them [`one_line`].
pub fn lined(lines: &[String]) -> String {
    let lines: Vec<String> = lines.iter().map(|line| one_line(line)).collect();
    lines.join("\n")
}

/// One of an error's details. An indented one is an entry of a list, such as the environments there
/// are, and is [`one_line`]; another may be a server's or a parser's text of several lines.
pub fn detail(text: &str) -> String {
    if text.starts_with(LIST_INDENT) {
        one_line(text)
    } else {
        text.to_owned()
    }
}

/// `error`, whose details are names or problems with a line each, each of them [`one_line`].
pub fn one_line_details(mut error: PremanError) -> PremanError {
    for detail in &mut error.details {
        *detail = one_line(detail);
    }
    error
}

/// `text` with its control characters marked, so [`settled`] leaves them as they are.
pub fn marked(text: &str) -> String {
    let mut kept = String::with_capacity(text.len());
    for next in text.chars() {
        if next.is_control() && !matches!(next, '\n' | '\t') {
            kept.push_str(&MARK);
        }
        kept.push(next);
    }
    kept
}

/// A body, or other text somebody may save or parse: as it came, unless a terminal shows it.
pub fn data(text: &str) -> String {
    data_for(text, std::io::stdout().is_terminal())
}

fn data_for(text: &str, terminal: bool) -> String {
    if terminal {
        text.to_owned()
    } else {
        marked(text)
    }
}

/// What is written: marked control characters as they are, every other one escaped.
pub fn settled(text: &str) -> String {
    let mut written = String::with_capacity(text.len());
    let mut parts = text.split(MARK.as_str());
    written.push_str(&printable(parts.next().unwrap_or_default()));
    for part in parts {
        let mut rest = part.chars();
        written.extend(rest.next());
        written.push_str(&printable(rest.as_str()));
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOSTILE: &str = "a\tb\r\nc\nd\re\u{1b}[2J\u{7f}\u{9b}é";
    const SHOWN: &str = "a\tb\r\nc\nd\\u000de\\u001b[2J\\u007f\\u009bé";

    #[test]
    fn given_control_characters_when_printed_then_all_but_tabs_and_line_breaks_are_escaped() {
        assert_eq!(printable(HOSTILE), SHOWN);
        assert_eq!(settled(HOSTILE), SHOWN);
    }

    #[test]
    fn given_a_value_with_one_line_to_itself_when_printed_then_its_line_breaks_are_escaped() {
        assert_eq!(printable_line("a\r\n✓ b\tc\u{1b}"), "a\\r\\n✓ b\tc\\u001b");
    }

    #[test]
    fn given_a_body_when_a_terminal_shows_it_then_it_is_escaped_and_otherwise_as_it_came() {
        assert_eq!(settled(&data_for(HOSTILE, true)), SHOWN);
        assert_eq!(settled(&data_for(HOSTILE, false)), HOSTILE);
    }

    #[test]
    fn given_a_mark_from_elsewhere_when_written_then_its_control_character_is_escaped() {
        let forged = "\u{1b}<0000000000000000>\u{1b}[32m✓ 200 OK";
        assert_eq!(
            settled(forged),
            "\\u001b<0000000000000000>\\u001b[32m✓ 200 OK"
        );
    }
}
