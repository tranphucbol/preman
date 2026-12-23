//! What a `kafka-request` says about its cluster: the saved connection it names, or the brokers,
//! login, TLS and schema registry it holds itself in Postman's fields (records 124 and 137). One
//! place for the run, the lint and the move into a connection, so all three agree on which of
//! the two a request is.

use preman_yaml::parse::{Mode, parse};
use preman_yaml::{Map, Value};

use super::splice::splice;

pub const PREMAN_FIELD: &str = "preman";
pub const CONNECTION_FIELD: &str = "connection";
pub const BROKERS_FIELD: &str = "url";
pub const AUTH_FIELD: &str = "auth";
pub const AUTH_TYPE_FIELD: &str = "type";
pub const SETTINGS_FIELD: &str = "settings";
pub const SECURE_FIELD: &str = "secureConnection";
pub const STRICT_FIELD: &str = "strictSSL";
pub const SCHEMA_FIELD: &str = "schema";
pub const SCHEMA_URL_FIELD: &str = "url";
const SCHEMA_SOURCE_FIELD: &str = "source";
/// The `schema.source` a registry's url goes with.
pub const REGISTRY_SOURCE: &str = "url";
/// Where a request names its connection, as a message writes it.
pub const CONNECTION_PATH: &str = "preman.connection";
/// Postman's `auth.type` where the folder's block applies.
const INHERIT_AUTH: &str = "inherit";

/// The connection the request names, variables and all; a blank one is none.
pub fn connection_name(request: &Value) -> Option<&str> {
    request
        .get(PREMAN_FIELD)?
        .get(CONNECTION_FIELD)?
        .as_str()
        .filter(|name| !name.trim().is_empty())
}

/// The request's own `auth` block; `type: inherit` is where the folder's applies, so it is none.
pub fn own_auth(request: &Value) -> Option<&Value> {
    request.get(AUTH_FIELD).filter(|auth| {
        !matches!(auth, Value::Null)
            && auth
                .get(AUTH_TYPE_FIELD)
                .and_then(Value::as_str)
                .is_none_or(|kind| !kind.trim().eq_ignore_ascii_case(INHERIT_AUTH))
    })
}

/// The fields in which the request itself says how its cluster is reached. A connection gives
/// all of that, so none may stand beside one.
pub fn own_fields(request: &Value) -> Vec<&'static str> {
    let setting = |name: &str| {
        request
            .get(SETTINGS_FIELD)
            .and_then(|settings| settings.get(name))
            .is_some()
    };
    let brokers = match request.get(BROKERS_FIELD) {
        Some(Value::Seq(brokers)) => !brokers.is_empty(),
        _ => false,
    };
    let registry = request
        .get(SCHEMA_FIELD)
        .and_then(|schema| schema.get(SCHEMA_URL_FIELD))
        .and_then(Value::as_str)
        .is_some_and(|url| !url.trim().is_empty());
    [
        ("url", brokers),
        ("auth", own_auth(request).is_some()),
        ("settings.secureConnection", setting(SECURE_FIELD)),
        ("settings.strictSSL", setting(STRICT_FIELD)),
        ("schema.url", registry),
    ]
    .into_iter()
    .filter_map(|(field, held)| held.then_some(field))
    .collect()
}

