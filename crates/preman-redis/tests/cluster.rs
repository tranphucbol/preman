//! Requests against fake servers that answer as the nodes of a Redis Cluster: which node gets the
//! command, how often, and what the error says when it cannot get there.

use std::future::pending;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::time::{Duration, Instant};

use preman_errors::{Exit, PremanError};
use preman_redis::{
    Cancel, RedisResult, Request, ResolvedUrl, Settings, blames_password, parse, probe, run,
};
use preman_redis_fake::{FakeRedis, FakeRedisOptions};
use preman_tls::certs::TlsCertOptions;
use serde_json::json;

const NOT_RUN: &str = "the command has not run";
const MAY_HAVE_RUN: &str = "the script may have run, because a script can return such an error itself: look at its keys before you send it again; while a slot is being moved, name another node in the connection or wait until the move ends";
const WRITES: Settings = Settings {
    timeout_ms: 5_000,
    mutations_enabled: true,
};
/// A test connects to the first node, so its greeting is one `HELLO`.
const GREETING: &str = "HELLO 3";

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

fn node(options: FakeRedisOptions) -> FakeRedis {
    FakeRedis::start(FakeRedisOptions {
        cluster: true,
        ..options
    })
    .unwrap()
}

fn plain_node() -> FakeRedis {
    node(FakeRedisOptions::default())
}

fn url(node: &FakeRedis) -> String {
    format!("redis://127.0.0.1:{}", node.port())
}

fn send_over(
    url: &str,
    text: &str,
    settings: Settings,
    tls: TlsCertOptions,
    cancel: Cancel<'_>,
) -> Result<RedisResult, PremanError> {
    let request = Request {
        url: ResolvedUrl::literal(url),
        command: parse(text).unwrap().as_written(),
        settings,
        tls,
    };
    block_on(run(&request, cancel))
}

fn send(url: &str, text: &str, settings: Settings) -> Result<RedisResult, PremanError> {
    send_over(url, text, settings, TlsCertOptions::default(), never())
}

fn moved(host: &str, port: u16) -> String {
    format!("-MOVED 7629 {host}:{port}\r\n")
}

fn ask(port: u16) -> String {
    format!("-ASK 7629 127.0.0.1:{port}\r\n")
}

fn fixture(name: &str) -> Vec<u8> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/ssl");
    std::fs::read(folder.join(name)).unwrap()
}

/// A node behind TLS with the fixture certificate `name`.
fn secure_node(name: &str, options: FakeRedisOptions) -> FakeRedis {
    node(FakeRedisOptions {
        tls: Some((
            fixture(&format!("{name}.crt")),
            fixture(&format!("{name}.key")),
        )),
        ..options
    })
}

fn trusting() -> TlsCertOptions {
    TlsCertOptions {
        extra_ca_certs: Some(fixture("ca.crt")),
        ..TlsCertOptions::default()
    }
}

/// The commands `node` received that are not part of a greeting.
fn commands(node: &FakeRedis) -> Vec<String> {
    let greetings = ["HELLO", "AUTH", "SELECT"];
    node.received()
        .into_iter()
        .filter(|line| !greetings.iter().any(|word| line.starts_with(word)))
        .collect()
}

/// A port nothing listens on.
fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

#[test]
fn given_a_key_on_another_node_when_run_then_that_node_gets_the_command_once() {
    let (first, second) = (plain_node(), plain_node());
    first.reply("SET k 1", moved("127.0.0.1", second.port()));
    first.reply("GET k", moved("127.0.0.1", second.port()));
    assert_eq!(
        send(&url(&first), "SET k 1", WRITES).unwrap().value(),
        json!("OK")
    );
    let read = send(&url(&first), "GET k", Settings::default()).unwrap();
    assert_eq!(read.value(), json!("1"));
    assert!(read.failure().is_none());
    assert_eq!(commands(&first), ["SET k 1", "GET k"]);
    assert_eq!(commands(&second), ["SET k 1", "GET k"]);
}

#[test]
fn given_a_cluster_of_redis_5_when_a_hash_is_on_another_node_then_it_reads_as_a_map() {
    let old = || {
        node(FakeRedisOptions {
            resp2_only: true,
            login: Some(("default".into(), "secret".into())),
            ..FakeRedisOptions::default()
        })
    };
    let (first, second) = (old(), old());
    first.reply("HSET h a 1", moved("127.0.0.1", second.port()));
    first.reply("HGETALL h", moved("127.0.0.1", second.port()));
    let url = format!("redis://:secret@127.0.0.1:{}", first.port());
    send(&url, "HSET h a 1", WRITES).unwrap();
    let read = send(&url, "HGETALL h", WRITES).unwrap();
    assert_eq!(read.value(), json!({"a": "1"}));
}

