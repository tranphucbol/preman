//! Which statements a MySQL-family server keeps at once, so that no rollback undoes them (record
//! 149).
//!
//! The rules are what MySQL 8.4, MariaDB 11.4 and TiDB 8.5 did when each statement ran in a
//! transaction that rolled back, not only what their manuals list as an implicit commit: TiDB keeps
//! `SET PASSWORD` and `ANALYZE TABLE` with the transaction still open, and MariaDB commits a
//! `CREATE TEMPORARY SEQUENCE`.
//!
//! It also names what a rollback leaves for another reason: `KILL`, `PURGE BINARY LOGS`, or the file
//! of a `SELECT ... INTO OUTFILE`.
//!
//! A statement is named here only when every way the server could read the text names it, and a text
//! whose comment hides which statement it is counts as [`Kept::Unclear`]. What the text does not show,
//! such as the DDL of a procedure, the server tells after it ran: see `mysql.rs`.

use crate::statement::{ESCAPING_QUOTES, OUTSIDE, Scan, Stop, Word, find};
use crate::tidb::{is_mariadb, tidb_version};

/// How far into a statement the kind of object it works on may stand:
/// `CREATE OR REPLACE DEFINER = a@b PROCEDURE`.
const LABEL_REACH: usize = 8;
/// The kinds of object a statement is named with.
const OBJECTS: [&str; 34] = [
    "BINDING",
    "COMPONENT",
    "DATABASE",
    "EVENT",
    "FUNCTION",
    "GLOBAL",
    "INDEX",
    "INSTANCE",
    "LOGFILE",
    "MASTER",
    "PACKAGE",
    "PASSWORD",
    "PERSIST",
    "PERSIST_ONLY",
    "PLACEMENT",
    "PLUGIN",
    "PRIVILEGES",
    "PROCEDURE",
    "REPLICA",
    "REPLICATION",
    "RESOURCE",
    "ROLE",
    "SCHEMA",
    "SEQUENCE",
    "SERVER",
    "SLAVE",
    "STATS",
    "TABLE",
    "TABLES",
    "TABLESPACE",
    "TRANSACTION",
    "TRIGGER",
    "USER",
    "VIEW",
];
/// The verbs whose next words name no object of theirs: `GRANT SELECT ON TABLE t`.
const VERBS_ALONE: [&str; 7] = [
    "BEGIN", "COMMIT", "GRANT", "KILL", "PURGE", "RESET", "REVOKE",
];
/// The settings of the whole server, which outlive the session that sets them.
const SERVER_WIDE: [&str; 3] = ["GLOBAL", "PERSIST", "PERSIST_ONLY"];
/// Behind `INTO`, they have the server write a file.
const FILE_WORDS: [&str; 2] = ["OUTFILE", "DUMPFILE"];
/// The verbs of a statement that may write one.
const QUERY_VERBS: [&str; 8] = [
    "ANALYZE", "DESC", "DESCRIBE", "EXPLAIN", "SELECT", "TABLE", "VALUES", "WITH",
];
/// What a text may not hold for its error to be taken at its word: a comment, which the server may run,
/// a second statement, and a query, whose functions may change data before the statement fails.
const NOT_PLAIN: [&str; 7] = ["/*", "--", "#", ";", "SELECT", "VALUES", "WITH"];
/// The writes a deadlock undoes whole. None of them can commit.
const PLAIN_WRITES: [&str; 4] = ["DELETE", "INSERT", "REPLACE", "UPDATE"];
const INTO_FILE: &str = "SELECT INTO OUTFILE";
const TEMPORARY_WORD: &str = "TEMPORARY";
const TABLE_WORDS: [&str; 2] = ["TABLE", "TABLES"];
/// What may stand between `ANALYZE` and `TABLE`.
const ANALYZE_MODIFIERS: [&str; 3] = ["LOCAL", "NO_WRITE_TO_BINLOG", "INCREMENTAL"];
/// MariaDB skips `/*!50700 */` to `/*!99999 */`: those numbers are MySQL's.
const MYSQL_ONLY_GATES: std::ops::RangeInclusive<u32> = 50_700..=99_999;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Product {
    Mysql,
    Mariadb,
    Tidb,
}