/// `text`, a request file, on the saved connection `name`: what the request itself says about its
/// cluster goes, and every other byte stays.
pub fn on_connection(text: &str, name: &str) -> Result<String, String> {
    let Value::Map(before) = parse(text, Mode::Lenient)? else {
        return Err("a request file is a map".into());
    };
    let mut after = before.clone();
    after.remove(BROKERS_FIELD);
    after.remove(AUTH_FIELD);
    without(&mut after, SETTINGS_FIELD, &[SECURE_FIELD, STRICT_FIELD]);
    let of_registry = after
        .get(SCHEMA_FIELD)
        .and_then(|schema| schema.get(SCHEMA_SOURCE_FIELD))
        .and_then(Value::as_str)
        == Some(REGISTRY_SOURCE);
    if of_registry {
        without(
            &mut after,
            SCHEMA_FIELD,
            &[SCHEMA_SOURCE_FIELD, SCHEMA_URL_FIELD],
        );
    } else {
        without(&mut after, SCHEMA_FIELD, &[SCHEMA_URL_FIELD]);
    }
    let mut own = match after.get(PREMAN_FIELD) {
        Some(Value::Map(own)) => own.clone(),
        _ => Map::new(),
    };
    own.insert(CONNECTION_FIELD, Value::Str(name.to_owned()));
    after.insert(PREMAN_FIELD, Value::Map(own));
    splice(text, &[], &before, &after)
}

/// `map` with `fields` gone from the map under `key`, and `key` too when that leaves it empty.
fn without(map: &mut Map, key: &str, fields: &[&str]) {
    let Some(Value::Map(inner)) = map.get_mut(key) else {
        return;
    };
    for field in fields {
        inner.remove(field);
    }
    if inner.is_empty() {
        map.remove(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REST: &str = "# who gets it\nmode: producer\nmessages:\n  - $kind: kafka-message\n    name: 'order'   # kept\n    topic: orders\n    value:\n      contentType: json\n      content: |-\n        {\"id\": 1}\n";

    #[test]
    fn given_a_request_with_its_own_cluster_when_put_on_a_connection_then_only_that_changes() {
        let own = "url:\n  - \"{{brokers}}\"\nauth:\n  type: sasl\n  credentials:\n    username: app\n    password: pw\nsettings:\n  secureConnection: true\n  compression: gzip # small\nschema:\n  source: url\n  url: http://localhost:8081\n";
        let head = "$kind: kafka-request\nname: \"Order\"\n";
        assert_eq!(
            on_connection(&format!("{head}{own}{REST}order: 10\n"), "orders_events").unwrap(),
            format!(
                "{head}settings:\n  compression: gzip # small\n{REST}order: 10\npreman:\n  connection: orders_events\n"
            )
        );
    }

    #[test]
    fn given_a_consumer_with_preman_fields_when_put_on_a_connection_then_they_stay_beside_it() {
        let text = "$kind: kafka-request\nname: Feed\nurl: [localhost:9092]\nmode: consumer\nsettings: {strictSSL: false}\npreman:\n  startPosition: run-start\norder: 2 # last\n";
        assert_eq!(
            on_connection(text, "events").unwrap(),
            "$kind: kafka-request\nname: Feed\nmode: consumer\npreman:\n  startPosition: run-start\n  connection: events\norder: 2 # last\n"
        );
    }

    #[test]
    fn given_a_request_on_a_connection_when_put_on_another_then_the_name_changes_in_its_quotes() {
        let text = "$kind: kafka-request\nname: Feed\nmode: consumer\npreman:\n  connection: 'events' # qc\n";
        assert_eq!(
            on_connection(text, "audit").unwrap(),
            text.replace("events", "audit")
        );
    }

    #[test]
    fn given_a_connection_name_written_as_a_block_when_changed_then_the_next_line_stays() {
        let text = "$kind: kafka-request\nmode: consumer\npreman:\n  connection: >-\n    events\n  startPosition: run-start\norder: 2\n";
        assert_eq!(
            on_connection(text, "audit").unwrap(),
            text.replace("events", "audit")
        );
    }

    #[test]
    fn given_a_request_in_crlf_when_put_on_a_connection_then_every_line_still_ends_so() {
        let text = "$kind: kafka-request\r\nurl:\r\n  - localhost:9092\r\nmode: consumer\r\n";
        assert_eq!(
            on_connection(text, "events").unwrap(),
            "$kind: kafka-request\r\nmode: consumer\r\npreman:\r\n  connection: events\r\n"
        );
    }
}
