//! A connection's tab as data (records 134 and 137): its id, the document it edits, the fields its
//! form shows, and every sentence the tab writes about it.
//!
//! A database is one url: a field edit rewrites the url, and the fields are read from it. A Kafka
//! cluster is several values, and each field of its form is one of them. A Redis server is one url
//! too, split its own way in `redis_url`.

use protocol::connection::url::{self, Database, MASKED_PASSWORD, Tls, UrlParts};
use protocol::connection::{
    ConnectionKind, ConnectionPlace, ConnectionSpec, ConnectionTest, ConnectionUse, KafkaConnection, KafkaSasl,
    RedisConnection, SchemaRegistry, VariableSource,
};
use protocol::{DocumentKind, FieldEdit, NodeDocument, PathStep};
use serde_json::{Value, json};

use super::redis_url;

/// A saved connection's tab: the prefix, then its name.
const TAB_PREFIX: &str = "connection:";
/// A connection not written yet: the prefix, then a counter.
const NEW_PREFIX: &str = "connection-new:";
pub const CONNECTIONS_FILE: &str = ".postman/connections.yaml";
pub const NEW_TITLE: &str = "New connection";
pub const NAME: &str = "name";
pub const LABEL: &str = "label";
pub const KIND: &str = "kind";
pub const URL: &str = "url";
pub const BROKERS: &str = "brokers";
pub const SASL: &str = "sasl";
pub const USERNAME: &str = "username";
pub const PASSWORD: &str = "password";
pub const TLS: &str = "tls";
pub const REGISTRY: &str = "registry";
/// What the SASL select writes for a cluster without a login.
pub const SASL_NONE: &str = "none";
/// Between two brokers in the one field they share.
const BROKERS_JOIN: &str = ", ";
/// What the TLS select writes for each of its three choices.
pub const TLS_OFF: &str = "off";
pub const TLS_ENCRYPT: &str = "encrypt";
pub const TLS_VERIFY: &str = "verify";
/// The port a Redis server listens on by default.
pub const REDIS_PORT: &str = "6379";
/// TLS off in a file that also says `strictSSL: false`, which a save must leave there.
const TLS_OFF_UNCHECKED: &str = "off-unchecked";
const TLS_WRITTEN_PREFIX: &str = "written:";
const WORDS: [&str; 12] = [
    "One", "Two", "Three", "Four", "Five", "Six", "Seven", "Eight", "Nine", "Ten", "Eleven", "Twelve",
];
/// How a request's place is written in the dialog and the Used by list.
const PATH_JOIN: &str = " / ";

/// The last test of a tab: the connection and environment it ran with, and what it found once it did.
#[derive(Debug, Clone, PartialEq)]
pub struct Tested {
    pub spec: ConnectionSpec,
    pub environment: Option<String>,
    /// `None` while it runs; `Err` when the engine could not run it at all.
    pub outcome: Option<Result<ConnectionTest, String>>,
}

pub fn tab_id(name: &str) -> String {
    format!("{TAB_PREFIX}{name}")
}

pub fn new_tab_id(counter: u32) -> String {
    format!("{NEW_PREFIX}{counter}")
}

pub fn is_new_tab(node_id: &str) -> bool {
    node_id.starts_with(NEW_PREFIX)
}

/// The entry as the YAML sub-tab shows it and the tab keeps it as its baseline.
pub fn document(node_id: &str, draft: &Draft) -> NodeDocument {
    NodeDocument {
        node_id: node_id.to_owned(),
        file: CONNECTIONS_FILE.to_owned(),
        kind: DocumentKind::Connection,
        text: yaml_of(draft),
        data: json!({
            NAME: draft.name,
            LABEL: draft.label,
            KIND: draft.kind.name(),
            URL: draft.url,
            BROKERS: draft.brokers,
            SASL: draft.sasl,
            USERNAME: draft.username,
            PASSWORD: draft.password,
            TLS: draft.tls,
            REGISTRY: draft.registry,
        }),
    }
}

/// What a connection's tab holds: its name, its label, and the values of its kind as written. The
/// fields of the other kinds stay at their defaults.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    pub name: String,
    pub label: String,
    pub kind: ConnectionKind,
    pub url: String,
    pub brokers: String,
    pub sasl: String,
    pub username: String,
    pub password: String,
    pub tls: String,
    pub registry: String,
}

impl Default for Draft {
    fn default() -> Self {
        Self::of(&Value::Null)
    }
}

