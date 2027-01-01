//! `preman run` on a sql-request: the built binary against a copy of `tests/fixtures/sql-ws`, whose
//! `shop.db` is `seed.sql` built for SQLite (record 131). The copy takes every write, so the
//! fixture stays as committed.
//!
//! The live checks are `#[ignore]`d: each reads a url from the environment and expects the server
//! seeded from `seed.sql`.

use std::path::Path;
use std::process::{Command, Output};

use preman_mysql_fake::FakeMysql;

const LIVE_URLS: [(&str, &str, &str); 4] = [
    ("mysql", "mysqlUrl", "PREMAN_SQL_MYSQL_URL"),
    // MariaDB behind a `mysql://` connection: the server says which one it is.
    ("mysql", "mysqlUrl", "PREMAN_SQL_MARIADB_URL"),
    ("tidb", "tidbUrl", "PREMAN_SQL_TIDB_URL"),
    ("postgres", "postgresUrl", "PREMAN_SQL_POSTGRES_URL"),
];

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("a target dir");
    for entry in std::fs::read_dir(from).expect("the fixture") {
        let entry = entry.expect("an entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("a file type").is_dir() {
            copy(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).expect("a copy");
        }
    }
}

/// A fresh copy of the fixture, with one more request written into it as `(path, yaml)`.
struct Workspace {
    dir: tempfile::TempDir,
}

impl Workspace {
    fn new(request: Option<(&str, &str)>) -> Self {
        let dir = tempfile::tempdir().expect("a temp dir");
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/sql-ws");
        copy(&fixture, &dir.path().join("ws"));
        if let Some((path, yaml)) = request {
            std::fs::write(dir.path().join("ws").join(path), yaml).expect("the extra request");
        }
        Self { dir }
    }

    fn preman(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_preman"))
            .args(args)
            .args(["-e", "local"])
            .current_dir(self.dir.path().join("ws"))
            .env("PREMAN_PROFILE_DIR", self.dir.path().join("profile"))
            .env("NO_COLOR", "1")
            .env_remove("FORCE_COLOR")
            .output()
            .expect("run preman")
    }

