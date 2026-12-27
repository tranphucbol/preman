//! Whether a statement changes data, read from its words.
//!
//! SQLite refuses a write under `PRAGMA query_only`, and Postgres inside `BEGIN READ ONLY`, except
//! what [`leaves_read_only`] names. MySQL does not: DDL commits the read-only transaction and runs
//! anyway, and TiDB ignores (4.x) or refuses (5.x and later) the read-only switch. So the MySQL
//! family is classified here before anything is sent, as TableCraft does.
//!
//! For those servers this is the only guard against a single write, and it reads text a server may
//! read otherwise: its version decides which `/*! */` runs, its `sql_mode` what a backslash means.
//! So every way a server could read the text counts, and text that cannot be told is refused: a read
//! refused by mistake is a nuisance, a write let through is the fault.

/// The first words of a statement that only reads.
const READ_VERBS: [&str; 8] = [
    "SELECT", "SHOW", "EXPLAIN", "DESCRIBE", "DESC", "WITH", "VALUES", "TABLE",
];
/// Those that `EXPLAIN ANALYZE` may run.
const QUERY_VERBS: [&str; 4] = ["SELECT", "WITH", "VALUES", "TABLE"];
/// The verb whose statement never runs another one, whatever follows.
const SHOW_VERB: &str = "SHOW";
/// One verb under three names: it runs the statement it explains only with `ANALYZE`.
const EXPLAIN_VERBS: [&str; 3] = ["EXPLAIN", "DESCRIBE", "DESC"];
const ANALYZE_WORD: &str = "ANALYZE";
/// Words that make a reading statement write: a CTE before `UPDATE`, `EXPLAIN ANALYZE DELETE`,
/// `SELECT ... INTO OUTFILE`.
const WRITE_WORDS: [&str; 17] = [
    "INSERT", "UPDATE", "DELETE", "REPLACE", "MERGE", "CREATE", "ALTER", "DROP", "TRUNCATE",
    "RENAME", "GRANT", "REVOKE", "CALL", "LOAD", "LOCK", "OUTFILE", "DUMPFILE",
];
/// TiDB's `IMPORT INTO`, which only `EXPLAIN ANALYZE` could put behind a reading verb. Elsewhere it
/// is a likely column name.
const IMPORT_WORD: &str = "IMPORT";
/// `SELECT ... FOR UPDATE` locks rows and writes nothing.
const FOR_WORD: &str = "FOR";
const UPDATE_WORD: &str = "UPDATE";

/// The functions that move a sequence, and the words of the other way to write the first.
const SEQUENCE_FUNCTIONS: [&str; 2] = ["NEXTVAL", "SETVAL"];
const NEXT_WORD: &str = "NEXT";
const VALUE_WORD: &str = "VALUE";

const SET_VERB: &str = "SET";

const COMMENT_OPEN: &[u8] = b"/*";
const COMMENT_CLOSE: &[u8] = b"*/";
const DASHES: &[u8] = b"--";
const HINT_MARK: &[u8] = b"+";
/// What follows `/*` in a comment that MySQL and MariaDB (`!`), MariaDB alone (`M!`) or TiDB (`T!`)
/// runs as code.
const EXECUTABLE_MARKS: [&[u8]; 3] = [b"!", b"M!", b"T!"];
/// What may stand in one beside letters, digits and [`SPACES`]. No quote, `\`, `#` or `;`: a server
/// that skips the comment and one that runs it would then differ on where it ends.
const EXECUTABLE_PUNCTUATION: &[u8] = b"_$.,()[]=<>+-*/%@:!&|^~?";
/// The space of the servers' grammar; any other control character is suspect.
const SPACES: [u8; 6] = [b' ', b'\t', b'\n', 0x0b, 0x0c, b'\r'];
/// The words outside every executable comment.
pub(crate) const OUTSIDE: usize = 0;

/// The quotes in which a backslash escapes: by default, under `ANSI_QUOTES` (a `"` then quotes a
/// name), and under `NO_BACKSLASH_ESCAPES`. The server's `sql_mode` is not known here.
pub(crate) const ESCAPING_QUOTES: [&[u8]; 3] = [b"'\"", b"'", b""];
/// The brackets that quote a name under MariaDB's `sql_mode` `MSSQL`, and mean nothing elsewhere.
const NAME_OPEN: u8 = b'[';
const NAME_CLOSE: u8 = b']';

/// Why a statement does not run in a read-only request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal<'s> {
    /// It changes data or schema, or may.
    Write,
    /// It holds this comment, which servers may read in more than one way.
    Comment(&'s str),
}

/// Why `sql` is not a plain read, or none when it is one.
pub fn refusal(sql: &str) -> Option<Refusal<'_>> {
    let read_all =
        |brackets| ESCAPING_QUOTES.map(|escaping| read(sql.as_bytes(), escaping, brackets));
    let mut readings = read_all(false).to_vec();
    if sql.as_bytes().contains(&NAME_OPEN) {
        readings.extend(read_all(true));
    }
    if readings.contains(&Reading::Writes) {
        return Some(Refusal::Write);
    }
    let comment = readings.iter().find_map(|reading| match reading {
        Reading::Comment { start, end } => Some(Refusal::Comment(&sql[*start..*end])),
        _ => None,
    });
    comment.or((!readings.contains(&Reading::Reads)).then_some(Refusal::Write))
}