impl Draft {
    pub fn of(data: &Value) -> Self {
        let text = |key: &str, absent: &str| data.get(key).and_then(Value::as_str).unwrap_or(absent).to_owned();
        Self {
            name: text(NAME, ""),
            label: text(LABEL, ""),
            kind: ConnectionKind::of_name(&text(KIND, "")).unwrap_or(ConnectionKind::Sql),
            url: text(URL, ""),
            brokers: text(BROKERS, ""),
            sasl: text(SASL, SASL_NONE),
            username: text(USERNAME, ""),
            password: text(PASSWORD, ""),
            tls: text(TLS, TLS_OFF),
            registry: text(REGISTRY, ""),
        }
    }

    pub fn from_spec(name: String, label: Option<String>, spec: &ConnectionSpec) -> Self {
        let mut draft = Self {
            name,
            label: label.unwrap_or_default(),
            url: url_of(spec),
            ..Self::default()
        };
        if spec.as_redis().is_some() {
            draft.kind = ConnectionKind::Redis;
        }
        if let Some(kafka) = spec.as_kafka() {
            draft.kind = ConnectionKind::Kafka;
            draft.brokers = kafka.brokers.join(BROKERS_JOIN);
            draft.tls = match (kafka.secure_connection, kafka.strict_ssl) {
                (true, true) => TLS_VERIFY,
                (true, false) => TLS_ENCRYPT,
                (false, true) => TLS_OFF,
                (false, false) => TLS_OFF_UNCHECKED,
            }
            .to_owned();
            if let Some(sasl) = &kafka.sasl {
                draft.sasl.clone_from(&sasl.mechanism);
                draft.username.clone_from(&sasl.username);
                draft.password.clone_from(&sasl.password);
            }
            if let Some(registry) = &kafka.schema_registry {
                draft.registry.clone_from(&registry.url);
            }
        }
        draft
    }

    /// The connection the engine saves and tests.
    pub fn spec(&self) -> ConnectionSpec {
        match self.kind {
            ConnectionKind::Sql => ConnectionSpec::sql(self.url.clone()),
            ConnectionKind::Redis => ConnectionSpec::redis(self.url.clone()),
            ConnectionKind::Kafka => {
                let brokers = self.brokers.split(BROKERS_JOIN).filter(|broker| !broker.is_empty());
                let mut kafka = KafkaConnection::with_brokers(brokers.map(str::to_owned));
                kafka.secure_connection = self.tls == TLS_ENCRYPT || self.tls == TLS_VERIFY;
                kafka.strict_ssl = self.tls != TLS_ENCRYPT && self.tls != TLS_OFF_UNCHECKED;
                kafka.sasl = (self.sasl != SASL_NONE).then(|| KafkaSasl {
                    mechanism: self.sasl.clone(),
                    username: self.username.clone(),
                    password: self.password.clone(),
                });
                kafka.schema_registry = (!self.registry.trim().is_empty()).then(|| SchemaRegistry {
                    url: self.registry.clone(),
                });
                ConnectionSpec::Kafka(kafka)
            }
        }
    }

    /// Whether it says where to connect: without that there is nothing to test or save.
    pub fn reaches_nothing(&self) -> bool {
        match self.kind {
            ConnectionKind::Sql => self.url.trim().is_empty(),
            ConnectionKind::Kafka => self.brokers.trim().is_empty(),
            // A url without its host is what a half filled form holds. Any other text is the
            // engine's to refuse.
            ConnectionKind::Redis => {
                self.url.trim().is_empty() || redis_url::parts(&self.url).is_some_and(|parts| parts.host.is_empty())
            }
        }
    }

    /// The edit that puts the password of `self` into a tab.
    pub fn password_edit(&self) -> FieldEdit {
        match self.kind {
            ConnectionKind::Sql | ConnectionKind::Redis => edit(URL, &self.url),
            ConnectionKind::Kafka => edit(PASSWORD, &self.password),
        }
    }

    /// What the TLS select shows for a Kafka cluster.
    pub fn tls_shown(&self) -> &str {
        if self.tls == TLS_OFF_UNCHECKED {
            TLS_OFF
        } else {
            &self.tls
        }
    }

    /// The url's fields, `None` too when one of them would show a piece of a password.
    pub fn parts(&self) -> Option<UrlParts> {
        match self.kind {
            ConnectionKind::Redis => redis_url::parts(&self.url),
            _ => url::shown_parts(&self.url),
        }
    }

    pub fn database(&self) -> Option<Database> {
        Database::of_url(&self.url)
    }
}

/// What the brokers field committed: one separator between brokers, however they were typed.
pub fn typed_brokers(typed: &str) -> String {
    typed
        .split(',')
        .map(str::trim)
        .filter(|broker| !broker.is_empty())
        .collect::<Vec<_>>()
        .join(BROKERS_JOIN)
}

