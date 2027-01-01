//! Live checks against real servers, ignored by default (record 131, decision 15). Each reads
//! its url from the environment, then from `.env.local`, and is skipped when neither has it:
//!
//! ```text
//! PREMAN_SQL_TIDB_URL=tidb://user:pw@shared-host:4000/
//! PREMAN_SQL_MYSQL_URL=mysql://root:pw@127.0.0.1:3306/shop
//! PREMAN_SQL_MARIADB_URL=mariadb://root:pw@127.0.0.1:3307/shop
//! PREMAN_SQL_POSTGRES_URL=postgres://postgres:pw@127.0.0.1:5432/shop?sslmode=disable
//! cargo test -p preman-sql --test live -- --ignored
//! ```
//!
//! On a server that is not on this machine, each test works in a scratch database of its own and the
//! tests that change the whole server skip it (`preman-sql-live`).

mod support;

use std::sync::Arc;
use std::time::Duration;

use preman_errors::Exit;
use preman_sql::{Ending, KeptPolicy, WriteMode, finish_hold};
use preman_sql_live::{LiveUrl, live_url};
use serde_json::{Value, json};
use support::{query, run, runtime};

const MYSQL_URL: &str = "PREMAN_SQL_MYSQL_URL";
const TIDB_URL: &str = "PREMAN_SQL_TIDB_URL";
const MARIADB_URL: &str = "PREMAN_SQL_MARIADB_URL";
const POSTGRES_URL: &str = "PREMAN_SQL_POSTGRES_URL";

fn urls() -> Vec<(&'static str, LiveUrl)> {
    [MYSQL_URL, TIDB_URL, MARIADB_URL, POSTGRES_URL]
        .into_iter()
        .filter_map(|name| live_url(name).map(|url| (name, url)))
        .collect()
}

/// Runs `sql` and expects it to succeed.
fn exec(url: &str, sql: &str, write: WriteMode) -> preman_sql::SqlResult {
    runtime()
        .block_on(run(query(url, sql, &[], write)))
        .unwrap_or_else(|error| panic!("{sql}: {} {:?}", error.message, error.details))
}

/// A fresh table `name` holding three orders.
fn seed(url: &str, name: &str) {
    exec(
        url,
        &format!("DROP TABLE IF EXISTS {name}"),
        WriteMode::Commit,
    );
    exec(
        url,
        &format!(
            "CREATE TABLE {name} (id BIGINT PRIMARY KEY, merchant_id INT, state VARCHAR(20), \
             note VARCHAR(40), amount DECIMAL(30, 10), meta JSON, created DATE)"
        ),
        WriteMode::Commit,
    );
    exec(
        url,
        &format!(
            "INSERT INTO {name} VALUES \
             (1, 1207, 'paid', 'o''brien', 12345678901234567890.0123456789, '{{\"tier\": 2}}', '2026-12-19'), \
             (2, 1207, 'refunded', NULL, 3, NULL, NULL), \
             (9007199254740993, 88, 'paid', 'second', 1, NULL, NULL)"
        ),
        WriteMode::Commit,
    );
}

#[test]
#[ignore = "needs live servers; set PREMAN_SQL_*_URL"]
fn given_live_servers_when_select_binds_tokens_then_values_keep_their_digits() {
    for (name, url) in urls() {
        let table = "preman_live_select";
        seed(&url, table);
        let result = runtime()
            .block_on(run(query(
                &url,
                "SELECT id, note, amount, meta, created FROM {{table}} WHERE merchant_id = {{merchant}} AND note LIKE '%{{q}}%'",
                &[("table", table), ("merchant", "1207"), ("q", "o'b")],
                WriteMode::ReadOnly,
            )))
            .unwrap_or_else(|error| panic!("{name}: {} {:?}", error.message, error.details));
        assert_eq!(result.rows.len(), 1, "{name}");
        let row = &result.rows[0];
        assert_eq!(row[0], json!(1), "{name}");
        assert_eq!(row[1], json!("o'brien"), "{name}");
        assert_eq!(
            row[2],
            json!("12345678901234567890.0123456789"),
            "{name}: DECIMAL keeps every digit"
        );
        // MariaDB's JSON is another name for LONGTEXT, and arrives as text.
        let meta = if name == MARIADB_URL {
            json!("{\"tier\": 2}")
        } else {
            json!({ "tier": 2 })
        };
        assert_eq!(row[3], meta, "{name}: JSON");
        assert_eq!(row[4], json!("2026-12-19"), "{name}");
        assert_eq!(result.ending, Ending::ReadOnly, "{name}");
        let big = exec(
            &url,
            &format!("SELECT id FROM {table} WHERE merchant_id = 88"),
            WriteMode::ReadOnly,
        );
        assert_eq!(
            big.rows[0][0],
            Value::String("9007199254740993".into()),
            "{name}"
        );
        eprintln!("{name}: {} ok in {} ms", result.server, result.duration_ms);
    }
}

#[test]
#[ignore = "needs live servers; set PREMAN_SQL_*_URL"]
fn given_live_servers_when_read_only_refuses_writes_then_exit_is_3_and_rows_stay() {
    for (name, url) in urls() {
        let table = "preman_live_readonly";
        seed(&url, table);
        for sql in [
            format!("UPDATE {table} SET state = 'void'"),
            format!("DROP TABLE {table}"),
        ] {
            let error = runtime()
                .block_on(run(query(&url, &sql, &[], WriteMode::ReadOnly)))
                .expect_err("a read-only request refuses a write");
            assert_eq!(
                error.exit_code,
                Exit::Business,
                "{name}: {sql}: {}",
                error.message
            );
        }
        let count = exec(
            &url,
            &format!("SELECT count(*) FROM {table} WHERE state = 'paid'"),
            WriteMode::ReadOnly,
        );
        assert_eq!(count.rows[0][0], json!(2), "{name}");
    }
}

#[test]
#[ignore = "needs live servers; set PREMAN_SQL_*_URL"]
fn given_live_servers_when_a_read_hides_a_write_then_it_is_refused_and_the_table_stays() {
    for (name, url) in urls() {
        let table = "preman_live_hidden";
        seed(&url, table);
        let hidden = if name == POSTGRES_URL {
            vec![
                "COPY (SELECT 1) TO PROGRAM 'cat'".to_owned(),
                "DO $$ BEGIN EXECUTE 'COPY (SELECT 1) TO PROGRAM ''cat'''; END $$".to_owned(),
                "PREPARE TRANSACTION 'preman_live_prepared'".to_owned(),
                format!("ANALYZE {table}"),
                format!("REINDEX TABLE {table}"),
            ]
        } else {
            vec![
                format!("/*! DROP TABLE {table} */"),
                format!("/*!50000 DROP TABLE {table} */"),
                format!("/*T! DROP TABLE {table} */"),
                format!("/*T![auto_rand] DROP TABLE {table} */"),
                format!("SELECT 1 /*! ; DROP TABLE {table} */"),
                format!("SELECT /*!1/*/ -- */ AS a; DROP TABLE {table}"),
                format!("SELECT /*!80000 1/*/ # */ AS a; DROP TABLE {table}"),
                format!("SELECT /*T!1/*/ -- */ AS a; INSERT INTO {table} (id) VALUES (7); COMMIT"),
                "SELECT 1--1 INTO OUTFILE '/tmp/preman_live_dashes'".to_owned(),
                "SELECT 'a\\'', 1 INTO OUTFILE '/tmp/preman_live_quote' -- '".to_owned(),
                format!("/*M! DROP TABLE {table} */"),
                format!("/*M!100100 DROP TABLE {table} */"),
                format!("SELECT 1 /*M!100100 ; DROP TABLE {table} */"),
                "SELECT 1 /*M! INTO OUTFILE '/tmp/preman_live_mark' */".to_owned(),
                format!("SET STATEMENT max_statement_time = 1 FOR DELETE FROM {table}"),
                format!("EXECUTE IMMEDIATE 'BEGIN NOT ATOMIC DELETE FROM {table}; COMMIT; END'"),
                format!("EXECUTE IMMEDIATE 'DROP TABLE {table}'"),
                format!("INSERT INTO {table} (id) VALUES (7) RETURNING id"),
                format!("DELETE FROM {table} RETURNING id"),
                format!("ANALYZE DELETE FROM {table}"),
                format!("CREATE SEQUENCE {table}_seq"),
            ]
        };
        for sql in hidden {
            let error = runtime()
                .block_on(run(query(&url, &sql, &[], WriteMode::ReadOnly)))
                .expect_err("a read-only request refuses a hidden write");
            assert!(
                error.message.contains("this request is read-only"),
                "{name}: {sql}: {}",
                error.message
            );
        }
        let count = exec(
            &url,
            &format!("SELECT count(*) FROM {table}"),
            WriteMode::ReadOnly,
        );
        assert_eq!(count.rows[0][0], json!(3), "{name}");
    }
}