    /// The statuses of merchant 1207's orders, read back through preman itself.
    fn statuses(&self, extra: &[&str]) -> Vec<String> {
        let mut args = vec!["run", "shop/Orders By Merchant", "--json"];
        args.extend_from_slice(extra);
        let output = self.preman(&args);
        let report: serde_json::Value =
            serde_json::from_slice(&output.stdout).expect("a JSON report");
        report["result"]["rows"]
            .as_array()
            .expect("rows")
            .iter()
            .map(|row| row[1].as_str().unwrap_or_default().to_owned())
            .collect()
    }
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn given_a_select_when_run_then_rows_print_as_a_table_and_exit_0() {
    let ws = Workspace::new(None);

    let output = ws.preman(&["run", "shop/Orders By Merchant"]);

    let printed = stdout(&output);
    assert_eq!(output.status.code(), Some(0), "{printed}");
    assert!(
        printed.contains("shop/Orders By Merchant  →  SQL shop"),
        "{printed}"
    );
    assert!(printed.contains("✓ OK 4 rows"), "{printed}");
    assert!(
        printed.contains("1002  paid      89000.5  gift wrap   2026-12-02"),
        "{printed}"
    );
    assert!(printed.contains("1 test · 1 passed"), "{printed}");
}

#[test]
fn given_tokens_when_run_then_the_table_is_quoted_and_the_value_is_bound() {
    let ws = Workspace::new(None);

    let output = ws.preman(&["run", "shop/Orders By Merchant", "--json"]);

    let report: serde_json::Value = serde_json::from_slice(&output.stdout).expect("a JSON report");
    assert_eq!(report["protocol"], "sql");
    assert_eq!(
        report["query"],
        "SELECT id, status, amount, note, created_at\nFROM \"orders\"\nWHERE merchant_id = ?\nORDER BY id"
    );
    assert_eq!(report["params"], serde_json::json!(["1207"]));
}

#[test]
fn given_mutations_enabled_without_commit_when_run_then_rolled_back() {
    let ws = Workspace::new(None);

    let output = ws.preman(&["run", "shop/Mark Shipped"]);

    let printed = stdout(&output);
    assert_eq!(output.status.code(), Some(0), "{printed}");
    assert!(
        printed.contains("✓ ROLLED BACK 2 rows changed"),
        "{printed}"
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("run with --commit to keep the change")
            || printed.contains("run with --commit to keep the change"),
        "{printed}"
    );
    assert_eq!(ws.statuses(&[]), ["paid", "paid", "refunded", "pending"]);
}

#[test]
fn given_commit_flag_when_update_then_rows_persist() {
    let ws = Workspace::new(None);

    let output = ws.preman(&["run", "shop/Mark Shipped", "--commit"]);

    let printed = stdout(&output);
    assert_eq!(output.status.code(), Some(0), "{printed}");
    assert!(printed.contains("✓ COMMITTED 2 rows changed"), "{printed}");
    assert_eq!(
        ws.statuses(&[]),
        ["shipped", "shipped", "refunded", "pending"]
    );
}

#[test]
fn given_read_only_when_update_then_server_refuses_with_exit_3() {
    let ws = Workspace::new(None);

    let output = ws.preman(&["run", "shop/Cancel Pending"]);

    let printed = stdout(&output);
    assert_eq!(output.status.code(), Some(3), "{printed}");
    assert!(
        printed.contains("the statement changes data, and this request is read-only"),
        "{printed}"
    );
    assert_eq!(ws.statuses(&[]), ["paid", "paid", "refunded", "pending"]);
}

#[test]
fn given_an_unknown_column_when_run_then_it_exits_3_and_names_the_line() {
    let ws = Workspace::new(None);

    let output = ws.preman(&["run", "shop/Missing Column"]);

    let printed = stdout(&output);
    assert_eq!(output.status.code(), Some(3), "{printed}");
    assert!(printed.contains("no such column: merchant"), "{printed}");
    assert!(printed.contains("at line 2 of the query"), "{printed}");
}

#[test]
fn given_unknown_connection_when_run_then_details_list_names() {
    let ws = Workspace::new(None);

    let output = ws.preman(&["run", "shop/Orders By Merchant", "--var", "db=orders"]);

    let all = format!(
        "{}{}",
        stdout(&output),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.status.code(), Some(1), "{all}");
    assert!(all.contains("no connection named \"orders\""), "{all}");
    assert!(
        all.contains("connections: shop, mysql, tidb, postgres, perf_db"),
        "{all}"
    );
}

#[test]
fn given_a_password_a_run_cannot_place_when_it_fails_then_no_output_holds_a_piece_of_it() {
    let ws = Workspace::new(Some((
        ".postman/connections.yaml",
        "mysql:
  url: mysql://app@127.0.0.1:1/shop?password={{pw}}
postgres:
  url: postgres://app@127.0.0.1:1/shop?password={{pw}}
login:
  url: mysql://app:{{pw}}@127.0.0.1:1/shop
unsupported:
  url: sqlserver://127.0.0.1:1;user=sa;password={{pw}};TAIL=1
",
    )));

    for (connection, exit) in [
        ("mysql", 1),
        ("postgres", 1),
        ("login", 2),
        ("unsupported", 1),
    ] {
        for extra in [&[][..], &["--json"], &["--verbose"]] {
            let db = format!("db={connection}");
            let mut args = vec!["run", "shop/Orders By Merchant"];
            args.extend(["--var", &db, "--var", "pw=SEC&TAIL"]);
            args.extend_from_slice(extra);

            let output = ws.preman(&args);

            let all = format!(
                "{}{}",
                stdout(&output),
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(output.status.code(), Some(exit), "{all}");
            assert!(all.contains("127.0.0.1:1"), "{all}");
            assert!(!all.contains("SEC") && !all.contains("TAIL"), "{all}");
        }
    }
}

/// A url, words the cause must hold, and whether the advice on escaping belongs beside it.
type Failure = (&'static str, &'static str, bool);

const ADVICE: &str = "as %40 %2F %3F %23 and %26";
/// One password for each character a url gives a meaning to.
const PASSWORDS: &str = "
  - { key: blank, value: '' }
  - { key: plain, value: SECTAIL }
  - { key: at, value: SEC@TAIL }
  - { key: slash, value: SEC/TAIL }
  - { key: question, value: SEC?TAIL }
  - { key: hash, value: 'SEC#TAIL' }
  - { key: and, value: SEC&TAIL }
  - { key: colon, value: 'SEC:TAIL' }
  - { key: percent, value: SEC%TAIL }
";
/// What each driver says of a port nobody listens on, of a port that is no number, and of a
/// parameter it does not know.
const REFUSED: &str = "Connection refused";
const UNREACHED: &str = "error connecting to server";
const PORT: &str = "invalid port number";
const NO_PASSWORD_PARAM: &str = "Unknown connection URL parameter `password'";
const NO_NAME_PARAM: &str = "Unknown connection URL parameter `application_name'";
const UNPARSED: &str = "invalid connection string";
const FAILURES: &[Failure] = &[
    ("mysql://app@127.0.0.1:1/shop", REFUSED, false),
    ("mysql://app:{{blank}}@127.0.0.1:1/shop", REFUSED, false),
    ("mysql://app:{{plain}}@127.0.0.1:1/shop", REFUSED, false),
    ("mysql://app:{{at}}@127.0.0.1:1/shop", REFUSED, false),
    ("mysql://app:{{slash}}@127.0.0.1:1/shop", PORT, true),
    ("mysql://app:{{question}}@127.0.0.1:1/shop", PORT, true),
    ("mysql://app:{{hash}}@127.0.0.1:1/shop", PORT, true),
    ("mysql://app:{{and}}@127.0.0.1:1/shop", REFUSED, false),
    ("mysql://app:{{colon}}@127.0.0.1:1/shop", REFUSED, false),
    ("mysql://app:{{percent}}@127.0.0.1:1/shop", REFUSED, false),
    (
        "mysql://app@127.0.0.1:1/shop?password={{blank}}",
        NO_PASSWORD_PARAM,
        false,
    ),
    (
        "mysql://app@127.0.0.1:1/shop?password={{plain}}",
        NO_PASSWORD_PARAM,
        false,
    ),
    (
        "mysql://app@127.0.0.1:1/shop?password={{at}}",
        NO_PASSWORD_PARAM,
        false,
    ),
    (
        "mysql://app@127.0.0.1:1/shop?password={{slash}}",
        NO_PASSWORD_PARAM,
        false,
    ),
    (
        "mysql://app@127.0.0.1:1/shop?password={{question}}",
        NO_PASSWORD_PARAM,
        false,
    ),
    (
        "mysql://app@127.0.0.1:1/shop?password={{hash}}",
        NO_PASSWORD_PARAM,
        false,
    ),
    (
        "mysql://app@127.0.0.1:1/shop?password={{and}}",
        NO_PASSWORD_PARAM,
        true,
    ),
    (
        "mysql://app@127.0.0.1:1/shop?password={{colon}}",
        NO_PASSWORD_PARAM,
        false,
    ),
    (
        "mysql://app@127.0.0.1:1/shop?password={{percent}}",
        NO_PASSWORD_PARAM,
        false,
    ),
    ("mysql://app@127.0.0.1:33o6/shop", PORT, false),
    ("mysql://app:{{plain}}@127.0.0.1:33o6/shop", PORT, false),
    (
        "mysql://app@127.0.0.1:1/shop?application_name={{$guid}}",
        NO_NAME_PARAM,
        false,
    ),
    (
        "mysql://app@127.0.0.1:1/shop?application_name=a@b",
        NO_NAME_PARAM,
        false,
    ),
    (
        "mysql://app@127.0.0.1:1?application_name=a@b",
        NO_NAME_PARAM,
        false,
    ),
    ("postgres://app@127.0.0.1:1/shop", UNREACHED, false),
    (
        "postgres://app:{{blank}}@127.0.0.1:1/shop",
        UNREACHED,
        false,
    ),
    (
        "postgres://app:{{plain}}@127.0.0.1:1/shop",
        UNREACHED,
        false,
    ),
    ("postgres://app:{{at}}@127.0.0.1:1/shop", UNREACHED, false),
    ("postgres://app:{{slash}}@127.0.0.1:1/shop", PORT, true),
    ("postgres://app:{{question}}@127.0.0.1:1/shop", PORT, true),
    ("postgres://app:{{hash}}@127.0.0.1:1/shop", PORT, true),
    ("postgres://app:{{and}}@127.0.0.1:1/shop", UNREACHED, false),
    (
        "postgres://app:{{colon}}@127.0.0.1:1/shop",
        UNREACHED,
        false,
    ),
    (
        "postgres://app:{{percent}}@127.0.0.1:1/shop",
        UNREACHED,
        false,
    ),
    (
        "postgres://app@127.0.0.1:1/shop?password={{blank}}",
        UNREACHED,
        false,
    ),
    (
        "postgres://app@127.0.0.1:1/shop?password={{plain}}",
        UNREACHED,
        false,
    ),
    (
        "postgres://app@127.0.0.1:1/shop?password={{at}}",
        UNREACHED,
        false,
    ),
    (
        "postgres://app@127.0.0.1:1/shop?password={{slash}}",
        UNREACHED,
        false,
    ),
    (
        "postgres://app@127.0.0.1:1/shop?password={{question}}",
        UNREACHED,
        false,
    ),
    (
        "postgres://app@127.0.0.1:1/shop?password={{hash}}",
        UNREACHED,
        false,
    ),
    (
        "postgres://app@127.0.0.1:1/shop?password={{and}}",
        UNPARSED,
        true,
    ),
    (
        "postgres://app@127.0.0.1:1/shop?password={{colon}}",
        UNREACHED,
        false,
    ),
    (
        "postgres://app@127.0.0.1:1/shop?password={{percent}}",
        UNREACHED,
        false,
    ),
    ("postgres://app@127.0.0.1:33o6/shop", PORT, false),
    ("postgres://app:{{plain}}@127.0.0.1:33o6/shop", PORT, false),
    (
        "postgres://app@127.0.0.1:1/shop?application_name={{$guid}}",
        UNREACHED,
        false,
    ),
    (
        "postgres://app@127.0.0.1:1/shop?application_name=a@b",
        UNREACHED,
        false,
    ),
    (
        "postgres://app@127.0.0.1:1?application_name=a@b",
        UNREACHED,
        false,
    ),
];

/// The reason a run or a connection test gives, on one line.
fn reason(printed: &str) -> String {
    let json: serde_json::Value = serde_json::from_str(printed).unwrap_or_default();
    if let Some(detail) = json["detail"].as_str() {
        return detail.to_owned();
    }
    let details = json["failure"]["details"].as_array();
    let lines = details.into_iter().flatten().filter_map(|it| it.as_str());
    lines.collect::<Vec<_>>().join("; ")
}

#[test]
fn given_a_url_that_fails_when_run_or_tested_then_the_real_cause_shows_and_advice_only_if_due() {
    let connections: String = FAILURES
        .iter()
        .enumerate()
        .map(|(at, (url, ..))| format!("c{at}:\n  url: '{url}'\n"))
        .collect();
    let ws = Workspace::new(Some((".postman/connections.yaml", &connections)));
    let environment = ws
        .dir
        .path()
        .join("ws/postman/environments/local.environment.yaml");
    let written = std::fs::read_to_string(&environment).expect("the environment");
    std::fs::write(&environment, format!("{}{PASSWORDS}", written.trim_end()))
        .expect("the passwords");

    for (at, (url, cause, advice)) in FAILURES.iter().enumerate() {
        let name = format!("c{at}");
        let db = format!("db={name}");
        for args in [
            &["run", "shop/Orders By Merchant", "--json", "--var", &db][..],
            &["connections", "test", &name, "--json"],
        ] {
            let output = ws.preman(args);
            let printed = format!(
                "{}{}",
                stdout(&output),
                String::from_utf8_lossy(&output.stderr)
            );
            let reason = reason(&stdout(&output));
            let (words, advised) = match reason.split_once("; ") {
                Some((words, advised)) => (words, advised.contains(ADVICE)),
                None => (reason.as_str(), false),
            };
            assert!(words.contains(cause), "{url} {args:?}\n{printed}");
            assert_eq!(advised, *advice, "{url} {args:?}\n{printed}");
            assert_eq!(
                printed.contains(ADVICE),
                *advice,
                "{url} {args:?}\n{printed}"
            );
            assert!(
                !printed.contains("SEC") && !printed.contains("TAIL"),
                "{printed}"
            );
        }
    }
}

#[test]
fn given_two_statements_when_run_then_error_lists_both_starts() {
    let ws = Workspace::new(Some((
        "postman/collections/shop/Two.request.yaml",
        "$kind: sql-request\nname: Two\nconnection: shop\nquery: |-\n  SELECT 1;\n    SELECT 2\n",
    )));

    let output = ws.preman(&["run", "shop/Two"]);

    let all = format!(
        "{}{}",
        stdout(&output),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.status.code(), Some(1), "{all}");
    assert!(
        all.contains("the query holds 2 statements, and a SQL request runs one"),
        "{all}"
    );
    assert!(
        all.contains("statements start at line 1 column 1, line 2 column 3"),
        "{all}"
    );
}

#[test]
fn given_the_sql_fixture_when_linted_then_it_is_clean() {
    let ws = Workspace::new(None);

    let output = ws.preman(&["lint"]);

    let printed = stdout(&output);
    assert_eq!(output.status.code(), Some(0), "{printed}");
    assert!(printed.contains("4 requests checked"), "{printed}");
}

#[test]
fn given_a_value_token_in_the_select_list_when_linted_then_it_warns() {
    let ws = Workspace::new(Some((
        "postman/collections/shop/Pick.request.yaml",
        "$kind: sql-request\nname: Pick\nconnection: shop\nquery: SELECT {{table}} FROM orders\n",
    )));

    let output = ws.preman(&["lint"]);

    let printed = stdout(&output);
    assert!(
        printed.contains("{{table}} in the select list is sent as a value"),
        "{printed}"
    );
    assert!(
        printed.contains("write \"{{table}}\" to name a column"),
        "{printed}"
    );
}

/// Every request on each live server whose url is set, the way a user runs them.
#[test]
#[ignore = "needs MySQL, MariaDB, TiDB or Postgres seeded from seed.sql; set PREMAN_SQL_*_URL"]
fn given_live_servers_when_the_shop_runs_then_each_answers_as_sqlite_does() {
    let mut ran = 0;
    for (connection, variable, env) in LIVE_URLS {
        let Some(url) = preman_sql_live::live_url(env) else {
            continue;
        };
        url.seed_scratch(include_str!("../../../tests/fixtures/sql-ws/seed.sql"));
        ran += 1;
        let ws = Workspace::new(None);
        let vars = [
            "--var".to_owned(),
            format!("{variable}={}", &*url),
            "--var".to_owned(),
            format!("db={connection}"),
        ];
        let vars: Vec<&str> = vars.iter().map(String::as_str).collect();
        let run = |name: &str, extra: &[&str]| {
            let mut args = vec!["run", name];
            args.extend_from_slice(&vars);
            args.extend_from_slice(extra);
            ws.preman(&args)
        };

        let select = run("shop/Orders By Merchant", &[]);
        assert_eq!(select.status.code(), Some(0), "{}", stdout(&select));
        assert!(
            stdout(&select).contains("89000.50  gift wrap"),
            "{}",
            stdout(&select)
        );

        let rolled = run("shop/Mark Shipped", &[]);
        assert!(
            stdout(&rolled).contains("✓ ROLLED BACK 2 rows changed"),
            "{}",
            stdout(&rolled)
        );
        assert_eq!(ws.statuses(&vars), ["paid", "paid", "refunded", "pending"]);

        let refused = run("shop/Cancel Pending", &[]);
        assert_eq!(refused.status.code(), Some(3), "{}", stdout(&refused));

        let missing = run("shop/Missing Column", &[]);
        assert_eq!(missing.status.code(), Some(3), "{}", stdout(&missing));
        println!(
            "{connection}: {}",
            stdout(&select).lines().nth(1).unwrap_or("")
        );
    }
    assert!(ran > 0, "set at least one of PREMAN_SQL_*_URL");
}

const FAKE_VERSION: &str = "8.4.13";
const TIMEOUT_MS: u64 = 2_000;

/// A request on the `mysql` connection that may change data.
fn write_request(sql: &str) -> String {
    format!(
        "$kind: sql-request\nname: Change\nconnection: mysql\nquery: {sql}\nsettings:\n  mutationsEnabled: true\n  queryTimeoutMs: {TIMEOUT_MS}\n"
    )
}

const CHANGE: &str = "postman/collections/shop/Change.request.yaml";
const CHANGE_FLOW: &str = r#"{"version":1,"name":"Change","flow":{"nodes":{
"start001":{"type":"ev/endpoint@3","pos":{"x":0,"y":0},"config":{"inputs":[]}},
"request01":{"type":"task/http-request@2","pos":{"x":350,"y":0},"config":{"element":{"name":"Change","path":"postman/collections/shop/Change.request.yaml"}}}},
"connections":{"wire0001":{"source":"start001","sourcePort":"success","target":"request01","targetPort":"@"}}}}"#;