struct Server {
    product: Product,
    /// As executable comments write it: 80413 for 8.4.13.
    number: u32,
}

impl Server {
    fn of(version: &str) -> Self {
        if tidb_version(version).is_some() {
            return Self {
                product: Product::Tidb,
                number: 0,
            };
        }
        let mariadb = is_mariadb(version);
        let own = version.strip_prefix("5.5.5-").filter(|_| mariadb);
        let mut parts = own
            .unwrap_or(version)
            .split(|c: char| !c.is_ascii_digit())
            .map(|part| part.parse::<u32>().unwrap_or_default());
        let mut next = || parts.next().unwrap_or_default();
        Self {
            product: if mariadb {
                Product::Mariadb
            } else {
                Product::Mysql
            },
            number: next() * 10_000 + next() * 100 + next(),
        }
    }

    /// Whether this server runs what stands in an executable comment, given with its mark. None when
    /// that depends on a feature the server has or lacks.
    fn runs(&self, comment: &[u8]) -> Option<bool> {
        let (mark, code) = match comment.split_first() {
            Some((b'!', code)) => (b'!', code),
            Some((mark, code)) => (*mark, code.get(1..).unwrap_or_default()),
            None => return Some(false),
        };
        let digits = code.iter().take_while(|byte| byte.is_ascii_digit()).count();
        let gate = std::str::from_utf8(&code[..digits])
            .ok()
            .and_then(|digits| digits.parse::<u32>().ok())
            .unwrap_or_default();
        Some(match (self.product, mark) {
            (Product::Tidb, b'!') => true,
            (Product::Tidb, b'T') if code.first() == Some(&b'[') => return None,
            (Product::Tidb, b'T') => true,
            (Product::Mysql, b'!') => gate <= self.number,
            (Product::Mariadb, b'!') => gate <= self.number && !MYSQL_ONLY_GATES.contains(&gate),
            (Product::Mariadb, b'M') => gate <= self.number,
            _ => false,
        })
    }
}

/// What a server makes of a statement once its transaction rolled back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kept {
    /// The text names nothing the server keeps.
    No,
    /// The server keeps it at once; the statement, as `DROP TABLE`.
    Yes(String),
    /// Servers may read this comment in more than one way, and it decides which statement runs. None
    /// when something other than a comment hides that.
    Unclear(Option<String>),
}

/// Whether the server of this `VERSION()` keeps the statement `sql` at once.
pub fn kept_statement(sql: &str, version: &str) -> Kept {
    let server = Server::of(version);
    let readings = ESCAPING_QUOTES.map(|escaping| read(sql, escaping, &server));
    let mut readings = readings.into_iter().flatten();
    let Some(first) = readings.next() else {
        return Kept::No;
    };
    readings.fold(first, |sofar, reading| match (sofar, reading) {
        (Kept::Unclear(comment), _) | (_, Kept::Unclear(comment)) => Kept::Unclear(comment),
        (Kept::Yes(name), Kept::Yes(_)) => Kept::Yes(name),
        _ => Kept::No,
    })
}

/// Whether the server's error settles that a statement that ended its transaction changed nothing: it
/// creates what exists already, or changes what does not exist.
///
/// Only plain statements about one thing count, and the raw text decides, quoted words included. A
/// needless note is better than a kept change nobody hears of: `CREATE OR REPLACE TABLE` drops the old
/// table before it fails, `DROP TABLE a, b` may drop `a` before it misses `b`, and TiDB runs the
/// second statement of `DROP TABLE a /*!; DROP TABLE b */`.
pub(crate) fn failed_before_a_change(code: u16, sql: &str) -> bool {
    let text = plain(sql);
    if NOT_PLAIN.iter().any(|word| text.contains(word)) || text.matches("TABLE").count() > 1 {
        return false;
    }
    let mut words = text.split_whitespace();
    let start = [words.next(), words.next()].map(Option::unwrap_or_default);
    let codes: &[u16] = match start {
        ["CREATE", "TABLE"] => return code == 1050,
        ["CREATE", "DATABASE" | "SCHEMA"] => &[1007],
        ["CREATE" | "DROP", "USER" | "ROLE"] => &[1396],
        ["CREATE", "INDEX" | "UNIQUE"] => &[1061, 1146],
        ["DROP", "INDEX"] => &[1091, 1146],
        ["DROP", "DATABASE" | "SCHEMA"] => &[1008],
        ["DROP", "TABLE"] => &[1051],
        // MariaDB has a code of its own for a view.
        ["DROP", "VIEW"] => &[1051, 4092],
        ["ALTER", "TABLE"] => &[1060, 1061, 1091, 1146],
        ["RENAME", "TABLE"] => &[1050, 1146],
        ["TRUNCATE", _] => &[1146],
        _ => return false,
    };
    !text.contains(',') && codes.contains(&code)
}