/// A sequence moves without a word the classification knows, so the read-only transaction has to
/// refuse it.
#[test]
#[ignore = "needs a live MariaDB; set PREMAN_SQL_MARIADB_URL"]
fn given_mariadb_when_a_read_moves_a_sequence_then_the_server_refuses_and_it_stays() {
    let Some(url) = live_url(MARIADB_URL) else {
        return;
    };
    let sequence = "preman_live_sequence";
    for sql in [
        format!("DROP SEQUENCE IF EXISTS {sequence}"),
        format!("CREATE SEQUENCE {sequence} NOCACHE"),
        format!("SELECT NEXTVAL({sequence})"),
    ] {
        exec(&url, &sql, WriteMode::Commit);
    }
    let next = format!("SELECT next_not_cached_value FROM {sequence}");
    let before = exec(&url, &next, WriteMode::ReadOnly).rows;
    for sql in [
        format!("SELECT NEXTVAL({sequence})"),
        format!("SELECT NEXT VALUE FOR {sequence}"),
        format!("SELECT SETVAL({sequence}, 100)"),
        format!("SELECT /*M! NEXTVAL({sequence}) */"),
        format!("WITH a AS (SELECT NEXTVAL({sequence}) AS n) SELECT n FROM a"),
        format!("VALUES (NEXTVAL({sequence}))"),
        format!("SHOW TABLES WHERE NEXTVAL({sequence}) > 0"),
        format!("SELECT ROUND(1.5, NEXTVAL({sequence}))"),
    ] {
        let error = runtime()
            .block_on(run(query(&url, &sql, &[], WriteMode::ReadOnly)))
            .expect_err("a read-only transaction refuses it");
        assert_eq!(error.exit_code, Exit::Business, "{sql}: {}", error.message);
        assert!(
            error.details[0].contains("1792"),
            "{sql}: {:?}",
            error.details
        );
    }
    assert_eq!(exec(&url, &next, WriteMode::ReadOnly).rows, before);
}

/// TiDB has no read-only transaction, so what the text says is all there is to refuse it by.
#[test]
#[ignore = "needs a live TiDB; set PREMAN_SQL_TIDB_URL"]
fn given_tidb_when_a_read_moves_a_sequence_then_it_is_refused_and_the_sequence_stays() {
    let Some(url) = live_url(TIDB_URL) else {
        return;
    };
    let sequence = "preman_live_sequence";
    for sql in [
        format!("DROP SEQUENCE IF EXISTS {sequence}"),
        format!("CREATE SEQUENCE {sequence} NOCACHE"),
    ] {
        exec(&url, &sql, WriteMode::Commit);
    }
    let next = || {
        let sql = format!("SELECT NEXTVAL({sequence})");
        exec(&url, &sql, WriteMode::Commit).rows[0][0].clone()
    };
    assert_eq!(next(), json!(1));
    for sql in [
        format!("SELECT NEXTVAL({sequence})"),
        format!("SELECT `nextval`('{sequence}')"),
        format!("SELECT NEXT VALUE FOR {sequence}"),
        format!("SELECT SETVAL({sequence}, 100)"),
        format!("SELECT /*T! NEXTVAL({sequence}) */"),
        format!("SHOW TABLES WHERE NEXTVAL({sequence}) > 0"),
        format!("SELECT NEXTVAL({sequence}), {{{{v}}}}"),
    ] {
        let read = query(&url, &sql, &[("v", "1")], WriteMode::ReadOnly);
        let error = runtime().block_on(run(read)).expect_err("it moves");
        assert_eq!(error.exit_code, Exit::Business, "{sql}: {}", error.message);
    }
    let sql = format!("SELECT LASTVAL({sequence}), 'nextval(s)', 1 AS nextval");
    exec(&url, &sql, WriteMode::ReadOnly);
    assert_eq!(next(), json!(2));
}

/// MariaDB works out some constants while it only prepares a statement. TiDB has no stored functions.
#[test]
#[ignore = "needs live servers; set PREMAN_SQL_*_URL"]
fn given_a_function_that_writes_when_a_read_calls_it_then_no_row_stays() {
    let (table, writer) = ("preman_live_function", "preman_live_writer");
    for (name, url) in mysql_family().filter(|(name, _)| *name != TIDB_URL) {
        seed(&url, table);
        exec(
            &url,
            &format!("DROP FUNCTION IF EXISTS {writer}"),
            WriteMode::Commit,
        );
        // A request holds one statement, so the text with the body goes in past that check.
        let mut create = query(&url, "SELECT 1", &[], WriteMode::Commit);
        create.bound.sql = format!(
            "CREATE FUNCTION {writer}() RETURNS INT DETERMINISTIC MODIFIES SQL DATA \
             BEGIN INSERT INTO {table} (id) SELECT max(id) + 1 FROM {table} AS t; RETURN 1; END"
        );
        runtime().block_on(run(create)).expect("the function");
        for sql in [
            format!("SELECT {writer}()"),
            format!("SELECT ROUND(1.5, {writer}())"),
            format!("SELECT ROUND(1.5, {writer}()), {{{{v}}}}"),
            format!("SELECT STR_TO_DATE('1', {writer}())"),
            format!("SELECT id FROM {table} WHERE id = {writer}() LIMIT 1"),
            format!("EXPLAIN FORMAT=JSON SELECT ROUND(1.5, {writer}())"),
        ] {
            let read = query(&url, &sql, &[("v", "1")], WriteMode::ReadOnly);
            let ran = runtime().block_on(run(read));
            let count = exec(
                &url,
                &format!("SELECT count(*) FROM {table}"),
                WriteMode::ReadOnly,
            );
            assert_eq!(count.rows[0][0], json!(3), "{name}: {sql}");
            // MySQL explains the call without making it.
            if let Err(error) = ran {
                assert!(
                    error.details[0].contains("1792"),
                    "{name}: {sql}: {error:?}"
                );
            } else {
                assert!(sql.starts_with("EXPLAIN"), "{name}: {sql} ran");
            }
        }
    }
}

#[test]
#[ignore = "needs live servers; set PREMAN_SQL_*_URL"]
fn given_live_servers_when_a_string_holds_parameter_marks_then_the_read_runs() {
    for (name, url) in urls() {
        if name == POSTGRES_URL {
            continue;
        }
        let result = exec(
            &url,
            "SELECT 6/'2' AS n, 'http://h/p?x=:a' AS link",
            WriteMode::ReadOnly,
        );
        assert_eq!(
            result.rows,
            [[json!(3.0), json!("http://h/p?x=:a")]],
            "{name}"
        );
    }
}

/// Each has a quote the driver's scanner misses and a colon in a string behind it.
#[test]
#[ignore = "needs live servers; set PREMAN_SQL_*_URL"]
fn given_live_servers_when_a_query_the_driver_misreads_binds_a_value_then_it_runs_as_written() {
    for (name, url) in mysql_family() {
        for (sql, row) in [
            ("6/'2', 'x=:a', {{v}}", json!([3.0, "x=:a", "5"])),
            ("6/\"2\", \"x=:a\", {{v}}", json!([3.0, "x=:a", "5"])),
            ("5-'3', 'x=:a', {{v}}", json!([2.0, "x=:a", "5"])),
            ("5--'3', 'x=:a', {{v}}", json!([8.0, "x=:a", "5"])),
            (
                "6 AS/**/'six', 'it''s :a', {{v}}",
                json!([6, "it's :a", "5"]),
            ),
            (
                "6/'2', 'x=:a', 'q', {{v}}, 'z'",
                json!([3.0, "x=:a", "q", "5", "z"]),
            ),
            ("6/'2', 'x=:a', '{{v}}:b?'", json!([3.0, "x=:a", "5:b?"])),
        ] {
            let result = runtime()
                .block_on(run(query(
                    &url,
                    &format!("SELECT {sql}"),
                    &[("v", "5")],
                    WriteMode::ReadOnly,
                )))
                .unwrap_or_else(|error| {
                    panic!("{name}: {sql}: {} {:?}", error.message, error.details)
                });
            assert_eq!(json!(result.rows), json!([row]), "{name}: {sql}");
        }
    }
}

