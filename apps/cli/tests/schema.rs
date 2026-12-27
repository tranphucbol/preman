//! `preman schema` (record 151): the built binary, in a folder that is no workspace.

use std::process::{Command, Output};

use preman_schema::FILE_TYPES;
use serde_json::Value;

fn run(args: &[&str]) -> Output {
    let outside = tempfile::tempdir().expect("a temp dir");
    Command::new(env!("CARGO_BIN_EXE_preman"))
        .arg("schema")
        .args(args)
        .current_dir(outside.path())
        // `CI` turns colour on, and this is what a pipe gets.
        .env_remove("CI")
        .env_remove("FORCE_COLOR")
        .env_remove("NO_COLOR")
        .output()
        .expect("preman runs")
}

fn shown(args: &[&str]) -> String {
    let output = run(args);
    assert_eq!(output.status.code(), Some(0), "{args:?}: {output:?}");
    assert!(output.stderr.is_empty(), "{args:?}: {output:?}");
    String::from_utf8(output.stdout).expect("text")
}

fn json(args: &[&str]) -> Value {
    serde_json::from_str(&shown(&[args, &["--json"]].concat())).expect("JSON")
}

fn refused(args: &[&str]) -> String {
    let output = run(args);
    assert_eq!(output.status.code(), Some(1), "{args:?}: {output:?}");
    assert!(output.stdout.is_empty(), "{args:?}: {output:?}");
    String::from_utf8(output.stderr).expect("text")
}

/// The line of a field, its columns parted by one space.
fn line(text: &str, start: &str) -> String {
    text.lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .find(|line| line.starts_with(start))
        .unwrap_or_else(|| panic!("no line starts with {start:?} in\n{text}"))
}

#[test]
fn given_no_type_when_listed_then_every_type_has_its_place() {
    let text = shown(&[]);
    let types = json(&[]);
    let types = types["types"].as_array().expect("types");
    assert_eq!(types.len(), FILE_TYPES.len());
    for (file, listed) in FILE_TYPES.iter().zip(types) {
        assert_eq!(
            line(&text, &format!("{} ", file.name)),
            format!("{} {} {}", file.name, file.path, file.about)
        );
        assert_eq!(listed["type"], file.name);
        assert_eq!(listed["path"], file.path);
    }
}

#[test]
fn given_each_type_when_shown_then_its_fields_and_example_are_there_without_colour() {
    for file in &FILE_TYPES {
        let text = shown(&[file.name]);
        assert!(text.starts_with(&format!("{}  {}\n", file.name, file.about)));
        let example: String = file
            .example
            .lines()
            .map(|line| format!("  {line}\n"))
            .collect();
        assert!(text.ends_with(&format!("\nexample\n{example}")), "{text}");
        assert!(!text.contains('\u{1b}'), "colour in a pipe: {text}");
        let schema = json(&[file.name]);
        assert_eq!(schema["$schema"], "http://json-schema.org/draft-07/schema#");
    }
}

#[test]
fn given_a_field_when_shown_then_its_type_its_words_and_those_below_are_there() {
    let http = shown(&["http"]);
    assert_eq!(
        line(&http, "url"),
        "url text Required. Address. {{variables}} allowed."
    );
    assert_eq!(
        line(&http, "headers"),
        "headers map or rows Headers to send, without the empty ones. auth wins over a header of the same name."
    );
    assert!(line(&http, "method").ends_with("Default: GET."));
    // Known values the sentence does not name.
    assert!(line(&http, "type").ends_with(
        "Values: json, text, xml, html, javascript, graphql, urlencoded, formdata, file, raw."
    ));

    let graphql = shown(&["http", "body.graphql"]);
    assert!(graphql.starts_with("http body.graphql  map  "), "{graphql}");
    assert!(line(&graphql, "query").starts_with("query text Required."));
    // Through a list, and into keys the check leaves loose.
    assert!(shown(&["kafka", "messages.key.contentType"]).contains("text | json | hex | base64"));
    assert!(line(&shown(&["http", "auth.credentials"]), "token").starts_with("token text"));
    assert_eq!(shown(&["http-request"]), http);
}