/// Whether a deadlock undid all that `sql` did: true for one plain write.
pub(crate) fn undone_by_a_deadlock(sql: &str) -> bool {
    let text = plain(sql);
    let verb = text.split_whitespace().next().unwrap_or_default();
    PLAIN_WRITES.contains(&verb) && !text.contains(';') && !text.contains("/*")
}

/// `sql` in upper case, without the `;` that ends it.
fn plain(sql: &str) -> String {
    let sql = sql.trim();
    sql.strip_suffix(';').unwrap_or(sql).to_ascii_uppercase()
}

/// What a server under one `sql_mode` makes of `sql`, or none when it runs nothing.
fn read(sql: &str, escaping: &'static [u8], server: &Server) -> Option<Kept> {
    let mut scan = Scan::new(sql.as_bytes(), escaping, false);
    let mut hiding = None;
    let mut unread = None;
    match scan.whole() {
        Ok(()) => {}
        Err(Stop::Malformed) => return None,
        Err(Stop::Comment { start, end }) => {
            unread = Some(&sql.as_bytes()[start..]);
            hiding = Some(sql[start..end].to_owned());
        }
        Err(Stop::Unclear) => {
            let last = scan.words.last().map_or(0, |word| word.start);
            unread = Some(&sql.as_bytes()[last..]);
        }
    }
    let depends = scan
        .comments
        .iter()
        .find(|comment| server.runs(comment).is_none());
    let verdict = |by_default: bool| {
        let words = scan
            .words
            .iter()
            .filter(|word| {
                word.comment == OUTSIDE
                    || server
                        .runs(scan.comments[word.comment - 1])
                        .unwrap_or(by_default)
            })
            .collect::<Vec<_>>();
        let text = Text {
            words: run_by_set_statement(&words, server.product),
            sql: sql.as_bytes(),
            unread,
        };
        is_kept(&text, server.product).map(|kept| kept.then(|| label(&text)))
    };
    let run = verdict(true);
    if depends.is_some() && run.as_ref().map(Option::is_some) != verdict(false).map(|v| v.is_some())
    {
        let comment = depends.map(|body| format!("/*{}*/", String::from_utf8_lossy(body)));
        return Some(Kept::Unclear(comment));
    }
    Some(match run {
        Some(Some(name)) => Kept::Yes(name),
        Some(None) => Kept::No,
        None => Kept::Unclear(hiding),
    })
}

/// The statement of MariaDB's `SET STATEMENT a = 1 FOR DROP TABLE t`; any other text as it is.
fn run_by_set_statement<'w, 's>(words: &'w [&'s Word], product: Product) -> &'w [&'s Word] {
    let is = |index: usize, wanted: &str| words.get(index).is_some_and(|word| word.text == wanted);
    if product != Product::Mariadb || !is(0, "SET") || !is(1, "STATEMENT") {
        return words;
    }
    let run = words
        .iter()
        .position(|word| word.text == "FOR" && !word.in_name)
        .map_or(words.len(), |index| index + 1);
    &words[run..]
}

/// The words a server runs, up to where the text can be read in one way only.
struct Text<'w, 's> {
    words: &'w [&'s Word],
    sql: &'s [u8],
    /// What follows then, or none when all of it was read.
    unread: Option<&'s [u8]>,
}

impl Text<'_, '_> {
    /// The keyword at `index`, empty when another kind of word or nothing stands there, or none when
    /// it was not read.
    fn at(&self, index: usize) -> Option<&str> {
        match self.words.get(index) {
            Some(word) if word.in_name => Some(""),
            Some(word) => Some(&word.text),
            None if self.unread.is_some() => None,
            None => Some(""),
        }
    }

