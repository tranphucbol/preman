//! The text of a request as its one command, split as redis-cli splits a line.
//!
//! The text is split before its `{{tokens}}` are resolved, so a value holding spaces, quotes or
//! line breaks stays the one argument it stands in and can never add another (record 138).

use std::fmt;

use preman_errors::PremanError;
use preman_vars::interpolate::next_token;

use crate::address::{MASKED_PASSWORD, Secrets};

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
/// The same for `SENTINEL SET` and `SENTINEL CONFIG SET`.
const SENTINEL_SECRET_PARAMETERS: [&str; 2] = ["auth-pass", "sentinel-pass"];
/// The first characters of the `ACL SETUSER` rules that hold a password or its hash.
const SECRET_RULES: &[u8] = b"><#!";

/// Why a text is not one command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// Nothing but blank lines and comments.
    Empty,
    /// A quote that is never closed, or text glued to a closing one.
    Quoting,
    /// More text on a line after the command's own, outside quotes.
    SecondCommand,
}

impl Fault {
    /// What to do about it.
    pub fn remedy(self) -> &'static str {
        match self {
            Self::Empty => "write the command, such as GET order:1",
            Self::Quoting => {
                "quote an argument the way redis-cli does; inside double quotes a quote is \\\""
            }
            Self::SecondCommand => {
                "move it to a request of its own, or join the lines when they are one command"
            }
        }
    }
}

/// A text that is not one command. The place is 1-based, its column in characters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyntaxError {
    pub fault: Fault,
    pub line: usize,
    pub column: usize,
    pub message: String,
}

impl fmt::Display for SyntaxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<SyntaxError> for PremanError {
    fn from(error: SyntaxError) -> Self {
        PremanError::new(error.message).with_details([error.fault.remedy()])
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Piece {
    Bytes(Vec<u8>),
    /// A `{{token}}` as written.
    Token(String),
}

/// The command as written, its `{{tokens}}` unresolved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandText {
    /// The 1-based line its name stands on.
    pub line: usize,
    /// The 1-based column of the command's name, in characters.
    pub column: usize,
    arguments: Vec<Vec<Piece>>,
}

/// Resolves one token, given as written (`{{name}}`), to its value.
pub type Resolve<'a> = dyn FnMut(&str) -> Result<String, PremanError> + 'a;

impl CommandText {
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
        Ok(Command { arguments })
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
        Command { arguments }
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

/// A command ready to send.
#[derive(Clone, PartialEq, Eq)]
pub struct Command {
    /// The name and its arguments; never empty from [`parse`].
    pub arguments: Vec<Vec<u8>>,
}

/// As [`Command::shown`], so a password never reaches an assertion or a log.
impl fmt::Debug for Command {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.shown())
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

    /// A server's words without the command's passwords, which an error can repeat: `ACL SETUSER`
    /// quotes the rule it refuses.
    pub(crate) fn without_secrets(&self, text: &str) -> String {
        Secrets::new(self.secrets()).hide(text)
    }

    /// The command's passwords. An `ACL SETUSER` rule is there with its first character, which says
    /// what it does, and without it.
    pub(crate) fn secrets(&self) -> Vec<String> {
        self.secret_arguments()
            .into_iter()
            .filter_map(|index| self.arguments.get(index))
            .flat_map(|argument| {
                let secret = String::from_utf8_lossy(argument).into_owned();
                let bare = secret
                    .strip_prefix(|first: char| {
                        u8::try_from(first).is_ok_and(|first| SECRET_RULES.contains(&first))
                    })
                    .map(str::to_owned);
                [Some(secret), bare].into_iter().flatten()
            })
            .collect()
    }