/// Whether `sql` moves a sequence, which TiDB lets a read do and does not undo. It has no read-only
/// transaction that would refuse it, as MariaDB has. `sql` is one that [`refusal`] lets through. A
/// name counts only where it is called, so a column may have it.
pub fn moves_a_sequence(sql: &str) -> bool {
    ESCAPING_QUOTES.into_iter().any(|escaping| {
        let mut scan = Scan::new(sql.as_bytes(), escaping, false);
        !matches!(scan.whole(), Err(Stop::Malformed)) && scan.moves_a_sequence
    })
}

/// What a server under one `sql_mode` makes of a text.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reading {
    Reads,
    Writes,
    /// Servers may differ on the comment at `start..end`.
    Comment {
        start: usize,
        end: usize,
    },
    /// No statement at all, so the server runs nothing: a quote that never closes.
    Malformed,
}

fn read(sql: &[u8], escaping: &'static [u8], brackets: bool) -> Reading {
    let mut scan = Scan::new(sql, escaping, brackets);
    match scan.whole() {
        Ok(()) if !writes(&scan.words) => Reading::Reads,
        Ok(()) | Err(Stop::Unclear) => Reading::Writes,
        Err(Stop::Comment { start, end }) => Reading::Comment { start, end },
        Err(Stop::Malformed) => Reading::Malformed,
    }
}

/// Classifies one statement by its verb and the words after it. A server may run or skip each
/// executable comment before the verb, so the first word of each is a verb too.
fn writes(words: &[Word]) -> bool {
    let outside = words.iter().position(|word| word.comment == OUTSIDE);
    let leading = &words[..outside.map_or(words.len(), |index| index + 1)];
    leading
        .iter()
        .enumerate()
        .filter(|(index, word)| *index == 0 || leading[index - 1].comment != word.comment)
        .any(|(_, verb)| verb_writes(&verb.text, words))
}

fn verb_writes(verb: &str, words: &[Word]) -> bool {
    if !READ_VERBS.contains(&verb) {
        return true;
    }
    if verb == SHOW_VERB {
        return false;
    }
    let explains = EXPLAIN_VERBS.contains(&verb);
    let holds = |wanted: &str| words.iter().any(|word| word.text == wanted);
    if explains && !holds(ANALYZE_WORD) {
        return false;
    }
    // A statement named by its digest runs without showing its verb.
    if explains && !QUERY_VERBS.iter().any(|verb| holds(verb)) {
        return true;
    }
    words.iter().enumerate().any(|(index, word)| {
        (WRITE_WORDS.contains(&word.text.as_str()) && !locks_rows(words, index))
            || (explains && word.text == IMPORT_WORD)
    })
}

/// True for the `UPDATE` of `FOR UPDATE`: nothing stands between the two, and no server can skip
/// one and run the other.
fn locks_rows(words: &[Word], index: usize) -> bool {
    let word = &words[index];
    word.text == UPDATE_WORD
        && word.after_word
        && words[index - 1].text == FOR_WORD
        && !words[index - 1].in_name
        && words[index - 1].comment == word.comment
}

/// A bare word, outside quotes and plain comments.
pub(crate) struct Word {
    /// In upper case.
    pub text: String,
    /// Where it starts in the text.
    pub start: usize,
    /// The executable comment it stands in, counted from 1, or [`OUTSIDE`].
    pub comment: usize,
    /// Only space and comments stand between it and the word before.
    pub after_word: bool,
    /// It goes on a name, as in `@for`, `t.for` or `1for`, so it is no keyword.
    pub in_name: bool,
    /// Only a `@` or two may stand between it and a `SET`, or a comma of the list a `SET` takes.
    pub heads_item: bool,
}

/// What the names just before a place come to, with only space and comments between. More than one
/// can hold, as a server may run or skip an executable comment.
#[derive(Clone, Copy, Default)]
struct Before {
    sequence_function: bool,
    next: bool,
    next_value: bool,
}

/// Why a text has no words to classify.
pub(crate) enum Stop {
    /// Servers may differ on it, or it holds a second statement.
    Unclear,
    /// See [`Reading::Comment`].
    Comment { start: usize, end: usize },
    /// See [`Reading::Malformed`].
    Malformed,
}

pub(crate) struct Scan<'s> {
    sql: &'s [u8],
    escaping: &'static [u8],
    /// `[` opens a quoted name.
    brackets: bool,
    pub words: Vec<Word>,
    before: Before,
    moves_a_sequence: bool,
    /// What stands in each executable comment, its mark first.
    pub comments: Vec<&'s [u8]>,
    after_word: bool,
    /// How many parentheses are open.
    depth: usize,
    /// The next word [heads an item](Word::heads_item).
    at_item: bool,
    /// A `;` was read: more code is a second statement.
    ended: bool,
}