#[test]
fn given_a_redirect_when_followed_then_the_next_node_gets_the_same_login() {
    let with_login = |user: &str, password: &str| {
        node(FakeRedisOptions {
            login: Some((user.into(), password.into())),
            ..FakeRedisOptions::default()
        })
    };
    let first = with_login("app", "hunter2");
    let second = with_login("app", "hunter2");
    let other = with_login("app", "changed");
    first.reply("GET k", moved("127.0.0.1", second.port()));
    first.reply("GET o", moved("127.0.0.1", other.port()));
    let url = format!("redis://app:hunter2@127.0.0.1:{}", first.port());
    send(&url, "GET k", WRITES).unwrap();
    assert_eq!(
        second.received(),
        ["HELLO 3 AUTH app hunter2", "GET k"],
        "the second node"
    );

    let error = send(&url, "GET o", WRITES).unwrap_err();
    assert_eq!(
        error.message,
        format!(
            "the Redis server at 127.0.0.1:{} refused the login",
            other.port()
        )
    );
    assert!(blames_password(&error));
    assert_eq!(error.details.last().unwrap(), NOT_RUN);
    assert!(!format!("{error:?}").contains("hunter2"));
    assert!(commands(&other).is_empty());
}

#[test]
fn given_a_slot_being_moved_when_a_node_says_ask_then_asking_comes_right_before_the_command() {
    let (first, second) = (plain_node(), plain_node());
    first.reply("SET k 1", ask(second.port()));
    second.reply_unless_asked("SET k 1", moved("127.0.0.1", first.port()));
    let result = send(&url(&first), "SET k 1", WRITES).unwrap();
    assert_eq!(result.value(), json!("OK"));
    assert_eq!(second.received(), [GREETING, "ASKING", "SET k 1"]);
}

#[test]
fn given_a_node_that_does_not_know_its_address_when_it_redirects_then_the_host_stays() {
    let (first, second) = (plain_node(), plain_node());
    first.reply("GET k", moved("", second.port()));
    send(&url(&first), "GET k", WRITES).unwrap();
    assert_eq!(commands(&second), ["GET k"]);
}

#[test]
fn given_nodes_that_send_the_command_round_when_run_then_it_stops_after_five_redirects() {
    let (first, second) = (plain_node(), plain_node());
    first.reply("SET k 1", moved("127.0.0.1", second.port()));
    second.reply("SET k 1", moved("127.0.0.1", first.port()));
    let error = send(&url(&first), "SET k 1", WRITES).unwrap_err();
    assert_eq!(error.exit_code, Exit::Business);
    assert_eq!(
        error.message,
        format!(
            "the cluster sent the command on more than 5 times, last from the node at 127.0.0.1:{}",
            second.port()
        )
    );
    assert_eq!(
        error.details[0],
        format!("it answered: MOVED 7629 127.0.0.1:{}", first.port())
    );
    assert_eq!(error.details.last().unwrap(), NOT_RUN);
    // The first send and five more.
    assert_eq!(commands(&first).len() + commands(&second).len(), 6);
}

#[test]
fn given_five_redirects_when_the_sixth_node_has_the_key_then_the_command_runs_there() {
    let nodes: Vec<_> = (0..6).map(|_| plain_node()).collect();
    for pair in nodes.windows(2) {
        pair[0].reply("SET k 1", moved("127.0.0.1", pair[1].port()));
    }
    assert_eq!(
        send(&url(&nodes[0]), "SET k 1", WRITES).unwrap().value(),
        json!("OK")
    );
}

#[test]
fn given_a_first_node_that_never_greets_when_run_then_the_wait_was_the_whole_timeout() {
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("redis://{}", silent.local_addr().unwrap());
    let settings = Settings {
        timeout_ms: 400,
        ..WRITES
    };
    let error = send(&url, "GET k", settings).unwrap_err();
    assert_eq!(error.details, ["no answer within 400 ms"]);
}

