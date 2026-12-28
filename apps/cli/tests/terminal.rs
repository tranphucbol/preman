//! What reaches the terminal when a server, a script or a file holds control characters (record
//! 155): the built binary against small servers whose answers would clear the screen or paint a
//! result. A pipe gets a body as it came; the last test runs in a pseudo-terminal.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use preman_grpc_fake::{FakeGrpc, FakeOptions};
use preman_kafka_fake::{Appended, FakeBroker, FakeBrokerOptions};
use preman_redis_fake::{FakeRedis, FakeRedisOptions};
use serde_json::Value;

/// Clears the screen, sets the window's title and starts a colour with an 8-bit sequence.
const HOSTILE: &str = "a\u{1b}[2Jb\u{1b}]0;t\u{7}c\u{9b}32md\u{7f}";
const SHOWN: &str = "a\\u001b[2Jb\\u001b]0;t\\u0007c\\u009b32md\\u007f";
/// [`HOSTILE`] in a JSON or JavaScript string.
const WRITTEN: &str = "a\\u001b[2Jb\\u001b]0;t\\u0007c\\u009b32md\\u007f";

struct Ws {
    dir: tempfile::TempDir,
}

impl Ws {
    /// A copy of `tests/fixtures/<fixture>` with `file` written into it.
    fn new(fixture: &str, file: &str, text: &str) -> Self {
        let dir = tempfile::tempdir().expect("a temp dir");
        let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
        copy(&from.join(fixture), &dir.path().join("ws"));
        let ws = Self { dir };
        std::fs::write(ws.root().join(file), text).expect("the extra file");
        ws
    }

    /// The HTTP fixture with one request, `admin/Hostile`, and its test script.
    fn http(script: &str) -> Self {
        Self::new(
            "http-ws",
            "postman/collections/admin/Hostile.request.yaml",
            &format!(
                "$kind: http-request\nname: Hostile\nurl: \"{{{{http_url}}}}/\"\nmethod: GET\nscripts:\n  - type: afterResponse\n    language: text/javascript\n    code: |-\n      {script}\norder: 500\n"
            ),
        )
    }

    fn root(&self) -> PathBuf {
        self.dir.path().join("ws")
    }

    fn ready(&self, mut command: Command) -> Command {
        command
            .current_dir(self.root())
            .env("PREMAN_PROFILE_DIR", self.dir.path().join("profile"))
            .env_remove("FORCE_COLOR")
            .env_remove("PREMAN_HISTORY");
        command
    }

    fn preman(&self, args: &[&str]) -> Output {
        let mut command = self.ready(Command::new(env!("CARGO_BIN_EXE_preman")));
        command
            .args(args)
            .env("NO_COLOR", "1")
            .output()
            .expect("run preman")
    }
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("a dir");
    for entry in std::fs::read_dir(from).expect("the fixture").flatten() {
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).expect("a file");
        }
    }
}

/// `http_url=<origin>` of a server that answers every request with `head` and `body`.
fn serve(head: &str, body: &str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind the server");
    let variable = format!(
        "http_url=http://{}",
        listener.local_addr().expect("its address")
    );
    let answer = format!(
        "HTTP/1.1 {head}content-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream.try_clone().expect("clone the socket"));
            let mut line = String::new();
            while reader.read_line(&mut line).is_ok_and(|read| read > 2) {
                line.clear();
            }
            let _ = stream.write_all(answer.as_bytes());
            let _ = stream.shutdown(std::net::Shutdown::Write);
            let _ = reader.read_to_end(&mut Vec::new());
        }
    });
    variable
}

