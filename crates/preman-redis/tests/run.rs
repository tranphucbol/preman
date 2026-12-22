//! Requests run against the in-process fake server: what is sent, what comes back, and what stops a
//! run.

use std::future::pending;
use std::path::Path;
use std::time::{Duration, Instant};

use preman_errors::{Exit, PremanError};
use preman_redis::{
    Batch, Cancel, Command, ProbeOutcome, RedisResult, Reply, Settings, Tls, parse, probe, run,
};
use preman_redis_fake::{FakeRedis, FakeRedisOptions};
use preman_tls::certs::TlsCertOptions;
use serde_json::json;

const MIB: usize = 1024 * 1024;
const WRITES: Settings = Settings {
    timeout_ms: 5_000,
    mutations_enabled: true,
};

fn block_on<T>(work: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(work)
}

fn never() -> Cancel<'static> {
    Box::pin(pending())
}

fn commands(text: &str) -> Vec<Command> {
    let mut resolve = |token: &str| panic!("{token} in a test's commands");
    parse(text)
        .unwrap()
        .iter()
        .map(|line| line.bind(&mut resolve).unwrap())
        .collect()
}

fn batch(url: &str, text: &str, settings: Settings) -> Batch {
    Batch {
        url: url.to_owned(),
        commands: commands(text),
        settings,
        tls: TlsCertOptions::default(),
    }
}

fn send(url: &str, text: &str, settings: Settings) -> Result<RedisResult, PremanError> {
    block_on(run(&batch(url, text, settings), never()))
}

fn fake(options: FakeRedisOptions) -> (FakeRedis, String) {
    let server = FakeRedis::start(options).unwrap();
    let url = format!("redis://{}", server.address());
    (server, url)
}

fn certificate(name: &str) -> Vec<u8> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/ssl");
    std::fs::read(folder.join(name)).unwrap()
}

fn secure_fake(name: &str) -> (FakeRedis, String) {
    let server = FakeRedis::start(FakeRedisOptions {
        tls: Some((
            certificate(&format!("{name}.crt")),
            certificate(&format!("{name}.key")),
        )),
        ..FakeRedisOptions::default()
    })
    .unwrap();
    let url = format!("rediss://localhost:{}", server.port());
    (server, url)
}

fn trusting() -> TlsCertOptions {
    TlsCertOptions {
        extra_ca_certs: Some(certificate("ca.crt")),
        ..TlsCertOptions::default()
    }
}

fn check(url: &str, tls: &TlsCertOptions) -> ProbeOutcome {
    block_on(probe(url, tls, 5_000, never()))
}

const EVERY_KIND: &str = "SET order:1 \"two words\"\nGET order:1\nGET order:2\nINCR orders\nHSET customer:1 name Ann city Hue\nHGETALL customer:1\nRPUSH queue a b c\nLRANGE queue 0 -1\nSADD tags new\nSMEMBERS tags";

#[test]
fn given_a_server_that_speaks_resp3_when_run_then_every_reply_keeps_its_kind() {
    let (_server, url) = fake(FakeRedisOptions::default());
    let result = send(&url, EVERY_KIND, WRITES).unwrap();
    assert_eq!(result.server, "Redis 7.4.1");
    assert_eq!(result.protocol, 3);
    assert_eq!(result.not_sent, 0);
    assert!(result.failure().is_none());
    assert_eq!(
        result.records(),
        json!([
            "OK",
            "two words",
            null,
            1,
            2,
            {"city": "Hue", "name": "Ann"},
            3,
            ["a", "b", "c"],
            1,
            ["new"],
        ])
    );
    let body = result.body();
    assert_eq!(body["protocol"], 3);
    assert_eq!(body["replies"][0]["line"], 1);
    assert_eq!(body["replies"][0]["command"], "SET order:1 \"two words\"");
    assert_eq!(
        body["replies"][0]["reply"],
        json!({"type": "status", "value": "OK"})
    );
    assert_eq!(body["replies"][1]["reply"], "two words");
    assert_eq!(
        body["replies"][5]["reply"],
        json!({"type": "map", "value": [["city", "Hue"], ["name", "Ann"]]})
    );
    assert_eq!(
        body["replies"][9]["reply"],
        json!({"type": "set", "value": ["new"]})
    );
}