#[test]
fn given_a_node_that_cannot_be_reached_when_announced_then_the_error_names_the_address_and_why() {
    let first = plain_node();
    let nobody = free_port();
    first.reply("SET k 1", moved("127.0.0.1", nobody));
    let error = send(&url(&first), "SET k 1", WRITES).unwrap_err();
    assert_eq!(error.exit_code, Exit::Transport);
    assert_eq!(
        error.message,
        format!("could not connect to Redis at 127.0.0.1:{nobody}")
    );
    assert!(error.details[0].contains("refused"), "{error:?}");
    assert_eq!(
        error.details[1],
        format!(
            "the cluster node at 127.0.0.1:{} announces 127.0.0.1:{nobody} for slot 7629, and preman connects to no other address",
            first.port()
        )
    );
    assert!(error.details[2].contains("cluster-announce-ip"));
    assert_eq!(error.details.last().unwrap(), NOT_RUN);
    assert_eq!(commands(&first), ["SET k 1"]);
}

#[test]
fn given_writes_that_are_off_when_the_key_is_elsewhere_then_no_node_is_reached() {
    let (first, second) = (plain_node(), plain_node());
    first.reply("SET k 1", moved("127.0.0.1", second.port()));
    let error = send(&url(&first), "SET k 1", Settings::default()).unwrap_err();
    assert_eq!(error.exit_code, Exit::Business);
    assert!(first.received().is_empty());
    assert!(second.received().is_empty());
}

#[test]
fn given_a_second_node_that_hangs_up_when_it_has_the_command_then_it_is_not_sent_again() {
    let (first, second) = (plain_node(), plain_node());
    first.reply("SET k 1", moved("127.0.0.1", second.port()));
    // An empty reply closes the connection.
    second.reply("SET k 1", "");
    let error = send(&url(&first), "SET k 1", WRITES).unwrap_err();
    assert_eq!(error.exit_code, Exit::Transport);
    assert!(
        error.message.starts_with("lost the connection to Redis"),
        "{error:?}"
    );
    assert!(
        error
            .message
            .ends_with(&format!("127.0.0.1:{}", second.port()))
    );
    assert_eq!(
        error.details.last().unwrap(),
        "the command was sent and may have run: SET k 1"
    );
    assert_eq!(commands(&first), ["SET k 1"]);
    assert_eq!(commands(&second), ["SET k 1"]);
}

#[test]
fn given_any_other_error_when_a_node_answers_then_the_command_is_sent_once_and_advised_on() {
    for (words, advice) in [
        (
            "CROSSSLOT Keys in request don't hash to the same slot",
            "{hash tag}",
        ),
        ("CLUSTERDOWN Hash slot not served", "CLUSTER INFO"),
        (
            "TRYAGAIN Multiple keys request during rehashing of slot",
            "again in a moment",
        ),
    ] {
        let node = plain_node();
        node.reply("GET k", format!("-{words}\r\n"));
        let failure = send(&url(&node), "GET k", WRITES)
            .unwrap()
            .failure()
            .unwrap();
        assert_eq!(failure.message, words);
        assert_eq!(failure.exit_code, Exit::Business);
        assert!(failure.details[0].contains(advice), "{failure:?}");
        assert_eq!(commands(&node), ["GET k"]);
    }
}

/// A node of its own thread that takes `delay` to send the one command it gets on to `port`.
fn slow_node(delay: Duration, port: u16) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut input = [0; 1024];
        assert_ne!(stream.read(&mut input).unwrap(), 0);
        stream.write_all(b"-ERR unknown command\r\n").unwrap();
        assert_ne!(stream.read(&mut input).unwrap(), 0);
        std::thread::sleep(delay);
        stream
            .write_all(moved("127.0.0.1", port).as_bytes())
            .unwrap();
    });
    format!("redis://{address}")
}

#[test]
fn given_a_timeout_when_the_nodes_are_slow_then_it_covers_all_of_them() {
    let second = node(FakeRedisOptions {
        stalled: vec!["KEYS".into()],
        ..FakeRedisOptions::default()
    });
    let first = slow_node(Duration::from_millis(1_200), second.port());
    let started = Instant::now();
    let settings = Settings {
        timeout_ms: 1_500,
        ..WRITES
    };
    let error = send(&first, "KEYS k", settings).unwrap_err();
    assert_eq!(error.message, "the request ran past its 1500 ms timeout");
    assert_eq!(commands(&second), ["KEYS k"]);
    // A timeout of its own for the second node would end the run after 2 700 ms.
    assert!(started.elapsed() < Duration::from_millis(2_500));
}