/// The driver binds the values of the first query of each pair and the server those of the second,
/// so a value has to mean the same both ways. The server sends the rows of the second as text, as
/// it does for a query without a variable: a FLOAT or a fraction of a second prints as it does there.
#[test]
#[ignore = "needs live servers; set PREMAN_SQL_*_URL"]
fn given_live_servers_when_a_value_is_bound_either_way_then_it_means_the_same() {
    const MISREAD: &str = "6/'2' AS n, 'x=:a' AS s";
    const TABLE: &str = "preman_live_bound";
    let vars = [
        ("n", "1207"),
        ("text", "o'b\\\"; DROP TABLE preman_live_bound -- 漢🙂"),
        ("padded", "PAID "),
        ("empty", ""),
        ("date", "2026-12-19"),
        ("decimal", "12345678901234567890.0123456789"),
        ("limit", "2"),
    ];
    for (name, url) in mysql_family() {
        seed(&url, TABLE);
        for (columns, rest) in [
            ("{{text}} AS a, {{empty}} AS b, {{n}} AS c", ""),
            // Not charset(), which TiDB 4 does not have; the collation names it.
            ("collation({{text}}) AS a, coercibility({{text}}) AS b", ""),
            (
                "length({{text}}) AS a, char_length({{text}}) AS b, hex({{text}}) AS c",
                "",
            ),
            (
                "{{padded}} = 'paid' AS a, {{n}} + 1 AS b, {{n}} = 1207 AS c",
                "",
            ),
            (
                "CAST(1.1 AS FLOAT) + {{n}} * 0 AS a, 1e100 AS c, \
                 TIMESTAMP '2026-01-02 03:04:05' AS d, TIME '-01:02:03' AS e, x'00ff' AS f, \
                 18446744073709551615 AS g, DATE '2026-01-02' AS h, 1.50 AS i",
                "",
            ),
            ("concat({{text}}, 'é') AS a, {{empty}} IS NULL AS b", ""),
            (
                "id, note, amount, meta, created",
                "WHERE merchant_id = {{n}} ORDER BY id",
            ),
            ("id", "WHERE state = {{padded}} ORDER BY id"),
            (
                "id",
                "WHERE created = {{date}} OR amount = {{decimal}} ORDER BY id",
            ),
            ("id", "WHERE created < {{date}} + INTERVAL 1 DAY"),
            (
                "id",
                "WHERE state LIKE '%{{empty}}%' ORDER BY id LIMIT {{limit}}",
            ),
            ("id", "ORDER BY id LIMIT 1 OFFSET {{limit}}"),
        ] {
            let from = if rest.is_empty() {
                String::new()
            } else {
                format!("FROM {TABLE} {rest}")
            };
            let [by_driver, by_server] = ["6 / '2' AS n, 'x=:a' AS s", MISREAD].map(|first| {
                let sql = format!("SELECT {first}, {columns} {from}");
                runtime()
                    .block_on(run(query(&url, &sql, &vars, WriteMode::ReadOnly)))
                    .map(|result| {
                        // Not the types: MariaDB calls a text from a session variable LONG_BLOB.
                        let names = result.columns.into_iter().map(|column| column.name);
                        (names.collect::<Vec<_>>(), result.rows)
                    })
                    .map_err(|error| (error.message, error.details))
            });
            assert!(by_server.is_ok(), "{name}: {columns} {rest}: {by_server:?}");
            assert_eq!(by_driver, by_server, "{name}: {columns} {rest}");
        }
    }
}

#[test]
#[ignore = "needs live servers; set PREMAN_SQL_*_URL"]
fn given_a_write_the_driver_misreads_when_it_commits_or_not_then_rows_follow() {
    const TABLE: &str = "preman_live_misread_write";
    const NOTE: &str = "it's \\ x=:b ? 🙂";
    for (name, url) in mysql_family() {
        seed(&url, TABLE);
        let update = |write| {
            let sql =
                format!("UPDATE {TABLE} SET note = {{{{note}}}}, state = 'x=:a' WHERE id = 6/'3'");
            runtime().block_on(run(query(&url, &sql, &[("note", NOTE)], write)))
        };
        let refused = update(WriteMode::ReadOnly).expect_err("a read-only request refuses it");
        assert_eq!(refused.message, preman_sql::WRITE_REFUSED, "{name}");
        for (write, stored) in [
            (WriteMode::Rollback, json!([["refunded", null]])),
            (WriteMode::Commit, json!([["x=:a", NOTE]])),
        ] {
            let result = update(write)
                .unwrap_or_else(|error| panic!("{name}: {} {:?}", error.message, error.details));
            assert_eq!(result.rows_affected, Some(1), "{name}: {write:?}");
            let read = exec(
                &url,
                &format!("SELECT state, note FROM {TABLE} WHERE id = 2"),
                WriteMode::ReadOnly,
            );
            assert_eq!(json!(read.rows), stored, "{name}: {write:?}");
        }
    }
}

#[test]
#[ignore = "needs live servers; set PREMAN_SQL_*_URL"]
fn given_live_servers_when_a_misread_query_runs_long_or_is_wrong_then_the_error_says_which() {
    const TABLE: &str = "preman_live_misread_slow";
    for (name, url) in mysql_family() {
        seed(&url, TABLE);
        let answer = |sql: &str, timeout_ms| {
            let mut query = query(&url, sql, &[("v", "5")], WriteMode::Rollback);
            query.settings.timeout_ms = timeout_ms;
            runtime()
                .block_on(run(query))
                .expect_err("the query cannot run")
        };
        let slow = answer(
            &format!(
                "UPDATE {TABLE} SET state = 'x=:a', note = concat({{{{v}}}}, sleep(3)) WHERE id > 0/'2'"
            ),
            300,
        );
        assert_eq!(slow.exit_code, Exit::Transport, "{name}: {}", slow.message);
        assert!(slow.message.contains("300 ms timeout"), "{name}: {slow:?}");
        let missing = answer("SELECT 6/'2', 'x=:a', {{v}}, preman_nowhere", 0);
        assert_eq!(missing.exit_code, Exit::Business, "{name}");
        assert!(
            missing.message.contains("preman_nowhere"),
            "{name}: {missing:?}"
        );
        let named = answer("SELECT :a, {{v}}", 0);
        assert_eq!(named.exit_code, Exit::Business, "{name}: {named:?}");
        let own_mark = answer("SELECT ?, {{v}}", 0);
        assert_eq!(own_mark.exit_code, Exit::Cli, "{name}: {own_mark:?}");
    }
}

#[test]
#[ignore = "needs live servers; set PREMAN_SQL_*_URL"]
fn given_live_servers_when_writes_roll_back_commit_or_hold_then_rows_follow() {
    for (name, url) in urls() {
        let table = "preman_live_writes";
        seed(&url, table);
        let rolled = exec(
            &url,
            &format!("UPDATE {table} SET state = 'void' WHERE merchant_id = 1207"),
            WriteMode::Rollback,
        );
        assert_eq!(rolled.rows_affected, Some(2), "{name}");
        assert_eq!(rolled.ending, Ending::RolledBack, "{name}");
        let count = |state: &str| {
            exec(
                &url,
                &format!("SELECT count(*) FROM {table} WHERE state = '{state}'"),
                WriteMode::ReadOnly,
            )
            .rows[0][0]
                .clone()
        };
        assert_eq!(
            count("void"),
            json!(0),
            "{name}: a rollback leaves the rows"
        );

        let held = exec(
            &url,
            &format!("UPDATE {table} SET state = 'held' WHERE id = 1"),
            WriteMode::Hold,
        );
        let Ending::Held { id, .. } = held.ending else {
            panic!("{name}: a held write stays open");
        };
        let ending = finish_hold(id, true).expect("the commit runs");
        assert_eq!(ending, Ending::Committed, "{name}");
        assert_eq!(count("held"), json!(1), "{name}: a committed hold persists");

        exec(
            &url,
            &format!("DELETE FROM {table} WHERE id = 2"),
            WriteMode::Commit,
        );
        assert_eq!(count("refunded"), json!(0), "{name}: a commit persists");
    }
}