impl<'s> Scan<'s> {
    pub fn new(sql: &'s [u8], escaping: &'static [u8], brackets: bool) -> Self {
        Self {
            sql,
            escaping,
            brackets,
            words: Vec::new(),
            before: Before::default(),
            moves_a_sequence: false,
            comments: Vec::new(),
            after_word: false,
            depth: 0,
            at_item: false,
            ended: false,
        }
    }

    pub fn whole(&mut self) -> Result<(), Stop> {
        self.code(0, self.sql.len(), OUTSIDE)
    }

    /// Reads a bare word or a quoted name.
    fn name(&mut self, text: &[u8]) {
        let is = |wanted: &str| text.eq_ignore_ascii_case(wanted.as_bytes());
        self.moves_a_sequence |= self.before.next_value && is(FOR_WORD);
        self.before = Before {
            sequence_function: SEQUENCE_FUNCTIONS.into_iter().any(is),
            next: is(NEXT_WORD),
            next_value: self.before.next && is(VALUE_WORD),
        };
    }

    /// Reads what is no name, space or comment.
    fn mark(&mut self, byte: u8) {
        self.after_word = false;
        match byte {
            b'(' => self.depth += 1,
            b')' => self.depth = self.depth.saturating_sub(1),
            _ => {}
        }
        self.at_item = byte == b'@' && self.at_item || byte == b',' && self.depth == 0;
        self.moves_a_sequence |= self.before.sequence_function && byte == b'(';
        self.before = Before::default();
    }