/// `sql` against a fake MySQL that has the table `orders`, as `args` runs it.
fn change(sql: &str, args: &[&str]) -> (Output, FakeMysql) {
    let server = FakeMysql::start(0, FAKE_VERSION, &["orders"]).expect("the fake server");
    let ws = Workspace::new(Some((CHANGE, &write_request(sql))));
    let flows = ws.dir.path().join("ws/postman/flows");
    std::fs::create_dir_all(&flows).expect("flows");
    std::fs::write(flows.join("Change.flow"), CHANGE_FLOW).expect("the flow");
    let url = format!("mysqlUrl={}", server.url());
    let args = [args, &["--var", &url]].concat();
    (ws.preman(&args), server)
}

fn said(output: &Output) -> String {
    stdout(output) + &String::from_utf8_lossy(&output.stderr)
}

/// Record 149: MySQL commits a `DROP TABLE` by itself, so a run that would roll it back never sends
/// it.
#[test]
fn given_a_statement_mysql_keeps_when_run_without_commit_then_it_is_refused_and_never_sent() {
    for (args, exit, advice) in [
        (
            &["run", "shop/Change"][..],
            3,
            "--commit runs it and keeps the change",
        ),
        (
            &["flow", "run", "Change"],
            3,
            "a flow cannot commit, so run the request on its own: preman run \"shop/Change\" --commit",
        ),
    ] {
        let (output, server) = change("DROP TABLE orders", args);

        let said = said(&output);
        assert_eq!(output.status.code(), Some(exit), "{said}");
        assert!(
            said.contains("DROP TABLE cannot be rolled back: MySQL 8.4.13 keeps it at once"),
            "{said}"
        );
        assert!(said.contains(advice), "{said}");
        assert!(!said.contains("ROLLED BACK"), "{said}");
        assert!(server.tables().contains_key("orders"));
        let sent = server.statements();
        assert!(!sent.iter().any(|sql| sql.contains("DROP")), "{sent:?}");
    }
}

