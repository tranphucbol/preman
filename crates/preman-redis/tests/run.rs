//! Requests run against the in-process fake server: what is sent, what comes back, and what stops a
//! run.

use std::future::pending;
use std::path::Path;
use std::time::{Duration, Instant};

use preman_errors::{Exit, PremanError};
use preman_redis::{
    Access, Cancel, ProbeOutcome, RedisResult, Reply, Request, ResolvedUrl, Settings, Tls,
    blames_password, classify, parse, probe, run,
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

fn request(url: &str, text: &str, settings: Settings) -> Request {
    Request {
        url: ResolvedUrl::literal(url),
        command: parse(text).unwrap().as_written(),
        settings,
        tls: TlsCertOptions::default(),
    }
}

fn send(url: &str, text: &str, settings: Settings) -> Result<RedisResult, PremanError> {
    block_on(run(&request(url, text, settings), never()))
}

fn fake(options: FakeRedisOptions) -> (FakeRedis, String) {
    let server = FakeRedis::start(options).unwrap();
    let url = format!("redis://{}", server.address());
    (server, url)
}

/// A server as Redis 5, with or without its one password.
fn old_fake(password: Option<&str>) -> (FakeRedis, String) {
    fake(FakeRedisOptions {
        resp2_only: true,
        login: password.map(|password| ("default".to_owned(), password.to_owned())),
        ..FakeRedisOptions::default()
    })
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
    block_on(probe(&ResolvedUrl::literal(url), tls, 5_000, never()))
}

#[test]
fn given_a_server_that_speaks_resp3_when_run_then_every_reply_keeps_its_kind() {
    let (_server, url) = fake(FakeRedisOptions::default());
    for (command, value, typed) in [
        (
            "SET order:1 \"two words\"",
            json!("OK"),
            json!({"type": "status", "value": "OK"}),
        ),
        ("GET order:1", json!("two words"), json!("two words")),
        ("GET order:2", json!(null), json!(null)),
        ("INCR orders", json!(1), json!(1)),
        ("HSET customer:1 name Ann city Hue", json!(2), json!(2)),
        (
            "HGETALL customer:1",
            json!({"city": "Hue", "name": "Ann"}),
            json!({"type": "map", "value": [["city", "Hue"], ["name", "Ann"]]}),
        ),
        ("RPUSH queue a b", json!(2), json!(2)),
        ("LRANGE queue 0 -1", json!(["a", "b"]), json!(["a", "b"])),
        ("SADD tags new", json!(1), json!(1)),
        (
            "SMEMBERS tags",
            json!(["new"]),
            json!({"type": "set", "value": ["new"]}),
        ),
    ] {
        let result = send(&url, command, WRITES).unwrap();
        assert!(result.failure().is_none(), "{command}");
        assert_eq!(result.value(), value, "{command}");
        assert_eq!(
            result.body(),
            json!({
                "server": "Redis 7.4.1",
                "protocol": 3,
                "command": command,
                "reply": typed,
                "truncated": false,
            })
        );
    }
}

#[test]
fn given_a_server_without_hello_when_run_then_it_is_spoken_to_in_resp2() {
    for (login, attempts) in [
        (":secret", vec!["AUTH secret"]),
        ("default:secret", vec!["AUTH default secret", "AUTH secret"]),
    ] {
        let (server, url) = old_fake(Some("secret"));
        let url = url.replace("redis://", &format!("redis://{login}@"));
        let result = send(&format!("{url}/3"), "GET a", WRITES).unwrap();
        assert_eq!(result.protocol, 2);
        assert_eq!(result.server, "Redis");
        assert_eq!(result.value(), json!(null));
        assert_eq!(
            server.received(),
            [
                vec!["HELLO 3 AUTH default secret"],
                attempts,
                vec!["SELECT 3", "GET a"]
            ]
            .concat(),
            "{login}"
        );
    }
}

/// A server with users that was started with `rename-command HELLO ""`.
fn fake_without_hello(login: Option<(&str, &str)>, sent: &str) -> (FakeRedis, String) {
    fake(FakeRedisOptions {
        login: login.map(|(user, password)| (user.to_owned(), password.to_owned())),
        canned: vec![(
            format!("HELLO 3 AUTH {sent}"),
            b"-ERR unknown command 'HELLO', with args beginning with: '3' 'AUTH' \r\n".to_vec(),
        )],
        ..FakeRedisOptions::default()
    })
}

#[test]
fn given_a_server_with_users_and_no_hello_when_the_default_user_logs_in_then_it_is_named() {
    // No password is set, so the default user may write any, and a password alone is refused.
    let (server, url) = fake_without_hello(None, "default anything");
    let url = url.replace("redis://", "redis://default:anything@");
    let result = send(&url, "PING", Settings::default()).unwrap();
    assert_eq!(result.value(), json!("PONG"));
    assert_eq!(server.received()[1..], ["AUTH default anything", "PING"]);
}

#[test]
fn given_a_refused_user_when_the_server_has_no_hello_then_no_other_login_is_tried() {
    for (login, sent) in [
        (("default", "secret"), "default wrong"),
        (("default", "secret"), "app secret"),
    ] {
        let (server, url) = fake_without_hello(Some(login), sent);
        let url = url.replace("redis://", &format!("redis://{}@", sent.replace(' ', ":")));
        let error = send(&url, "PING", Settings::default()).unwrap_err();
        assert!(error.details[0].starts_with("WRONGPASS"), "{error:?}");
        assert_eq!(server.received().len(), 2, "{:?}", server.received());
    }
    let (server, url) = old_fake(Some("secret"));
    let url = url.replace("redis://", "redis://app:secret@");
    send(&url, "PING", Settings::default()).unwrap_err();
    assert_eq!(
        server.received(),
        ["HELLO 3 AUTH app secret", "AUTH app secret"]
    );
}

#[test]
fn given_a_password_that_is_a_word_of_the_refusal_when_masked_then_the_advice_stays() {
    let (_server, url) = old_fake(Some("secret"));
    let refused = |login: &str| {
        let url = url.replace("redis://", &format!("redis://{login}@"));
        send(&url, "PING", Settings::default()).unwrap_err()
    };
    for word in ["wrong", "ERR", "number"] {
        let error = refused(&format!("app:{word}"));
        assert!(
            error.details[0].starts_with("the server has no users"),
            "{word}: {error:?}"
        );
        assert!(!error.details[1].contains(word), "{word}: {error:?}");
        assert!(!blames_password(&error), "{word}");
    }
    let error = refused(":password");
    assert_eq!(error.details, ["ERR invalid •••••"]);
    assert!(blames_password(&error));
}

#[test]
fn given_a_server_without_users_when_the_login_is_refused_then_the_error_says_what_to_write() {
    let (_server, url) = old_fake(Some("secret"));
    let refused = |login: &str| {
        let error = send(
            &url.replace("redis://", &format!("redis://{login}")),
            "GET a",
            WRITES,
        )
        .unwrap_err();
        assert_eq!(error.exit_code, Exit::Business, "{login}");
        assert!(
            error.message.ends_with("refused the login"),
            "{}",
            error.message
        );
        error.details
    };
    assert_eq!(refused(":wrong@"), ["ERR invalid password"]);
    assert_eq!(refused("default:wrong@"), ["ERR invalid password"]);
    assert_eq!(
        refused("app:secret@"),
        [
            "the server has no users, which came with Redis 6: write the password alone in the connection url, redis://:password@host",
            "ERR wrong number of arguments for 'auth' command"
        ]
    );

    let missing = send(&url, "GET a", WRITES).unwrap().failure().unwrap();
    assert_eq!(missing.message, "NOAUTH Authentication required.");
    assert!(
        missing.details[0].contains("redis://:password@host for a password alone"),
        "{:?}",
        missing.details
    );

    let (_server, url) = old_fake(None);
    let error = send(
        &url.replace("redis://", "redis://:secret@"),
        "GET a",
        WRITES,
    )
    .unwrap_err();
    assert_eq!(
        error.details,
        ["ERR Client sent AUTH, but no password is set"]
    );
}

#[test]
fn given_a_server_without_hello_when_run_then_its_replies_have_the_kinds_of_resp3() {
    let scored = b"*4\r\n$3\r\none\r\n$1\r\n1\r\n$3\r\ntwo\r\n$3\r\n2.5\r\n";
    let (_server, url) = fake(FakeRedisOptions {
        resp2_only: true,
        canned: vec![
            ("ZRANGE z 0 -1 WITHSCORES".to_owned(), scored.to_vec()),
            ("ZSCORE z two".to_owned(), b"$3\r\n2.5\r\n".to_vec()),
            (
                "XREAD STREAMS s 0".to_owned(),
                b"*1\r\n*2\r\n$1\r\ns\r\n*1\r\n*2\r\n$3\r\n1-0\r\n*2\r\n$1\r\na\r\n$1\r\n1\r\n"
                    .to_vec(),
            ),
        ],
        ..FakeRedisOptions::default()
    });
    for text in ["HSET h a 1 b 2", "SADD tags new", "RPUSH l x y"] {
        send(&url, text, WRITES).unwrap();
    }
    for (command, summary, value) in [
        ("HGETALL h", "Map, 2 fields", json!({"a": "1", "b": "2"})),
        ("SMEMBERS tags", "Set, 1 member", json!(["new"])),
        ("LRANGE l 0 -1", "Array, 2 items", json!(["x", "y"])),
        (
            "ZRANGE z 0 -1 WITHSCORES",
            "Array, 2 items",
            json!([["one", 1.0], ["two", 2.5]]),
        ),
        ("ZSCORE z two", "Double", json!(2.5)),
        (
            "XREAD STREAMS s 0",
            "Map, 1 field",
            json!({"s": [["1-0", ["a", "1"]]]}),
        ),
    ] {
        let result = send(&url, command, WRITES).unwrap();
        assert_eq!(result.protocol, 2, "{command}");
        assert_eq!(result.reply.summary(), summary, "{command}");
        assert_eq!(result.value(), value, "{command}");
    }
}

#[test]
fn given_an_old_server_that_cuts_a_password_short_when_it_refuses_then_no_part_of_it_shows() {
    let (_server, url) = old_fake(None);
    let secret = "s3cret-".repeat(40);
    for text in [
        format!("HELLO 3 AUTH default {secret}"),
        format!("ACL SETUSER app >{secret}"),
    ] {
        let error = send(&url, &text, WRITES).unwrap().failure().unwrap();
        assert!(
            error.message.starts_with("ERR unknown command"),
            "{error:?}"
        );
        assert!(!error.message.contains("s3cret"), "{}", error.message);
    }
}

#[test]
fn given_a_password_with_a_line_break_when_an_old_server_repeats_it_then_no_part_of_it_shows() {
    let (_server, url) = old_fake(None);
    for text in [
        r#"HELLO 3 AUTH default "first\r\nsecond" SETNAME me"#,
        r#"ACL SETUSER app ">first\nsecond" on"#,
    ] {
        let error = send(&url, text, WRITES).unwrap().failure().unwrap();
        assert!(error.message.contains("•••••"), "{error:?}");
        for part in ["first", "second"] {
            assert!(!error.message.contains(part), "{}", error.message);
        }
    }
}

/// `COMMAND` of Redis 5.0.14: each name and its flags.
const COMMANDS_5: &str = include_str!("commands-5.0.txt");
/// Flagged as writes for the `STORE` they may take; without it preman calls them reads.
const WRITES_WITH_STORE: [&str; 3] = ["sort", "georadius", "georadiusbymember"];

#[test]
fn given_the_commands_of_redis_5_when_classified_then_none_that_writes_is_a_read() {
    let access = |text: &str| classify(&parse(text).unwrap().as_written());
    let mut reads = 0;
    for line in COMMANDS_5.lines() {
        let (name, flags) = line.split_once(' ').unwrap_or((line, ""));
        let kept = flags
            .split(' ')
            .any(|flag| matches!(flag, "write" | "admin"));
        let read = access(name) == Access::Read;
        assert!(
            !(kept && read) || WRITES_WITH_STORE.contains(&name),
            "{name} is called a read"
        );
        reads += usize::from(read);
    }
    assert!(reads > 0);
    // Redis 5 lists no subcommands: these are the ones that change something, by its own `HELP`.
    for text in [
        "SORT k STORE d",
        "GEORADIUS k 1 1 1 km STORE d",
        "GEORADIUSBYMEMBER k m 1 km STOREDIST d",
        "CLIENT KILL a",
        "CLIENT PAUSE 1",
        "CLIENT REPLY OFF",
        "CLIENT UNBLOCK 1",
        "CLUSTER ADDSLOTS 1",
        "CLUSTER BUMPEPOCH",
        "CLUSTER DELSLOTS 1",
        "CLUSTER FAILOVER",
        "CLUSTER FLUSHSLOTS",
        "CLUSTER FORGET a",
        "CLUSTER MEET h 1",
        "CLUSTER REPLICATE a",
        "CLUSTER RESET",
        "CLUSTER SAVECONFIG",
        "CLUSTER SET-CONFIG-EPOCH 1",
        "CLUSTER SETSLOT 1 STABLE",
        "CONFIG RESETSTAT",
        "CONFIG REWRITE",
        "CONFIG SET a b",
        "LATENCY RESET",
        "MEMORY PURGE",
        "MODULE LOAD a",
        "MODULE UNLOAD a",
        "SCRIPT DEBUG YES",
        "SCRIPT FLUSH",
        "SCRIPT KILL",
        "SCRIPT LOAD a",
        "SLOWLOG RESET",
        "XGROUP CREATE s g 0",
        "XGROUP DELCONSUMER s g c",
        "XGROUP DESTROY s g",
        "XGROUP SETID s g 0",
    ] {
        assert_ne!(access(text), Access::Read, "{text}");
    }
}

#[test]
fn given_a_login_when_it_is_right_wrong_or_missing_then_the_server_decides() {
    let (server, plain) = fake(FakeRedisOptions {
        login: Some(("reader".into(), "s3cret".into())),
        ..FakeRedisOptions::default()
    });
    let with = |login: &str| plain.replace("redis://", &format!("redis://{login}@"));

    let result = send(&with("reader:s3cret"), "PING", Settings::default()).unwrap();
    assert_eq!(result.reply, Reply::Status("PONG".into()));
    assert_eq!(server.received()[0], "HELLO 3 AUTH reader s3cret");

    let refused = format!("the Redis server at {} refused the login", server.address());
    let wrong = send(&with("reader:nope"), "PING", Settings::default()).unwrap_err();
    assert_eq!(wrong.exit_code, Exit::Business);
    assert_eq!(wrong.message, refused);
    // The url has a login, so no advice on writing one.
    assert_eq!(
        wrong.details,
        ["WRONGPASS invalid username-password pair or user is disabled."]
    );
    assert!(!format!("{wrong:?}").contains("nope"));

    let missing = send(&plain, "PING", Settings::default()).unwrap_err();
    assert_eq!(missing.exit_code, Exit::Business);
    assert_eq!(missing.message, refused);
    assert!(missing.details[0].starts_with("NOAUTH"));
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
    let error = send(&url, "SET k 1", Settings::default()).unwrap_err();
    assert_eq!(error.exit_code, Exit::Business);
    assert_eq!(
        error.message,
        "SET changes data, and this request is read-only"
    );
    assert!(server.received().is_empty());

    let error = send(&url, "SUBSCRIBE news", WRITES).unwrap_err();
    assert_eq!(error.exit_code, Exit::Cli);
    assert!(server.received().is_empty());
}

#[test]
fn given_an_error_reply_when_run_then_it_is_the_result_and_the_failure() {
    let (_server, url) = fake(FakeRedisOptions::default());
    send(&url, "SET k text", WRITES).unwrap();
    let result = send(&url, "INCR k", WRITES).unwrap();
    let words = "ERR value is not an integer or out of range";
    assert_eq!(result.reply, Reply::Error(words.into()));
    let failure = result.failure().unwrap();
    assert_eq!(failure.exit_code, Exit::Business);
    assert_eq!(failure.message, words);
    assert!(failure.details.is_empty());
}

#[test]
fn given_an_error_inside_a_list_when_run_then_it_is_a_value_and_no_failure() {
    let (_server, url) = fake(FakeRedisOptions {
        canned: vec![("LRANGE k 0 1".into(), b"*2\r\n:1\r\n-ERR one\r\n".to_vec())],
        ..FakeRedisOptions::default()
    });
    let result = send(&url, "LRANGE k 0 1", Settings::default()).unwrap();
    assert!(result.failure().is_none());
    assert_eq!(result.value(), json!([1, {"error": "ERR one"}]));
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
fn given_a_reply_past_the_limit_when_run_then_its_start_is_kept_without_waiting_for_the_rest() {
    // The server says 1 GiB and sends 12 MiB of it: a client that waits for the end times out.
    let mut raw = format!("${}\r\n", 1024 * MIB).into_bytes();
    raw.resize(raw.len() + 12 * MIB, b'x');
    let (_server, url) = fake(FakeRedisOptions {
        canned: vec![("GET big".into(), raw)],
        ..FakeRedisOptions::default()
    });
    let result = send(&url, "GET big", WRITES).unwrap();
    let Reply::Bulk(kept) = &result.reply else {
        panic!("not text");
    };
    assert!(result.truncated);
    assert!(kept.len() <= preman_redis::MAX_REPLY_BYTES);
    assert!(kept.len() > preman_redis::MAX_REPLY_BYTES - 1024);
}

#[test]
fn given_a_command_that_is_not_answered_when_the_timeout_passes_then_the_error_names_it() {
    let (_server, url) = fake(FakeRedisOptions {
        stalled: vec!["KEYS".into()],
        ..FakeRedisOptions::default()
    });
    let settings = Settings {
        timeout_ms: 300,
        ..Settings::default()
    };
    let error = send(&url, "KEYS *", settings).unwrap_err();
    assert_eq!(error.exit_code, Exit::Transport);
    assert_eq!(error.message, "the request ran past its 300 ms timeout");
    assert_eq!(
        error.details[0],
        "the command was sent and may have run: KEYS *"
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
        &request(&url, "KEYS *", Settings::default()),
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
    let (server, url) = fake(FakeRedisOptions {
        // Half a reply, then the end: the fake closes after an answer to QUIT.
        canned: vec![("QUIT".into(), b"$9\r\nhal".to_vec())],
        ..FakeRedisOptions::default()
    });
    let error = send(&url, "QUIT", Settings::default()).unwrap_err();
    assert_eq!(error.exit_code, Exit::Transport);
    assert_eq!(
        error.message,
        format!("lost the connection to Redis 7.4.1 at {}", server.address())
    );
    assert!(error.details.last().unwrap().contains("QUIT"));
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
        format!("could not connect to Redis at 127.0.0.1:{port}")
    );
}

#[test]
fn given_a_tls_server_when_its_certificate_is_trusted_then_commands_run_over_it() {
    let (_server, url) = secure_fake("server");
    let mut request = request(&url, "PING", Settings::default());
    request.tls = trusting();
    let result = block_on(run(&request, never())).unwrap();
    assert_eq!(result.value(), json!("PONG"));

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
    assert_eq!(found.server, "Redis 5.0.14");
    assert_eq!(found.protocol, 2);
    assert_eq!(found.tls, None);
    assert_eq!(server.received(), ["HELLO 3", "INFO server"]);
}

#[test]
fn given_a_server_that_repeats_a_password_when_it_refuses_then_no_answer_holds_it() {
    const RULE: &str = "ACL SETUSER app >hunter2";
    let (_server, url) = fake(FakeRedisOptions {
        canned: vec![(
            RULE.into(),
            b"-ERR Error in ACL SETUSER modifier '>hunter2': Syntax error\r\n".to_vec(),
        )],
        ..FakeRedisOptions::default()
    });
    let result = send(&url, RULE, WRITES).unwrap();
    assert_eq!(
        result.failure().unwrap().message,
        "ERR Error in ACL SETUSER modifier '•••••': Syntax error"
    );
    assert!(!result.body().to_string().contains("hunter2"));
    assert!(!result.value().to_string().contains("hunter2"));
}

#[test]
fn given_a_server_that_repeats_the_login_when_it_refuses_then_the_error_masks_it() {
    let hello = "HELLO 3 AUTH app hunter2".to_owned();
    let echo = |code: &str| format!("-{code} refused `AUTH`, `app`, `hunter2`\r\n").into_bytes();
    for canned in [
        vec![(hello.clone(), echo("WRONGPASS"))],
        vec![(hello.clone(), echo("LOADING"))],
        vec![
            (hello.clone(), echo("ERR")),
            ("AUTH app hunter2".to_owned(), echo("WRONGPASS")),
        ],
    ] {
        let (server, _) = fake(FakeRedisOptions {
            canned,
            ..FakeRedisOptions::default()
        });
        let url = format!("redis://app:hunter2@{}", server.address());
        let error = send(&url, "PING", Settings::default()).unwrap_err();
        assert_eq!(error.exit_code, Exit::Business);
        let shown = format!("{error:?}");
        assert!(
            shown.contains("•••••") && !shown.contains("hunter2"),
            "{shown}"
        );
    }
}