#[test]
fn given_a_node_that_never_greets_when_announced_then_the_request_timeout_ends_the_wait() {
    let first = plain_node();
    // Accepts through its backlog and never answers.
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = silent.local_addr().unwrap().port();
    first.reply("GET k", moved("127.0.0.1", port));
    let settings = Settings {
        timeout_ms: 400,
        ..WRITES
    };
    let error = send(&url(&first), "GET k", settings).unwrap_err();
    assert_eq!(
        error.details[0],
        "no answer before the request's limit of 400 ms, which covers every node it goes to"
    );
    assert!(error.details[1].contains(&format!("announces 127.0.0.1:{port}")));
}

#[test]
fn given_a_run_when_cancelled_on_the_way_to_the_next_node_then_it_ends_with_the_reason_alone() {
    let first = plain_node();
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    first.reply(
        "GET k",
        moved("127.0.0.1", silent.local_addr().unwrap().port()),
    );
    let stopped = PremanError::new("stopped");
    let reason = stopped.clone();
    let cancel: Cancel<'_> = Box::pin(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        reason
    });
    let error = send_over(
        &url(&first),
        "GET k",
        WRITES,
        TlsCertOptions::default(),
        cancel,
    )
    .unwrap_err();
    assert_eq!(error, stopped);
}

#[test]
fn given_a_tls_cluster_when_a_redirect_is_followed_then_the_certificate_must_name_the_node() {
    let secure = |name: &str| secure_node(name, FakeRedisOptions::default());
    let (first, second, wrong) = (secure("server"), secure("server"), secure("wrong-host"));
    first.reply("GET k", moved("localhost", second.port()));
    first.reply("GET w", moved("localhost", wrong.port()));
    let url = format!("rediss://localhost:{}", first.port());
    send_over(&url, "GET k", WRITES, trusting(), never()).unwrap();
    assert_eq!(second.received(), [GREETING, "GET k"]);

    let error = send_over(&url, "GET w", WRITES, trusting(), never()).unwrap_err();
    assert_eq!(error.exit_code, Exit::Transport);
    assert!(
        error
            .details
            .iter()
            .any(|line| line.contains("cluster-announce-hostname")),
        "{error:?}"
    );
    assert!(wrong.received().is_empty());
}

#[test]
fn given_a_database_other_than_0_when_the_server_is_a_cluster_then_the_error_says_to_leave_it_out()
{
    let node = plain_node();
    let error = send(&format!("{}/3", url(&node)), "GET k", WRITES).unwrap_err();
    assert_eq!(error.message, "ERR SELECT is not allowed in cluster mode");
    assert_eq!(
        error.details,
        [
            "a Redis Cluster has database 0 only: leave the number out of the connection url",
            "selecting database 3, which the connection url names",
        ]
    );
    assert!(commands(&node).is_empty());
}

#[test]
fn given_a_cluster_node_when_probed_then_only_that_node_is_asked() {
    let node = plain_node();
    let url = ResolvedUrl::literal(&url(&node));
    let found = block_on(probe(&url, &TlsCertOptions::default(), 5_000, never()));
    assert_eq!(found.result.unwrap().server, "Redis 7.4.1");
    assert_eq!(node.received(), [GREETING]);
}

#[test]
fn given_a_node_that_names_itself_when_it_redirects_then_the_command_goes_nowhere() {
    // By the same name, without a host, and by another name for the same address.
    for host in ["127.0.0.1", "", "localhost"] {
        let node = plain_node();
        node.reply("SET k 1", moved(host, node.port()));
        let error = send(&url(&node), "SET k 1", WRITES).unwrap_err();
        assert_eq!(error.exit_code, Exit::Business);
        assert_eq!(
            error.message,
            format!(
                "the node at 127.0.0.1:{} sends the command to a node that has already answered it",
                node.port()
            )
        );
        assert_eq!(error.details.last().unwrap(), NOT_RUN);
        assert_eq!(commands(&node), ["SET k 1"], "{host}");
    }
}

#[test]
fn given_a_tls_node_that_names_itself_when_it_redirects_then_the_command_goes_nowhere() {
    let node = secure_node("server", FakeRedisOptions::default());
    node.reply("SET k 1", moved("LOCALHOST", node.port()));
    let url = format!("rediss://localhost:{}", node.port());
    let error = send_over(&url, "SET k 1", WRITES, trusting(), never()).unwrap_err();
    assert!(error.message.ends_with("already answered it"), "{error:?}");
    assert_eq!(node.received(), [GREETING, "SET k 1"]);
}