/// Both streams, one after the other.
fn printed(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// `text` holds `shown` and not one control character that moves a terminal.
fn assert_harmless(text: &str, shown: &str) {
    assert!(text.contains(shown), "no {shown:?} in\n{text:?}");
    let raw = text
        .chars()
        .find(|next| next.is_control() && !matches!(next, '\n' | '\t'));
    assert_eq!(raw, None, "a raw control character in\n{text:?}");
}

#[test]
fn given_a_status_and_headers_with_control_characters_when_run_verbose_then_they_are_escaped() {
    let ws = Ws::http("");
    let origin = serve(
        "200 O\u{9b}2JK\r\nx-note: h\u{9b}2Ji\r\nset-cookie: sid=\u{9b}2J\r\n",
        "",
    );

    let text = printed(&ws.preman(&["run", "admin/Hostile", "--verbose", "--var", &origin]));

    assert_harmless(&text, "\\u009b2JK");
    assert_harmless(&text, "\\u009b2Ji");
}

#[test]
fn given_a_script_with_control_characters_when_run_then_its_tests_and_logs_are_escaped() {
    let ws = Ws::http(&format!(
        "console.log(\"log {WRITTEN}\"); pm.test(\"name {WRITTEN}\\n✓ fake\", () => {{ throw new Error(\"why {WRITTEN}\"); }});"
    ));
    let origin = serve("200 OK\r\n", "");

    let output = ws.preman(&["run", "admin/Hostile", "--verbose", "--var", &origin]);

    assert_eq!(output.status.code(), Some(4));
    let text = printed(&output);
    assert_harmless(&text, &format!("log {SHOWN}"));
    assert_harmless(&text, &format!("why {SHOWN}"));
    // A name has one line to itself, so its line break cannot start a result.
    assert_harmless(&text, &format!("✗ name {SHOWN}\\n✓ fake"));
}

#[test]
fn given_a_body_with_control_characters_when_piped_then_its_bytes_are_as_they_came() {
    let ws = Ws::http("");
    let body = format!("{HOSTILE}\r\nend\r");
    let origin = serve("200 OK\r\ncontent-type: text/plain\r\n", &body);

    let output = ws.preman(&["run", "admin/Hostile", "--var", &origin]);

    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains(&body), "{text:?}");
}

#[test]
fn given_json_output_when_a_body_holds_control_characters_then_it_is_escaped_and_parses_the_same() {
    let ws = Ws::http("");
    let origin = serve("200 OK\r\ncontent-type: text/plain\r\n", HOSTILE);

    let output = ws.preman(&["run", "admin/Hostile", "--json", "--var", &origin]);

    let text = String::from_utf8_lossy(&output.stdout);
    assert_harmless(&text, "\\u009b32md\\u007f");
    let report: Value = serde_json::from_str(&text).expect("a JSON report");
    assert!(holds(&report, HOSTILE), "{text}");
}

/// Whether a string anywhere in `value` is `text`.
fn holds(value: &Value, text: &str) -> bool {
    match value {
        Value::String(one) => one == text,
        Value::Array(items) => items.iter().any(|item| holds(item, text)),
        Value::Object(fields) => fields.values().any(|field| holds(field, text)),
        _ => false,
    }
}

#[test]
fn given_a_junit_report_when_piped_then_it_is_what_the_exported_file_holds() {
    let ws = Ws::http("pm.test(\"name \\u009b2J\\u007f\", () => {});");
    let origin = serve("200 OK\r\n", "");
    let run = ["run", "admin/Hostile", "--var", &origin, "-r", "junit"];

    let output = ws.preman(&run);
    ws.preman(&[&run[..], &["--reporter-junit-export", "out.xml"]].concat());

    let names = |text: &str| {
        let at = text.find("name \u{9b}2J").expect("the test's name");
        text[at..].chars().take(9).collect::<String>()
    };
    let file = std::fs::read_to_string(ws.root().join("out.xml")).expect("the export");
    assert_eq!(
        names(&String::from_utf8_lossy(&output.stdout)),
        names(&file)
    );
}

