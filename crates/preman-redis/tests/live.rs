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

use preman_redis::{Access, Batch, Command, RedisResult, Settings, classify, parse, probe, run};
use preman_tls::certs::TlsCertOptions;
use serde_json::{Value, json};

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

fn command(text: &str) -> Vec<Command> {
    let mut resolve = |token: &str| panic!("{token} in a test's commands");
    parse(text)
        .unwrap()
        .iter()
        .map(|line| line.bind(&mut resolve).unwrap())
        .collect()
}

fn send(url: &str, text: &str) -> RedisResult {
    let batch = Batch {
        url: url.to_owned(),
        commands: command(text),
        settings: Settings {
            mutations_enabled: true,
            ..Settings::default()
        },
        tls: TlsCertOptions::default(),
    };
    block_on(run(&batch, Box::pin(pending()))).unwrap_or_else(|error| panic!("{text}: {error:?}"))
}

#[test]
#[ignore = "needs a server: see the module"]
fn given_a_live_server_when_every_kind_is_read_then_it_reads_as_written() {
    let Ok(url) = std::env::var(URL) else { return };
    let found = block_on(probe(
        &url,
        &TlsCertOptions::default(),
        0,
        Box::pin(pending()),
    ));
    println!("{:?}", found.result.unwrap());

    let result = send(
        &url,
        "DEL preman:live:s preman:live:h preman:live:l preman:live:n\n\
         SET preman:live:s \"caf\\xc3\\xa9\"\nGET preman:live:s\n\
         HSET preman:live:h a 1\nHGETALL preman:live:h\n\
         RPUSH preman:live:l x y\nLRANGE preman:live:l 0 -1\n\
         MULTI\nINCR preman:live:n\nGET preman:live:none\nEXEC\n\
         DEL preman:live:s preman:live:h preman:live:l preman:live:n",
    );
    assert!(result.failure().is_none(), "{:?}", result.failure());
    let records = result.records();
    assert_eq!(records[2], "café");
    let hash = if result.protocol == 3 {
        json!({"a": "1"})
    } else {
        json!(["a", "1"])
    };
    assert_eq!(records[4], hash);
    assert_eq!(records[6], json!(["x", "y"]));
    assert_eq!(records[10], json!([1, null]));
    assert_eq!(records[11], 4);
}

/// The server's own flags against preman's lists: nothing the server calls a write may be a read
/// here, whatever version it is.
#[test]
#[ignore = "needs a server: see the module"]
fn given_a_live_server_when_its_commands_are_classified_then_no_write_is_called_a_read() {
    let Ok(url) = std::env::var(URL) else { return };
    let result = send(&url, "COMMAND");
    let mut wrong = Vec::new();
    let mut admin = Vec::new();
    let mut unknown = Vec::new();
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    walk(&result.records()[0], &mut |name, flags| {
        let text = name.replace('|', " ");
        let access = classify(&command(&text)[0]);
        *kinds.entry(format!("{access:?}")).or_default() += 1;
        let writes = flags.iter().any(|flag| flag == "write");
        if access == Access::Read && writes && !WRITES_WITH_STORE.contains(&name) {
            wrong.push(name.to_owned());
        }
        if access == Access::Read && flags.iter().any(|flag| flag == "admin") {
            admin.push(name.to_owned());
        }
        if access == Access::Unknown {
            unknown.push(name.to_owned());
        }
    });
    println!("{kinds:?}\nnot known: {unknown:?}\nadmin, called a read: {admin:?}");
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