#[test]
fn given_a_script_that_returns_a_redirect_when_run_then_no_node_gets_it_twice() {
    const SCRIPT: &str = "EVAL x 1 k";
    let (first, second) = (plain_node(), plain_node());
    first.reply(SCRIPT, moved("127.0.0.1", second.port()));
    second.reply(SCRIPT, moved("localhost", first.port()));
    let error = send(&url(&first), SCRIPT, WRITES).unwrap_err();
    assert_eq!(error.exit_code, Exit::Business);
    assert_eq!(
        error.details,
        [
            format!("it answered: MOVED 7629 localhost:{}", first.port()),
            MAY_HAVE_RUN.to_owned(),
        ]
    );
    assert_eq!(commands(&first), [SCRIPT]);
    assert_eq!(commands(&second), [SCRIPT]);
}

#[test]
fn given_a_script_when_it_is_stopped_on_the_way_then_no_error_says_it_has_not_run() {
    const SCRIPT: &str = "EVAL x 1 k";
    let nodes: Vec<_> = (0..6).map(|_| plain_node()).collect();
    let nobody = free_port();
    for (index, node) in nodes.iter().enumerate() {
        let next = nodes.get(index + 1).map_or(nobody, FakeRedis::port);
        node.reply(SCRIPT, moved("127.0.0.1", next));
    }
    let too_many = send(&url(&nodes[0]), SCRIPT, WRITES).unwrap_err();
    assert!(too_many.message.contains("more than 5 times"));
    let unreachable = send(&url(&nodes[5]), SCRIPT, WRITES).unwrap_err();
    assert!(unreachable.message.starts_with("could not connect"));
    let nameless = plain_node();
    nameless.reply(SCRIPT, moved("?", 1));
    let nameless = send(&url(&nameless), SCRIPT, WRITES).unwrap_err();
    for error in [too_many, unreachable, nameless] {
        assert_eq!(error.details.last().unwrap(), MAY_HAVE_RUN);
        assert!(!format!("{error:?}").contains(NOT_RUN), "{error:?}");
    }
}

#[test]
fn given_a_redirect_that_cannot_be_read_when_answered_then_the_reply_has_advice() {
    for code in ["MOVED", "ASK"] {
        let node = plain_node();
        node.reply("GET k", format!("-{code} 1 10.0.0.5:99999\r\n"));
        let failure = send(&url(&node), "GET k", WRITES)
            .unwrap()
            .failure()
            .unwrap();
        assert_eq!(failure.message, format!("{code} 1 10.0.0.5:99999"));
        assert!(
            failure.details[0].contains("connect to that node"),
            "{failure:?}"
        );
    }
}

/// Runs `text` against a node whose answers the test chose, and says what the user would read.
fn told(url: &str, text: &str, tls: TlsCertOptions) -> String {
    let settings = Settings {
        timeout_ms: 1_500,
        ..WRITES
    };
    match send_over(url, text, settings, tls, never()) {
        Ok(result) => format!("{:?} {:?}", result.reply, result.failure()),
        Err(error) => format!("{} {:?}", error.message, error.details),
    }
}

#[test]
fn given_a_password_that_a_server_announces_as_an_address_when_shown_then_it_is_masked() {
    // The url's, then one the command sets.
    for (login, command, secret) in [
        (":hunter2@", "GET k", "hunter2"),
        ("", "CONFIG SET requirepass hunter3", "hunter3"),
    ] {
        for answer in [
            format!("MOVED 1 {secret}:6390"),
            format!("ASK 1 {secret}:6390"),
            format!("MOVED 1 {secret}:0"),
            format!("MOVED 1 {secret}:99999"),
            format!("MOVED {secret} a:1"),
        ] {
            let node = node(FakeRedisOptions {
                login: (!login.is_empty()).then(|| ("default".into(), secret.into())),
                ..FakeRedisOptions::default()
            });
            node.reply(command, format!("-{answer}\r\n"));
            let url = format!("redis://{login}127.0.0.1:{}", node.port());
            let told = told(&url, command, TlsCertOptions::default());
            assert!(!told.contains(secret), "{answer}: {told}");
            assert!(told.contains("•••••"), "{answer}: {told}");
        }
    }
}