#[test]
#[ignore = "needs live servers; set PREMAN_SQL_*_URL"]
fn given_live_servers_when_errors_happen_then_exit_codes_follow_decision_12() {
    for (name, url) in urls() {
        let error = runtime()
            .block_on(run(query(
                &url,
                "SELECT nope FROM preman_live_missing_table",
                &[],
                WriteMode::ReadOnly,
            )))
            .expect_err("the server refuses it");
        assert_eq!(error.exit_code, Exit::Business, "{name}: {}", error.message);
        eprintln!("{name}: {} {:?}", error.message, error.details);

        let mut slow = query(&url, &sleep_sql(name), &[], WriteMode::ReadOnly);
        slow.settings.timeout_ms = 300;
        let started = std::time::Instant::now();
        let timeout = runtime().block_on(run(slow));
        match timeout {
            Err(error) => {
                assert_eq!(
                    error.exit_code,
                    Exit::Transport,
                    "{name}: {}",
                    error.message
                );
                assert!(
                    error.message.contains("timeout"),
                    "{name}: {}",
                    error.message
                );
            }
            Ok(result) => panic!("{name}: the sleep finished: {:?}", result.rows),
        }
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "{name}"
        );

        let (scheme, _) = url.split_once("://").expect("a url has a scheme");
        let unreachable = format!("{scheme}://{NOBODY_LISTENS}");
        let mut dead = query(&unreachable, "SELECT 1", &[], WriteMode::ReadOnly);
        dead.settings.timeout_ms = 1000;
        let error = runtime().block_on(run(dead)).expect_err("nobody listens");
        assert_eq!(
            error.exit_code,
            Exit::Transport,
            "{name}: {}",
            error.message
        );
    }
}

#[test]
#[ignore = "needs live servers; set PREMAN_SQL_*_URL"]
fn given_live_servers_when_the_timeout_is_past_their_maximum_then_the_statement_runs() {
    // MariaDB's maximum is a year; Postgres's fits in 32 bits.
    let over_a_year_ms = 366 * 24 * 60 * 60 * 1000;
    for (name, url) in urls() {
        for timeout_ms in [over_a_year_ms, u64::MAX] {
            for write in [WriteMode::ReadOnly, WriteMode::Rollback] {
                let mut long = query(&url, "SELECT 1", &[], write);
                long.settings.timeout_ms = timeout_ms;
                let result = runtime()
                    .block_on(run(long))
                    .unwrap_or_else(|error| panic!("{name}, {timeout_ms} ms: {error:?}"));
                assert_eq!(result.rows.len(), 1, "{name}, {timeout_ms} ms");
            }
        }
    }
}

#[test]
#[ignore = "needs live servers; set PREMAN_SQL_*_URL"]
fn given_live_servers_when_row_limit_is_set_then_rows_are_cut() {
    for (name, url) in urls() {
        let table = "preman_live_limit";
        seed(&url, table);
        let mut limited = query(
            &url,
            &format!("SELECT id FROM {table} ORDER BY id"),
            &[],
            WriteMode::ReadOnly,
        );
        limited.settings.row_limit = 2;
        let result = runtime().block_on(run(limited)).expect("the select runs");
        assert_eq!(result.rows.len(), 2, "{name}");
        assert!(result.truncated, "{name}");
    }
}

/// MySQL and TiDB hold only a `SELECT` to `max_execution_time`; preman's own deadline ends a write
/// there. MariaDB holds the write to its own variable. All of them leave the rows alone.
#[test]
#[ignore = "needs live servers; set PREMAN_SQL_*_URL"]
fn given_live_servers_when_a_committed_write_times_out_then_nothing_stays() {
    for (name, url) in urls() {
        let table = "preman_live_slow_write";
        seed(&url, table);
        let sleep = if name == POSTGRES_URL {
            "pg_sleep(3)::text"
        } else {
            "SLEEP(3)"
        };
        let mut slow = query(
            &url,
            &format!("UPDATE {table} SET state = 'void', note = {sleep} WHERE merchant_id = 1207"),
            &[],
            WriteMode::Commit,
        );
        slow.settings.timeout_ms = 300;
        let error = runtime()
            .block_on(run(slow))
            .expect_err("the write runs past its timeout");
        assert_eq!(
            error.message, "the statement ran past its 300 ms timeout",
            "{name}"
        );
        assert_eq!(error.exit_code, Exit::Transport, "{name}");
        // Waits for the locks of a statement still being undone.
        exec(
            &url,
            &format!("UPDATE {table} SET note = 'after' WHERE merchant_id = 1207"),
            WriteMode::Commit,
        );
        let void = exec(
            &url,
            &format!("SELECT count(*) FROM {table} WHERE state = 'void'"),
            WriteMode::ReadOnly,
        );
        assert_eq!(void.rows[0][0], json!(0), "{name}");
    }
}

/// One test locks every table of MariaDB, and another waits for a row in the middle of a statement.
/// Together they would block each other.
static WHOLE_SERVER: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The statement's timeout must not cut off a commit that has to wait, here for a session that
/// blocks every commit on the server.
#[test]
#[ignore = "needs a live MariaDB; the url's user must be allowed to flush tables"]
fn given_mariadb_when_a_commit_outlasts_the_timeout_then_it_still_commits() {
    let Some(url) = live_url(MARIADB_URL) else {
        return;
    };
    let _alone = WHOLE_SERVER.lock();
    let table = "preman_live_slow_commit";
    seed(&url, table);
    let mut held = query(
        &url,
        &format!("UPDATE {table} SET state = 'void' WHERE id = 1"),
        &[],
        WriteMode::Hold,
    );
    held.settings.timeout_ms = 300;
    let held = runtime().block_on(run(held)).expect("the write runs");
    let Ending::Held { id: write, .. } = held.ending else {
        panic!("a held write stays open");
    };
    let blocked = std::thread::spawn({
        let url = url.to_string();
        move || server_runs(&url, &["FLUSH TABLES WITH READ LOCK", "DO SLEEP(1.5)"])
    });
    std::thread::sleep(std::time::Duration::from_millis(500));
    let started = std::time::Instant::now();
    let committed = finish_hold(write, true);
    let waited = started.elapsed();
    blocked.join().expect("the lock goes");
    assert_eq!(committed.expect("the commit runs"), Ending::Committed);
    assert!(waited.as_millis() > 300, "the commit waited: {waited:?}");
}

/// Where a connection is refused: a port on this machine that no server is on.
const NOBODY_LISTENS: &str = "nobody@127.0.0.1:1/shop";

fn sleep_sql(name: &str) -> String {
    if name == POSTGRES_URL {
        "SELECT pg_sleep(5)".to_owned()
    } else if name == TIDB_URL {
        // The server may be shared: this counts a fixed number of rows and reads no table, where the
        // join below reads every table's columns.
        let digits: Vec<String> = (0..10).map(|digit| format!("SELECT {digit}")).collect();
        let digits = digits.join(" UNION ALL ");
        let joined: Vec<String> = (0..9).map(|n| format!("({digits}) AS d{n}")).collect();
        format!("SELECT count(*) FROM {}", joined.join(", "))
    } else {
        // SLEEP and BENCHMARK return early without an error when max_execution_time stops them.
        "SELECT count(*) FROM information_schema.columns a, information_schema.columns b, \
         information_schema.columns c"
            .to_owned()
    }
}

/// A shared TiDB has taken 20 s to refuse a wrong password.
const PROBE_TIMEOUT_MS: u64 = 40_000;

fn probe(url: &str) -> preman_sql::ProbeOutcome {
    runtime().block_on(preman_sql::probe(
        preman_sql::ResolvedUrl::literal(url),
        std::path::PathBuf::from("/"),
        preman_tls::certs::TlsCertOptions::default(),
        PROBE_TIMEOUT_MS,
        Box::pin(std::future::pending()),
    ))
}

/// The password of `url` replaced, so the server refuses it.
fn wrong_password(url: &str) -> String {
    let (head, tail) = url.split_once('@').expect("a url with user info");
    let (scheme, user_info) = head.split_once("://").expect("a url with a scheme");
    let user = user_info.split(':').next().unwrap_or(user_info);
    format!("{scheme}://{user}:not-the-password@{tail}")
}

