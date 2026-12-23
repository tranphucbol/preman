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
        if name != "parameter" {
            assert_eq!(
                test.message.as_deref(),
                Some("could not connect to Redis at 127.0.0.1:1"),
                "{name}"
            );
            // The cause alone: a Redis login may hold these characters, so there is no advice.
            let detail = test.detail.as_deref().unwrap_or_default();
            assert!(detail.contains("refused"), "{name}: {detail}");
            assert!(!detail.contains("%40"), "{name}: {detail}");
        }
    }
}

#[test]
fn given_a_password_in_any_place_of_a_redis_url_when_shown_or_tested_then_it_is_masked() {
    let clone = workspace(NOWHERE);

    for scheme in ["redis", "rediss"] {
        for (written, shown) in [
            ("?auth=SEC", "?auth=•••••"),
            ("?p%61ssword=SEC", "?p%61ssword=•••••"),
            ("?x=1;pwd=SEC", "?x=1;pwd=•••••"),
            ("#SEC", "#•••••"),
        ] {
            let spec = ConnectionSpec::redis(format!("{scheme}://{NOWHERE}/0{written}"));
            assert_eq!(
                spec.masked(),
                ConnectionSpec::redis(format!("{scheme}://{NOWHERE}/0{shown}"))
            );

            let answer = match connections::test(&clone.root, &spec, Some(ENVIRONMENT), None) {
                Ok(test) => serde_json::to_string(&test).expect("json"),
                Err(error) => format!("{} {:?}", error.message, error.details),
            };
            assert_no_secret(&answer);

            let saved = connections::save(&clone.root, None, "new", &spec, None)
                .expect_err("no run reads such a url");
            assert!(saved.message.contains(shown), "{}", saved.message);
            assert_no_secret(&format!("{} {:?}", saved.message, saved.details));
        }
    }
}

#[test]
fn given_a_redis_url_whose_host_is_forgotten_when_shown_or_tested_then_the_password_is_masked() {
    let clone = workspace(NOWHERE);
    std::fs::write(
        format!("{}/.postman/connections.yaml", clone.root),
        "forgotten:\n  kind: redis\n  url: 'redis://app:SEC/one'\n",
    )
    .expect("connections.yaml");

    let places = connections::places(&clone.root, Some(ENVIRONMENT)).expect("the places");
    assert_no_secret(&serde_json::to_string(&places).expect("json"));

    let spec = spec(&clone.root, "forgotten");
    assert_eq!(spec.masked(), ConnectionSpec::redis("redis://app:•••••"));
    let answer = match connections::test(&clone.root, &spec, Some(ENVIRONMENT), None) {
        Ok(test) => serde_json::to_string(&test).expect("json"),
        Err(error) => format!("{} {:?}", error.message, error.details),
    };
    assert_no_secret(&answer);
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