    fn secret_arguments(&self) -> Vec<usize> {
        let count = self.arguments.len();
        let after = |word: &str, offset: usize| {
            (1..count)
                .filter(|index| self.word(*index) == word)
                .map(|index| index + offset)
                .collect::<Vec<_>>()
        };
        let values_of = |first: usize, names: &[&str]| {
            (first..count)
                .step_by(2)
                .filter(|index| names.contains(&self.word(*index).to_ascii_lowercase().as_str()))
                .map(|index| index + 1)
                .collect::<Vec<_>>()
        };
        match (self.word(0).as_str(), self.word(1).as_str()) {
            // `AUTH password` and `AUTH user password`; a password with a space left unquoted
            // makes more words, all of them part of it.
            ("AUTH", _) if count > 2 => (2..count).collect(),
            ("AUTH", _) => vec![1],
            ("HELLO", _) => after("AUTH", 2),
            ("MIGRATE", _) => [after("AUTH", 1), after("AUTH2", 2)].concat(),
            ("CONFIG", "SET") => values_of(2, &SECRET_PARAMETERS),
            // After the name of the watched server, and after `CONFIG SET`.
            ("SENTINEL", "SET" | "CONFIG") => values_of(3, &SENTINEL_SECRET_PARAMETERS),
            // `>password`, `<password`, `#hash` and `!hash` rules.
            ("ACL", "SETUSER") => (3..count)
                .filter(|index| {
                    self.arguments[*index]
                        .first()
                        .is_some_and(|first| SECRET_RULES.contains(first))
                })
                .collect(),
            _ => Vec::new(),
        }
    }
}

/// Reads `text` as one command. Blank lines and lines starting with `#` around it are skipped.
///
/// The words are redis-cli's `sdssplitargs`: double quotes read `\n`, `\r`, `\t`, `\b`, `\a` and
/// `\xHH`, single quotes only `\'`, and a closing quote ends its argument. A line break inside
/// quotes is part of the argument; one outside them ends the command, because a next line could
/// as well be a second command as more of this one.
pub fn parse(text: &str) -> Result<CommandText, SyntaxError> {
    let place = |at: usize| {
        let before = &text[..at];
        let line = before.matches('\n').count() + 1;
        let column = before
            .rsplit('\n')
            .next()
            .unwrap_or_default()
            .chars()
            .count()
            + 1;
        (line, column)
    };
    let fail = |fault: Fault, at: usize, message: String| {
        let (line, column) = place(at);
        SyntaxError {
            fault,
            line,
            column,
            message,
        }
    };
    let shown_place = |at: usize| {
        let (line, column) = place(at);
        format!("line {line}, column {column}")
    };
    let bytes = text.as_bytes();
    let mut arguments = Vec::new();
    let mut start = None;
    let mut at = 0;
    loop {
        let gap = text[at..].len() - text[at..].trim_start().len();
        let starts_line = start.is_none() || text[at..at + gap].contains('\n');
        at += gap;
        if at == text.len() {
            break;
        }
        if starts_line && text[at..].starts_with(COMMENT) {
            at += text[at..].find('\n').unwrap_or(text.len() - at);
            continue;
        }
        if starts_line && start.is_some() {
            return Err(fail(
                Fault::SecondCommand,
                at,
                format!(
                    "one Redis request holds one command, and line {} starts a second",
                    place(at).0
                ),
            ));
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
                            Fault::Quoting,
                            at,
                            format!(
                                "a space must follow the closing quote at {}",
                                shown_place(at - 1)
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
                Fault::Quoting,
                opened,
                format!(
                    "the {name} quote at {} is never closed",
                    shown_place(opened)
                ),
            ));
        }
        arguments.push(argument.0);
    }
    let Some(start) = start else {
        return Err(fail(
            Fault::Empty,
            0,
            "the request holds no command".to_owned(),
        ));
    };
    let (line, column) = place(start);
    Ok(CommandText {
        line,
        column,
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

    fn arguments(text: &str) -> Vec<String> {
        parse(text)
            .unwrap_or_else(|error| panic!("{text}: {error}"))
            .as_written()
            .arguments
            .iter()
            .map(|word| String::from_utf8_lossy(word).into_owned())
            .collect()
    }

    fn command(words: &[&str]) -> Command {
        Command {
            arguments: words.iter().map(|word| word.as_bytes().to_vec()).collect(),
        }
    }

    #[test]
    fn given_comments_and_blank_lines_when_parsed_then_the_command_between_them_is_read() {
        let text = "# read one order\r\n\r\n  GET order:1#lines # x\r\n\t# done\n\n#";
        let read = parse(text).unwrap();
        assert_eq!((read.line, read.column), (3, 3));
        assert_eq!(arguments(text), ["GET", "order:1#lines", "#", "x"]);
        for text in ["", " \n# nothing\n"] {
            let error = parse(text).unwrap_err();
            assert_eq!(error.fault, Fault::Empty);
            assert_eq!(error.message, "the request holds no command");
        }
    }

    #[test]
    fn given_a_second_line_when_parsed_then_it_is_refused_and_named() {
        for text in [
            "GET a\n# then\n  DEL b",
            "XADD orders *\n\n  id 1",
            "GET 'a'\nx",
        ] {
            let error = parse(text).unwrap_err();
            assert_eq!(error.fault, Fault::SecondCommand, "{text}");
        }
        let error = parse("GET a\n# then\n  DEL b").unwrap_err();
        assert_eq!((error.line, error.column), (3, 3));
        let error = PremanError::from(error);
        assert_eq!(
            error.message,
            "one Redis request holds one command, and line 3 starts a second"
        );
        assert_eq!(error.exit_code, preman_errors::Exit::Cli);
    }

    #[test]
    fn given_a_line_break_inside_quotes_when_parsed_then_it_is_part_of_the_argument() {
        assert_eq!(
            arguments("EVAL \"local a = 1\n# not a comment\nreturn a\" 0\n"),
            ["EVAL", "local a = 1\n# not a comment\nreturn a", "0"]
        );
        assert_eq!(
            arguments("SET k '{\n}' EX 5"),
            ["SET", "k", "{\n}", "EX", "5"]
        );
    }

    #[test]
    fn given_quotes_when_parsed_then_they_read_as_redis_cli_reads_them() {
        assert_eq!(
            arguments(r#"SET "a key" 'it\'s \n' "say \"hi\"\t\q" "" b\n k"v w""#),
            [
                "SET",
                "a key",
                r"it's \n",
                "say \"hi\"\tq",
                "",
                r"b\n",
                "kv w"
            ]
        );
        let bytes = parse(r#"SET k "\x00\xfF\xzz""#).unwrap().as_written();
        assert_eq!(bytes.arguments[2], b"\x00\xffxzz");
        assert_eq!(arguments("SET k \"é ü\""), ["SET", "k", "é ü"]);
    }

    #[test]
    fn given_quotes_that_do_not_split_when_parsed_then_the_error_names_the_place() {
        let open = parse("# one\nSET é \"abc\nGET b").unwrap_err();
        assert_eq!((open.fault, open.line, open.column), (Fault::Quoting, 2, 7));
        assert_eq!(
            open.to_string(),
            "the double quote at line 2, column 7 is never closed"
        );
        let glued = parse("SET k 'a\n'b").unwrap_err();
        assert_eq!(
            glued.to_string(),
            "a space must follow the closing quote at line 2, column 1"
        );
        assert_eq!((glued.line, glued.column), (2, 2));
        assert!(PremanError::from(glued).details[0].contains("redis-cli"));
        assert!(parse("GET \"a\\").is_err());
        assert!(parse("GET \"a\\\"").is_err());
    }

    #[test]
    fn given_tokens_when_bound_then_a_value_stays_inside_its_argument() {
        let written = parse(r#"SET order:{{ id }} "{\"note\":\"{{note}}\"}" {{open"#).unwrap();
        let bound = written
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
        assert!(written.is_literal(1));
        assert!(!written.is_literal(2));
    }

    #[test]
    fn given_a_token_that_does_not_resolve_when_bound_then_its_error_comes_back() {
        let written = parse("GET {{key}}").unwrap();
        let error = written
            .bind(&mut |_| Err(PremanError::new("no such variable")))
            .unwrap_err();
        assert_eq!(error.message, "no such variable");
    }

    #[test]
    fn given_a_command_when_shown_then_it_parses_back_to_itself() {
        let written = Command {
            arguments: vec![
                b"SET".to_vec(),
                b"a b".to_vec(),
                b"".to_vec(),
                b"\"\\\n\x00\xff".to_vec(),
                "é".as_bytes().to_vec(),
            ],
        };
        assert_eq!(written.shown(), r#"SET "a b" "" "\"\\\n\x00\xff" é"#);
        assert_eq!(parse(&written.shown()).unwrap().as_written(), written);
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
            (vec!["AUTH", "app", "my", "pw"], "AUTH app ••••• •••••"),
            (
                vec!["SENTINEL", "SET", "main", "quorum", "2", "auth-pass", "pw"],
                "SENTINEL SET main quorum 2 auth-pass •••••",
            ),
            (
                vec!["sentinel", "config", "set", "sentinel-pass", "pw"],
                "sentinel config set sentinel-pass •••••",
            ),
        ] {
            assert_eq!(command(&words).shown(), shown);
        }
    }

    #[test]
    fn given_a_servers_words_when_they_repeat_a_password_then_it_is_masked() {
        let rule = command(&["ACL", "SETUSER", "app", ">hunter2"]);
        assert_eq!(
            rule.without_secrets("ERR modifier '>hunter2': hunter2 is refused"),
            "ERR modifier '•••••': ••••• is refused"
        );
        assert_eq!(command(&["AUTH", ""]).without_secrets("ERR no"), "ERR no");
    }

    #[test]
    fn given_a_password_with_line_breaks_when_repeated_on_one_line_then_it_is_masked() {
        let rule = command(&["ACL", "SETUSER", "app", ">first\r\nsecond\nthird"]);
        for words in [
            "ERR `>first  second third`, `on`, ",
            // Cut short, after one break and in the other.
            "ERR `>first  sec`, ",
            "ERR `>first `, ",
        ] {
            let shown = rule.without_secrets(words);
            assert!(shown.contains("`•••••`"), "{shown}");
            assert!(!shown.contains("first"), "{shown}");
        }
    }

    #[test]
    fn given_a_password_a_server_cut_short_when_repeated_then_its_start_is_masked() {
        let rule = command(&["ACL", "SETUSER", "app", ">hunter2-hunter3"]);
        for (words, shown) in [
            (
                "ERR unknown command `ACL`, with args beginning with: `SETUSER`, `app`, `>hunter2-hu`, ",
                "ERR unknown command `ACL`, with args beginning with: `SETUSER`, `app`, `•••••`",
            ),
            (
                "ERR unknown command 'ACL', with args beginning with: 'SETUSER' 'app' '>hunter2-hu' ",
                "ERR unknown command 'ACL', with args beginning with: 'SETUSER' 'app' '•••••'",
            ),
        ] {
            assert_eq!(rule.without_secrets(words), shown);
        }
        let login = command(&["AUTH", "authentic"]);
        let words = "ERR wrong number of arguments for 'auth' command";
        assert_eq!(login.without_secrets(words), words);
        let accented = command(&["AUTH", "caf\u{e9}s"]);
        assert_eq!(
            accented.without_secrets("ERR `caf\u{fffd}`, "),
            "ERR `•••••`"
        );
    }
}
