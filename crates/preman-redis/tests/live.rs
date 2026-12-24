//! Checks against a real server, ignored by default (record 138). The url comes from the
//! environment and the tests are skipped when it is unset. They write only keys under
//! `preman:live:`, and remove them:
//!
//! ```text
//! PREMAN_REDIS_URL=redis://127.0.0.1:6379
//! cargo test -p preman-redis --test live -- --ignored
//! ```

use std::collections::BTreeMap;
use std::future::pending;

use preman_redis::{
    Access, Command, RedisResult, Request, ResolvedUrl, Settings, classify, parse, probe, run,
};
use preman_tls::certs::TlsCertOptions;
use serde_json::{Value, json};

/// Commands the server keeps for administrators that only report: preman calls them reads.
const ADMIN_READS: [&str; 13] = [
    "module|list",
    "client|list",
    "cluster|replicas",
    "cluster|slaves",
    "cluster|count-failure-reports",
    "latency|doctor",
    "latency|histogram",
    "latency|history",
    "latency|graph",
    "latency|latest",
    "acl|dryrun",
    "slowlog|get",
    "slowlog|len",
];

const URL: &str = "PREMAN_REDIS_URL";
/// Flagged as writes for the `STORE` option they may take; without it preman calls them reads.
const WRITES_WITH_STORE: [&str; 3] = ["sort", "georadius", "georadiusbymember"];

fn block_on<T>(work: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(work)
}

fn command(text: &str) -> Command {
    parse(text).unwrap().as_written()
}

fn send(url: &str, text: &str) -> RedisResult {
    let request = Request {
        url: ResolvedUrl::literal(url),
        command: command(text),
        settings: Settings {
            mutations_enabled: true,
            ..Settings::default()
        },
        tls: TlsCertOptions::default(),
    };
    block_on(run(&request, Box::pin(pending()))).unwrap_or_else(|error| panic!("{text}: {error:?}"))
}

#[test]
#[ignore = "needs a server: see the module"]
fn given_a_live_server_when_every_kind_is_read_then_it_reads_as_written() {
    let Ok(url) = std::env::var(URL) else { return };
    let found = block_on(probe(
        &ResolvedUrl::literal(&url),
        &TlsCertOptions::default(),
        0,
        Box::pin(pending()),
    ));
    println!("{:?}", found.result.unwrap());

    const CLEAN: &str =
        "DEL preman:live:s preman:live:h preman:live:l preman:live:t preman:live:z preman:live:x";
    send(&url, CLEAN);
    for (text, expected) in [
        ("SET preman:live:s \"caf\\xc3\\xa9\"", json!("OK")),
        ("GET preman:live:s", json!("café")),
        ("GET preman:live:none", json!(null)),
        ("HSET preman:live:h a 1", json!(1)),
        ("RPUSH preman:live:l x y", json!(2)),
        ("LRANGE preman:live:l 0 -1", json!(["x", "y"])),
        ("HGETALL preman:live:h", json!({"a": "1"})),
        ("SADD preman:live:t m", json!(1)),
        ("SMEMBERS preman:live:t", json!(["m"])),
        ("ZADD preman:live:z 1 one 2.5 two", json!(2)),
        (
            "ZRANGE preman:live:z 0 -1 WITHSCORES",
            json!([["one", 1.0], ["two", 2.5]]),
        ),
        ("ZSCORE preman:live:z two", json!(2.5)),
        ("ZPOPMIN preman:live:z", json!(["one", 1.0])),
        ("ZPOPMIN preman:live:z 1", json!([["two", 2.5]])),
        ("ZADD preman:live:z INCR 3 one", json!(3.0)),
        ("XADD preman:live:x 1-0 a 1", json!("1-0")),
        (
            "XREAD STREAMS preman:live:x 0",
            json!({"preman:live:x": [["1-0", ["a", "1"]]]}),
        ),
        ("CONFIG GET databases", json!({"databases": "16"})),
        ("EVAL \"return\n1\" 0", json!(1)),
    ] {
        let result = send(&url, text);
        assert!(result.failure().is_none(), "{:?}", result.failure());
        assert_eq!(result.value(), expected, "{text}");
    }
    assert_eq!(send(&url, CLEAN).value(), 6);
}