#[test]
fn given_a_server_without_hello_when_run_then_it_is_spoken_to_in_resp2() {
    let (server, url) = fake(FakeRedisOptions {
        resp2_only: true,
        login: Some(("default".into(), "secret".into())),
        ..FakeRedisOptions::default()
    });
    let url = url.replace("redis://", "redis://:secret@");
    let result = send(&url, "HSET h a 1\nHGETALL h", WRITES).unwrap();
    assert_eq!(result.protocol, 2);
    assert_eq!(result.server, "Redis");
    assert_eq!(result.records(), json!([1, ["a", "1"]]));
    assert_eq!(server.received()[1], "AUTH secret");
}

#[test]
fn given_a_login_when_it_is_right_wrong_or_missing_then_the_server_decides() {
    let (server, plain) = fake(FakeRedisOptions {
        login: Some(("reader".into(), "s3cret".into())),
        ..FakeRedisOptions::default()
    });
    let with = |login: &str| plain.replace("redis://", &format!("redis://{login}@"));

    let result = send(&with("reader:s3cret"), "PING", Settings::default()).unwrap();
    assert_eq!(result.answers[0].reply, Reply::Status("PONG".into()));
    assert_eq!(server.received()[0], "HELLO 3 AUTH reader s3cret");

    let wrong = send(&with("reader:nope"), "PING", Settings::default()).unwrap_err();
    assert_eq!(wrong.exit_code, Exit::Business);
    assert!(wrong.message.starts_with("WRONGPASS"), "{}", wrong.message);
    assert!(!format!("{wrong:?}").contains("nope"));

    let missing = send(&plain, "PING", Settings::default()).unwrap_err();
    assert_eq!(missing.exit_code, Exit::Business);
    assert!(missing.message.starts_with("NOAUTH"), "{}", missing.message);
    assert!(missing.details.iter().any(|line| line.contains("redis://")));
}

#[test]
fn given_a_database_in_the_url_when_connected_then_it_is_selected_first() {
    let (server, url) = fake(FakeRedisOptions::default());
    send(&format!("{url}/3"), "GET k", Settings::default()).unwrap();
    assert_eq!(server.received(), ["HELLO 3", "SELECT 3", "GET k"]);

    let error = send(&format!("{url}/99"), "GET k", Settings::default()).unwrap_err();
    assert_eq!(error.exit_code, Exit::Business);
    assert_eq!(error.message, "ERR DB index is out of range");
    assert!(error.details[0].contains("database 99"));
}

#[test]
fn given_a_command_that_writes_when_writes_are_off_then_nothing_is_sent() {
    let (server, url) = fake(FakeRedisOptions::default());
    let error = send(&url, "GET k\nSET k 1", Settings::default()).unwrap_err();
    assert_eq!(error.exit_code, Exit::Business);
    assert_eq!(
        error.message,
        "line 2: SET changes data, and this request is read-only"
    );
    assert!(server.received().is_empty());

    let error = send(&url, "SUBSCRIBE news", WRITES).unwrap_err();
    assert_eq!(error.exit_code, Exit::Cli);
    assert!(server.received().is_empty());
}

#[test]
fn given_an_error_reply_when_run_then_the_commands_after_it_are_not_sent() {
    let (server, url) = fake(FakeRedisOptions::default());
    let result = send(&url, "SET k text\nINCR k\nSET after 1\nSET later 1", WRITES).unwrap();
    assert_eq!(result.answers.len(), 2);
    assert_eq!(result.not_sent, 2);
    let failure = result.failure().unwrap();
    assert_eq!(failure.exit_code, Exit::Business);
    assert_eq!(
        failure.message,
        "ERR value is not an integer or out of range"
    );
    assert_eq!(
        failure.details,
        ["line 2: INCR k", "the 2 commands after it were not sent"]
    );
    assert!(!server.received().contains(&"SET after 1".to_owned()));
}