/// The url of a database or a Redis server, empty for every other kind.
pub fn url_of(spec: &ConnectionSpec) -> String {
    let database = spec.as_sql().map(|sql| &sql.url);
    database
        .or_else(|| spec.as_redis().map(|redis| &redis.url))
        .cloned()
        .unwrap_or_default()
}

/// The kind a url names with its scheme; `kind` when it names none.
pub fn kind_of_url(text: &str, kind: ConnectionKind) -> ConnectionKind {
    if redis_url::owns(text) {
        ConnectionKind::Redis
    } else if url::parse(text).is_some_and(|parts| parts.database.is_some()) {
        ConnectionKind::Sql
    } else {
        kind
    }
}

/// The fields of a url of either kind.
fn split(text: &str) -> Option<UrlParts> {
    if redis_url::owns(text) {
        redis_url::parts(text)
    } else {
        url::parse(text)
    }
}

pub fn edit(key: &str, value: &str) -> FieldEdit {
    FieldEdit {
        path: vec![PathStep::Key(key.to_owned())],
        value: Some(Value::String(value.to_owned())),
    }
}

/// A scalar as `.postman/connections.yaml` holds it: quoted when plain YAML would read it as
/// something else.
fn scalar(value: &str) -> String {
    let plain = !value.is_empty()
        && !value.starts_with([
            '{', '[', '"', '\'', '&', '*', '!', '|', '>', '%', '@', '`', '#', ' ', '-', '?',
        ])
        && !value.contains(": ")
        && !value.contains(" #")
        && !value.ends_with([' ', ':']);
    if plain {
        value.to_owned()
    } else {
        format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
    }
}

/// The entry of one connection, as the file holds it.
pub fn yaml_of(draft: &Draft) -> String {
    let name = if draft.name.is_empty() {
        "\"\"".to_owned()
    } else {
        scalar(&draft.name)
    };
    let mut text = format!("{name}:\n");
    match draft.spec() {
        ConnectionSpec::Kafka(kafka) => kafka_yaml(&mut text, &kafka),
        ConnectionSpec::Redis(redis) => {
            line(&mut text, 1, KIND, ConnectionKind::Redis.name());
            line(&mut text, 1, URL, &scalar(&redis.url));
        }
        _ => line(&mut text, 1, URL, &scalar(&draft.url)),
    }
    if !draft.label.trim().is_empty() {
        line(&mut text, 1, LABEL, &scalar(draft.label.trim()));
    }
    text
}

fn line(text: &mut String, depth: usize, key: &str, value: &str) {
    let gap = if value.is_empty() { "" } else { " " };
    text.push_str(&format!("{}{key}:{gap}{value}\n", "  ".repeat(depth)));
}

fn kafka_yaml(text: &mut String, kafka: &KafkaConnection) {
    line(text, 1, KIND, ConnectionKind::Kafka.name());
    line(text, 1, BROKERS, "");
    for broker in &kafka.brokers {
        text.push_str(&format!("    - {}\n", scalar(broker)));
    }
    if kafka.secure_connection {
        line(text, 1, "secureConnection", "true");
    }
    if !kafka.strict_ssl {
        line(text, 1, "strictSSL", "false");
    }
    if let Some(sasl) = &kafka.sasl {
        line(text, 1, SASL, "");
        line(text, 2, "mechanism", &scalar(&sasl.mechanism));
        line(text, 2, USERNAME, &scalar(&sasl.username));
        line(text, 2, PASSWORD, &scalar(&sasl.password));
    }
    if let Some(registry) = &kafka.schema_registry {
        line(text, 1, "schemaRegistry", "");
        line(text, 2, URL, &scalar(&registry.url));
    }
}

/// A password written out, not a `{{variable}}`.
pub fn is_literal(password: &str) -> bool {
    !password.is_empty() && url::token_names(password).is_empty()
}

/// The url as the bar shows it: its passwords masked.
pub fn shown_url(text: &str) -> String {
    if redis_url::owns(text) {
        return RedisConnection { url: text.to_owned() }.masked_url();
    }
    url::masked(text)
}

/// What the bar's field committed, the literal password the mask stood for put back.
pub fn typed_url(typed: &str, current: &str) -> String {
    let restored = url::unmasked(typed, current);
    if !redis_url::owns(typed) || !restored.contains(MASKED_PASSWORD) {
        return restored;
    }
    // A Redis password that stands alone before the `@`, which the shared split takes for a user.
    let (Some(mut parts), Some(before)) = (split(typed), split(current)) else {
        return restored;
    };
    if parts.password != MASKED_PASSWORD {
        return restored;
    }
    parts.password = before.password;
    parts.compose()
}