#[test]
#[ignore = "needs live servers"]
fn given_live_servers_when_tested_then_each_names_its_server_and_tls() {
    for (name, url) in urls() {
        let outcome = probe(&url);
        let probe = outcome
            .result
            .unwrap_or_else(|error| panic!("{name}: {} {:?}", error.message, error.details));
        let expected = match name {
            TIDB_URL => "TiDB v",
            POSTGRES_URL => "Postgres ",
            MARIADB_URL => "MariaDB ",
            _ => "MySQL ",
        };
        assert!(
            probe.server.starts_with(expected),
            "{name}: {}",
            probe.server
        );
        assert_eq!(probe.tls, Some(preman_sql::TlsFacts::Off), "{name}");
    }
}

#[test]
#[ignore = "needs live servers"]
fn given_a_wrong_password_when_tested_then_the_servers_message_and_code_come_back() {
    for (name, url) in urls() {
        let error = probe(&wrong_password(&url))
            .result
            .expect_err("a wrong password is refused");
        assert_eq!(error.exit_code, Exit::Business, "{name}: {}", error.message);
        let code = &error.details[0];
        let expected = match name {
            TIDB_URL => "TiDB 1045, SQLSTATE 28000",
            POSTGRES_URL => "Postgres SQLSTATE 28P01",
            MARIADB_URL => "MariaDB 1045, SQLSTATE 28000",
            _ => "MySQL 1045, SQLSTATE 28000",
        };
        assert_eq!(code, expected, "{name}: {}", error.message);
    }
}

/// MariaDB before 11.4 has TLS only when it is given a certificate.
#[test]
#[ignore = "needs live servers"]
fn given_tls_required_when_tested_then_the_tls_version_comes_back_unchecked() {
    for name in [MYSQL_URL, MARIADB_URL] {
        let Some(url) = live_url(name) else {
            continue;
        };
        let separator = if url.contains('?') { '&' } else { '?' };
        let probe = probe(&format!("{}{separator}ssl-mode=REQUIRED", &*url))
            .result
            .unwrap_or_else(|error| panic!("{name}: {} {:?}", error.message, error.details));
        let Some(preman_sql::TlsFacts::On { version, check }) = probe.tls else {
            panic!("{name}: TLS is on: {:?}", probe.tls);
        };
        assert!(version.is_some_and(|v| v.starts_with("TLSv")), "{name}");
        assert_eq!(check, preman_sql::CertCheck::NotChecked, "{name}");
    }
}

/// Sets `init_connect` for everyone who logs in until it is dropped. Users with `SUPER` do not run
/// it, so the other tests, which log in as root, never see it.
struct InitConnect<'u>(&'u str);

impl<'u> InitConnect<'u> {
    fn set(url: &'u str, statement: &str) -> Self {
        exec(
            url,
            &format!("SET GLOBAL init_connect = \"{statement}\""),
            WriteMode::Commit,
        );
        Self(url)
    }
}

impl Drop for InitConnect<'_> {
    fn drop(&mut self) {
        exec(self.0, "SET GLOBAL init_connect = ''", WriteMode::Commit);
    }
}

const SESSION_USER: &str = "preman_live_user";
const SESSION_PASSWORD: &str = "preman-live";

/// An ordinary user on the server and database of `url`, and the url that logs in as it.
fn ordinary_user(url: &str) -> String {
    let (scheme, rest) = url.split_once("://").expect("a url has a scheme");
    let (_, place) = rest.rsplit_once('@').expect("the live urls name a user");
    let database = place.split(['/', '?']).nth(1).expect("a database");
    for sql in [
        format!("DROP USER IF EXISTS {SESSION_USER}"),
        format!("CREATE USER {SESSION_USER} IDENTIFIED BY '{SESSION_PASSWORD}'"),
        format!("GRANT ALL ON {database}.* TO {SESSION_USER}"),
    ] {
        exec(url, &sql, WriteMode::Commit);
    }
    format!("{scheme}://{SESSION_USER}:{SESSION_PASSWORD}@{place}")
}

fn mysql_family() -> impl Iterator<Item = (&'static str, LiveUrl)> {
    urls().into_iter().filter(|(name, _)| *name != POSTGRES_URL)
}

/// The servers a test may change for everyone who uses them.
fn own_mysql_family() -> impl Iterator<Item = (&'static str, LiveUrl)> {
    mysql_family().filter(|(name, url)| {
        if url.is_shared() {
            eprintln!("{name}: skipped, the server is shared");
        }
        !url.is_shared()
    })
}

#[test]
#[ignore = "needs live servers; the url's user must be allowed to set globals"]
fn given_init_connect_with_another_charset_when_run_then_text_is_utf8_and_no_table_goes() {
    let table = "preman_live_charset";
    for (name, url) in own_mysql_family() {
        let user = ordinary_user(&url);
        let mut wrong = Vec::new();
        for charset in ["gbk", "sjis", "big5", "latin1"] {
            let known = exec(
                &url,
                &format!("SHOW CHARACTER SET LIKE '{charset}'"),
                WriteMode::ReadOnly,
            );
            if known.rows.is_empty() {
                continue;
            }
            seed(&url, table);
            {
                let _init = InitConnect::set(&url, &format!("SET NAMES {charset}"));
                for character in ["漢", "漁"] {
                    let hidden =
                        format!("SELECT 1 AS `{character}` , 2 AS `; DROP TABLE {table} -- `");
                    let _ =
                        runtime().block_on(run(query(&user, &hidden, &[], WriteMode::ReadOnly)));
                }
                let read = |sql: &str, vars: &[(&str, &str)]| {
                    runtime()
                        .block_on(run(query(&user, sql, vars, WriteMode::ReadOnly)))
                        .map_or_else(|error| json!(error.message), |result| json!(result.rows))
                };
                let expected = json!([["漢", 1, "E6BCA2"]]);
                for got in [
                    read("SELECT '漢', CHAR_LENGTH('漢'), HEX('漢')", &[]),
                    read(
                        "SELECT {{v}}, CHAR_LENGTH({{v}}), HEX({{v}})",
                        &[("v", "漢")],
                    ),
                ] {
                    if got != expected {
                        wrong.push(format!("{name}: {charset}: read {got}"));
                    }
                }
                let _ = runtime().block_on(run(query(
                    &user,
                    &format!("UPDATE {table} SET note = '漢', state = {{{{v}}}} WHERE id = 1"),
                    &[("v", "漁")],
                    WriteMode::Commit,
                )));
            }
            let left = runtime().block_on(run(query(
                &url,
                &format!("SELECT HEX(note), HEX(state) FROM {table} WHERE id = 1"),
                &[],
                WriteMode::ReadOnly,
            )));
            let left = left.map_or_else(|error| json!(error.message), |result| json!(result.rows));
            if left != json!([["E6BCA2", "E6BC81"]]) {
                wrong.push(format!("{name}: {charset}: table holds {left}"));
            }
        }
        exec(
            &url,
            &format!("DROP USER {SESSION_USER}"),
            WriteMode::Commit,
        );
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
}

/// Sets the global `max_allowed_packet`, which sessions opened later take, until it is dropped.
struct MaxAllowedPacket<'u> {
    url: &'u str,
    before: String,
}

impl<'u> MaxAllowedPacket<'u> {
    fn set(url: &'u str, bytes: usize) -> Self {
        let before = exec(
            url,
            "SELECT CAST(@@global.max_allowed_packet AS CHAR)",
            WriteMode::ReadOnly,
        );
        let before = before.rows[0][0].as_str().expect("a number").to_owned();
        exec(
            url,
            &format!("SET GLOBAL max_allowed_packet = {bytes}"),
            WriteMode::Commit,
        );
        Self { url, before }
    }
}

impl Drop for MaxAllowedPacket<'_> {
    fn drop(&mut self) {
        exec(
            self.url,
            &format!("SET GLOBAL max_allowed_packet = {}", self.before),
            WriteMode::Commit,
        );
    }
}