/// Any node of a cluster with three masters, which announces addresses this machine can reach.
const CLUSTER_URL: &str = "PREMAN_REDIS_CLUSTER_URL";

#[test]
#[ignore = "needs a cluster: see CLUSTER_URL"]
fn given_a_live_cluster_when_one_node_is_named_then_the_keys_of_every_node_are_reached() {
    let Ok(url) = std::env::var(CLUSTER_URL) else {
        return;
    };
    // Their slots, 15495, 3300 and 7365, belong to the three masters of an evenly split cluster.
    for tag in ["a", "b", "c"] {
        let key = format!("preman:live:{{{tag}}}");
        for (text, expected) in [
            (format!("SET {key}:s {tag}"), json!("OK")),
            (format!("GET {key}:s"), json!(tag)),
            (format!("HSET {key}:h a 1"), json!(1)),
            (format!("HGETALL {key}:h"), json!({"a": "1"})),
            (
                format!("EVAL \"return redis.call('GET', KEYS[1])\" 1 {key}:s"),
                json!(tag),
            ),
            (format!("DEL {key}:s {key}:h"), json!(2)),
        ] {
            let result = send(&url, &text);
            assert!(result.failure().is_none(), "{:?}", result.failure());
            assert_eq!(result.value(), expected, "{text}");
        }
    }
}

/// The server must have been started with `rename-command HELLO ""` and without a password.
const NO_HELLO_URL: &str = "PREMAN_REDIS_NO_HELLO_URL";

#[test]
#[ignore = "needs a server: see NO_HELLO_URL"]
fn given_a_live_server_with_users_and_no_hello_when_the_default_user_logs_in_then_it_answers() {
    let Ok(url) = std::env::var(NO_HELLO_URL) else {
        return;
    };
    let url = url.replace("redis://", "redis://default:anything@");
    let result = send(&url, "PING");
    assert_eq!((result.protocol, result.value()), (2, json!("PONG")));
}

/// The server's own flags against preman's lists: nothing the server calls a write, or keeps for
/// administrators, may be a read here, whatever version it is.
#[test]
#[ignore = "needs a server: see the module"]
fn given_a_live_server_when_its_commands_are_classified_then_no_write_or_admin_command_is_called_a_read()
 {
    let Ok(url) = std::env::var(URL) else { return };
    let result = send(&url, "COMMAND");
    let mut wrong = Vec::new();
    let mut unknown = Vec::new();
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    walk(&result.value(), &mut |name, flags| {
        let text = name.replace('|', " ");
        let access = classify(&command(&text));
        *kinds.entry(format!("{access:?}")).or_default() += 1;
        let writes = flags.iter().any(|flag| flag == "write");
        if access == Access::Read && writes && !WRITES_WITH_STORE.contains(&name) {
            wrong.push(name.to_owned());
        }
        let admin = flags.iter().any(|flag| flag == "admin");
        if access == Access::Read && admin && !ADMIN_READS.contains(&name) {
            wrong.push(name.to_owned());
        }
        if access == Access::Unknown {
            unknown.push(name.to_owned());
        }
    });
    println!("{kinds:?}\nnot known: {unknown:?}");
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// Calls `each` with every command and subcommand `COMMAND` lists, and its flags.
fn walk(commands: &Value, each: &mut dyn FnMut(&str, &[Value])) {
    const NAME: usize = 0;
    const FLAGS: usize = 2;
    const SUBCOMMANDS: usize = 9;
    for entry in commands.as_array().into_iter().flatten() {
        if let (Some(name), Some(flags)) = (entry[NAME].as_str(), entry[FLAGS].as_array()) {
            each(name, flags);
        }
        walk(&entry[SUBCOMMANDS], each);
    }
}
