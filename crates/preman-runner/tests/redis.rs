//! A redis-request end to end, against the in-process fake server (record 138): no Docker.

mod support;

use indexmap::IndexMap;
use preman_errors::{Exit, PremanError};
use preman_redis_fake::{FakeRedis, FakeRedisOptions};
use preman_runner::outcome::RedisRunOutcome;
use preman_runner::{
    RunOutcome, RunPorts, RunSelectionArgs, RunSelectionResult, SqlWrites, run_selection,
};
use preman_scripts::tests::TestStatus;
use serde_json::json;
use support::{Clone, Collect, Failure};

const TIMEOUT_MS: u64 = 5_000;
const SAVE_ORDER: &str = "shop/Save Order";
const ORDER_FIELDS: &str = "shop/Order Fields";
const DROP_ORDER: &str = "shop/Drop Order";
const NOTE: &str = "gift wrap, \"fragile\"";
/// Port 1 on this machine: nothing listens there.
const NO_SERVER: &str = "127.0.0.1:1";

/// A copy of the fixture workspace and the server its connections point at.
struct Shop {
    ws: Clone,
    server: FakeRedis,
}

impl Shop {
    fn start(options: FakeRedisOptions) -> Result<Self, Failure> {
        Ok(Self {
            ws: Clone::of(&support::fixtures().join("redis-ws"))?,
            server: FakeRedis::start(options)?,
        })
    }

    fn add(&self, name: &str, yaml: &str) -> Result<String, Failure> {
        let file = format!("postman/collections/shop/{name}.request.yaml");
        let text = format!("$kind: redis-request\nname: {name}\n{yaml}");
        std::fs::write(self.ws.path(&file), text)?;
        Ok(format!("shop/{name}"))
    }

    fn args(
        &self,
        selector: &str,
        vars: &[(&str, &str)],
        sql_writes: SqlWrites,
    ) -> RunSelectionArgs {
        let address = self.server.address();
        let vars = [
            ("redisAddress", address.as_str()),
            ("orderId", "1001"),
            ("note", NOTE),
        ]
        .iter()
        .chain(vars)
        .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
        .collect::<IndexMap<_, _>>();
        RunSelectionArgs {
            dir: self.ws.root(),
            selector: Some(selector.to_owned()),
            cert_base_dir: self.ws.root(),
            timeout_ms: TIMEOUT_MS,
            script_timeout_ms: TIMEOUT_MS,
            vars,
            sql_writes,
            ..RunSelectionArgs::default()
        }
    }

    fn try_run(
        &self,
        selector: &str,
        vars: &[(&str, &str)],
        sql_writes: SqlWrites,
    ) -> Result<RunSelectionResult, PremanError> {
        run_selection(&self.args(selector, vars, sql_writes), RunPorts::default())
    }

    fn run(&self, selector: &str) -> RunSelectionResult {
        self.try_run(selector, &[], SqlWrites::RollBack)
            .expect("a redis-request runs")
    }

    /// The commands that arrived after the handshake.
    fn sent(&self) -> Vec<String> {
        self.server
            .received()
            .into_iter()
            .filter(|line| {
                !["HELLO", "SELECT", "AUTH"]
                    .iter()
                    .any(|w| line.starts_with(w))
            })
            .collect()
    }
}

fn redis(result: &RunSelectionResult) -> &RedisRunOutcome {
    match &result.outcome {
        Some(RunOutcome::Redis(redis)) => redis,
        other => panic!("expected a Redis outcome, got {other:?}"),
    }
}

fn failure(result: &RunSelectionResult) -> &PremanError {
    redis(result).failure.as_ref().expect("a failure")
}

#[test]
fn given_a_saved_hash_when_read_then_the_value_with_spaces_was_one_argument_and_the_test_passes()
-> Result<(), Failure> {
    let shop = Shop::start(FakeRedisOptions::default())?;

    let saved = shop.run(SAVE_ORDER);
    let read = shop.run(ORDER_FIELDS);

    assert_eq!(saved.exit_code, Exit::Ok, "{:?}", saved.outcome);
    assert_eq!(read.exit_code, Exit::Ok, "{:?}", read.outcome);
    let outcome = redis(&read);
    assert_eq!(outcome.connection, "cache");
    assert_eq!(outcome.command, "HGETALL order:1001");
    assert_eq!(outcome.value(), json!({ "status": "paid", "note": NOTE }));
    assert_eq!(outcome.report.tests.len(), 1);
    assert_eq!(outcome.report.tests[0].status, TestStatus::Passed);
    assert!(shop.server.received().iter().any(|line| line == "SELECT 2"));
    Ok(())
}

#[test]
fn given_a_failing_script_test_when_run_then_exit_4() -> Result<(), Failure> {
    let shop = Shop::start(FakeRedisOptions::default())?;

    let read = shop.run(ORDER_FIELDS);

    assert_eq!(read.exit_code, Exit::Test);
    assert!(redis(&read).failure.is_none());
    Ok(())
}

#[test]
fn given_a_pre_request_script_when_it_changes_the_body_then_that_command_runs()
-> Result<(), Failure> {
    let shop = Shop::start(FakeRedisOptions::default())?;
    let selector = shop.add(
        "Scripted",
        "connection: cache\ncommand: GET a\nscripts:\n  - type: beforeRequest\n    language: text/javascript\n    code: |-\n      pm.variables.set(\"word\", \"two words\");\n      pm.request.body.raw = \"ECHO {{word}}\";\n",
    )?;

    let ran = shop.run(&selector);

    assert_eq!(ran.exit_code, Exit::Ok, "{:?}", ran.outcome);
    assert_eq!(redis(&ran).value(), json!("two words"));
    Ok(())
}