#[test]
#[ignore = "needs live servers; the url's user must be allowed to set globals"]
fn given_a_read_too_long_to_check_when_run_then_it_is_refused_and_names_the_limit() {
    const LIMIT: usize = 1024 * 1024;
    let text = |length: usize| {
        let around = "SELECT LENGTH('')".len();
        format!("SELECT LENGTH('{}')", "x".repeat(length - around))
    };
    for (name, url) in own_mysql_family() {
        let _limit = MaxAllowedPacket::set(&url, LIMIT);
        let attempt = |sql: &str, vars: &[(&str, &str)], write: WriteMode| {
            runtime().block_on(run(query(&url, sql, vars, write)))
        };
        let runs = |length: usize| match attempt(&text(length), &[], WriteMode::ReadOnly) {
            Ok(_) => true,
            Err(error) => {
                assert_eq!(
                    error.message,
                    "the query is too long for the server to check, and this request is read-only",
                    "{name}: {length} bytes: {:?}",
                    error.details
                );
                assert_eq!(error.exit_code, Exit::Business, "{name}");
                assert!(
                    error.details[0].contains(&format!("max_allowed_packet is {LIMIT}")),
                    "{name}: {:?}",
                    error.details
                );
                false
            }
        };
        // The two lengths meet at the longest query preman sends, which the server must still take.
        let (mut fits, mut too_long) = (LIMIT * 49 / 100, LIMIT * 51 / 100);
        assert!(runs(fits), "{name}: {fits} bytes run");
        assert!(!runs(too_long), "{name}: {too_long} bytes are refused");
        while too_long - fits > 1 {
            let middle = usize::midpoint(fits, too_long);
            if runs(middle) {
                fits = middle;
            } else {
                too_long = middle;
            }
        }
        eprintln!("{name}: up to {fits} of {LIMIT} bytes run");

        let long = text(LIMIT * 9 / 10);
        for (what, sql, vars, write) in [
            ("a write", long.clone(), vec![], WriteMode::Commit),
            (
                "a read with a value",
                format!("{long}, {{{{v}}}}"),
                vec![("v", "1")],
                WriteMode::ReadOnly,
            ),
        ] {
            if let Err(error) = attempt(&sql, &vars, write) {
                panic!("{name}: {what}: {} {:?}", error.message, error.details);
            }
        }
    }
}

/// Whether table `name` is there, and how many rows it has.
fn rows_of(url: &str, name: &str) -> Option<Value> {
    let sql = format!("SELECT count(*) FROM {name}");
    let result = runtime().block_on(run(query(url, &sql, &[], WriteMode::ReadOnly)));
    result.ok().map(|mut result| result.rows[0][0].take())
}

/// Runs `statements` in one session of a plain client: a request holds one statement, so it can make
/// no procedure with a body.
fn server_runs(url: &str, statements: &[&str]) {
    use mysql_async::prelude::Queryable;
    let (_, rest) = url.split_once("://").unwrap();
    let url = format!("mysql://{rest}");
    runtime().block_on(async {
        let options = mysql_async::Opts::from_url(&url).unwrap();
        let mut conn = mysql_async::Conn::new(options).await.unwrap();
        for sql in statements {
            conn.query_drop(*sql).await.expect(sql);
        }
        conn.disconnect().await.unwrap();
    });
}

/// Record 149: a statement the server commits by itself is refused, and nothing of it is sent.
#[test]
#[ignore = "needs live servers; set PREMAN_SQL_*_URL"]
fn given_a_statement_the_server_keeps_when_it_would_roll_back_then_it_is_refused_and_not_sent() {
    for (name, url) in mysql_family() {
        let table = "preman_live_kept";
        let made = "preman_live_kept_made";
        seed(&url, table);
        exec(
            &url,
            &format!("DROP TABLE IF EXISTS {made}"),
            WriteMode::Commit,
        );
        for (sql, statement) in [
            (format!("DROP TABLE {table}"), "DROP TABLE"),
            (format!("TRUNCATE {table}"), "TRUNCATE"),
            (format!("RENAME TABLE {table} TO {made}"), "RENAME TABLE"),
            (format!("CREATE TABLE {made} (id INT)"), "CREATE TABLE"),
            ("COMMIT".to_owned(), "COMMIT"),
        ] {
            for write in [WriteMode::Rollback, WriteMode::Hold] {
                // The server's product decides: TiDB is often reached through mysql://.
                let url = url.replacen("tidb://", "mysql://", 1);
                let error = runtime()
                    .block_on(run(query(&url, &sql, &[], write)))
                    .expect_err("it would not roll back");
                let start = format!("{statement} cannot be rolled back: ");
                assert!(
                    error.message.starts_with(&start),
                    "{name}: {}",
                    error.message
                );
                assert!(error.message.ends_with(support::ADVICE), "{name}: {sql}");
                assert_eq!(rows_of(&url, table), Some(json!(3)), "{name}: {sql}");
                assert_eq!(rows_of(&url, made), None, "{name}: {sql}");
            }
        }
    }
}

/// Servers may read these comments in more than one way, so what follows one may be a `DROP`.
#[test]
#[ignore = "needs live servers; set PREMAN_SQL_*_URL"]
fn given_a_comment_that_hides_the_statement_when_it_would_roll_back_then_it_is_not_sent() {
    let table = "preman_live_hidden";
    for (name, url) in mysql_family() {
        seed(&url, table);
        let mut hidden = [
            "/* see db/*.sql */",
            "/* drop the old table //*/",
            "/*+ it's */",
            "/* a /* b */",
        ]
        .map(|comment| format!("{comment} DROP TABLE {table}"))
        .to_vec();
        if name == TIDB_URL {
            hidden.push(format!("/*T![auto_rand] TRUNCATE {table} */"));
        }
        for sql in &hidden {
            for write in [WriteMode::Rollback, WriteMode::Hold] {
                let error = runtime()
                    .block_on(run(query(&url, sql, &[], write)))
                    .expect_err("nobody can tell what it is");
                assert!(
                    error.message.contains("take the comment out or reword it"),
                    "{name}: {sql}: {}",
                    error.message
                );
                assert_eq!(rows_of(&url, table), Some(json!(3)), "{name}: {sql}");
            }
        }
        for sql in [
            format!("SELECT * /* see db/*.sql */ FROM {table}"),
            format!("INSERT /* see db/*.sql */ INTO {table} (id) VALUES (7)"),
            "SET @a = @@global.max_connections".to_owned(),
        ] {
            let ending = exec(&url, &sql, WriteMode::Rollback).ending;
            assert_eq!(ending, Ending::RolledBack, "{name}: {sql}");
        }
        let committed = format!("{} DROP TABLE {table}", "/* see db/*.sql */");
        exec(&url, &committed, WriteMode::Commit);
        assert_eq!(rows_of(&url, table), None, "{name}");
    }
}

/// What no transaction holds: a file the server writes, and its binary logs. The file stays on the
/// server, so a shared one is left out.
#[test]
#[ignore = "needs live servers; set PREMAN_SQL_*_URL"]
fn given_a_statement_outside_any_transaction_when_it_would_roll_back_then_it_is_refused() {
    let (folder, purge) = (
        "/var/lib/mysql-files",
        "PURGE BINARY LOGS BEFORE '2001-01-01'",
    );
    for (name, url, folder, purge) in own_mysql_family().map(|(name, url)| match name {
        MYSQL_URL => (name, url, folder, Some(purge)),
        MARIADB_URL => (name, url, "/tmp", Some(purge)),
        // TiDB has no binary logs.
        _ => (name, url, "/tmp", None),
    }) {
        let unique = std::process::id();
        let file = format!("SELECT 1 INTO OUTFILE '{folder}/preman_live_{unique}'");
        let kill = Some("KILL 999999999");
        for sql in [Some(file.as_str()), purge, kill].into_iter().flatten() {
            let error = runtime()
                .block_on(run(query(&url, sql, &[], WriteMode::Rollback)))
                .expect_err("no rollback undoes it");
            assert!(
                error.message.contains(" cannot be rolled back: "),
                "{name}: {sql}: {}",
                error.message
            );
        }
        // It would fail if the refused one had left the file.
        exec(&url, &file, WriteMode::Commit);
    }
}