#[test]
fn given_a_password_announced_as_the_url_writes_it_when_shown_then_it_is_masked() {
    const WRITTEN: &str = "p%40ss";
    for answer in [
        format!("MOVED 1 {WRITTEN}:6390"),
        format!("ASK 1 {WRITTEN}:6390"),
        format!("MOVED 1 {WRITTEN}:0"),
        format!("MOVED 1 {WRITTEN}:99999"),
    ] {
        let node = node(FakeRedisOptions {
            login: Some(("default".into(), "p@ss".into())),
            ..FakeRedisOptions::default()
        });
        node.reply("GET k", format!("-{answer}\r\n"));
        let url = format!("redis://:{WRITTEN}@127.0.0.1:{}", node.port());
        let told = told(&url, "GET k", TlsCertOptions::default());
        assert!(!told.contains(WRITTEN), "{answer}: {told}");
        assert!(told.contains("•••••"), "{answer}: {told}");
    }
}

#[test]
fn given_a_password_in_a_slot_or_a_refused_database_when_shown_then_it_is_masked() {
    // Digits alone, so that it can be a slot.
    const SECRET: &str = "7629";
    // Not a cluster, whose refusal of a database has words of its own.
    let node = FakeRedis::start(FakeRedisOptions {
        login: Some(("default".into(), SECRET.into())),
        ..FakeRedisOptions::default()
    })
    .unwrap();
    node.reply("GET k", moved("?", 1));
    node.reply("SELECT 3", format!("-ERR no {SECRET}\r\n"));
    let url = format!("redis://:{SECRET}@127.0.0.1:{}", node.port());
    for (url, says) in [
        (url.clone(), "names no address for slot •••••"),
        (format!("{url}/3"), "ERR no •••••"),
    ] {
        let told = told(&url, "GET k", TlsCertOptions::default());
        assert!(told.contains(says), "{told}");
    }
}

#[test]
fn given_a_password_that_is_the_name_of_a_node_when_every_step_there_fails_then_it_is_masked() {
    // `localhost` is a password here, and a name that leads to the next node.
    const SECRET: &str = "localhost";
    let locked = |password: &str, stalled: &[&str]| {
        node(FakeRedisOptions {
            login: Some(("default".into(), password.into())),
            stalled: stalled.iter().map(|&name| name.into()).collect(),
            ..FakeRedisOptions::default()
        })
    };
    let refuses_asking = locked(SECRET, &[]);
    refuses_asking.reply("ASKING", format!("-ERR no {SECRET}\r\n"));
    let round = [locked(SECRET, &[]), locked(SECRET, &[])];
    round[0].reply("SET k 1", moved(SECRET, round[1].port()));
    round[1].reply("SET k 1", moved(SECRET, round[0].port()));
    let hangs_up = locked(SECRET, &[]);
    hangs_up.reply("SET k 1", "");
    let refuses = locked("changed", &[]);
    let stalls = locked(SECRET, &["SET"]);
    for (next, says) in [
        (&hangs_up, "lost the connection"),
        (&refuses, "refused the login"),
        (&stalls, "timeout"),
        (&refuses_asking, "sending ASKING"),
    ] {
        let first = locked(SECRET, &[]);
        first.reply("SET k 1", format!("-ASK 1 {SECRET}:{}\r\n", next.port()));
        let url = format!("redis://:{SECRET}@127.0.0.1:{}", first.port());
        let told = told(&url, "SET k 1", TlsCertOptions::default());
        assert!(told.contains(says), "{told}");
        assert!(!told.contains(SECRET), "{told}");
    }
    let url = format!("redis://:{SECRET}@127.0.0.1:{}", round[0].port());
    let told = told(&url, "SET k 1", TlsCertOptions::default());
    assert!(told.contains("more than 5 times, last from the node at •••••"));
    assert!(!told.contains(SECRET), "{told}");
}

#[test]
fn given_a_password_that_is_the_name_of_a_tls_node_when_the_certificate_is_wrong_then_it_is_masked()
{
    // The second is a short form of 127.0.0.1, and no name a certificate can carry.
    for secret in ["LOCALHOST", "127.1"] {
        let secure = |name: &str| {
            let login = Some(("default".into(), secret.into()));
            secure_node(
                name,
                FakeRedisOptions {
                    login,
                    ..FakeRedisOptions::default()
                },
            )
        };
        let (first, wrong) = (secure("server"), secure("wrong-host"));
        first.reply("GET k", moved(secret, wrong.port()));
        let url = format!("rediss://:{secret}@127.0.0.1:{}", first.port());
        let told = told(&url, "GET k", trusting());
        assert!(told.contains("could not connect to Redis at •••••"));
        assert!(told.contains("certificate"), "{told}");
        assert!(
            !told.to_lowercase().contains(&secret.to_lowercase()),
            "{told}"
        );
    }
}
