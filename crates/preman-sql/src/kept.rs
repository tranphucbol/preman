//! Which statements a MySQL-family server keeps at once, so that no rollback undoes them (record
//! 149).
//!
//! The rules are what MySQL 8.4, MariaDB 11.4 and TiDB 8.5 did when each statement ran in a
//! transaction that rolled back, not only what their manuals list as an implicit commit: TiDB keeps
//! `SET PASSWORD` and `ANALYZE TABLE` with the transaction still open, and MariaDB commits a
//! `CREATE TEMPORARY SEQUENCE`.
//!
//! A statement is named here only when every way the server could read the text names it. What the
//! text does not show, such as the DDL of a procedure, the server tells after it ran: see
//! `mysql.rs`.

use crate::statement::{ESCAPING_QUOTES, OUTSIDE, Scan, Stop, Word};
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
const VERBS_ALONE: [&str; 5] = ["BEGIN", "COMMIT", "GRANT", "RESET", "REVOKE"];
/// The settings of the whole server, which outlive the session that sets them.
const SERVER_WIDE: [&str; 3] = ["GLOBAL", "PERSIST", "PERSIST_ONLY"];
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

    /// Whether this server surely runs what stands in an executable comment, given with its mark.
    fn runs(&self, comment: &[u8]) -> bool {
        let (mark, code) = match comment.split_first() {
            Some((b'!', code)) => (b'!', code),
            Some((mark, code)) => (*mark, code.get(1..).unwrap_or_default()),
            None => return false,
        };
        let digits = code.iter().take_while(|byte| byte.is_ascii_digit()).count();
        let gate = std::str::from_utf8(&code[..digits])
            .ok()
            .and_then(|digits| digits.parse::<u32>().ok())
            .unwrap_or_default();
        match (self.product, mark) {
            (Product::Tidb, b'!') => true,
            // Behind a feature's name it runs only where the server has the feature.
            (Product::Tidb, b'T') => code.first() != Some(&b'['),
            (Product::Mysql, b'!') => gate <= self.number,
            (Product::Mariadb, b'!') => gate <= self.number && !MYSQL_ONLY_GATES.contains(&gate),
            (Product::Mariadb, b'M') => gate <= self.number,
            _ => false,
        }
    }
}

/// The statement `sql` when the server of this `VERSION()` keeps it at once, as `DROP TABLE`, or none
/// when it is not surely one of those.
pub fn kept_statement(sql: &str, version: &str) -> Option<String> {
    let server = Server::of(version);
    let mut named = None;
    for escaping in ESCAPING_QUOTES {
        let mut scan = Scan::new(sql.as_bytes(), escaping, false);
        // A server that reads the text so runs nothing. What comes before any other stop is read.
        if matches!(scan.whole(), Err(Stop::Malformed)) {
            continue;
        }
        let words = scan
            .words
            .iter()
            .filter(|word| word.comment == OUTSIDE || server.runs(scan.comments[word.comment - 1]))
            .collect::<Vec<_>>();
        if !is_kept(&words, sql.as_bytes(), server.product) {
            return None;
        }
        named.get_or_insert_with(|| label(&words));
    }
    named
}

fn is_kept(words: &[&Word], sql: &[u8], product: Product) -> bool {
    let at = |index: usize| words.get(index).map_or("", |word| word.text.as_str());
    match at(0) {
        "ALTER" | "CHANGE" | "CHECK" | "COMMIT" | "FLUSH" | "GRANT" | "INSTALL" | "OPTIMIZE"
        | "RENAME" | "REPAIR" | "RESET" | "REVOKE" | "TRUNCATE" | "UNINSTALL" => true,
        "CREATE" | "DROP" => !ends_with_the_session(words, product),
        "ANALYZE" => {
            at(1) == TABLE_WORDS[0] || ANALYZE_MODIFIERS.contains(&at(1)) && at(2) == TABLE_WORDS[0]
        }
        // MariaDB's compound statement commits nothing by itself.
        "BEGIN" => at(1) != "NOT",
        "START" => at(1) == "TRANSACTION" || product == Product::Mysql,
        "LOCK" => at(1) != "INSTANCE",
        "SET" => {
            at(1) == "PASSWORD"
                || at(1) == "DEFAULT" && at(2) == "ROLE"
                || sets_the_server(words, sql)
        }
        "STOP" | "CACHE" => product == Product::Mysql,
        "LOAD" => at(1) == "INDEX" && product == Product::Mysql,
        "IMPORT" => at(1) == TABLE_WORDS[0] && product == Product::Mysql,
        "BACKUP" => product == Product::Mariadb,
        "FLASHBACK" | "RECOVER" | "UNLOCK" => product == Product::Tidb,
        _ => false,
    }
}

/// A `CREATE` or `DROP` whose object no other session sees.
fn ends_with_the_session(words: &[&Word], product: Product) -> bool {
    let at = |index: usize| words.get(index).map_or("", |word| word.text.as_str());
    let first = if at(1) == "OR" && at(2) == "REPLACE" {
        3
    } else {
        1
    };
    (at(first) == TEMPORARY_WORD && TABLE_WORDS.contains(&at(first + 1)))
        || at(first) == "PREPARE"
        || product == Product::Tidb
            && (at(first) == "BINDING" || at(first) == "SESSION" && at(first + 1) == "BINDING")
}

/// Whether a `SET` changes a variable of the whole server: `SET GLOBAL a = 1`,
/// `SET b = 1, PERSIST a = 1` or `SET @@global.a = 1`.
fn sets_the_server(words: &[&Word], sql: &[u8]) -> bool {
    words.iter().enumerate().skip(1).any(|(index, word)| {
        let scope = index == 1 || !word.after_word;
        let names_next = words.get(index + 1).is_some_and(|next| next.after_word);
        SERVER_WIDE.contains(&word.text.as_str())
            && (!word.in_name && scope && names_next || sql[..word.start].ends_with(b"@@"))
    })
}

/// The statement as an error names it: its verb and the kind of object it works on.
fn label(words: &[&Word]) -> String {
    let verb = &words[0].text;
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
            kept_statement(sql, version).as_deref(),
            Some(name),
            "{version}: {sql}"
        );
    }

    fn assert_not_kept(sql: &str, version: &str) {
        assert_eq!(kept_statement(sql, version), None, "{version}: {sql}");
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
        ] {
            for version in [MYSQL, MARIADB, OLD_MARIADB, TIDB] {
                assert_kept(sql, version, name);
            }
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
        ] {
            for version in [MYSQL, MARIADB, TIDB] {
                let expected = keeps.contains(&version).then_some(name);
                assert_eq!(
                    kept_statement(sql, version).as_deref(),
                    expected,
                    "{version}: {sql}"
                );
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
            ("/*T![nope] DROP TABLE t */", vec![]),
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
                assert_eq!(
                    kept_statement(sql, version).as_deref(),
                    keeps.contains(&version).then_some(name),
                    "{version}: {sql}"
                );
            }
        }
    }

    #[test]
    fn given_text_the_sql_mode_decides_when_read_then_only_what_every_reading_holds_counts() {
        // An executable comment to a server where a backslash escapes, a string to the others.
        assert_not_kept(r"/* '' */ SELECT ''/*!DROP TABLE t */", MYSQL);
        assert_kept(r"DROP TABLE t /* '' */", MYSQL, "DROP TABLE");
    }
}
