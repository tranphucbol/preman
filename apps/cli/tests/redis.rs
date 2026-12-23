//! `preman run` on a redis-request: the built binary against a copy of `tests/fixtures/redis-ws`
//! and the in-process fake server (record 138).

use std::path::Path;
use std::process::{Command, Output};

use preman_redis_fake::{FakeRedis, FakeRedisOptions};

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

struct Shop {
    dir: tempfile::TempDir,
    server: FakeRedis,
}

impl Shop {
    fn start() -> Self {
        Self::on(FakeRedisOptions::default())
    }

    fn on(server: FakeRedisOptions) -> Self {
        let dir = tempfile::tempdir().expect("a temp dir");
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/redis-ws");
        copy(&fixture, &dir.path().join("ws"));
        let server = FakeRedis::start(server).expect("the fake server");
        Self { dir, server }
    }

    fn preman(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_preman"))
            .args(args)
            .args(["-e", "local", "--var"])
            .arg(format!("redisAddress={}", self.server.address()))
            .current_dir(self.dir.path().join("ws"))
            .env("PREMAN_PROFILE_DIR", self.dir.path().join("profile"))
            .env("NO_COLOR", "1")
            .env_remove("FORCE_COLOR")
            .output()
            .expect("run preman")
    }
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn given_a_hash_when_run_then_its_fields_print_one_to_a_line_and_exit_0() {
    let shop = Shop::start();

    let saved = shop.preman(&["run", "shop/Save Order"]);
    let read = shop.preman(&["run", "shop/Order Fields"]);

    let printed = stdout(&saved);
    assert_eq!(saved.status.code(), Some(0), "{printed}");
    assert!(printed.contains("✓ OK Integer"), "{printed}");
    let printed = stdout(&read);
    assert_eq!(read.status.code(), Some(0), "{printed}");
    for line in [
        "shop/Order Fields  →  REDIS cache",
        "Redis 7.4.1 at redis://",
        "✓ OK Map, 2 fields",
        "status  paid",
        "note    gift wrap, \"fragile\"",
        "1 test · 1 passed",
    ] {
        assert!(printed.contains(line), "no {line:?} in\n{printed}");
    }
}

#[test]
fn given_a_server_before_redis_6_when_a_hash_is_read_then_it_prints_and_tests_the_same() {
    let shop = Shop::on(FakeRedisOptions {
        resp2_only: true,
        ..FakeRedisOptions::default()
    });
    shop.preman(&["run", "shop/Save Order"]);

    let printed = stdout(&shop.preman(&["run", "shop/Order Fields"]));

    for line in ["✓ OK Map, 2 fields", "status  paid", "1 test · 1 passed"] {
        assert!(printed.contains(line), "no {line:?} in\n{printed}");
    }
}

#[test]
fn given_json_when_run_then_the_report_holds_the_command_and_the_typed_reply() {
    let shop = Shop::start();
    shop.preman(&["run", "shop/Save Order"]);

    let output = shop.preman(&["run", "shop/Order Fields", "--json"]);

    let report: serde_json::Value = serde_json::from_slice(&output.stdout).expect("a JSON report");
    assert_eq!(report["protocol"], "redis");
    assert_eq!(report["ok"], true);
    assert_eq!(report["command"], "HGETALL order:1001");
    assert_eq!(report["result"]["reply"]["type"], "map");
}

#[test]
fn given_a_write_the_file_does_not_allow_when_run_then_exit_3_names_the_setting() {
    let shop = Shop::start();

    let output = shop.preman(&["run", "shop/Drop Order"]);

    let printed = stdout(&output);
    assert_eq!(output.status.code(), Some(3), "{printed}");
    assert!(
        printed.contains("DEL changes data, and this request is read-only"),
        "{printed}"
    );
    assert!(
        printed.contains("set settings.mutationsEnabled to true to send it"),
        "{printed}"
    );
    assert!(shop.server.received().is_empty());
}