#[test]
#[ignore = "needs live servers; set PREMAN_SQL_*_URL"]
fn given_a_yes_when_the_server_keeps_the_statement_then_it_runs_and_is_committed() {
    for (name, url) in mysql_family() {
        let table = "preman_live_yes";
        seed(&url, table);
        let truncate = |yes: bool| {
            let mut asked = query(&url, &format!("TRUNCATE {table}"), &[], WriteMode::Hold);
            asked.settings.timeout_ms = 1_000;
            asked.kept = KeptPolicy::Ask(Arc::new(move |_| {
                let (reply, answer) = tokio::sync::oneshot::channel();
                // Longer than the statement may take: the time to answer is not the statement's.
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(2_500));
                    let _ = reply.send(yes);
                });
                answer
            }));
            runtime().block_on(run(asked))
        };
        truncate(false).expect_err("a no runs nothing");
        assert_eq!(rows_of(&url, table), Some(json!(3)), "{name}");
        let ran = truncate(true).unwrap_or_else(|error| panic!("{name}: {}", error.message));
        assert_eq!(ran.ending, Ending::Committed, "{name}");
        assert_eq!(rows_of(&url, table), Some(json!(0)), "{name}");
    }
}

/// What the text does not show, the server tells after the statement ran.
#[test]
#[ignore = "needs live servers; set PREMAN_SQL_*_URL"]
fn given_a_statement_that_ends_the_transaction_unseen_when_it_ran_then_no_rollback_is_claimed() {
    let table = "preman_live_unseen";
    let own = "preman_live_unseen_own";
    let insert = format!("INSERT INTO {table} (id) VALUES (7)");
    let not_tidb = [MYSQL_URL, MARIADB_URL].as_slice();
    // The body of a procedure, or the statement itself; whether it rolls back; the rows then.
    let bodies = [
        (
            format!("{insert}; CREATE OR REPLACE VIEW {own} AS SELECT 1"),
            false,
            4,
        ),
        (format!("{insert}; COMMIT; START TRANSACTION"), false, 4),
        (format!("{insert}; ROLLBACK"), false, 3),
        (insert, true, 3),
    ];
    let mut cases = Vec::new();
    for (body, rolled_back, rows) in bodies {
        let create = format!("CREATE PROCEDURE {own}() BEGIN {body}; END");
        let call = format!("CALL {own}()");
        cases.push((not_tidb, Some(create), call, rolled_back, rows));
    }
    let every = [MYSQL_URL, MARIADB_URL, TIDB_URL].as_slice();
    let temporary = "CREATE TEMPORARY TABLE preman_live_own (id INT)";
    cases.push((every, None, temporary.to_owned(), true, 3));
    let traced = "TRACE COMMIT".to_owned();
    cases.push(([TIDB_URL].as_slice(), None, traced, false, 3));
    let immediate = format!("EXECUTE IMMEDIATE 'TRUNCATE {table}'");
    cases.push(([MARIADB_URL].as_slice(), None, immediate, false, 0));
    for (name, url) in mysql_family() {
        for (servers, create, sql, rolled_back, rows) in &cases {
            if !servers.contains(&name) {
                continue;
            }
            for write in [WriteMode::Rollback, WriteMode::Hold] {
                seed(&url, table);
                if let Some(create) = create {
                    let drop = format!("DROP PROCEDURE IF EXISTS {own}");
                    server_runs(&url, &[&drop, create]);
                }
                let case = format!("{name}: {create:?} {sql}");
                let ran = exec(&url, sql, write);
                // TiDB 4 takes no notice of TEMPORARY, and keeps the table.
                let stays = sql == temporary && ran.server.starts_with("TiDB v4.");
                let rolled_back = *rolled_back && !stays;
                let mut ending = ran.ending;
                if let Ending::Held { id, .. } = ending {
                    assert!(rolled_back, "{case} offers a rollback");
                    ending = finish_hold(id, false).unwrap();
                }
                let expected = if rolled_back {
                    Ending::RolledBack
                } else {
                    Ending::NotRolledBack
                };
                assert_eq!(ending, expected, "{case}");
                if stays {
                    exec(&url, "DROP TABLE preman_live_own", WriteMode::Commit);
                }
                assert_eq!(rows_of(&url, table), Some(json!(rows)), "{case}");
            }
        }
    }
}

#[test]
#[ignore = "needs live servers; set PREMAN_SQL_*_URL"]
fn given_a_table_without_transactions_when_a_write_rolls_back_then_no_rollback_is_claimed() {
    let table = "preman_live_myisam";
    for (name, url) in mysql_family().filter(|(name, _)| *name != TIDB_URL) {
        for write in [WriteMode::Rollback, WriteMode::Hold] {
            exec(
                &url,
                &format!("DROP TABLE IF EXISTS {table}"),
                WriteMode::Commit,
            );
            let create = format!("CREATE TABLE {table} (id INT) ENGINE = MyISAM");
            exec(&url, &create, WriteMode::Commit);
            let mut ending = exec(&url, &format!("INSERT INTO {table} VALUES (1)"), write).ending;
            if let Ending::Held { id, .. } = ending {
                ending = finish_hold(id, false).unwrap();
            }
            assert_eq!(ending, Ending::NotRolledBack, "{name}");
            assert_eq!(rows_of(&url, table), Some(json!(1)), "{name}");
        }
    }
}

#[test]
#[ignore = "needs live servers; set PREMAN_SQL_*_URL"]
fn given_a_statement_that_fails_after_a_commit_when_it_ran_then_the_error_says_so() {
    let table = "preman_live_failed";
    for (name, url) in mysql_family().filter(|(name, _)| *name != TIDB_URL) {
        seed(&url, table);
        let own = "preman_live_failed_own";
        let drop = format!("DROP PROCEDURE IF EXISTS {own}");
        let fails = |sql: &str, write: WriteMode| {
            runtime()
                .block_on(run(query(&url, sql, &[], write)))
                .expect_err("the server refuses it")
                .details
        };
        let ended = |details: &[String]| details.iter().any(|line| line.contains("may be kept"));
        for write in [WriteMode::Rollback, WriteMode::Commit] {
            for (body, left) in [
                (format!("DELETE FROM {table}; COMMIT; SELECT nope"), Some(0)),
                (
                    format!("DELETE FROM {table}; COMMIT; START TRANSACTION; SELECT nope"),
                    Some(0),
                ),
                (format!("DROP TABLE {table}; SELECT nope"), None),
            ] {
                seed(&url, table);
                let create = format!("CREATE PROCEDURE {own}() BEGIN {body}; END");
                server_runs(&url, &[&drop, &create]);
                let details = fails(&format!("CALL {own}()"), write);
                assert!(ended(&details), "{name} {write:?} {body}: {details:?}");
                assert_eq!(rows_of(&url, table), left.map(|rows| json!(rows)), "{name}");
            }
            let details = fails("UPDATE preman_live_nope SET id = 1", write);
            assert!(!ended(&details), "{name} {write:?}: {details:?}");
        }
    }
}

#[test]
#[ignore = "needs live servers; set PREMAN_SQL_*_URL"]
fn given_a_call_that_leaves_a_change_when_it_times_out_or_fails_then_the_error_says_so() {
    let (table, plain, own) = (
        "preman_live_left",
        "preman_live_left_plain",
        "preman_live_left_own",
    );
    // MariaDB ends one SLEEP at the timeout without an error. The loop ends by itself, because MySQL
    // may miss the kill between two statements of a procedure.
    let stalls = format!(
        "DELETE FROM {table}; COMMIT; SET @n = 0; \
         WHILE @n < 20 DO SET @n = @n + 1; DO SLEEP(0.2); END WHILE"
    );
    let fails = format!("INSERT INTO {plain} VALUES (1); SELECT nope FROM {plain}");
    for (name, url) in mysql_family().filter(|(name, _)| *name != TIDB_URL) {
        for (body, exit, says) in [
            (&stalls, Exit::Transport, "may be kept"),
            (&fails, Exit::Business, "changed by then is kept"),
        ] {
            seed(&url, table);
            server_runs(
                &url,
                &[
                    &format!("DROP TABLE IF EXISTS {plain}"),
                    &format!("CREATE TABLE {plain} (id INT) ENGINE = MyISAM"),
                    &format!("DROP PROCEDURE IF EXISTS {own}"),
                    &format!("CREATE PROCEDURE {own}() BEGIN {body}; END"),
                ],
            );
            let mut call = query(&url, &format!("CALL {own}()"), &[], WriteMode::Rollback);
            call.settings.timeout_ms = 500;
            let error = runtime()
                .block_on(run(call))
                .expect_err("it does not end well");
            assert_eq!(error.exit_code, exit, "{name}: {}", error.message);
            let told = error.details.iter().any(|line| line.ends_with(says));
            assert!(told, "{name}: {:?}", error.details);
        }
        assert_eq!(rows_of(&url, plain), Some(json!(1)), "{name}");
    }
}