#[test]
fn given_a_transaction_when_one_command_fails_then_the_error_inside_exec_is_found() {
    let (_server, url) = fake(FakeRedisOptions::default());
    let result = send(
        &url,
        "MULTI\nSET k text\nINCR k\nGET k\nEXEC\nGET k",
        WRITES,
    )
    .unwrap();
    assert_eq!(result.answers.len(), 5);
    assert_eq!(result.not_sent, 1);
    assert_eq!(
        result.records()[4],
        json!(["OK", {"error": "ERR value is not an integer or out of range"}, "text"])
    );
    let failure = result.failure().unwrap();
    assert_eq!(failure.exit_code, Exit::Business);
    assert_eq!(failure.details[0], "line 5: EXEC");
}

#[test]
fn given_a_key_on_another_cluster_node_when_run_then_the_error_says_what_preman_speaks_to() {
    let (_server, url) = fake(FakeRedisOptions {
        canned: vec![("GET k".into(), b"-MOVED 7629 localhost:6380\r\n".to_vec())],
        ..FakeRedisOptions::default()
    });
    let result = send(&url, "GET k", Settings::default()).unwrap();
    let failure = result.failure().unwrap();
    assert_eq!(failure.message, "MOVED 7629 localhost:6380");
    assert!(failure.details.iter().any(|line| line.contains("Cluster")));
}

#[test]
fn given_a_reply_past_the_limit_when_run_then_its_start_is_kept_and_the_next_reply_is_right() {
    const SENT: usize = 24 * MIB;
    let mut raw = format!("${SENT}\r\n").into_bytes();
    raw.resize(raw.len() + SENT, b'x');
    raw.extend_from_slice(b"\r\n");
    let (_server, url) = fake(FakeRedisOptions {
        canned: vec![("GET big".into(), raw)],
        ..FakeRedisOptions::default()
    });
    let result = send(&url, "GET big\nPING", WRITES).unwrap();
    let Reply::Bulk(kept) = &result.answers[0].reply else {
        panic!("not text");
    };
    assert!(result.answers[0].truncated);
    assert!(kept.len() <= preman_redis::MAX_REPLY_BYTES);
    assert!(kept.len() > preman_redis::MAX_REPLY_BYTES - 1024);
    assert_eq!(result.answers[1].reply, Reply::Status("PONG".into()));
    assert!(!result.answers[1].truncated);
}

#[test]
fn given_a_command_that_is_not_answered_when_the_timeout_passes_then_the_error_says_how_far_it_got()
{
    let (_server, url) = fake(FakeRedisOptions {
        stalled: vec!["KEYS".into()],
        ..FakeRedisOptions::default()
    });
    let settings = Settings {
        timeout_ms: 300,
        ..Settings::default()
    };
    let error = send(&url, "PING\nKEYS *", settings).unwrap_err();
    assert_eq!(error.exit_code, Exit::Transport);
    assert_eq!(error.message, "the request ran past its 300 ms timeout");
    assert_eq!(
        error.details[0],
        "1 of 2 commands were answered; line 2 was not, and may have run: KEYS *"
    );
}

#[test]
fn given_a_run_when_it_is_cancelled_then_it_ends_with_the_reason_given() {
    let (_server, url) = fake(FakeRedisOptions {
        stalled: vec!["KEYS".into()],
        ..FakeRedisOptions::default()
    });
    let started = Instant::now();
    let error = block_on(run(
        &batch(&url, "KEYS *", Settings::default()),
        Box::pin(async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            PremanError::new("stopped")
        }),
    ))
    .unwrap_err();
    assert_eq!(error.message, "stopped");
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn given_a_server_that_hangs_up_when_run_then_the_error_names_the_command() {
    let (_server, url) = fake(FakeRedisOptions::default());
    let error = send(&url, "QUIT\nPING", Settings::default()).unwrap_err();
    assert_eq!(error.exit_code, Exit::Transport);
    assert!(
        error
            .message
            .starts_with("lost the connection to Redis 7.4.1")
    );
    assert!(error.details.last().unwrap().contains("line 2"));
}

