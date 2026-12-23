//! Whether a statement changes data, read from its words.
//!
//! SQLite refuses a write under `PRAGMA query_only`, and Postgres inside `BEGIN READ ONLY`, except
//! what [`leaves_read_only`] names. MySQL does not: DDL commits the read-only transaction and runs
//! anyway, and TiDB ignores (4.x) or refuses (5.x and later) the read-only switch. So the MySQL
//! family is classified here before anything is sent, as TableCraft does.
//!
//! For those servers this is the only guard, and it reads text a server may read otherwise: its
//! version decides which `/*! */` runs, its `sql_mode` what a backslash means. So every way a
//! server could read the text counts, and text that cannot be told is a write: a read refused by
//! mistake is a nuisance, a write let through is the fault.

/// The first words of a statement that only reads.
const READ_VERBS: [&str; 8] = [
    "SELECT", "SHOW", "EXPLAIN", "DESCRIBE", "DESC", "WITH", "VALUES", "TABLE",
];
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
const LOCKING_PREFIX: &str = "FOR";
const UPDATE_WORD: &str = "UPDATE";

/// Postgres statements a `READ ONLY` transaction lets write outside the database: `COPY ... TO` a
/// file or a program, and `DO`, whose body can run one.
const POSTGRES_ESCAPES: [&str; 2] = ["COPY", "DO"];

const COMMENT_OPEN: &[u8] = b"/*";
const COMMENT_CLOSE: &[u8] = b"*/";
const DASHES: &[u8] = b"--";
const HINT_MARK: &[u8] = b"+";
/// What follows `/*` in a comment that MySQL and MariaDB (`!`), MariaDB alone (`M!`) or TiDB (`T!`)
/// runs as code.
const EXECUTABLE_MARKS: [&[u8]; 3] = [b"!", b"M!", b"T!"];
/// The space of the servers' grammar; any other control character is suspect.
const SPACES: [u8; 6] = [b' ', b'\t', b'\n', 0x0b, 0x0c, b'\r'];
/// The words outside every executable comment.
const OUTSIDE: usize = 0;

/// The quotes in which a backslash escapes: by default, under `ANSI_QUOTES` (a `"` then quotes a
/// name), and under `NO_BACKSLASH_ESCAPES`. The server's `sql_mode` is not known here.
const ESCAPING_QUOTES: [&[u8]; 3] = [b"'\"", b"'", b""];

/// True when `sql` may change data or schema.
pub fn changes_data(sql: &str) -> bool {
    let readings = ESCAPING_QUOTES.map(|escaping| read(sql.as_bytes(), escaping));
    readings.contains(&Reading::Writes) || !readings.contains(&Reading::Reads)
}

/// What a server under one `sql_mode` makes of a text.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reading {
    Reads,
    Writes,
    /// No statement at all, so the server runs nothing: a quote that never closes.
    Malformed,
}