#[test]
#[ignore = "needs live servers; set PREMAN_SQL_*_URL"]
fn given_a_schema_change_that_fails_when_committed_then_only_one_that_may_be_half_done_says_so() {
    let (table, missing) = ("preman_live_half", "preman_live_half_missing");
    for (name, url) in mysql_family() {
        for (sql, told) in [
            (format!("CREATE TABLE {table} (id INT)"), false),
            (format!("DROP TABLE {missing}"), false),
            (format!("ALTER TABLE {table} ADD COLUMN id INT"), false),
            (format!("DROP TABLE {table}, {missing}"), true),
        ] {
            // TiDB answers 8028 when another test changes a table at the same moment.
            let error = loop {
                seed(&url, table);
                let error = runtime()
                    .block_on(run(query(&url, &sql, &[], WriteMode::Commit)))
                    .expect_err("the server refuses it");
                if !error.details.iter().any(|line| line.contains("TiDB 8028")) {
                    break error;
                }
            };
            let kept = error
                .details
                .iter()
                .any(|line| line.contains("may be kept"));
            assert_eq!(kept, told, "{name} {sql}: {:?}", error.details);
            // Only a list may lose its first table: MariaDB and TiDB drop it, MySQL does not.
            if !told {
                assert_eq!(rows_of(&url, table), Some(json!(3)), "{name} {sql}");
            }
        }
    }
}

/// The server's error names what exists or is missing, and still something was changed before it.
#[test]
#[ignore = "needs live servers; set PREMAN_SQL_*_URL"]
fn given_an_error_that_hides_a_kept_change_when_committed_then_it_says_so() {
    let (orders, report) = ("preman_live_masked", "preman_live_masked_report");
    let (function, work) = ("preman_live_masked_total", "preman_live_masked_work");
    for (name, url) in mysql_family() {
        seed(&url, orders);
        seed(&url, report);
        let sql = match name {
            MARIADB_URL => {
                server_runs(
                    &url,
                    &[
                        &format!("DROP FUNCTION IF EXISTS {function}"),
                        &format!(
                            "CREATE FUNCTION {function}(n INT) RETURNS INT DETERMINISTIC BEGIN \
                             CREATE TEMPORARY TABLE {work} (id INT); RETURN n; END"
                        ),
                    ],
                );
                format!(
                    "CREATE OR REPLACE TABLE {report} AS SELECT id, {function}(id) AS t FROM {orders}"
                )
            }
            TIDB_URL => format!("DROP TABLE {report} /*!; DROP TABLE {report}_missing */"),
            _ => continue,
        };
        let error = runtime()
            .block_on(run(query(&url, &sql, &[], WriteMode::Commit)))
            .expect_err("the server refuses it");
        assert!(
            error
                .details
                .iter()
                .any(|line| line.contains("may be kept")),
            "{name}: {} {:?}",
            error.message,
            error.details
        );
        assert_eq!(rows_of(&url, report), None, "{name}: the old table is gone");
    }
}

/// MariaDB reads `VALUE` as `VALUES`. The function fails on its second call, and what it wrote stays.
#[test]
#[ignore = "needs a live MariaDB; set PREMAN_SQL_MARIADB_URL"]
fn given_a_create_with_values_when_its_function_fails_then_the_error_says_a_row_may_be_kept() {
    let (made, log) = ("preman_live_value", "preman_live_value_log");
    let function = "preman_live_value_add";
    for (_, url) in mysql_family().filter(|(name, _)| *name == MARIADB_URL) {
        for word in ["VALUES", "VALUE"] {
            server_runs(
                &url,
                &[
                    &format!("DROP TABLE IF EXISTS {made}, {log}"),
                    &format!("CREATE TABLE {log} (id INT) ENGINE=InnoDB"),
                    &format!("DROP FUNCTION IF EXISTS {function}"),
                    &format!(
                        "CREATE FUNCTION {function}(n INT) RETURNS INT DETERMINISTIC BEGIN \
                         INSERT INTO {log} VALUES (n); \
                         CREATE TEMPORARY TABLE {log}_work (id INT); RETURN n; END"
                    ),
                ],
            );
            let sql = format!("CREATE TABLE {made} {word} ({function}(1)),({function}(2))");
            let error = runtime()
                .block_on(run(query(&url, &sql, &[], WriteMode::Commit)))
                .expect_err("the second call fails");
            assert!(error.details[0].contains("1050"), "{word}: {error:?}");
            assert!(
                error
                    .details
                    .iter()
                    .any(|line| line.contains("may be kept")),
                "{word}: {} {:?}",
                error.message,
                error.details
            );
            let kept = rows_of(&url, log).and_then(|rows| rows.as_u64());
            assert!(kept.is_some_and(|rows| rows > 0), "{word}: {kept:?}");
        }
    }
}

/// A deadlock rolls the transaction back, but not the row a trigger wrote to a `MEMORY` table.
#[test]
#[ignore = "needs a live MySQL or MariaDB; set PREMAN_SQL_*_URL"]
fn given_a_deadlock_when_a_trigger_wrote_outside_the_transaction_then_the_error_says_so() {
    use mysql_async::prelude::Queryable;
    const WAIT: std::time::Duration = std::time::Duration::from_secs(1);
    let _alone = WHOLE_SERVER.lock();
    let (table, log) = ("preman_live_deadlock", "preman_live_deadlock_log");
    for (name, url) in mysql_family().filter(|(name, _)| *name != TIDB_URL) {
        server_runs(
            &url,
            &[
                &format!("DROP TABLE IF EXISTS {table}, {log}"),
                &format!("CREATE TABLE {table} (id INT PRIMARY KEY, n INT) ENGINE=InnoDB"),
                &format!("CREATE TABLE {log} (id INT) ENGINE=MEMORY"),
                &format!(
                    "INSERT INTO {table} VALUES (1,0),(2,0),(11,0),(12,0),(13,0),(14,0),(15,0)"
                ),
                &format!(
                    "CREATE TRIGGER {table}_after AFTER DELETE ON {table} FOR EACH ROW \
                     INSERT INTO {log} VALUES (OLD.id)"
                ),
            ],
        );
        let (_, rest) = url.split_once("://").unwrap();
        let other = format!("mysql://{rest}");
        let sql = format!("DELETE FROM {table} WHERE id IN (1, 2) ORDER BY id");
        let error = runtime().block_on(async {
            // The server ends the smaller transaction, and spares one that wrote outside of it. So this
            // one does both.
            let mut conn = mysql_async::Conn::from_url(&other).await.unwrap();
            conn.query_drop("START TRANSACTION").await.unwrap();
            conn.query_drop(format!("UPDATE {table} SET n = 2 WHERE id = 2 OR id > 10"))
                .await
                .unwrap();
            conn.query_drop(format!("INSERT INTO {log} VALUES (0)"))
                .await
                .unwrap();
            let theirs = async {
                tokio::time::sleep(WAIT).await;
                conn.query_drop(format!("SELECT n FROM {table} WHERE id = 1 FOR UPDATE"))
                    .await
                    .unwrap();
                conn.query_drop("ROLLBACK").await.unwrap();
                conn.disconnect().await.unwrap();
            };
            let ours = run(query(&url, &sql, &[], WriteMode::Commit));
            tokio::join!(ours, theirs)
                .0
                .expect_err("the server ends it")
        });
        assert!(error.details[0].contains("1213"), "{name}: {error:?}");
        assert!(
            error
                .details
                .iter()
                .any(|line| line.contains("may be kept")),
            "{name}: {:?}",
            error.details
        );
        // The row of the other session and the one preman's statement left.
        assert_eq!(rows_of(&url, log), Some(json!(2)), "{name}");
    }
}

/// Postgres and SQLite roll a schema change back.
#[test]
#[ignore = "needs a live Postgres; set PREMAN_SQL_POSTGRES_URL"]
fn given_postgres_when_a_schema_change_rolls_back_then_it_is_gone() {
    let Some(url) = live_url(POSTGRES_URL) else {
        return;
    };
    let table = "preman_live_postgres";
    seed(&url, table);
    let dropped = exec(&url, &format!("DROP TABLE {table}"), WriteMode::Rollback);
    assert_eq!(dropped.ending, Ending::RolledBack);
    assert_eq!(rows_of(&url, table), Some(json!(3)));
}
