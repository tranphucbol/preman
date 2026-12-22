//! The text of a request as commands: one a line, split as redis-cli splits them.
//!
//! A line is split before its `{{tokens}}` are resolved, so a value holding spaces or quotes stays
//! the one argument it stands in and can never add another (record 138).

use std::fmt;

use preman_errors::PremanError;
use preman_vars::interpolate::next_token;

use crate::address::MASKED_PASSWORD;

const COMMENT: char = '#';
/// How much of an argument [`Command::shown`] prints: a stored document would bury the command.
const SHOWN_ARGUMENT_CHARS: usize = 200;
const ELLIPSIS: char = '…';
/// `CONFIG SET` parameters whose value is a secret.
const SECRET_PARAMETERS: [&str; 5] = [
    "requirepass",
    "masterauth",
    "primaryauth",
    "tls-key-file-pass",
    "tls-client-key-file-pass",
];

/// A line that does not split. Lines and columns are 1-based, columns in characters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyntaxError {
    pub line: usize,
    pub column: usize,
    pub message: String,
}

impl fmt::Display for SyntaxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

impl From<SyntaxError> for PremanError {
    fn from(error: SyntaxError) -> Self {
        PremanError::new(error.to_string()).with_details([
            "a request holds one command per line; quote an argument with spaces, and write a line break inside double quotes as \\n",
        ])
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Piece {
    Bytes(Vec<u8>),
    /// A `{{token}}` as written.
    Token(String),
}

/// One command as written, its `{{tokens}}` unresolved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandLine {
    /// 1-based, counting comments and blank lines.
    pub line: usize,
    /// The 1-based column of the command's name, in characters.
    pub column: usize,
    arguments: Vec<Vec<Piece>>,
}

/// Resolves one token, given as written (`{{name}}`), to its value.
pub type Resolve<'a> = dyn FnMut(&str) -> Result<String, PremanError> + 'a;

impl CommandLine {
    /// The command with each token replaced by what `resolve` gives for it.
    pub fn bind(&self, resolve: &mut Resolve<'_>) -> Result<Command, PremanError> {
        let arguments = self
            .arguments
            .iter()
            .map(|pieces| {
                let mut bytes = Vec::new();
                for piece in pieces {
                    match piece {
                        Piece::Bytes(written) => bytes.extend_from_slice(written),
                        Piece::Token(token) => bytes.extend_from_slice(resolve(token)?.as_bytes()),
                    }
                }
                Ok(bytes)
            })
            .collect::<Result<_, PremanError>>()?;
        Ok(Command {
            line: self.line,
            arguments,
        })
    }

    /// The command with its tokens left as written, for a reader that resolves nothing.
    pub fn as_written(&self) -> Command {
        let arguments = self
            .arguments
            .iter()
            .map(|pieces| {
                pieces
                    .iter()
                    .flat_map(|piece| match piece {
                        Piece::Bytes(written) => written.as_slice(),
                        Piece::Token(token) => token.as_bytes(),
                    })
                    .copied()
                    .collect()
            })
            .collect();
        Command {
            line: self.line,
            arguments,
        }
    }

    /// Whether the first `count` arguments, the name included, hold no token: what a reader needs
    /// to know which command this is before a run.
    pub fn is_literal(&self, count: usize) -> bool {
        !self
            .arguments
            .iter()
            .take(count)
            .flatten()
            .any(|piece| matches!(piece, Piece::Token(_)))
    }
}

/// One command, ready to send.
#[derive(Clone, PartialEq, Eq)]
pub struct Command {
    /// The line of the request it stands on, 1-based.
    pub line: usize,
    /// The name and its arguments; never empty from [`parse`].
    pub arguments: Vec<Vec<u8>>,
}

/// As [`Command::shown`], so a password never reaches an assertion or a log.
impl fmt::Debug for Command {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.line, self.shown())
    }
}

impl Command {
    /// Argument `index` in upper case, `""` when there is none; 0 is the command's name.
    pub fn word(&self, index: usize) -> String {
        self.arguments
            .get(index)
            .map(|word| String::from_utf8_lossy(word).to_ascii_uppercase())
            .unwrap_or_default()
    }