#[test]
fn given_a_statement_mysql_keeps_when_run_with_commit_then_it_runs_and_is_committed() {
    let (output, server) = change("DROP TABLE orders", &["run", "shop/Change", "--commit"]);

    let said = said(&output);
    assert_eq!(output.status.code(), Some(0), "{said}");
    assert!(said.contains("✓ COMMITTED"), "{said}");
    assert!(!server.tables().contains_key("orders"));
}

/// A procedure that drops the table: only the server can tell that the transaction is gone.
#[test]
fn given_a_call_that_ends_the_transaction_when_run_then_nothing_claims_a_rollback() {
    let (output, server) = change("CALL drop_orders()", &["run", "shop/Change"]);

    let said = said(&output);
    assert_eq!(output.status.code(), Some(0), "{said}");
    assert!(!server.tables().contains_key("orders"));
    assert!(said.contains("! NOT ROLLED BACK"), "{said}");
    assert!(said.contains("what it changed may be kept"), "{said}");
    assert!(!said.contains("nothing changed"), "{said}");

    let (output, _) = change("CALL drop_orders()", &["run", "shop/Change", "--json"]);
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).expect("a JSON report");
    assert_eq!(report["result"]["transaction"], "not-rolled-back");
    assert_eq!(report["status"], "NOT ROLLED BACK");

    let (output, _) = change("CALL drop_orders()", &["flow", "run", "Change"]);
    let said = stdout(&output) + &String::from_utf8_lossy(&output.stderr);
    assert!(said.contains("NOT ROLLED BACK"), "{said}");
}