#[test]
fn given_fields_written_as_rows_when_shown_then_a_line_says_how_to_see_a_row() {
    let hint = |args: &[&str]| {
        shown(args)
            .lines()
            .find(|line| line.starts_with("map or rows: "))
            .map(str::to_owned)
    };
    for (args, path) in [
        (&["http"][..], "http headers"),
        (&["http", "body"], "http body.urlencoded"),
        (&["collection"], "collection auth.credentials"),
        (
            &["request", "grpc-request"],
            "request grpc-request.metadata",
        ),
    ] {
        assert_eq!(
            hint(args),
            Some(format!(
                "map or rows: preman schema {path} shows both forms."
            ))
        );
        let named: Vec<&str> = path.split(' ').collect();
        assert!(shown(&named).contains("As a map"), "{path}");
    }
    assert_eq!(hint(&["sql"]), None);
    assert_eq!(hint(&["http", "headers"]), None);
}

#[test]
fn given_help_when_asked_for_then_it_is_that_of_schema() {
    let help = shown(&["--help"]);
    assert!(help.starts_with("preman schema — "), "{help}");
    assert!(help.contains("preman schema <type> --json"), "{help}");
    assert!(help.contains("preman flow kinds --json"), "{help}");
}

#[test]
fn given_a_file_whose_kind_picks_the_fields_when_shown_then_a_path_starts_with_the_kind() {
    let connections = shown(&["connections"]);
    for kind in [
        "\nkind: sql, or left out\n",
        "\nkind: kafka\n",
        "\nkind: redis\n",
    ] {
        assert!(connections.contains(kind), "{connections}");
    }
    assert!(shown(&["connections", "kafka.sasl"]).contains("mechanism"));
    assert!(shown(&["connections", "redis"]).contains("url"));
    // Alone it is of one kind, so it takes no other.
    for kind in ["sql", "kafka", "redis"] {
        let schema = json(&["connections", kind]);
        assert_eq!(schema["properties"]["kind"]["const"], kind);
        assert!(schema["properties"]["kind"]["description"].is_string());
    }
    assert_eq!(
        refused(&["connections", "url"]),
        "error: connections has no field \"url\"\nits fields depend on kind: start with sql, kafka or redis\n"
    );
    assert_eq!(
        line(&shown(&["request"]), "sql-request"),
        "sql-request preman schema sql a database query"
    );
    assert_eq!(
        shown(&["request", "sql-request.query"]).lines().next(),
        Some(
            "request sql-request.query  text  One statement. A {{variable}} becomes a parameter, or a quoted name after FROM and the like. Comments keep it as typed. Default: empty."
        )
    );
}

#[test]
fn given_a_field_when_asked_for_json_then_it_is_the_schema_of_that_field() {
    let query = json(&["http", "body.graphql"]);
    assert_eq!(query["type"], "object");
    assert_eq!(query["required"], serde_json::json!(["query"]));
    // The check takes any credential, so the schema has no type to refuse one with.
    let mechanism = json(&["kafka", "auth.credentials.mechanism"]);
    assert!(mechanism.get("type").is_none(), "{mechanism}");
    let request = json(&["request"]);
    assert_eq!(request["allOf"].as_array().map(Vec::len), Some(7));
}

#[test]
fn given_an_unknown_name_when_asked_for_then_the_error_lists_what_there_is() {
    assert_eq!(
        refused(&["htpp"]),
        "error: unknown file type \"htpp\"\nexpected http, grpc, kafka, sql, redis, websocket, websocket-message, collection, example, environment, mock, resources, connections, preman or request\n"
    );
    assert_eq!(
        refused(&["http", "body.contents"]),
        "error: http has no field \"body.contents\"\nbody has type, content, formdata, urlencoded, file, graphql\n"
    );
    for (args, below) in [
        (
            ["http", "headers.Accept"],
            "headers takes any name; a row has key, value, disabled\n",
        ),
        (
            ["preman", "flows.files.a"],
            "each entry of files has scriptsModifyEnvVars\n",
        ),
        (
            ["kafka", "messages.x"],
            "each entry of messages has $kind, id, name, topic, ",
        ),
    ] {
        let text = refused(&args);
        let (_, details) = text.split_once('\n').expect("details");
        assert!(details.starts_with(below), "{text}");
    }
    assert!(
        refused(&["http", "auth.credentials.x"])
            .contains("\ncredentials takes any name; preman knows ")
    );
    assert!(refused(&["http", ""]).contains("\nhttp has $kind, name, description, url,"));
    assert_eq!(
        refused(&["http", "method.x", "--json"]),
        "error: http has no field \"method.x\"\nmethod has no fields that preman knows\n"
    );
    assert!(refused(&["http", "body", "graphql"]).starts_with("error: usage: preman schema"));
    assert!(refused(&["http", "--dir", "x"]).contains("Unknown option '--dir'"));
}