    /// Collects the words of `sql[at..end]`, which stands in the executable comment `comment`.
    fn code(&mut self, start: usize, end: usize, comment: usize) -> Result<(), Stop> {
        let mut at = start;
        while at < end {
            let byte = self.sql[at];
            let rest = &self.sql[at..end];
            if SPACES.contains(&byte) {
                at += 1;
            } else if byte.is_ascii_control() {
                return Err(Stop::Unclear);
            } else if byte == b'#' || rest.starts_with(DASHES) && !dashes_are_minuses(rest) {
                at = self.line_comment(at)?;
            } else if rest.starts_with(COMMENT_OPEN) {
                at = self.comment(at)?;
            } else if byte == b';' {
                self.ended = true;
                self.mark(byte);
                at += 1;
            } else if self.ended {
                return Err(Stop::Unclear);
            } else if matches!(byte, b'\'' | b'"' | b'`') {
                let len = self.quoted(rest).ok_or(Stop::Malformed)?;
                if byte == b'\'' {
                    self.mark(byte);
                } else {
                    self.after_word = false;
                    self.at_item = false;
                    self.name(&rest[1..len - 1]);
                }
                at += len;
            } else if byte == NAME_OPEN && self.brackets {
                self.mark(byte);
                // One left open in an executable comment goes on past its `*/`.
                let open = if comment == OUTSIDE {
                    Stop::Malformed
                } else {
                    Stop::Unclear
                };
                at += bracketed(rest).ok_or(open)?;
            } else if byte.is_ascii_alphabetic() || byte == b'_' {
                let len = rest
                    .iter()
                    .position(|b| !(b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$')))
                    .unwrap_or(rest.len());
                let text = String::from_utf8_lossy(&rest[..len]).to_ascii_uppercase();
                let sets = text == SET_VERB;
                self.words.push(Word {
                    text,
                    start: at,
                    comment,
                    after_word: self.after_word,
                    // The version of an executable comment ends where its code starts.
                    in_name: at > start && goes_on_name(self.sql[at - 1]),
                    heads_item: self.at_item,
                });
                self.at_item = sets;
                self.after_word = true;
                self.name(&rest[..len]);
                at += len;
            } else if byte == b'\\' && rest.get(1) != Some(&b'N') {
                return Err(Stop::Malformed);
            } else {
                self.mark(byte);
                at += 1;
            }
        }
        Ok(())
    }

    /// Returns where the comment that runs to the end of its line ends.
    fn line_comment(&self, start: usize) -> Result<usize, Stop> {
        let rest = &self.sql[start..];
        let len = rest.iter().position(|byte| *byte == b'\n');
        let end = start + len.unwrap_or(rest.len());
        if self.sql[start..end].contains(&0) || rest.starts_with(DASHES) && !dashes_comment(rest) {
            return Err(Stop::Comment { start, end });
        }
        Ok(end)
    }

    /// Reads the `/* */` at `start` and returns where it ends. What a server runs in one is read as
    /// code; a server that skips it goes on after the same `*/`.
    fn comment(&mut self, start: usize) -> Result<usize, Stop> {
        let inner = start + COMMENT_OPEN.len();
        let Some(len) = find(&self.sql[inner..], COMMENT_CLOSE) else {
            let end = self.sql.len();
            return Err(Stop::Comment { start, end });
        };
        let body = &self.sql[inner..inner + len];
        let end = inner + len + COMMENT_CLOSE.len();
        let mark = EXECUTABLE_MARKS.iter().find(|mark| body.starts_with(mark));
        let reads_one_way = match mark {
            _ if body.contains(&0) || opens_another(body) => false,
            Some(mark) => is_plain_code(&body[mark.len()..]),
            None => !body.starts_with(HINT_MARK) || hint_ends_here(body),
        };
        if !reads_one_way {
            return Err(Stop::Comment { start, end });
        }
        if let Some(mark) = mark {
            let code = inner + mark.len() + gate_len(&body[mark.len()..]);
            self.comments.push(body);
            let skipped = self.before;
            self.code(code, inner + len, self.comments.len())?;
            self.before.sequence_function |= skipped.sequence_function;
            self.before.next |= skipped.next;
            self.before.next_value |= skipped.next_value;
        }
        Ok(end)
    }

    /// The length of the quoted text `rest` starts with, or none when it never closes. A doubled
    /// quote reads as two texts side by side, which comes to the same.
    fn quoted(&self, rest: &[u8]) -> Option<usize> {
        let escapes = self.escaping.contains(&rest[0]);
        let mut at = 1;
        while at < rest.len() {
            if rest[at] == rest[0] {
                return Some(at + 1);
            }
            at += if escapes && rest[at] == b'\\' { 2 } else { 1 };
        }
        None
    }
}

/// The length of the name in brackets `rest` starts with, or none when it never closes. A doubled
/// `]` stands for one in the name.
fn bracketed(rest: &[u8]) -> Option<usize> {
    let mut at = 1;
    loop {
        at += rest[at..].iter().position(|byte| *byte == NAME_CLOSE)? + 1;
        if rest.get(at) != Some(&NAME_CLOSE) {
            return Some(at);
        }
        at += 1;
    }
}

/// Whether `rest`, which starts with `--`, is a comment on every server. MySQL wants space after the
/// dashes: `1--1` is 2.
fn dashes_comment(rest: &[u8]) -> bool {
    rest.get(DASHES.len())
        .is_none_or(|byte| SPACES.contains(byte))
}

/// Whether the `--` that `rest` starts with is two minuses on every server. They differ on which
/// control and non-ASCII characters are space.
fn dashes_are_minuses(rest: &[u8]) -> bool {
    rest.get(DASHES.len())
        .is_some_and(|byte| byte.is_ascii() && !byte.is_ascii_control() && *byte != b' ')
}

/// Whether a server that nests comments sees another one open in `body`, counting the `*` that
/// closes it: `/*/ */`.
fn opens_another(body: &[u8]) -> bool {
    find(body, COMMENT_OPEN).is_some() || body.ends_with(b"/")
}

/// Whether every server reads what stands in an executable comment the same way, and ends it at the
/// same place. Only what is known to be harmless passes.
fn is_plain_code(code: &[u8]) -> bool {
    code.iter().all(|byte| {
        byte.is_ascii_alphanumeric()
            || SPACES.contains(byte)
            || EXECUTABLE_PUNCTUATION.contains(byte)
    }) && find(code, DASHES).is_none()
        && !code.ends_with(b"*")
}

fn goes_on_name(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$' | b'@' | b'.') || !byte.is_ascii()
}

/// The length of the version (`50000`) or feature list (`[auto_rand]`) an executable comment starts
/// with.
fn gate_len(code: &[u8]) -> usize {
    if code.first() != Some(&b'[') {
        return code.iter().take_while(|byte| byte.is_ascii_digit()).count();
    }
    let list = code[1..]
        .iter()
        .take_while(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b','))
        .count();
    if code.get(list + 1) == Some(&b']') {
        list + 2
    } else {
        0
    }
}

/// Whether a hint ends at its first `*/`. MySQL reads quotes in a hint, so one left open would hide
/// that `*/`.
fn hint_ends_here(body: &[u8]) -> bool {
    let quotes: Vec<u8> = body
        .iter()
        .copied()
        .filter(|byte| matches!(byte, b'\'' | b'"' | b'`'))
        .collect();
    quotes.is_empty()
        || (!body.contains(&b'\\')
            && quotes.len().is_multiple_of(2)
            && quotes.chunks(2).all(|pair| pair[0] == pair[1]))
}

pub(crate) fn find(text: &[u8], wanted: &[u8]) -> Option<usize> {
    text.windows(wanted.len()).position(|part| part == wanted)
}

/// True when a Postgres statement does what a `READ ONLY` transaction and its rollback do not undo:
/// `COPY ... TO` a file or a program, `DO`, whose body can run one, `PREPARE TRANSACTION`, which
/// stays on the server with its locks, and `ANALYZE` and `REINDEX`, which write a table's row count
/// in place; `CLUSTER` rebuilds indexes as `REINDEX` does. None returns rows to preman, so no read is
/// lost.
pub fn leaves_read_only(sql: &str) -> bool {
    let (verb, rest) = postgres_word(sql);
    match verb.to_ascii_uppercase().as_str() {
        "ANALYZE" | "ANALYSE" | "CLUSTER" | "COPY" | "DO" | "REINDEX" => true,
        "PREPARE" => postgres_word(rest).0.eq_ignore_ascii_case("TRANSACTION"),
        _ => false,
    }
}

/// The word `sql` starts with, after space and comments, and what follows it.
fn postgres_word(sql: &str) -> (&str, &str) {
    let text = after_postgres_comments(sql);
    let end = text
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(text.len());
    text.split_at(end)
}

/// `sql` from its first token on. Postgres nests its comments and ends a line at a `\r` too.
fn after_postgres_comments(sql: &str) -> &str {
    let mut rest = sql;
    loop {
        rest = rest
            .trim_start_matches(|c: char| c.is_whitespace() || c.is_ascii_control() || c == ';');
        if rest.starts_with("--") {
            rest = &rest[rest.find(['\n', '\r']).unwrap_or(rest.len())..];
        } else if rest.starts_with("/*") {
            rest = &rest[nested_comment_len(rest.as_bytes())..];
        } else {
            return rest;
        }
    }
}

fn nested_comment_len(text: &[u8]) -> usize {
    let (mut at, mut depth) = (0, 0);
    while at < text.len() {
        if text[at..].starts_with(COMMENT_OPEN) {
            depth += 1;
            at += COMMENT_OPEN.len();
        } else if text[at..].starts_with(COMMENT_CLOSE) {
            depth -= 1;
            at += COMMENT_CLOSE.len();
            if depth == 0 {
                return at;
            }
        } else {
            at += 1;
        }
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_write(sql: &str) {
        assert!(refusal(sql).is_some(), "taken for a read: {sql}");
    }

    fn assert_read(sql: &str) {
        assert_eq!(refusal(sql), None, "refused: {sql}");
    }

    #[test]
    fn given_a_sequence_that_moves_when_read_then_it_is_found_however_it_is_written() {
        for sql in [
            "SELECT NEXTVAL(s)",
            "select nextval (s)",
            "SELECT nextval/**/(s)",
            "SELECT nextval -- next\n (s)",
            "SELECT `nextval`('s')",
            "SELECT \"nextval\"('s')",
            "SELECT shop.nextval(s)",
            "SELECT SETVAL(s, 900)",
            "SELECT NEXT VALUE FOR s",
            "SELECT next/**/value\n#\nfor/**/shop.s",
            "SHOW TABLES WHERE nextval(s) > 0",
            "EXPLAIN SELECT (SELECT nextval(s))",
            "WITH c AS (SELECT nextval(s) AS n) SELECT n FROM c",
            // Whether a server runs the comment or skips it.
            "SELECT /*! nextval(s) */",
            "SELECT /*T! nextval */ (s)",
            "SELECT nextval /*T![x] (s) */",
            "SELECT nextval /*T![x] + */ (s)",
            "SELECT next /*!50000 value */ for s",
            "SELECT next /*T![x] a */ value /*T![x] b */ for s",
            // The quote that ends the string depends on the server's sql_mode.
            r"SELECT '\' , nextval(s), '\'",
        ] {
            assert!(moves_a_sequence(sql), "{sql}");
        }
    }

    #[test]
    fn given_the_name_of_a_sequence_function_when_nothing_calls_it_then_it_is_a_name() {
        for sql in [
            "SELECT nextval, setval FROM t",
            "SELECT nextval, (1) FROM t",
            "SELECT 1 AS nextval",
            "SELECT nextval IN (1, 2), `setval` + (1) FROM t",
            "SELECT 'nextval(s)', \"next value for s\" -- nextval(s)",
            "SELECT /* nextval(s) */ 1",
            "SELECT next value FROM t FOR UPDATE",
            "SELECT next, value FROM t",
            "SELECT LASTVAL(s)",
            "SELECT my_nextval(s), nextval2(s)",
            "SHOW CREATE SEQUENCE s",
        ] {
            assert!(!moves_a_sequence(sql), "{sql}");
        }
    }

    #[test]
    fn given_reads_when_classified_then_they_do_not_change_data() {
        for sql in [
            "SELECT * FROM orders WHERE note = 'drop table'",
            "  -- note\n select id, updated_at from t for update",
            "SHOW CREATE TABLE orders",
            "EXPLAIN DELETE FROM orders",
            "WITH x AS (SELECT 1) SELECT * FROM x",
            "DESC orders",
        ] {
            assert_read(sql);
        }
    }

    #[test]
    fn given_writes_when_classified_then_they_change_data() {
        for sql in [
            "UPDATE orders SET state = 'x'",
            "drop table orders",
            "WITH x AS (SELECT 1) DELETE FROM orders",
            "EXPLAIN ANALYZE DELETE FROM orders",
            "SELECT * FROM t INTO OUTFILE '/tmp/x'",
            "SET @a = 1",
            "CALL refund(1)",
        ] {
            assert_write(sql);
        }
    }

    #[test]
    fn given_ordinary_reads_when_classified_then_they_pass() {
        for sql in [
            "",
            "-- only a note",
            "/* only a note */",
            "SELECT 1;",
            "SELECT 1; -- done",
            "SELECT 1; /* done */ # done",
            "(SELECT 1) UNION ALL (SELECT 2)",
            "TABLE orders",
            "VALUES ROW(1, 2)",
            "/* drop table orders */ SELECT 1 -- delete it\n# truncate\n",
            "SELECT /* don't */ id FROM orders",
            "/**/ SELECT /***/ 1 /* a * b / c */",
            "SELECT 1 --",
            "SELECT 1 --\tdrop table orders",
            "SELECT 1 --\r\n, 2",
            "SELECT 5--1, 5 - -1, a--b FROM t",
            "SELECT /*+ MAX_EXECUTION_TIME(1000) */ * FROM orders",
            "SELECT /*+ INDEX(o idx_a) NO_MERGE(@`qb`) */ * FROM orders o",
            "SELECT /*+ SET_VAR(optimizer_switch = 'mrr_cost_based=off') */ 1",
            "SELECT /*+ READ_FROM_STORAGE(TIKV[t]) */ * FROM t",
            "SELECT /*!40001 SQL_NO_CACHE */ * FROM orders",
            "SELECT * FROM orders /*!50100 PARTITION (p0) */ WHERE id = 1",
            "/*!50000 SELECT */ 1",
            "SELECT /*T! STRAIGHT_JOIN */ * FROM a, b",
            "SELECT 'it''s', 'it\\'s', \"say \\\"hi\\\"\", 'C:\\\\temp\\\\'",
            "SELECT 'don\\'t delete' FROM orders",
            "SELECT * FROM orders WHERE path LIKE '%\\_%' OR path LIKE 'a\\%'",
            "SELECT * FROM orders WHERE body REGEXP '^\\\\d+$'",
            "SELECT '/* ' AS a, ' */' AS b, '-- ' AS c, '#' AS d, ';' AS e",
            "SELECT data->>'$.update' FROM t WHERE data->'$.a' = JSON_OBJECT('k', \"v\")",
            "SELECT `delete`, `drop` FROM `update`",
            "SELECT \\N",
            "SELECT updated_at, is_deleted, created_by, analyze_id FROM orders",
            "SELECT import FROM orders",
            "SELECT * FROM đơn_hàng WHERE tên = 'Nguyễn' AND note = '注文 🚚'",
            "SELECT id INTO @last FROM orders LIMIT 1",
            "SELECT * FROM orders WHERE id = ? FOR UPDATE SKIP LOCKED",
            "SELECT * FROM (SELECT 1) t FOR /* rows */ UPDATE",
            "WITH RECURSIVE n AS (SELECT 1 UNION ALL SELECT n + 1 FROM n) SELECT * FROM n",
            "SHOW FULL PROCESSLIST",
            "SHOW INDEX FROM orders",
            "SHOW GRANTS",
            "DESCRIBE orders id",
            "DESC SELECT * FROM orders",
            "EXPLAIN FORMAT = 'brief' UPDATE orders SET a = 1",
            "EXPLAIN ANALYZE SELECT * FROM orders",
        ] {
            assert_read(sql);
        }
    }

    #[test]
    fn given_a_write_in_an_executable_comment_when_classified_then_it_changes_data() {
        for sql in [
            "/*! DROP TABLE t */",
            "/*!50000 DROP TABLE t */",
            "/*!50000DROP TABLE t */",
            "/*!080400 DROP TABLE t */",
            "/*M! DROP TABLE t */",
            "/*M!100100 DROP TABLE t */",
            "/*T! DROP TABLE t */",
            "/*T![auto_rand] DROP TABLE t */",
            "/*T![auto_rand,placement] DROP TABLE t */",
            "/* a note */ -- another\n /*! DROP TABLE t */",
            "/*! DROP */ /*! TABLE */ t",
            "SELECT 1 /*! INTO OUTFILE '/tmp/x' */",
            "SELECT 1 /*! INTO DUMPFILE '/tmp/x' */",
            "WITH x AS (SELECT 1) /*! DELETE FROM */ t",
            "EXPLAIN /*! ANALYZE */ DELETE FROM t",
        ] {
            assert_write(sql);
        }
    }

    #[test]
    fn given_a_reading_verb_a_server_may_skip_when_classified_then_the_verb_after_it_counts() {
        for sql in [
            "/*!99999 SHOW */ DROP TABLE t",
            "/*!99999 EXPLAIN */ DELETE FROM t",
            "/*M! SHOW */ DROP TABLE t",
            "/*T! SHOW */ DROP TABLE t",
            "/*T![unknown] SHOW */ DROP TABLE t",
            "/*!99999 SHOW */ /*! DROP TABLE t */",
        ] {
            assert_write(sql);
        }
    }

    #[test]
    fn given_dashes_without_space_when_classified_then_what_follows_is_code() {
        assert_write("SELECT 1--1 INTO OUTFILE '/tmp/x'");
        assert_write("SELECT 1--1; DROP TABLE t");
    }

    #[test]
    fn given_dashes_before_a_character_servers_read_apart_when_classified_then_it_is_refused() {
        assert_write("SELECT 1 --\u{1} 1 INTO OUTFILE '/tmp/x'");
        assert_write("SELECT 1 --\u{a0}1");
    }

    #[test]
    fn given_an_escaped_quote_when_classified_then_the_string_goes_on() {
        assert_write("SELECT 'a\\'', 1 INTO OUTFILE '/tmp/x' -- '");
        assert_write("SELECT \"a\\\"\", 1 INTO OUTFILE '/tmp/x' -- \"");
        assert_write("SELECT 'a\\\\' INTO OUTFILE '/tmp/x' -- '");
    }

    #[test]
    fn given_a_backslash_that_may_not_escape_when_classified_then_both_readings_count() {
        assert_write("SELECT 'a\\' INTO OUTFILE '/tmp/x' -- '");
        assert_write("SELECT \"a\\\" INTO OUTFILE '/tmp/x' -- \"");
        assert_write("SELECT `a\\` INTO OUTFILE '/tmp/x' -- `");
    }

    #[test]
    fn given_brackets_that_may_quote_a_name_when_classified_then_both_readings_count() {
        for sql in [
            "SELECT 1 AS [a'], 2 INTO OUTFILE /*'*/ '/tmp/x'",
            "SELECT 1 AS [a\"], 2 INTO OUTFILE /*\"*/ '/tmp/x'",
            "SELECT 1 AS [a`], 2 INTO DUMPFILE /*`*/ '/tmp/x'",
            "SELECT 1 AS [a]]'], 2 INTO OUTFILE /*'*/ '/tmp/x'",
            "SELECT 1 AS [a\\], 2 INTO OUTFILE '/tmp/x'",
            "SELECT 1 AS [a /*], 2 INTO OUTFILE '/tmp/x' -- */",
            "SELECT 1 AS [a -- ], 2 INTO OUTFILE '/tmp/x'",
            "SELECT 1 AS [a # ], 2 INTO OUTFILE '/tmp/x'",
            "SELECT 'a\\' AS [b'], 2 INTO OUTFILE /*'*/ '/tmp/x'",
            "SELECT 1 AS /*! [ */ a'], 2 INTO OUTFILE /*'*/ '/tmp/x'",
        ] {
            assert_write(sql);
        }
    }

    #[test]
    fn given_brackets_in_a_read_when_classified_then_it_passes() {
        for sql in [
            "SELECT [id], [a]]b] FROM [orders]",
            "SELECT [delete], [it's] FROM [update]",
            "SELECT data->'$[0]', '[' FROM orders",
            "SELECT 1 /* [ */, 2 -- [",
            "SELECT /*T![auto_rand] id, */ name FROM orders",
        ] {
            assert_read(sql);
        }
    }

    #[test]
    fn given_text_that_never_closes_when_classified_then_it_is_refused() {
        for sql in [
            "SELECT 'a",
            "SELECT \"a",
            "SELECT `a",
            "SELECT 1 /* a",
            "/*! DROP TABLE t",
            "/*! SELECT 1",
        ] {
            assert_write(sql);
        }
    }

    #[test]
    fn given_nested_comments_when_classified_then_they_are_refused() {
        assert_write("SELECT 1 /* /* */ INTO OUTFILE '/tmp/x' -- */");
        assert_write("/*! SELECT 1 /* */ INTO OUTFILE '/tmp/x' */");
    }

    #[test]
    fn given_a_comment_that_opens_another_as_it_closes_when_classified_then_it_is_refused() {
        for sql in [
            "SELECT /*!1/*/ -- */ AS a; DROP TABLE t",
            "SELECT /*!80000 1/*/ -- */ AS a; DROP TABLE t",
            "SELECT /*T!1/*/ -- */ AS a; DROP TABLE t",
            "SELECT /*T![auto_rand] 1/*/ -- */ AS a; DROP TABLE t",
            "SELECT /*M!1/*/ -- */ AS a; DROP TABLE t",
            "SELECT /*!1/*/ # */ AS a; DROP TABLE t",
            "SELECT /*!1/*/ -- */ AS a INTO OUTFILE '/tmp/x'",
            "SELECT 1 /* a /*/ -- */ ; DROP TABLE t",
            "SELECT /*+ a /*/ 1",
        ] {
            assert!(matches!(refusal(sql), Some(Refusal::Comment(_))), "{sql}");
        }
    }

    #[test]
    fn given_an_executable_comment_with_more_than_plain_code_when_classified_then_it_is_refused() {
        for body in [
            "'a'", "\"a\"", "`a`", "a\\", "\\N", "1;", "1 -- a\n", "1--1", "1 # a\n", "/* a",
            "1 *", "1 **", "1/", "đ", "\u{a0}", "\0", "\u{1}", "\u{7f}", "{1",
        ] {
            for mark in ["!", "!50000 ", "M!", "T!", "T![auto_rand] "] {
                let comment = format!("/*{mark}{body}*/");
                let sql = format!("SELECT {comment} 1");
                assert_eq!(refusal(&sql), Some(Refusal::Comment(&comment)), "{sql}");
            }
        }
    }

    #[test]
    fn given_a_read_in_an_executable_comment_when_classified_then_it_passes() {
        for sql in [
            "SELECT /*!40001 SQL_NO_CACHE */ * FROM orders",
            "SELECT /*!40001 SQL_NO_CACHE*/ * FROM orders",
            "/*!50000 SELECT a.b * 2 / 3 - 1 AS c FROM a WHERE (d >= 1 AND e != 2) */",
            "SELECT * FROM orders /*!80000 FORCE INDEX (idx_a, idx_b) */ WHERE id = 1",
            "SELECT /*T![auto_rand] id, */ name FROM orders",
            "SELECT /*M!100100 @a, */ 1",
            "SELECT 1 /*!*/",
        ] {
            assert_read(sql);
        }
    }

    #[test]
    fn given_a_refused_read_when_its_comment_is_the_reason_then_the_refusal_holds_it() {
        for (sql, comment) in [
            ("/* logs/*.gz */ SELECT 1", "/* logs/*.gz */"),
            ("SELECT 'it\\'s' /* a/*.gz */", "/* a/*.gz */"),
            ("SELECT 'ghi chú' /*! 'a' */, 1", "/*! 'a' */"),
            ("SELECT /*+ ' */ 1", "/*+ ' */"),
            ("SELECT 1 /* a", "/* a"),
            ("SELECT 1 --\u{a0}a\n, 2", "--\u{a0}a"),
            ("SELECT 1 # \0", "# \0"),
        ] {
            assert_eq!(refusal(sql), Some(Refusal::Comment(comment)), "{sql}");
        }
        assert_eq!(refusal("/*! DROP TABLE t */"), Some(Refusal::Write));
        assert_eq!(refusal("DROP TABLE t"), Some(Refusal::Write));
    }

    #[test]
    fn given_an_executable_comment_that_cuts_a_token_when_classified_then_it_is_refused() {
        assert_write("SELECT 1 /*! , '*/ INTO OUTFILE '/tmp/x' -- '");
        assert_write("SELECT 1 /*! -- */ INTO OUTFILE '/tmp/x'");
        assert_write("SELECT 1 /*! # */ INTO OUTFILE '/tmp/x'");
    }

    #[test]
    fn given_a_quote_open_in_a_hint_when_classified_then_it_is_refused() {
        assert_write("SELECT /*+ ' */ 1 /* ' */ INTO OUTFILE '/tmp/x' */");
        assert_write("SELECT /*+ '\"' */ 1");
        assert_write("SELECT /*+ 'a\\' */ 1");
    }

    #[test]
    fn given_a_character_that_ends_or_hides_text_when_classified_then_it_is_refused() {
        assert_write("SELECT 1 # \0 INTO OUTFILE '/tmp/x'");
        assert_write("SELECT 1 /* \0 */");
        assert_write("SELECT\u{1}1");
    }

    #[test]
    fn given_more_code_after_a_semicolon_when_classified_then_it_changes_data() {
        for sql in [
            "SELECT 1; DROP TABLE t",
            "SHOW TABLES; DROP TABLE t",
            "DESC t; DROP TABLE t",
            "; DROP TABLE t",
            "SELECT 1; SELECT 2",
            "SELECT 1 /*! ; DROP TABLE t */",
            "DESC t /*! ; DROP TABLE t */",
        ] {
            assert_write(sql);
        }
    }

    #[test]
    fn given_describe_as_explain_when_it_analyzes_a_write_then_it_changes_data() {
        assert_write("DESC ANALYZE DELETE FROM t");
        assert_write("DESCRIBE ANALYZE UPDATE t SET a = 1");
        assert_write("EXPLAIN ANALYZE IMPORT INTO t FROM '/tmp/x.csv'");
        assert_write("EXPLAIN ANALYZE '6176927dca242f9d'");
    }

    #[test]
    fn given_an_update_after_a_for_that_locks_nothing_when_classified_then_it_changes_data() {
        for sql in [
            "/*!99999 WITH x AS (SELECT 1) SELECT 1 FOR */ UPDATE t SET a = 1",
            "WITH x AS (SELECT 1 FROM g WHERE g.for) UPDATE t SET a = 1",
            "EXPLAIN ANALYZE FORMAT = JSON INTO @for UPDATE t SET a = 1",
        ] {
            assert_write(sql);
        }
    }

    #[test]
    fn given_a_postgres_verb_that_writes_outside_when_read_only_then_it_leaves_it() {
        for sql in [
            "COPY (SELECT 1) TO PROGRAM 'cat'",
            "copy t TO '/tmp/x'",
            "DO $$ BEGIN END $$",
            "do'BEGIN END'",
            " \t-- note\rCOPY t TO '/tmp/x'",
            "/* a /* b */ c */ COPY t TO '/tmp/x'",
            "PREPARE TRANSACTION 'x'",
            "prepare -- a\n/* b */ transaction'x'",
            "ANALYZE t",
            "REINDEX TABLE t",
            "CLUSTER t USING t_pkey",
            "analyse",
            "; COPY t TO '/tmp/x'",
        ] {
            assert!(leaves_read_only(sql), "{sql}");
        }
    }

    #[test]
    fn given_a_postgres_read_when_read_only_then_it_stays() {
        for sql in [
            "",
            "SELECT copy, \"do\" FROM t",
            "-- COPY t\nSELECT 1",
            "/* DO */ WITH x AS (SELECT 1) SELECT * FROM x",
            "/* never closed COPY t",
            "SHOW search_path",
            "copy_of_t",
            "PREPARE transactions AS SELECT 1",
            "PREPARE p AS SELECT 1",
            "EXPLAIN ANALYZE SELECT 1",
        ] {
            assert!(!leaves_read_only(sql), "{sql}");
        }
    }
}