#[test]
fn given_writes_off_when_a_write_runs_then_exit_3_and_nothing_is_sent() -> Result<(), Failure> {
    let shop = Shop::start(FakeRedisOptions::default())?;

    let ran = shop.run(DROP_ORDER);

    assert_eq!(ran.exit_code, Exit::Business);
    let error = failure(&ran);
    assert_eq!(
        error.message,
        "DEL changes data, and this request is read-only"
    );
    assert_eq!(
        error.details,
        ["set settings.mutationsEnabled to true to send it"]
    );
    assert!(shop.server.received().is_empty());
    Ok(())
}

#[test]
fn given_a_write_that_is_refused_when_announced_then_the_failure_says_nothing_was_sent()
-> Result<(), Failure> {
    let shop = Shop::start(FakeRedisOptions::default())?;
    let sink = Collect::new("run-1");
    let args = shop.args(DROP_ORDER, &[], SqlWrites::RollBack);

    run_selection(
        &args,
        RunPorts {
            sink: Some(sink.clone()),
            ..RunPorts::default()
        },
    )?;

    let events = sink.json();
    let failure = events
        .as_array()
        .into_iter()
        .flatten()
        .find(|event| event["type"] == "response-failure")
        .expect("a failure event");
    assert_eq!(failure["stage"], "build");
    Ok(())
}

#[test]
fn given_a_read_only_run_when_the_file_allows_writes_then_the_write_is_still_refused()
-> Result<(), Failure> {
    let shop = Shop::start(FakeRedisOptions::default())?;

    let ran = shop.try_run(SAVE_ORDER, &[], SqlWrites::Refuse)?;

    assert_eq!(ran.exit_code, Exit::Business);
    assert!(shop.server.received().is_empty());
    // The file already allows writes, so the advice is not to turn that on.
    assert_eq!(
        failure(&ran).details,
        ["an agent can only read; a write has to be run from the window or the CLI"]
    );
    let warnings = &redis(&ran).report.warnings;
    assert!(
        warnings.iter().any(|line| line.contains("read-only")),
        "{warnings:?}"
    );
    Ok(())
}

#[test]
fn given_an_error_reply_when_run_then_exit_3_with_the_servers_words() -> Result<(), Failure> {
    let shop = Shop::start(FakeRedisOptions {
        canned: vec![(
            "GET orders".to_owned(),
            b"-WRONGTYPE Operation against a key holding the wrong kind of value\r\n".to_vec(),
        )],
        ..FakeRedisOptions::default()
    })?;
    let selector = shop.add("Wrong Type", "connection: cache\ncommand: GET orders\n")?;

    let ran = shop.run(&selector);

    assert_eq!(ran.exit_code, Exit::Business);
    assert_eq!(
        failure(&ran).message,
        "WRONGTYPE Operation against a key holding the wrong kind of value"
    );
    Ok(())
}

#[test]
fn given_no_server_when_run_then_exit_2() -> Result<(), Failure> {
    let shop = Shop::start(FakeRedisOptions::default())?;

    let ran = shop.try_run(
        ORDER_FIELDS,
        &[("redisAddress", NO_SERVER)],
        SqlWrites::RollBack,
    )?;

    assert_eq!(ran.exit_code, Exit::Transport);
    assert_eq!(
        failure(&ran).message,
        format!("could not connect to Redis at {NO_SERVER}")
    );
    Ok(())
}

#[test]
fn given_a_wrong_password_when_run_then_exit_3_and_the_password_is_not_shown() -> Result<(), Failure>
{
    const WRONG: &str = "not/the?pass#word@1";
    let shop = Shop::start(FakeRedisOptions {
        login: Some(("app".to_owned(), "secret".to_owned())),
        ..FakeRedisOptions::default()
    })?;
    let selector = shop.add("Guarded", "connection: guarded\ncommand: PING\n")?;

    let right = shop.try_run(
        &selector,
        &[("cachePassword", "secret")],
        SqlWrites::RollBack,
    )?;
    let wrong = shop.try_run(&selector, &[("cachePassword", WRONG)], SqlWrites::RollBack)?;

    assert_eq!(right.exit_code, Exit::Ok, "{:?}", right.outcome);
    assert_eq!(wrong.exit_code, Exit::Business);
    assert!(!format!("{:?}", redis(&wrong)).contains(WRONG));
    Ok(())
}

#[test]
fn given_a_request_that_cannot_run_when_run_then_exit_1_and_nothing_is_sent() -> Result<(), Failure>
{
    let shop = Shop::start(FakeRedisOptions::default())?;
    let cases = [
        (
            "Subscribe",
            "connection: cache\ncommand: SUBSCRIBE orders\nsettings:\n  mutationsEnabled: true\n",
            "SUBSCRIBE is not supported in a Redis request",
        ),
        (
            "Two Commands",
            "connection: cache\ncommand: |-\n  GET a\n  GET b\n",
            "one Redis request holds one command, and line 2 starts a second",
        ),
        (
            "Unknown Connection",
            "connection: nowhere\ncommand: PING\n",
            "no connection named \"nowhere\"",
        ),
        (
            "Database",
            "connection: shop\ncommand: PING\n",
            "\"shop\" is a SQL connection, not a Redis one",
        ),
    ];

    for (name, yaml, message) in cases {
        let selector = shop.add(name, yaml)?;
        let error = shop
            .try_run(&selector, &[], SqlWrites::RollBack)
            .expect_err(name);

        assert_eq!(error.exit_code, Exit::Cli, "{name}");
        assert_eq!(error.message, message, "{name}");
    }
    assert!(shop.sent().is_empty());
    Ok(())
}