/// One field of the form that is a span of the url.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Host,
    Port,
    User,
    Password,
    Database,
    Schema,
    File,
}

impl Part {
    /// The order a change is named in: the password first, it is what a test most often fails on.
    const ALL: [Part; 7] = [
        Part::Password,
        Part::Host,
        Part::Port,
        Part::User,
        Part::Database,
        Part::Schema,
        Part::File,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Part::Host => "Host",
            Part::Port => "Port",
            Part::User => "User",
            Part::Password => "Password",
            Part::Database => "Database",
            Part::Schema => "Schema",
            Part::File => "File",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Part::Host => "connection-host",
            Part::Port => "connection-port",
            Part::User => "connection-user",
            Part::Password => "connection-password",
            Part::Database => "connection-database",
            Part::Schema => "connection-schema",
            Part::File => "connection-file",
        }
    }

    fn noun(self) -> &'static str {
        match self {
            Part::Host => "host",
            Part::Port => "port",
            Part::User => "user",
            Part::Password => "password",
            Part::Database => "database",
            Part::Schema => "schema",
            Part::File => "file",
        }
    }

    /// What a Redis server's form shows in the field while it is empty.
    pub fn redis_example(self) -> &'static str {
        match self {
            Part::Host => "localhost",
            Part::Port => REDIS_PORT,
            Part::User => "default",
            Part::Database => "0",
            _ => "",
        }
    }

    pub fn get(self, parts: &UrlParts) -> String {
        match self {
            Part::Host => parts.host.clone(),
            Part::Port => parts.port.clone(),
            Part::User => parts.user.clone(),
            Part::Password => parts.password.clone(),
            Part::Database => parts.name.clone(),
            Part::Schema => parts.param(url::SCHEMA_PARAM).unwrap_or_default().to_owned(),
            Part::File => parts.file.clone(),
        }
    }

    pub(super) fn set(self, parts: &mut UrlParts, value: &str) {
        let value = value.to_owned();
        match self {
            Part::Host => parts.host = value,
            Part::Port => parts.port = value,
            Part::User => parts.user = value,
            Part::Password => parts.password = value,
            Part::Database => parts.name = value,
            Part::Schema => parts.set_param(
                url::SCHEMA_PARAM,
                Some(value.as_str()).filter(|value| !value.is_empty()),
            ),
            Part::File => parts.file = value,
        }
    }
}

/// The url with one field set; `None` when the url has no fields to set.
pub fn with_part(text: &str, part: Part, value: &str) -> Option<String> {
    if part == Part::Password && value == MASKED_PASSWORD {
        return Some(text.to_owned());
    }
    if redis_url::owns(text) {
        return redis_url::with_part(text, part, value);
    }
    let mut parts = url::parse(text)?;
    part.set(&mut parts, value);
    Some(parts.compose())
}

/// The url for another database: the scheme rewritten and the default port set. An empty or
/// unreadable url starts afresh, and so does a Redis server's.
pub fn with_database(text: &str, database: Database) -> String {
    match url::parse(text).filter(|_| !redis_url::owns(text)) {
        // A password stands where the host, the port or the name should: composing the parts would
        // escape a piece of it.
        Some(parts) if !database.is_file() && parts.file.is_empty() && url::shown_parts(text).is_none() => {
            format!("{}{}", database.scheme(), &text[parts.scheme.len()..])
        }
        Some(mut parts) => {
            parts.set_database(database);
            parts.compose()
        }
        None => UrlParts::for_database(database).compose(),
    }
}

/// The url a connection starts from once Redis is its type: a Redis one stays, and so does a
/// variable that may hold one.
pub fn with_redis(text: &str) -> String {
    if redis_url::owns(text) || url::token_name(text.trim()).is_some() {
        text.to_owned()
    } else {
        String::new()
    }
}

pub fn tls_of(parts: &UrlParts) -> Tls {
    redis_url::tls(parts).unwrap_or_else(|| parts.tls())
}

/// The TLS select's value for what the url says.
pub fn tls_value(tls: &Tls) -> String {
    match tls {
        Tls::Off => TLS_OFF.to_owned(),
        Tls::Encrypt => TLS_ENCRYPT.to_owned(),
        Tls::VerifyIdentity => TLS_VERIFY.to_owned(),
        Tls::Written(written) => format!("{TLS_WRITTEN_PREFIX}{written}"),
    }
}

