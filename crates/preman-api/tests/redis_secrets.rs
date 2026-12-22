//! No answer about a Redis connection holds its password, whatever stands in it (records 137, 138).

mod support;

use preman_api::connections::{self, ConnectionTest};
use preman_connection::ConnectionSpec;
use preman_redis_fake::{FakeRedis, FakeRedisOptions};

const FIXTURE_SQL_WS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/sql-ws");
const ENVIRONMENT: &str = "Q";
/// Nothing listens there, so each test fails at once.
const NOWHERE: &str = "127.0.0.1:1";
/// Holds every character that could end a login early.
const PASSWORD: &str = "SEC/one?two@tri#ret";
const PIECES: [&str; 5] = ["SEC", "one", "two", "tri", "ret"];

fn workspace(server: &str) -> support::Clone {
    let clone = support::clone_of(FIXTURE_SQL_WS);
    std::fs::write(
        format!("{}/.postman/connections.yaml", clone.root),
        format!(
            "written:
  kind: redis
  url: 'redis://app:{PASSWORD}@{server}/0'
variable:
  kind: redis
  url: 'redis://app:{{{{cachePw}}}}@{server}/0'
whole:
  kind: redis
  url: '{{{{cacheUrl}}}}'
parameter:
  kind: redis
  url: 'redis://{server}/0?password=SEC'
"
        ),
    )
    .expect("connections.yaml");
    std::fs::write(
        format!("{}/postman/environments/Q.environment.yaml", clone.root),
        format!(
            "name: Q
values:
  - key: cachePw
    value: '{PASSWORD}'
  - key: cacheUrl
    value: 'redis://app:{PASSWORD}@{server}/0'
"
        ),
    )
    .expect("the environment");
    clone
}

fn assert_no_secret(shown: &str) {
    for piece in PIECES {
        assert!(!shown.contains(piece), "{piece} in {shown}");
    }
}

fn spec(root: &str, name: &str) -> ConnectionSpec {
    connections::read(root, name, Some(ENVIRONMENT))
        .expect(name)
        .spec
}

fn test(root: &str, name: &str) -> ConnectionTest {
    connections::test(root, &spec(root, name), Some(ENVIRONMENT), None).expect(name)
}

#[test]
fn given_a_redis_password_of_separators_when_listed_then_only_the_server_shows() {
    let clone = workspace("cache.example:6380");

    let places = connections::places(&clone.root, Some(ENVIRONMENT)).expect("the places");

    assert_eq!(places.len(), 4);
    for place in places {
        assert_eq!(
            place.place.as_deref(),
            Some("cache.example:6380"),
            "{place:?}"
        );
        assert_no_secret(&serde_json::to_string(&place).expect("json"));
    }
}

#[test]
fn given_a_redis_password_of_separators_when_shown_then_it_is_masked_and_a_variable_stays() {
    let clone = workspace("h:6380");

    for (name, url) in [
        ("written", "redis://app:•••••@h:6380/0"),
        ("variable", "redis://app:{{cachePw}}@h:6380/0"),
        ("whole", "{{cacheUrl}}"),
        ("parameter", "redis://h:6380/0?password=•••••"),
    ] {
        assert_eq!(
            spec(&clone.root, name).masked(),
            ConnectionSpec::redis(url),
            "{name}"
        );
    }
}

#[test]
fn given_a_redis_password_of_separators_when_no_server_answers_then_the_test_does_not_hold_it() {
    let clone = workspace(NOWHERE);

    for name in ["written", "variable", "whole", "parameter"] {
        let test = test(&clone.root, name);

        assert!(!test.ok, "{name}");
        assert_no_secret(&serde_json::to_string(&test).expect("json"));
    }
}

#[test]
fn given_a_redis_password_of_separators_when_the_login_is_refused_then_the_test_does_not_hold_it() {
    let server = FakeRedis::start(FakeRedisOptions {
        login: Some(("app".to_owned(), "another".to_owned())),
        ..FakeRedisOptions::default()
    })
    .expect("fake");
    let clone = workspace(&server.address());

    for name in ["written", "variable", "whole"] {
        let test = test(&clone.root, name);

        let detail = test.detail.as_deref().unwrap_or_default();
        assert!(detail.starts_with("WRONGPASS"), "{name}: {test:?}");
        assert_no_secret(&serde_json::to_string(&test).expect("json"));
    }
}

#[test]
fn given_a_redis_password_of_separators_when_the_server_takes_it_then_it_was_sent_whole() {
    let server = FakeRedis::start(FakeRedisOptions {
        login: Some(("app".to_owned(), PASSWORD.to_owned())),
        ..FakeRedisOptions::default()
    })
    .expect("fake");
    let clone = workspace(&server.address());

    for name in ["written", "variable", "whole"] {
        let test = test(&clone.root, name);

        assert!(test.ok, "{name}: {test:?}");
        assert_no_secret(&serde_json::to_string(&test).expect("json"));
    }
}