    /// Whether `found`, or none when it is false and the unread part names one of `words`.
    fn unless_unread(&self, found: bool, words: &[&str]) -> Option<bool> {
        let hidden = |rest: &[u8]| {
            let rest = rest.to_ascii_uppercase();
            words
                .iter()
                .any(|word| find(&rest, word.as_bytes()).is_some())
        };
        (found || !self.unread.is_some_and(hidden)).then_some(found)
    }
}

/// Whether the server keeps it, or none when that stands in the unread part.
fn is_kept(text: &Text, product: Product) -> Option<bool> {
    let at = |index: usize| text.at(index);
    Some(match at(0)? {
        "ALTER" | "CHANGE" | "CHECK" | "COMMIT" | "FLUSH" | "GRANT" | "INSTALL" | "KILL"
        | "OPTIMIZE" | "RENAME" | "REPAIR" | "RESET" | "REVOKE" | "SHUTDOWN" | "TRUNCATE"
        | "UNINSTALL" => true,
        "CREATE" | "DROP" => !ends_with_the_session(text, product)?,
        "ANALYZE" => {
            at(1)? == TABLE_WORDS[0]
                || ANALYZE_MODIFIERS.contains(&at(1)?) && at(2)? == TABLE_WORDS[0]
                || product == Product::Mariadb && writes_a_file(text)?
        }
        // MariaDB's compound statement commits nothing by itself.
        "BEGIN" => at(1)? != "NOT",
        "START" => product == Product::Mysql || at(1)? == "TRANSACTION",
        "LOCK" => at(1)? != "INSTANCE",
        "SET" => {
            at(1)? == "PASSWORD"
                || at(1)? == "DEFAULT" && at(2)? == "ROLE"
                || sets_the_server(text)?
        }
        "SELECT" | "TABLE" | "VALUES" | "WITH" => writes_a_file(text)?,
        // MySQL shows the plan and writes no file.
        "DESC" | "DESCRIBE" | "EXPLAIN" => {
            product == Product::Tidb
                && text.unless_unread(
                    text.words.iter().any(|word| word.text == "ANALYZE"),
                    &["ANALYZE"],
                )?
                && writes_a_file(text)?
        }
        "RESTART" | "STOP" | "CACHE" => product == Product::Mysql,
        "LOAD" => product == Product::Mysql && at(1)? == "INDEX",
        "IMPORT" => product == Product::Mysql && at(1)? == TABLE_WORDS[0],
        "PURGE" => product != Product::Tidb,
        "BACKUP" => product == Product::Mariadb,
        "FLASHBACK" | "RECOVER" | "UNLOCK" => product == Product::Tidb,
        _ => false,
    })
}

/// A `CREATE` or `DROP` whose object no other session sees.
fn ends_with_the_session(text: &Text, product: Product) -> Option<bool> {
    let first = if text.at(1)? == "OR" && text.at(2)? == "REPLACE" {
        3
    } else {
        1
    };
    Some(match text.at(first)? {
        TEMPORARY_WORD => TABLE_WORDS.contains(&text.at(first + 1)?),
        "PREPARE" => true,
        "BINDING" => product == Product::Tidb,
        "SESSION" => product == Product::Tidb && text.at(first + 1)? == "BINDING",
        _ => false,
    })
}

/// Whether a `SET` changes a variable of the whole server: `SET GLOBAL a = 1`,
/// `SET b = 1, PERSIST a = 1` or `SET @@global.a = 1`, and not `SET @a = @@global.b`.
fn sets_the_server(text: &Text) -> Option<bool> {
    let found = text.words.iter().any(|word| {
        SERVER_WIDE.contains(&word.text.as_str())
            && word.heads_item
            && (!word.in_name || text.sql[..word.start].ends_with(b"@@"))
    });
    text.unless_unread(found, &SERVER_WIDE)
}

/// Whether a query has the server write its rows to a file.
fn writes_a_file(text: &Text) -> Option<bool> {
    text.unless_unread(file_word(text.words).is_some(), &FILE_WORDS)
}