/// The url with the select's choice written as `ssl-mode=` or `sslmode=`, or as the scheme for Redis.
pub fn with_tls(text: &str, value: &str) -> Option<String> {
    if redis_url::owns(text) {
        return redis_url::with_tls(text, value);
    }
    let tls = match value {
        TLS_OFF => Tls::Off,
        TLS_ENCRYPT => Tls::Encrypt,
        TLS_VERIFY => Tls::VerifyIdentity,
        written => Tls::Written(written.strip_prefix(TLS_WRITTEN_PREFIX).unwrap_or(written).to_owned()),
    };
    let mut parts = url::parse(text)?;
    parts.set_tls(&tls);
    Some(parts.compose())
}

/// A mode the three choices do not name, as written; Postgres without `sslmode` uses TLS when the
/// server offers it.
pub fn tls_written_label(written: &str) -> String {
    if written.is_empty() {
        "When offered".to_owned()
    } else {
        written.to_owned()
    }
}

/// What changed since the last test, as the test pane names it.
pub fn changed_since(tested: &ConnectionSpec, current: &ConnectionSpec) -> Option<&'static str> {
    if tested == current {
        return None;
    }
    let (before, after) = (
        Draft::from_spec(String::new(), None, tested),
        Draft::from_spec(String::new(), None, current),
    );
    if before.kind != after.kind {
        return Some("type");
    }
    // The password first: it is what a test most often fails on.
    [
        (before.password != after.password, "password"),
        (before.brokers != after.brokers, "brokers"),
        (before.sasl != after.sasl, "SASL"),
        (before.username != after.username, "user"),
        (before.tls != after.tls, "TLS"),
        (before.registry != after.registry, "schema registry"),
    ]
    .into_iter()
    .find_map(|(changed, noun)| changed.then_some(noun))
    .or_else(|| url_change(&before.url, &after.url))
}

fn url_change(tested: &str, current: &str) -> Option<&'static str> {
    let (Some(before), Some(after)) = (split(tested), split(current)) else {
        return Some("connection string");
    };
    if before.database != after.database {
        return Some("database");
    }
    if tls_of(&before) != tls_of(&after) {
        return Some("TLS");
    }
    Some(
        Part::ALL
            .into_iter()
            .find(|part| part.get(&before) != part.get(&after))
            .map_or("connection string", Part::noun),
    )
}

pub fn not_tested_since(changed: &str) -> String {
    format!("Not tested since the {changed} changed.")
}

/// `Three` for 3: a count at the start of a sentence, in words while it is short.
pub fn count_words(count: usize) -> String {
    match count.checked_sub(1).and_then(|at| WORDS.get(at)) {
        Some(word) => (*word).to_owned(),
        None => count.to_string(),
    }
}

/// The delete dialog's body; `None` when no request names it.
pub fn delete_body(count: usize) -> Option<String> {
    match count {
        0 => None,
        1 => Some("One request names it. It stops running until it names another connection.".to_owned()),
        _ => Some(format!(
            "{} requests name it. They stop running until they name another connection.",
            count_words(count)
        )),
    }
}

/// `shop / Orders By Merchant`: where a request lives, then its name.
pub fn use_path(used: &ConnectionUse) -> String {
    used.location
        .split('/')
        .filter(|segment| !segment.is_empty())
        .chain(std::iter::once(used.name.as_str()))
        .collect::<Vec<_>>()
        .join(PATH_JOIN)
}

/// Where a request lives, its own name left off, as the Used by list's right column shows it.
pub fn use_location(used: &ConnectionUse) -> String {
    used.location.split('/').collect::<Vec<_>>().join(PATH_JOIN)
}

/// The variable the requests that reach the connection through one name it by, for the note
/// under the Used by list.
pub fn uses_through(uses: &[ConnectionUse]) -> Option<String> {
    uses.iter().find_map(|used| used.through.clone())
}

/// `in QC`, or how a value reads with no environment selected.
pub fn in_environment(environment: Option<&str>) -> String {
    match environment {
        Some(environment) => format!("in {environment}"),
        None => "with no environment selected".to_owned(),
    }
}

/// Where a variable's value comes from, as the line under a field says it.
pub fn source_note(source: &VariableSource, environment: Option<&str>) -> (String, bool) {
    match (source.scope.as_deref(), source.environment.as_deref()) {
        (Some("environment"), Some(name)) if source.personal => {
            (format!("From your personal environment for {name}"), false)
        }
        (Some("environment"), Some(name)) => (format!("From the {name} environment"), false),
        (Some("globals"), _) => ("From globals".to_owned(), false),
        (Some("collection"), _) => ("From the collection".to_owned(), false),
        _ => (format!("Not set {}", in_environment(environment)), true),
    }
}