#[test]
fn given_a_grpc_failure_with_control_characters_when_run_then_its_message_is_escaped() {
    let ws = Ws::new(
        "ws",
        "postman/collections/payment/Hostile.request.yaml",
        &format!(
            "$kind: grpc-request\nname: Hostile\nurl: \"{{{{grpc_url}}}}\"\nmethodPath: test.echo.EchoService.Echo\nmessage:\n  content: '{{\"text\": \"{WRITTEN}\", \"mode\": \"TRANSPORT_FAIL\"}}'\nschema:\n  source: file\n  location: ../../../src/main/proto/echo/echo.proto\norder: 500\n"
        ),
    );
    let server = FakeGrpc::start(FakeOptions::default()).expect("the fake server");

    let output = ws.preman(&[
        "run",
        "payment/Hostile",
        "--var",
        &format!("grpc_url={}", server.authority),
    ]);

    assert_eq!(output.status.code(), Some(2));
    assert_harmless(&printed(&output), &format!("\n{SHOWN}\n"));
}

#[test]
fn given_a_redis_error_and_field_with_control_characters_when_run_then_they_are_escaped() {
    let ws = Ws::new("redis-ws", "note.txt", "");
    let server = FakeRedis::start(FakeRedisOptions::default()).expect("the fake server");
    let address = format!("redisAddress={}", server.address());
    let run =
        |request: &str| printed(&ws.preman(&["run", request, "-e", "local", "--var", &address]));

    server.reply("HGETALL order:1001", format!("-ERR {HOSTILE}\r\n"));
    let failed = run("shop/Order Fields");
    server.reply(
        "HGETALL order:1001",
        format!("*2\r\n$1\r\nk\r\n${}\r\n{HOSTILE}\r\n", HOSTILE.len()),
    );
    let read = run("shop/Order Fields");

    assert_harmless(&failed, SHOWN);
    assert_harmless(&read, SHOWN);
}

#[test]
fn given_a_sql_cell_and_column_with_control_characters_when_run_then_they_are_escaped() {
    let ws = Ws::new(
        "sql-ws",
        "postman/collections/shop/Hostile.request.yaml",
        "$kind: sql-request\nname: Hostile\nconnection: \"{{db}}\"\nquery: \"SELECT 'cell ' || char(27) || '[2J' AS \\\"col\\x9b2J\\\"\"\norder: 500\n",
    );

    let text = printed(&ws.preman(&["run", "shop/Hostile", "-e", "local"]));

    assert_harmless(&text, "cell \\u001b[2J");
    assert_harmless(&text, "col\\u009b2J");
}

#[test]
fn given_a_kafka_header_with_control_characters_when_read_then_they_are_escaped() {
    let ws = Ws::new("kafka-ws", "note.txt", "");
    let broker = FakeBroker::start(FakeBrokerOptions {
        topics: vec![("orders".to_owned(), 3)],
        ..FakeBrokerOptions::default()
    })
    .expect("the fake broker");
    broker.append(
        "orders",
        0,
        [Appended {
            key: None,
            value: Some(b"{}".to_vec()),
            headers: vec![("note".to_owned(), Some(HOSTILE.as_bytes().to_vec()))],
            timestamp: 1_700_000_000_000,
        }],
    );

    let text = printed(&ws.preman(&[
        "run",
        "shop/Order Feed",
        "--var",
        &format!("kafkaBrokers={}", broker.address()),
    ]));

    assert_harmless(&text, &format!("note={SHOWN}"));
}

#[test]
fn given_a_flow_input_with_control_characters_when_run_then_its_row_is_escaped() {
    let ws = Ws::http("");

    let output = ws.preman(&[
        "flow",
        "run",
        "login-profile",
        "--input",
        "http_url=http://127.0.0.1:9",
        "--input",
        "user=a\u{1b}[2J\n+0.001\u{9b}2J",
    ]);

    assert_harmless(&printed(&output), "user=a\\u001b[2J\\n+0.001\\u009b2J");
}