fn file_word<'s>(words: &[&'s Word]) -> Option<&'s Word> {
    words.windows(2).find_map(|pair| {
        let [into, file] = pair else { return None };
        let names_file = FILE_WORDS.contains(&file.text.as_str()) && file.after_word;
        (into.text == "INTO" && !into.in_name && names_file).then_some(*file)
    })
}

/// The statement as an error names it: its verb and the kind of object it works on.
fn label(text: &Text) -> String {
    let words = text.words;
    let verb = &words[0].text;
    if QUERY_VERBS.contains(&verb.as_str()) && file_word(words).is_some() {
        return INTO_FILE.to_owned();
    }
    if verb == "SET" && words.get(1).is_some_and(|word| word.text == "DEFAULT") {
        return "SET DEFAULT ROLE".to_owned();
    }
    let object = words
        .iter()
        .skip(1)
        .take(LABEL_REACH)
        .find(|word| OBJECTS.contains(&word.text.as_str()))
        .filter(|_| !VERBS_ALONE.contains(&verb.as_str()));
    match object {
        Some(object) => format!("{verb} {}", object.text),
        None => verb.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MYSQL: &str = "8.4.13";
    const MARIADB: &str = "11.4.14-MariaDB-ubu2404";
    const OLD_MARIADB: &str = "5.5.5-10.11.6-MariaDB-log";
    const TIDB: &str = "8.0.11-TiDB-v8.5.1";

    fn assert_kept(sql: &str, version: &str, name: &str) {
        assert_eq!(
            kept_statement(sql, version),
            Kept::Yes(name.to_owned()),
            "{version}: {sql}"
        );
    }

    fn assert_not_kept(sql: &str, version: &str) {
        assert_eq!(kept_statement(sql, version), Kept::No, "{version}: {sql}");
    }

    #[test]
    fn given_a_statement_every_server_keeps_when_read_then_it_is_named() {
        for (sql, name) in [
            ("CREATE TABLE a (id INT)", "CREATE TABLE"),
            ("create table a as select 1", "CREATE TABLE"),
            ("CREATE UNIQUE INDEX i ON t (v)", "CREATE INDEX"),
            ("CREATE OR REPLACE VIEW v AS SELECT 1", "CREATE VIEW"),
            (
                "CREATE DEFINER = root@localhost PROCEDURE p() BEGIN DELETE FROM t; END",
                "CREATE PROCEDURE",
            ),
            ("DROP TABLE `orders`", "DROP TABLE"),
            ("DROP TABLE IF EXISTS temporary_orders", "DROP TABLE"),
            ("ALTER TABLE t ADD INDEX (v)", "ALTER TABLE"),
            ("RENAME TABLE t TO t2", "RENAME TABLE"),
            ("TRUNCATE orders", "TRUNCATE"),
            ("TRUNCATE TABLE orders", "TRUNCATE TABLE"),
            ("GRANT SELECT ON TABLE t TO u", "GRANT"),
            ("REVOKE SELECT ON *.* FROM u", "REVOKE"),
            ("FLUSH PRIVILEGES", "FLUSH PRIVILEGES"),
            ("ANALYZE TABLE t", "ANALYZE TABLE"),
            ("LOCK TABLES t WRITE", "LOCK TABLES"),
            ("BEGIN", "BEGIN"),
            ("START TRANSACTION", "START TRANSACTION"),
            ("SET PASSWORD FOR u = ''", "SET PASSWORD"),
            ("SET DEFAULT ROLE NONE TO u", "SET DEFAULT ROLE"),
            ("SET GLOBAL max_connections = 9", "SET GLOBAL"),
            ("SET @@global.max_connections = 9", "SET GLOBAL"),
            (
                "SET sql_mode = '', GLOBAL max_connections = 9",
                "SET GLOBAL",
            ),
            ("-- a note\n/* another */ DROP TABLE t", "DROP TABLE"),
            ("/*!40000 DROP TABLE t */", "DROP TABLE"),
            ("/*!40000 ALTER */ TABLE t DISABLE KEYS", "ALTER TABLE"),
            ("COMMIT;", "COMMIT"),
            (r"CREATE TABLE t (v INT COMMENT 'it\'s')", "CREATE TABLE"),
            // Only what follows the words it is named by cannot be told.
            ("DROP TABLE t /* logs/*.gz */", "DROP TABLE"),
            ("RENAME /* logs/*.gz */ TABLE t TO t2", "RENAME"),
            ("/*!40000DROP TABLE t */", "DROP TABLE"),
            ("SET GLOBAL `max_connections` = 9", "SET GLOBAL"),
            ("SET @a = 1, @@global.max_connections = 9", "SET GLOBAL"),
            ("SET /*!40000GLOBAL max_connections = 9 */", "SET GLOBAL"),
            (
                "SELECT * FROM t INTO OUTFILE '/tmp/t'",
                "SELECT INTO OUTFILE",
            ),
            (
                "WITH c AS (SELECT 1) SELECT * FROM c INTO DUMPFILE '/tmp/t'",
                "SELECT INTO OUTFILE",
            ),
            ("KILL QUERY 5", "KILL"),
            ("SHUTDOWN", "SHUTDOWN"),
        ] {
            for version in [MYSQL, MARIADB, OLD_MARIADB, TIDB] {
                assert_kept(sql, version, name);
            }
        }
    }

    #[test]
    fn given_an_error_when_a_plain_statement_names_one_thing_then_nothing_changed() {
        for (sql, code) in [
            ("CREATE TABLE t (id INT, name VARCHAR(9) DEFAULT 'x')", 1050),
            ("create table t (id INT);", 1050),
            ("CREATE DATABASE d", 1007),
            ("CREATE USER 'u'@'%'", 1396),
            ("CREATE UNIQUE INDEX i ON t (a)", 1061),
            ("DROP TABLE t", 1051),
            ("DROP DATABASE d", 1008),
            ("DROP VIEW v", 4092),
            ("ALTER TABLE t ADD COLUMN a INT", 1060),
            ("RENAME TABLE a TO b", 1050),
            ("TRUNCATE t", 1146),
        ] {
            assert!(failed_before_a_change(code, sql), "{sql}");
        }
    }

    #[test]
    fn given_an_error_when_something_may_have_changed_before_it_then_it_settles_nothing() {
        for (sql, code) in [
            (
                "CREATE OR REPLACE TABLE r AS SELECT id, total(id) AS t FROM orders",
                1050,
            ),
            (
                "CREATE TABLE r AS SELECT id, total(id) AS t FROM orders",
                1050,
            ),
            ("CREATE TABLE r (id INT DEFAULT 1.0)SELECT total(1)", 1050),
            ("CREATE TABLE r /*!50000 SELECT total(1) */", 1050),
            ("CREATE TABLE r AS VALUES (total(1))", 1050),
            ("CREATE TABLE r AS (TABLE orders)", 1050),
            ("CREATE TABLE r AS WITH c AS (TABLE orders) TABLE c", 1050),
            ("CREATE OR REPLACE TABLE a LIKE b", 1146),
            ("DROP TABLE a /*!; DROP TABLE nope */", 1051),
            ("DROP TABLE a; DROP TABLE nope", 1051),
            (
                "CREATE TABLE a (id INT) /*!; CREATE TABLE a (id INT) */",
                1050,
            ),
            ("DROP TABLE a, b", 1051),
            ("DROP TABLE `a`, `b`", 1051),
            ("CREATE USER a, b", 1396),
            ("DROP DATABASE d", 1010),
            ("CALL p()", 1050),
            ("INSERT INTO t VALUES (1)", 1146),
        ] {
            assert!(!failed_before_a_change(code, sql), "{sql}");
        }
    }

    #[test]
    fn given_a_deadlock_when_the_statement_is_not_one_plain_write_then_it_settles_nothing() {
        for sql in [
            "UPDATE t SET a = 1",
            "insert into t select 1;",
            "DELETE FROM t",
        ] {
            assert!(undone_by_a_deadlock(sql), "{sql}");
        }
        for sql in [
            "CALL p()",
            "EXECUTE IMMEDIATE 'CALL p()'",
            "CREATE OR REPLACE TABLE r AS SELECT id FROM orders",
            "UPDATE t SET a = 1 /*!; COMMIT */",
        ] {
            assert!(!undone_by_a_deadlock(sql), "{sql}");
        }
    }

    #[test]
    fn given_a_statement_no_server_keeps_when_read_then_it_is_not_named() {
        for sql in [
            "INSERT INTO t VALUES (1)",
            "INSERT INTO t VALUES ('DROP TABLE t')",
            "UPDATE t SET v = 'x; DROP TABLE t'",
            "DELETE FROM `drop` -- DROP TABLE t",
            "REPLACE INTO t VALUES (1)",
            "SELECT 1 /* DROP TABLE t */",
            "WITH c AS (SELECT 1) UPDATE t SET v = 1",
            "CREATE TEMPORARY TABLE a (id INT)",
            "CREATE /* own */ TEMPORARY TABLE a (id INT)",
            "DROP TEMPORARY TABLE a",
            "DROP PREPARE p",
            "SET @global = 1",
            "SET @a = (SELECT global FROM t)",
            "SET @a = @@global.max_connections",
            "SET @a = CONCAT(1, @@global.max_connections), @b = 2",
            "SET SESSION sql_mode = @@global.sql_mode",
            "SET @`x` = @@global.max_connections",
            "SET @password = 'x'",
            "SELECT @@global.max_connections INTO @a",
            "SELECT 'INTO OUTFILE'",
            "SELECT a AS outfile FROM t",
            "INSERT INTO dumpfile VALUES (1)",
            "EXPLAIN SELECT 1 INTO OUTFILE '/tmp/t'",
            // No comment after the first word hides what these are.
            "SELECT * FROM t /* logs/*.gz */ WHERE id = 1",
            "SELECT /*+ it's */ 1",
            "INSERT /* a /* b */ INTO t VALUES (1)",
            "UPDATE t SET v = 1 /* never closed",
            "SET @a = 1 /* logs/*.gz */",
            "SET autocommit = 1",
            "SET SESSION sql_mode = ''",
            "SET ROLE NONE",
            "ANALYZE UPDATE t SET v = 1",
            "BEGIN NOT ATOMIC INSERT INTO t VALUES (1); END",
            "CALL p()",
            "ROLLBACK",
            "PREPARE p FROM 'DROP TABLE t'",
            "DROP TABLE 'never closed",
            "",
            ";",
        ] {
            for version in [MYSQL, MARIADB, OLD_MARIADB, TIDB] {
                assert_not_kept(sql, version);
            }
        }
    }

    #[test]
    fn given_a_statement_only_one_product_keeps_when_read_then_the_product_decides() {
        for (sql, name, keeps) in [
            (
                "CREATE OR REPLACE TEMPORARY SEQUENCE s",
                "CREATE SEQUENCE",
                vec![MYSQL, MARIADB, TIDB],
            ),
            ("UNLOCK TABLES", "UNLOCK TABLES", vec![TIDB]),
            (
                "CREATE BINDING FOR SELECT 1",
                "CREATE BINDING",
                vec![MYSQL, MARIADB],
            ),
            (
                "CREATE GLOBAL BINDING FOR SELECT 1",
                "CREATE GLOBAL",
                vec![MYSQL, MARIADB, TIDB],
            ),
            ("STOP REPLICA", "STOP REPLICA", vec![MYSQL]),
            ("LOAD INDEX INTO CACHE t", "LOAD INDEX", vec![MYSQL]),
            ("BACKUP STAGE START", "BACKUP", vec![MARIADB]),
            (
                "PURGE BINARY LOGS BEFORE '2026-01-01'",
                "PURGE",
                vec![MYSQL, MARIADB],
            ),
            (
                "SET STATEMENT max_statement_time = 5 FOR DROP TABLE t",
                "DROP TABLE",
                vec![MARIADB],
            ),
            (
                "ANALYZE SELECT 1 INTO OUTFILE '/tmp/t'",
                "SELECT INTO OUTFILE",
                vec![MARIADB],
            ),
            (
                "EXPLAIN ANALYZE SELECT 1 INTO OUTFILE '/tmp/t'",
                "SELECT INTO OUTFILE",
                vec![TIDB],
            ),
        ] {
            for version in [MYSQL, MARIADB, TIDB] {
                if keeps.contains(&version) {
                    assert_kept(sql, version, name);
                } else {
                    assert_not_kept(sql, version);
                }
            }
        }
    }

    #[test]
    fn given_a_statement_in_an_executable_comment_when_read_then_it_counts_where_the_server_runs_it()
     {
        let drop = "DROP TABLE";
        for (sql, keeps) in [
            ("/*!80000 DROP TABLE t */", vec![MYSQL, TIDB]),
            ("/*!99999 DROP TABLE t */", vec![TIDB]),
            ("/*!100000 DROP TABLE t */", vec![MARIADB, TIDB]),
            ("/*M! DROP TABLE t */", vec![MARIADB]),
            ("/*M!100000 DROP TABLE t */", vec![MARIADB]),
            ("/*T! DROP TABLE t */", vec![TIDB]),
            (
                "CREATE /*!80000 TEMPORARY */ TABLE t (id INT)",
                vec![MARIADB],
            ),
        ] {
            for version in [MYSQL, MARIADB, TIDB] {
                let name = if sql.starts_with("CREATE") {
                    "CREATE TABLE"
                } else {
                    drop
                };
                if keeps.contains(&version) {
                    assert_kept(sql, version, name);
                } else {
                    assert_not_kept(sql, version);
                }
            }
        }
    }

    #[test]
    fn given_text_the_sql_mode_decides_when_read_then_only_what_every_reading_holds_counts() {
        // An executable comment to a server where a backslash escapes, a string to the others.
        assert_not_kept(r"/* '' */ SELECT ''/*!DROP TABLE t */", MYSQL);
        assert_kept(r"DROP TABLE t /* '' */", MYSQL, "DROP TABLE");
    }

    /// A comment that servers may read in more than one way, before the words that name the statement.
    #[test]
    fn given_a_comment_that_hides_the_statement_when_read_then_it_is_unclear_and_the_comment_shown()
    {
        for (sql, comment) in [
            ("/* see db/*.sql */ DROP TABLE t", "/* see db/*.sql */"),
            (
                "/* the old table //*/ DROP TABLE t",
                "/* the old table //*/",
            ),
            ("/*+ it's */ DROP TABLE t", "/*+ it's */"),
            ("/* a /* b */ TRUNCATE TABLE t", "/* a /* b */"),
            ("/* a /* b */ SELECT 1", "/* a /* b */"),
            ("/*! DROP TABLE t -- */", "/*! DROP TABLE t -- */"),
            ("/* DROP TABLE t", "/* DROP TABLE t"),
            (
                "CREATE /* a /* b */ TEMPORARY TABLE t (id INT)",
                "/* a /* b */",
            ),
            (
                "CREATE TEMPORARY /* a /* b */ TABLE t (id INT)",
                "/* a /* b */",
            ),
            ("DROP /* a /* b */ TABLE t", "/* a /* b */"),
            (
                "SET /* a /* b */ GLOBAL max_connections = 9",
                "/* a /* b */",
            ),
            ("SET @a = 1, /* a /* b */ GLOBAL x = 9", "/* a /* b */"),
            ("ANALYZE /* a /* b */ TABLE t", "/* a /* b */"),
            (
                "SELECT 1 /* a /* b */ INTO OUTFILE '/tmp/t'",
                "/* a /* b */",
            ),
        ] {
            for version in [MYSQL, MARIADB, OLD_MARIADB, TIDB] {
                assert_eq!(
                    kept_statement(sql, version),
                    Kept::Unclear(Some(comment.to_owned())),
                    "{version}: {sql}"
                );
            }
        }
        // TiDB skips the empty statement before it.
        assert_eq!(kept_statement("; DROP TABLE t", TIDB), Kept::Unclear(None));
    }

    #[test]
    fn given_a_comment_a_feature_of_tidb_decides_when_read_then_it_counts_only_where_it_matters() {
        let hides = "/*T![nope] TRUNCATE t */";
        assert_eq!(
            kept_statement(hides, TIDB),
            Kept::Unclear(Some(hides.to_owned()))
        );
        assert_not_kept(hides, MYSQL);
        assert_kept(
            "CREATE TABLE t (id BIGINT /*T![auto_rand] AUTO_RANDOM */)",
            TIDB,
            "CREATE TABLE",
        );
        assert_not_kept("SELECT /*T![nope] STRAIGHT_JOIN */ 1", TIDB);
    }
}