fn read(sql: &[u8], escaping: &'static [u8]) -> Reading {
    let mut scan = Scan {
        sql,
        escaping,
        words: Vec::new(),
        comments: 0,
        after_word: false,
        ended: false,
    };
    match scan.code(0, sql.len(), OUTSIDE) {
        Ok(()) if !writes(&scan.words) => Reading::Reads,
        Ok(()) | Err(Stop::Unclear) => Reading::Writes,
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
    if explains && !words.iter().any(|word| word.text == ANALYZE_WORD) {
        return false;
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
        && words[index - 1].text == LOCKING_PREFIX
        && !words[index - 1].in_name
        && words[index - 1].comment == word.comment
}

/// A bare word, outside quotes and plain comments.
struct Word {
    /// In upper case.
    text: String,
    /// The executable comment it stands in, counted from 1, or [`OUTSIDE`].
    comment: usize,
    /// Only space and comments stand between it and the word before.
    after_word: bool,
    /// It goes on a name, as in `@for`, `t.for` or `1for`, so it is no keyword.
    in_name: bool,
}

/// Why a text has no words to classify.
enum Stop {
    /// Servers may differ on it, or it holds a second statement.
    Unclear,
    /// See [`Reading::Malformed`].
    Malformed,
}

struct Scan<'s> {
    sql: &'s [u8],
    escaping: &'static [u8],
    words: Vec<Word>,
    comments: usize,
    after_word: bool,
    /// A `;` was read: more code is a second statement.
    ended: bool,
}

impl Scan<'_> {
    /// Collects the words of `sql[at..end]`, which stands in the executable comment `comment`.
    fn code(&mut self, mut at: usize, end: usize, comment: usize) -> Result<(), Stop> {
        while at < end {
            let byte = self.sql[at];
            let rest = &self.sql[at..end];
            if SPACES.contains(&byte) {
                at += 1;
            } else if byte.is_ascii_control() {
                return Err(Stop::Unclear);
            } else if byte == b'#' || dashes_comment(rest)? {
                at += line_comment(rest, comment)?;
            } else if rest.starts_with(COMMENT_OPEN) {
                at = self.comment(at, end)?;
            } else if byte == b';' {
                self.ended = true;
                self.after_word = false;
                at += 1;
            } else if self.ended {
                return Err(Stop::Unclear);
            } else if matches!(byte, b'\'' | b'"' | b'`') {
                self.after_word = false;
                at += self.quoted(rest).ok_or(Stop::Malformed)?;
            } else if byte.is_ascii_alphabetic() || byte == b'_' {
                let len = rest
                    .iter()
                    .position(|b| !(b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$')))
                    .unwrap_or(rest.len());
                self.words.push(Word {
                    text: String::from_utf8_lossy(&rest[..len]).to_ascii_uppercase(),
                    comment,
                    after_word: self.after_word,
                    in_name: at > 0 && goes_on_name(self.sql[at - 1]),
                });
                self.after_word = true;
                at += len;
            } else if byte == b'\\' && rest.get(1) != Some(&b'N') {
                return Err(Stop::Malformed);
            } else {
                self.after_word = false;
                at += 1;
            }
        }
        Ok(())
    }

    /// Reads the comment at `at` and returns where it ends. One a server runs is read as code, and
    /// must hold whole tokens: a server that skips it goes on after its `*/`.
    fn comment(&mut self, at: usize, end: usize) -> Result<usize, Stop> {
        let start = at + COMMENT_OPEN.len();
        let len = find(&self.sql[start..end], COMMENT_CLOSE).ok_or(Stop::Unclear)?;
        let body = &self.sql[start..start + len];
        if body.contains(&0) || find(body, COMMENT_OPEN).is_some() {
            return Err(Stop::Unclear);
        }
        if let Some(mark) = EXECUTABLE_MARKS.iter().find(|mark| body.starts_with(mark)) {
            let code = start + mark.len() + gate_len(&body[mark.len()..]);
            self.comments += 1;
            self.code(code, start + len, self.comments)
                .map_err(|_| Stop::Unclear)?;
        } else if body.starts_with(HINT_MARK) && !hint_ends_here(body) {
            return Err(Stop::Unclear);
        }
        Ok(start + len + COMMENT_CLOSE.len())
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

/// Whether `rest` starts with a `--` comment. MySQL wants space after the dashes: `1--1` is 2.
fn dashes_comment(rest: &[u8]) -> Result<bool, Stop> {
    if !rest.starts_with(DASHES) {
        return Ok(false);
    }
    match rest.get(DASHES.len()) {
        None => Ok(true),
        Some(byte) if SPACES.contains(byte) => Ok(true),
        Some(byte) if byte.is_ascii_control() || !byte.is_ascii() => Err(Stop::Unclear),
        Some(_) => Ok(false),
    }
}

fn goes_on_name(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$' | b'@' | b'.') || !byte.is_ascii()
}

/// The length of a comment that runs to the end of its line. In an executable comment the line must
/// end first, or a server that runs it reads past its `*/`.
fn line_comment(rest: &[u8], comment: usize) -> Result<usize, Stop> {
    let end = rest.iter().position(|byte| *byte == b'\n');
    if rest[..end.unwrap_or(rest.len())].contains(&0) || (end.is_none() && comment != OUTSIDE) {
        return Err(Stop::Unclear);
    }
    Ok(end.unwrap_or(rest.len()))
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

fn find(text: &[u8], wanted: &[u8]) -> Option<usize> {
    text.windows(wanted.len()).position(|part| part == wanted)
}

/// True when a Postgres statement can write although its transaction is read-only. Neither verb
/// returns rows to preman, so no read is lost.
pub fn leaves_read_only(sql: &str) -> bool {
    let statement = after_postgres_comments(sql);
    let end = statement
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(statement.len());
    POSTGRES_ESCAPES
        .iter()
        .any(|verb| statement[..end].eq_ignore_ascii_case(verb))
}

/// `sql` from its first token on. Postgres nests its comments and ends a line at a `\r` too.
fn after_postgres_comments(sql: &str) -> &str {
    let mut rest = sql;
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c.is_ascii_control());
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
        assert!(changes_data(sql), "taken for a read: {sql}");
    }

    fn assert_read(sql: &str) {
        assert!(!changes_data(sql), "taken for a write: {sql}");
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
        ] {
            assert!(!leaves_read_only(sql), "{sql}");
        }
    }
}