#[test]
fn given_nothing_listening_when_run_then_it_is_unreachable_and_the_password_is_hidden() {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let url = format!("redis://:s3cret@127.0.0.1:{port}");
    let error = send(&url, "PING", Settings::default()).unwrap_err();
    assert_eq!(error.exit_code, Exit::Transport);
    assert_eq!(
        error.message,
        format!("could not connect to Redis at redis://:•••••@127.0.0.1:{port}")
    );
}

#[test]
fn given_a_tls_server_when_its_certificate_is_trusted_then_commands_run_over_it() {
    let (_server, url) = secure_fake("server");
    let mut batch = batch(&url, "PING", Settings::default());
    batch.tls = trusting();
    let result = block_on(run(&batch, never())).unwrap();
    assert_eq!(result.records(), json!(["PONG"]));

    let found = check(&url, &trusting()).result.unwrap();
    assert_eq!(found.server, "Redis 7.4.1");
    assert_eq!(
        found.tls,
        Some(Tls {
            version: Some("TLS 1.3".into()),
            verified_host: Some("localhost".into()),
        })
    );
}

#[test]
fn given_a_tls_server_when_its_certificate_is_not_trusted_then_only_insecure_reaches_it() {
    let (_server, url) = secure_fake("server");
    let error = check(&url, &TlsCertOptions::default()).result.unwrap_err();
    assert_eq!(error.exit_code, Exit::Transport);
    assert!(
        error.details.iter().any(|line| line.contains("--ssl")),
        "{:?}",
        error.details
    );

    let insecure = TlsCertOptions {
        insecure: true,
        ..TlsCertOptions::default()
    };
    let found = check(&url, &insecure).result.unwrap();
    assert_eq!(found.tls.unwrap().verified_host, None);
}

#[test]
fn given_a_certificate_for_another_host_when_connected_then_it_is_refused() {
    let (_server, url) = secure_fake("wrong-host");
    let error = check(&url, &trusting()).result.unwrap_err();
    assert_eq!(error.exit_code, Exit::Transport);
}

#[test]
fn given_tls_and_plain_mixed_up_when_connected_then_the_error_names_the_other_scheme() {
    let (_secure, url) = secure_fake("server");
    let error = check(&url.replace("rediss://", "redis://"), &trusting())
        .result
        .unwrap_err();
    assert!(
        error.details.iter().any(|line| line.contains("rediss://")),
        "{:?}",
        error.details
    );

    let (_plain, url) = fake(FakeRedisOptions::default());
    let error = check(&url.replace("redis://", "rediss://"), &trusting())
        .result
        .unwrap_err();
    assert!(
        error.details.iter().any(|line| line.contains("redis://")),
        "{:?}",
        error.details
    );
}

#[test]
fn given_an_old_server_when_probed_then_its_version_comes_from_info() {
    let (server, url) = fake(FakeRedisOptions {
        resp2_only: true,
        ..FakeRedisOptions::default()
    });
    let found = check(&url, &TlsCertOptions::default()).result.unwrap();
    assert_eq!(found.server, "Redis 7.4.1");
    assert_eq!(found.protocol, 2);
    assert_eq!(found.tls, None);
    assert_eq!(server.received(), ["HELLO 3", "INFO server"]);
}

#[test]
fn given_a_request_without_commands_when_run_then_it_is_a_usage_error() {
    let error = send("redis://localhost", "# nothing yet", Settings::default()).unwrap_err();
    assert_eq!(error.exit_code, Exit::Cli);
}
