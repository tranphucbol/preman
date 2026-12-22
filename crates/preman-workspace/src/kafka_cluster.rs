//! What a `kafka-request` says about its cluster: the saved connection it names, or the brokers,
//! login, TLS and schema registry it holds itself in Postman's fields (records 124 and 137). One
//! place for the run, the lint and the move into a connection, so all three agree on which of
//! the two a request is.

use preman_yaml::Value;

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