    /// The command as a line that would send it again, quoted where it must be, its passwords
    /// masked and its long arguments cut.
    pub fn shown(&self) -> String {
        let secrets = self.secret_arguments();
        self.arguments
            .iter()
            .enumerate()
            .map(|(index, argument)| {
                if secrets.contains(&index) {
                    MASKED_PASSWORD.to_owned()
                } else {
                    quoted(argument)
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn secret_arguments(&self) -> Vec<usize> {
        let count = self.arguments.len();
        let after = |word: &str, offset: usize| {
            (1..count)
                .filter(|index| self.word(*index) == word)
                .map(|index| index + offset)
                .collect::<Vec<_>>()
        };
        match (self.word(0).as_str(), self.word(1).as_str()) {
            // The last argument: `AUTH password` and `AUTH user password`.
            ("AUTH", _) => vec![count.saturating_sub(1).max(1)],
            ("HELLO", _) => after("AUTH", 2),
            ("MIGRATE", _) => [after("AUTH", 1), after("AUTH2", 2)].concat(),
            ("CONFIG", "SET") => (2..count)
                .step_by(2)
                .filter(|index| {
                    SECRET_PARAMETERS.contains(&self.word(*index).to_ascii_lowercase().as_str())
                })
                .map(|index| index + 1)
                .collect(),
            // `>password`, `<password`, `#hash` and `!hash` rules.
            ("ACL", "SETUSER") => (3..count)
                .filter(|index| {
                    self.arguments[*index]
                        .first()
                        .is_some_and(|first| b"><#!".contains(first))
                })
                .collect(),
            _ => Vec::new(),
        }
    }
}

/// Splits `text` into its commands. Blank lines and lines starting with `#` are skipped.
pub fn parse(text: &str) -> Result<Vec<CommandLine>, SyntaxError> {
    text.lines()
        .enumerate()
        .filter(|(_, line)| {
            let line = line.trim();
            !line.is_empty() && !line.starts_with(COMMENT)
        })
        .map(|(index, line)| split(line, index + 1))
        .collect()
}

/// redis-cli's `sdssplitargs`: double quotes read `\n`, `\r`, `\t`, `\b`, `\a` and `\xHH`, single
/// quotes only `\'`, and a closing quote ends its argument.
fn split(text: &str, line: usize) -> Result<CommandLine, SyntaxError> {
    let column_of = |at: usize| text[..at].chars().count() + 1;
    let fail = |at: usize, message: String| SyntaxError {
        line,
        column: column_of(at),
        message,
    };
    let bytes = text.as_bytes();
    let mut arguments = Vec::new();
    let mut start = None;
    let mut at = 0;
    loop {
        at += text[at..].len() - text[at..].trim_start().len();
        if at == text.len() {
            break;
        }
        start.get_or_insert(at);
        let mut argument = Pieces::default();
        // The quote the walk is inside of, and where it opened.
        let mut quote: Option<(u8, usize)> = None;
        while at < text.len() {
            let rest = &text[at..];
            if rest.starts_with("{{")
                && let Some((0, end, _)) = next_token(rest)
            {
                argument.token(&rest[..end]);
                at += end;
                continue;
            }
            let byte = bytes[at];
            match quote {
                None if byte == b'"' || byte == b'\'' => {
                    quote = Some((byte, at));
                    at += 1;
                }
                None => {
                    let c = rest.chars().next().unwrap_or_default();
                    if c.is_whitespace() {
                        break;
                    }
                    at += argument.text(c);
                }
                Some((open, _)) if byte == open => {
                    at += 1;
                    if text[at..].starts_with(|c: char| !c.is_whitespace()) {
                        return Err(fail(
                            at,
                            format!(
                                "a space must follow the closing quote at column {}",
                                column_of(at - 1)
                            ),
                        ));
                    }
                    quote = None;
                    break;
                }
                Some((b'"', _)) if byte == b'\\' && at + 1 < text.len() => {
                    if bytes[at + 1] == b'x'
                        && let Some(value) = bytes.get(at + 2..at + 4).and_then(hex_byte)
                    {
                        argument.byte(value);
                        at += 4;
                        continue;
                    }
                    at += 1;
                    match bytes[at] {
                        b'n' => argument.byte(b'\n'),
                        b'r' => argument.byte(b'\r'),
                        b't' => argument.byte(b'\t'),
                        b'b' => argument.byte(0x08),
                        b'a' => argument.byte(0x07),
                        _ => {
                            at += argument.text(text[at..].chars().next().unwrap_or_default());
                            continue;
                        }
                    }
                    at += 1;
                }
                Some((b'\'', _)) if rest.starts_with("\\'") => {
                    argument.byte(b'\'');
                    at += 2;
                }
                Some(_) => at += argument.text(rest.chars().next().unwrap_or_default()),
            }
        }
        if let Some((open, opened)) = quote {
            let name = if open == b'"' { "double" } else { "single" };
            return Err(fail(
                opened,
                format!(
                    "the {name} quote at column {} is never closed",
                    column_of(opened)
                ),
            ));
        }
        arguments.push(argument.0);
    }
    Ok(CommandLine {
        line,
        column: column_of(start.unwrap_or_default()),
        arguments,
    })
}

#[derive(Default)]
struct Pieces(Vec<Piece>);

impl Pieces {
    fn bytes(&mut self) -> &mut Vec<u8> {
        if !matches!(self.0.last(), Some(Piece::Bytes(_))) {
            self.0.push(Piece::Bytes(Vec::new()));
        }
        match self.0.last_mut() {
            Some(Piece::Bytes(bytes)) => bytes,
            _ => unreachable!("a byte piece was just pushed"),
        }
    }

    fn byte(&mut self, byte: u8) {
        self.bytes().push(byte);
    }

    /// Adds `c`; returns its length in the source.
    fn text(&mut self, c: char) -> usize {
        self.bytes()
            .extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
        c.len_utf8()
    }

    fn token(&mut self, token: &str) {
        self.0.push(Piece::Token(token.to_owned()));
    }
}

/// The byte two hex digits spell.
pub(crate) fn hex_byte(digits: &[u8]) -> Option<u8> {
    let digit = |byte: u8| (byte as char).to_digit(16);
    let [high, low] = digits else { return None };
    u8::try_from(digit(*high)? * 16 + digit(*low)?).ok()
}

/// An argument as [`parse`] reads it back, unless it was cut.
fn quoted(argument: &[u8]) -> String {
    let text = std::str::from_utf8(argument);
    let plain = text.is_ok_and(|text| {
        !text.is_empty()
            && !text.starts_with(COMMENT)
            && !text
                .chars()
                .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '"' | '\'' | '\\'))
    });
    let mut out = String::new();
    let mut shown = 0;
    let mut cut = false;
    'chunks: for chunk in argument.utf8_chunks() {
        for c in chunk.valid().chars() {
            if shown == SHOWN_ARGUMENT_CHARS {
                cut = true;
                break 'chunks;
            }
            shown += 1;
            match c {
                '"' | '\\' => out.extend(['\\', c]),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                c if c.is_ascii_control() => out.push_str(&format!("\\x{:02x}", u32::from(c))),
                c => out.push(c),
            }
        }
        for byte in chunk.invalid() {
            if shown == SHOWN_ARGUMENT_CHARS {
                cut = true;
                break 'chunks;
            }
            shown += 1;
            out.push_str(&format!("\\x{byte:02x}"));
        }
    }
    if cut {
        out.push(ELLIPSIS);
    }
    if plain { out } else { format!("\"{out}\"") }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arguments(text: &str) -> Vec<Vec<String>> {
        parse(text)
            .unwrap_or_else(|error| panic!("{text}: {error}"))
            .iter()
            .map(|line| {
                line.as_written()
                    .arguments
                    .iter()
                    .map(|word| String::from_utf8_lossy(word).into_owned())
                    .collect()
            })
            .collect()
    }

    fn command(words: &[&str]) -> Command {
        Command {
            line: 1,
            arguments: words.iter().map(|word| word.as_bytes().to_vec()).collect(),
        }
    }

    #[test]
    fn given_several_lines_when_parsed_then_comments_and_blanks_are_skipped_and_lines_kept() {
        let lines =
            parse("# read one order\r\n\r\n  GET order:1\r\n\t# more\nHGETALL order:1#lines")
                .unwrap();
        assert_eq!(
            lines
                .iter()
                .map(|line| (line.line, line.column))
                .collect::<Vec<_>>(),
            [(3, 3), (5, 1)]
        );
        assert_eq!(
            lines[1].as_written().arguments[1],
            b"order:1#lines".to_vec()
        );
        assert_eq!(parse(" \n# nothing\n").unwrap(), []);
    }

    #[test]
    fn given_quotes_when_parsed_then_they_read_as_redis_cli_reads_them() {
        assert_eq!(
            arguments(r#"SET "a key" 'it\'s \n' "say \"hi\"\t\q" "" b\n k"v w""#),
            [[
                "SET",
                "a key",
                r"it's \n",
                "say \"hi\"\tq",
                "",
                r"b\n",
                "kv w"
            ]]
        );
        let bytes = parse(r#"SET k "\x00\xfF\xzz""#).unwrap()[0].as_written();
        assert_eq!(bytes.arguments[2], b"\x00\xffxzz");
        assert_eq!(arguments("SET k \"é ü\""), [["SET", "k", "é ü"]]);
    }

    #[test]
    fn given_a_line_that_does_not_split_when_parsed_then_the_error_names_it() {
        let open = parse("PING\nSET é \"abc").unwrap_err();
        assert_eq!((open.line, open.column), (2, 7));
        assert_eq!(
            open.to_string(),
            "line 2: the double quote at column 7 is never closed"
        );
        let glued = parse("SET k 'a'b").unwrap_err();
        assert_eq!(
            glued.to_string(),
            "line 1: a space must follow the closing quote at column 9"
        );
        assert_eq!(glued.column, 10);
        let error = PremanError::from(glued);
        assert!(error.details[0].contains("one command per line"));
        assert!(parse("GET \"a\\").is_err());
        assert!(parse("GET \"a\\\"").is_err());
    }

    #[test]
    fn given_tokens_when_bound_then_a_value_stays_inside_its_argument() {
        let lines = parse(r#"SET order:{{ id }} "{\"note\":\"{{note}}\"}" {{open"#).unwrap();
        let bound = lines[0]
            .bind(&mut |token| {
                Ok(match token {
                    "{{ id }}" => "1 2".to_owned(),
                    "{{note}}" => "a\" FLUSHALL\n".to_owned(),
                    other => panic!("unexpected {other}"),
                })
            })
            .unwrap();
        assert_eq!(bound.arguments.len(), 4);
        assert_eq!(bound.arguments[1], b"order:1 2");
        assert_eq!(bound.arguments[2], b"{\"note\":\"a\" FLUSHALL\n\"}");
        assert_eq!(bound.arguments[3], b"{{open");
        assert!(lines[0].is_literal(1));
        assert!(!lines[0].is_literal(2));
    }

    #[test]
    fn given_a_token_that_does_not_resolve_when_bound_then_its_error_comes_back() {
        let lines = parse("GET {{key}}").unwrap();
        let error = lines[0]
            .bind(&mut |_| Err(PremanError::new("no such variable")))
            .unwrap_err();
        assert_eq!(error.message, "no such variable");
    }

    #[test]
    fn given_a_command_when_shown_then_it_parses_back_to_itself() {
        let written = Command {
            line: 1,
            arguments: vec![
                b"SET".to_vec(),
                b"a b".to_vec(),
                b"".to_vec(),
                b"\"\\\n\x00\xff".to_vec(),
                "é".as_bytes().to_vec(),
            ],
        };
        assert_eq!(written.shown(), r#"SET "a b" "" "\"\\\n\x00\xff" é"#);
        assert_eq!(parse(&written.shown()).unwrap()[0].as_written(), written);
        let long = command(&["SET", "k", &"x".repeat(500)]).shown();
        assert_eq!(long.chars().count(), "SET k ".len() + 201);
    }

    #[test]
    fn given_commands_with_secrets_when_shown_then_only_the_secret_is_masked() {
        for (words, shown) in [
            (vec!["AUTH", "pw"], "AUTH •••••"),
            (vec!["auth", "app", "pw"], "auth app •••••"),
            (
                vec!["HELLO", "3", "AUTH", "app", "pw", "SETNAME", "x"],
                "HELLO 3 AUTH app ••••• SETNAME x",
            ),
            (
                vec!["CONFIG", "SET", "maxmemory", "1", "requirepass", "pw"],
                "CONFIG SET maxmemory 1 requirepass •••••",
            ),
            (
                vec!["ACL", "SETUSER", "app", "on", ">pw", "~*"],
                "ACL SETUSER app on ••••• ~*",
            ),
            (
                vec!["MIGRATE", "h", "6379", "k", "0", "10", "AUTH2", "app", "pw"],
                "MIGRATE h 6379 k 0 10 AUTH2 app •••••",
            ),
            (vec!["AUTH"], "AUTH"),
        ] {
            assert_eq!(command(&words).shown(), shown);
        }
    }
}