/// The end of the failure's sentence: where the variable that fills the failing field comes from.
pub fn source_phrase(source: &VariableSource, environment: Option<&str>) -> String {
    match (source.scope.as_deref(), source.environment.as_deref()) {
        (Some("environment"), Some(name)) if source.personal => format!("from your personal environment for {name}"),
        (Some("environment"), Some(name)) => format!("from the {name} environment"),
        (Some("globals"), _) => "from globals".to_owned(),
        (Some("collection"), _) => "from the collection".to_owned(),
        _ => format!("which is not set {}", in_environment(environment)),
    }
}

/// The sidebar row's meta: only when it does not resolve in the active environment.
pub fn place_meta(place: &ConnectionPlace, environment: Option<&str>) -> Option<String> {
    if place.missing.is_empty() {
        return None;
    }
    Some(match environment {
        Some(environment) => format!("not set in {environment}"),
        None => "not set".to_owned(),
    })
}

/// The picker row's right column: where it reaches, or why it reaches nowhere.
pub fn place_reach(place: &ConnectionPlace, environment: Option<&str>) -> Result<String, String> {
    match (place.missing.first(), &place.place) {
        (Some(token), _) => Err(format!("{token} is not set {}", in_environment(environment))),
        (None, Some(reach)) => Ok(reach.clone()),
        (None, None) if place.spec.as_kafka().is_some() => Err("No brokers".to_owned()),
        (None, None) => Err("No host in its url".to_owned()),
    }
}