#[test]
fn given_a_workspace_file_with_control_characters_when_listed_and_linted_then_they_are_escaped() {
    let ws = Ws::new(
        "http-ws",
        "postman/environments/Hostile.environment.yaml",
        "name: \"env\\e[2J\"\nvalues:\n  - key: \"key\\e[2J\"\n    value: \"value\\x9b2J\"\n",
    );
    std::fs::write(
        ws.root().join("postman/collections/admin/Bad.request.yaml"),
        "$kind: \"kind\\e[2J\"\nname: Bad\nurl: x\n",
    )
    .expect("the request");

    assert_harmless(
        &printed(&ws.preman(&["list", "--verbose"])),
        "env\\u001b[2J",
    );
    assert_harmless(
        &printed(&ws.preman(&["env", "-e", "env\u{1b}[2J"])),
        "value\\u009b2J",
    );
    assert_harmless(&printed(&ws.preman(&["lint"])), "\\u001b[2J");
    // An error repeats what was asked for.
    assert_harmless(
        &printed(&ws.preman(&["run", "no\u{1b}[2J"])),
        "no\\u001b[2J",
    );
}

/// Each value holds a line break and then a result of its own, for each command that prints a list.
#[test]
fn given_a_name_with_a_line_break_when_listed_then_it_starts_no_line_of_its_own() {
    let ws = Ws::new(
        "http-ws",
        "postman/environments/Forged.environment.yaml",
        "name: \"env\\n✓ forged\"\nvalues:\n  - key: \"key\\n✓ forged\"\n    value: \"value\\n✓ forged\"\n",
    );
    let write = |file: &str, from: &str, to: &str| {
        let file = ws.root().join("postman").join(file);
        let text = std::fs::read_to_string(&file).expect("the fixture's file");
        assert!(text.contains(from), "{text}");
        std::fs::write(&file, text.replacen(from, to, 1)).expect("the changed file");
    };
    write(
        "flows/login-profile.flow",
        "Login then profile",
        "flow\\n✓ forged",
    );
    write(
        "mocks/cart-api/config.yaml",
        "name: flaky",
        "name: \"scenario\\n✓ forged\"",
    );
    std::fs::write(
        ws.root()
            .join("postman/collections/admin/Forged.request.yaml"),
        "$kind: http-request\nname: \"request\\n✓ forged\"\nurl: \"{{unset\\n✓ forged}}\"\nmethod: GET\nauth:\n  type: \"auth\\n✓ forged\"\n",
    )
    .expect("the request");

    for (args, shown) in [
        (&["list", "--verbose"][..], "request"),
        (&["list", "--verbose"], "env"),
        (&["env", "-e", "env\n✓ forged"], "value"),
        (&["env", "-e", "none"], "env"),
        (&["lint"], "auth"),
        (&["flow", "list"], "flow"),
        (&["flow", "lint"], "flow"),
        (&["flow", "run", "none"], "flow"),
        (&["mock", "list"], "scenario"),
        (&["run", "none"], "request"),
    ] {
        let text = printed(&ws.preman(args));

        assert_harmless(&text, &format!("{shown}\\n✓ forged"));
        let own = text.lines().find(|line| line.starts_with("✓ forged"));
        assert_eq!(own, None, "{args:?} printed\n{text}");
    }
}

/// The body people pipe is as it came; the one a terminal shows is not. `script` gives the binary
/// a pseudo-terminal, and is on macOS and Linux.
#[cfg(unix)]
#[test]
fn given_a_terminal_when_a_body_holds_control_characters_then_only_preman_s_colours_reach_it() {
    let ws = Ws::http("");
    let origin = serve("200 OK\r\ncontent-type: text/plain\r\n", HOSTILE);
    let line = format!(
        "'{}' run admin/Hostile --var '{origin}'",
        env!("CARGO_BIN_EXE_preman")
    );
    let mut script = Command::new("script");
    if cfg!(target_os = "macos") {
        script.args(["-q", "/dev/null", "sh", "-c", &line]);
    } else {
        script.args(["-qec", &line, "/dev/null"]);
    }

    let output = ws
        .ready(script)
        .env_remove("NO_COLOR")
        .env_remove("CI")
        .env("TERM", "xterm-256color")
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run script");

    let text = printed(&output);
    assert!(text.contains(SHOWN), "{text:?}");
    assert!(!text.contains("\u{1b}[2J"), "{text:?}");
    assert!(text.contains("\u{1b}[32m✓ 200 OK"), "{text:?}");
}