#[test]
fn given_an_insert_when_run_on_mysql_then_it_still_rolls_back() {
    let (output, server) = change("INSERT INTO orders VALUES (1)", &["run", "shop/Change"]);

    let said = said(&output);
    assert!(said.contains("✓ ROLLED BACK 1 row changed"), "{said}");
    assert!(said.contains("so nothing changed"), "{said}");
    assert_eq!(server.tables()["orders"], 0);
}

/// Servers may read these comments in more than one way, so preman cannot see the statement after one.
#[test]
fn given_a_comment_that_hides_the_statement_when_run_without_commit_then_it_is_never_sent() {
    for comment in [
        "/* see db/*.sql */",
        "/* drop the old table //*/",
        "/*+ it's */",
        "/* a /* b */",
    ] {
        let sql = format!("{comment} DROP TABLE orders");
        for args in [&["run", "shop/Change"][..], &["flow", "run", "Change"]] {
            let (output, server) = change(&sql, args);

            let said = said(&output);
            assert_eq!(output.status.code(), Some(3), "{sql}: {said}");
            let advice = format!("take the comment out or reword it: {comment}");
            assert!(said.contains(&advice), "{sql}: {said}");
            let sent = server.statements();
            assert!(!sent.iter().any(|sql| sql.contains("DROP")), "{sent:?}");
        }
        let (output, server) = change(&sql, &["run", "shop/Change", "--commit"]);
        assert_eq!(output.status.code(), Some(0), "{sql}: {}", said(&output));
        assert!(server.statements().contains(&sql), "{sql}");
    }
    let insert = "INSERT /* see db/*.sql */ INTO orders VALUES (1)";
    let (output, _) = change(insert, &["run", "shop/Change"]);
    assert!(said(&output).contains("✓ ROLLED BACK"), "{}", said(&output));
}

#[test]
fn given_a_call_that_fails_after_a_change_when_run_then_a_change_may_be_kept() {
    for args in [
        &["run", "shop/Change"][..],
        &["run", "shop/Change", "--commit"],
        &["flow", "run", "Change"],
    ] {
        let (output, server) = change("CALL fail_orders()", args);

        let said = said(&output);
        assert_eq!(output.status.code(), Some(3), "{said}");
        assert!(said.contains("Unknown table"), "{said}");
        assert!(said.contains("changed by then may be kept"), "{said}");
        assert!(!server.tables().contains_key("orders"));
    }
}

#[test]
fn given_a_call_that_runs_past_its_timeout_when_run_then_a_change_may_be_kept() {
    for args in [
        &["run", "shop/Change"][..],
        &["run", "shop/Change", "--commit"],
        &["flow", "run", "Change"],
    ] {
        let (output, server) = change("CALL stall_orders()", args);

        let said = said(&output);
        assert_eq!(output.status.code(), Some(2), "{said}");
        assert!(said.contains("ran past its 2000 ms timeout"), "{said}");
        assert!(said.contains("a change it made may be kept"), "{said}");
        assert!(!server.tables().contains_key("orders"));
    }
}