/// The port a database listens on by default, as the database menu shows it.
pub fn default_port_label(database: Database) -> String {
    database
        .default_port()
        .map_or_else(|| "file".to_owned(), |port| port.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORDERS: &str = "mysql://app:{{ordersPw}}@orders-qc.db.internal:3306/orders?ssl-mode=VERIFY_IDENTITY";

    fn source(scope: Option<&str>, environment: Option<&str>, personal: bool) -> VariableSource {
        VariableSource {
            token: "ordersPw".to_owned(),
            scope: scope.map(str::to_owned),
            environment: environment.map(str::to_owned),
            personal,
        }
    }

    #[test]
    fn given_a_literal_password_when_shown_then_it_is_masked_and_a_commit_keeps_it() {
        let written = "mysql://app:s3cret@db:3306/orders";
        let shown = shown_url(written);
        assert_eq!(shown, "mysql://app:•••••@db:3306/orders");
        assert_eq!(
            typed_url(&shown.replace("db:", "db2:"), written),
            "mysql://app:s3cret@db2:3306/orders"
        );
        assert_eq!(shown_url(ORDERS), ORDERS);
    }

    #[test]
    fn given_a_password_in_an_odd_shape_when_shown_then_no_piece_of_it_is_and_a_commit_keeps_it() {
        for written in [
            "mysql://app:s/3@db.example:3306/shop",
            "postgres://app@db.example/shop?password=s/3&Password=s/3",
            "https://key:s/3@reg.example",
        ] {
            let shown = shown_url(written);
            assert!(!shown.contains("s/3"), "{shown}");
            assert_eq!(
                typed_url(&shown.replace("example", "test"), written),
                written.replace("example", "test")
            );
        }
        let draft = Draft {
            url: "mysql://app:s/3@db.example:3306/shop".to_owned(),
            ..Draft::default()
        };
        assert!(draft.parts().is_none());
    }

    #[test]
    fn given_a_url_without_its_host_when_shown_and_edited_then_its_text_is_hidden_and_kept() {
        let written = "mysql://app:s/3%c";
        let shown = shown_url(written);
        assert_eq!(shown, "mysql://app:•••••");
        assert_eq!(typed_url(&shown, written), written);
        assert_eq!(
            typed_url("mysql://app:•••••@db:3306/shop", written),
            "mysql://app:s/3%c@db:3306/shop"
        );
        assert_eq!(with_database(written, Database::Tidb), "tidb://app:s/3%c");
        let draft = Draft {
            url: written.to_owned(),
            ..Draft::default()
        };
        assert!(draft.parts().is_none());
    }

    #[test]
    fn given_a_field_edit_when_applied_then_only_its_span_of_the_url_changes() {
        let edited = with_part(ORDERS, Part::Host, "orders-perf.db.internal").unwrap_or_default();
        assert_eq!(edited, ORDERS.replace("orders-qc", "orders-perf"));
        assert_eq!(
            with_part(ORDERS, Part::Password, MASKED_PASSWORD).as_deref(),
            Some(ORDERS)
        );
        assert_eq!(with_part("{{mysqlUrl}}", Part::Host, "x"), None);
    }

    #[test]
    fn given_a_database_picked_when_the_url_is_empty_then_it_starts_with_the_default_port() {
        assert_eq!(with_database("", Database::Tidb), "tidb://:4000");
        assert_eq!(
            with_database("mysql://app@db:3306/orders", Database::Postgres),
            "postgres://app@db:5432/orders?sslmode=disable",
            "MySQL without ssl-mode is off, which Postgres has to say"
        );
    }

    #[test]
    fn given_tls_chosen_when_written_then_each_dialect_spells_its_own_parameter() {
        assert_eq!(
            with_tls("mysql://app@db:3306/orders", TLS_ENCRYPT).as_deref(),
            Some("mysql://app@db:3306/orders?ssl-mode=REQUIRED")
        );
        assert_eq!(
            with_tls("postgres://app@db:5432/orders", TLS_VERIFY).as_deref(),
            Some("postgres://app@db:5432/orders?sslmode=verify-full")
        );
        let tls = url::parse(ORDERS).map(|parts| parts.tls()).unwrap_or(Tls::Off);
        assert_eq!(tls_value(&tls), TLS_VERIFY);
    }

    #[test]
    fn given_a_url_edited_after_a_test_when_compared_then_the_changed_field_is_named() {
        let changed = ORDERS.replace("{{ordersPw}}", "hunter2");
        let since = |url: &str| changed_since(&ConnectionSpec::sql(ORDERS), &ConnectionSpec::sql(url));
        assert_eq!(since(&changed), Some("password"));
        assert_eq!(since(&ORDERS.replace("3306", "3307")), Some("port"));
        assert_eq!(since(ORDERS), None);
        assert_eq!(not_tested_since("password"), "Not tested since the password changed.");
    }

    #[test]
    fn given_requests_naming_it_when_deleting_then_the_count_reads_in_words() {
        assert_eq!(delete_body(0), None);
        assert_eq!(
            delete_body(3).as_deref(),
            Some("Three requests name it. They stop running until they name another connection.")
        );
        assert_eq!(count_words(13), "13");
    }

    #[test]
    fn given_a_variable_when_its_layer_is_named_then_the_note_says_where() {
        let personal = source(Some("environment"), Some("QC"), true);
        assert_eq!(
            source_note(&personal, Some("QC")),
            ("From your personal environment for QC".to_owned(), false)
        );
        assert_eq!(
            source_phrase(&personal, Some("QC")),
            "from your personal environment for QC"
        );
        let unset = source(None, None, false);
        assert_eq!(source_note(&unset, Some("QC")), ("Not set in QC".to_owned(), true));
    }

    #[test]
    fn given_an_unresolved_url_when_placed_then_the_sidebar_and_picker_say_why() {
        let place = ConnectionPlace {
            name: "perf_db".to_owned(),
            label: None,
            spec: ConnectionSpec::sql("{{perfUrl}}"),
            database: None,
            place: None,
            missing: vec!["perfUrl".to_owned()],
        };
        assert_eq!(place_meta(&place, Some("QC")).as_deref(), Some("not set in QC"));
        assert_eq!(
            place_reach(&place, Some("QC")),
            Err("perfUrl is not set in QC".to_owned())
        );
    }

    #[test]
    fn given_a_draft_when_shown_as_yaml_then_a_token_url_is_quoted() {
        let draft = Draft {
            name: "mysql".to_owned(),
            url: "{{mysqlUrl}}".to_owned(),
            ..Draft::default()
        };
        assert_eq!(yaml_of(&draft), "mysql:\n  url: \"{{mysqlUrl}}\"\n");
        assert!(!is_new_tab(&tab_id("orders_db")));
        assert!(is_new_tab(&new_tab_id(1)));
    }

    fn events() -> Draft {
        Draft {
            name: "orders_events".to_owned(),
            label: "Order events".to_owned(),
            kind: ConnectionKind::Kafka,
            brokers: typed_brokers("localhost:9092,localhost:9093 , "),
            sasl: "scram-sha-512".to_owned(),
            username: "app".to_owned(),
            password: "{{ordersEventsPw}}".to_owned(),
            tls: TLS_ENCRYPT.to_owned(),
            registry: "http://localhost:8081".to_owned(),
            ..Draft::default()
        }
    }

    #[test]
    fn given_a_kafka_draft_when_read_back_then_the_tab_and_the_connection_keep_every_field() {
        let draft = events();
        assert_eq!(draft.brokers, "localhost:9092, localhost:9093");
        assert_eq!(Draft::of(&document("x", &draft).data), draft);
        assert_eq!(
            Draft::from_spec(draft.name.clone(), Some(draft.label.clone()), &draft.spec()),
            draft
        );
        assert!(!draft.reaches_nothing());
        assert!(Draft::default().reaches_nothing());
    }

    #[test]
    fn given_tls_off_and_unchecked_when_saved_then_both_facts_stay() {
        let mut kafka = KafkaConnection::with_brokers(["localhost:9092".to_owned()]);
        kafka.strict_ssl = false;
        let spec = ConnectionSpec::Kafka(kafka);
        let draft = Draft::from_spec("x".to_owned(), None, &spec);
        assert_eq!(draft.tls_shown(), TLS_OFF);
        assert_eq!(draft.spec(), spec);
    }

    #[test]
    fn given_a_kafka_draft_when_shown_as_yaml_then_it_reads_as_the_file_holds_it() {
        assert_eq!(
            yaml_of(&events()),
            "orders_events:\n  kind: kafka\n  brokers:\n    - localhost:9092\n    - localhost:9093\n  \
             secureConnection: true\n  strictSSL: false\n  sasl:\n    mechanism: scram-sha-512\n    \
             username: app\n    password: \"{{ordersEventsPw}}\"\n  schemaRegistry:\n    \
             url: http://localhost:8081\n  label: Order events\n"
        );
    }

    fn sessions(url: &str) -> Draft {
        Draft {
            name: "sessions".to_owned(),
            label: "Sessions".to_owned(),
            kind: ConnectionKind::Redis,
            url: url.to_owned(),
            ..Draft::default()
        }
    }

    #[test]
    fn given_a_redis_draft_when_read_back_then_the_tab_and_the_file_keep_it() {
        let draft = sessions("redis://app:{{pw}}@localhost:6379/0");
        assert_eq!(Draft::of(&document("x", &draft).data), draft);
        assert_eq!(
            Draft::from_spec(draft.name.clone(), Some(draft.label.clone()), &draft.spec()),
            draft
        );
        assert_eq!(
            yaml_of(&draft),
            "sessions:\n  kind: redis\n  url: redis://app:{{pw}}@localhost:6379/0\n  label: Sessions\n"
        );
        assert!(!draft.reaches_nothing());
        assert!(!sessions("{{cacheUrl}}").reaches_nothing());
        assert!(sessions("").reaches_nothing());
        assert!(sessions("rediss://:6379").reaches_nothing());
    }

    #[test]
    fn given_a_redis_url_edited_after_a_test_when_compared_then_the_changed_field_is_named() {
        let tested = sessions("redis://app:one@h:6379/0").spec();
        let since = |url: &str| changed_since(&tested, &sessions(url).spec());
        assert_eq!(since("redis://app:two@h:6379/0"), Some("password"));
        assert_eq!(since("rediss://app:one@h:6379/0"), Some("TLS"));
        assert_eq!(since("redis://app:one@h:6379/1"), Some("database"));
        assert_eq!(changed_since(&tested, &ConnectionSpec::sql(ORDERS)), Some("type"));
    }

    #[test]
    fn given_a_url_when_its_kind_is_read_then_the_scheme_decides() {
        let kind = ConnectionKind::Kafka;
        assert_eq!(kind_of_url("rediss://h", kind), ConnectionKind::Redis);
        assert_eq!(kind_of_url(ORDERS, kind), ConnectionKind::Sql);
        assert_eq!(kind_of_url("{{anyUrl}}", kind), kind);
        assert_eq!(with_database("redis://h:6379/0", Database::Tidb), "tidb://:4000");
        assert_eq!(with_redis(ORDERS), "");
        assert_eq!(with_redis("{{cacheUrl}}"), "{{cacheUrl}}");
    }

    #[test]
    fn given_a_cluster_edited_after_a_test_when_compared_then_the_changed_field_is_named() {
        let tested = events().spec();
        let since = |draft: Draft| changed_since(&tested, &draft.spec());
        let brokers = "localhost:9092".to_owned();
        assert_eq!(since(events()), None);
        assert_eq!(since(Draft { brokers, ..events() }), Some("brokers"));
        let tls = TLS_VERIFY.to_owned();
        assert_eq!(since(Draft { tls, ..events() }), Some("TLS"));
        let registry = String::new();
        assert_eq!(since(Draft { registry, ..events() }), Some("schema registry"));
    }
}
