//! A saved connection of `.postman/connections.yaml`, one value per kind (record 137).
//!
//! The workspace crate reads and writes it, the api reads it in an environment, and the page
//! edits it, so everything that differs between kinds is here: the fields, which of them hold
//! text a `{{variable}}` may stand in, which hold a password, and what a save refuses.
//!
//! A new kind is one [`ConnectionKind`], one [`ConnectionSpec`] variant with its struct, and an
//! arm in each `match` below; the compiler names every one that is missing.

#![forbid(unsafe_code)]

mod facts;
mod fields;
mod kafka;
mod redis;
mod sql;
pub mod url_login;

use preman_errors::PremanError;
use preman_sql_url::{MASKED_PASSWORD, masked, token_name, token_names};
use serde::{Deserialize, Serialize};

pub use facts::{ConnectionFacts, FactRow, RegistryFacts};
pub use fields::{ConnectionFields, TLS_MODES};
pub use kafka::{KafkaConnection, KafkaSasl, SASL_MECHANISMS, SchemaRegistry};
pub use redis::RedisConnection;
pub use sql::SqlConnection;

/// What a connection reaches, as the `kind` of its entry names it. An entry without a `kind` is
/// a database: the file held nothing else before record 137.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ConnectionKind {
    Sql,
    Kafka,
    Redis,
}

impl ConnectionKind {
    pub const ALL: [ConnectionKind; 3] = [
        ConnectionKind::Sql,
        ConnectionKind::Kafka,
        ConnectionKind::Redis,
    ];

    /// As `kind` writes it.
    pub fn name(self) -> &'static str {
        match self {
            ConnectionKind::Sql => "sql",
            ConnectionKind::Kafka => "kafka",
            ConnectionKind::Redis => "redis",
        }
    }

    pub fn of_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }

    /// As a sentence names it.
    pub fn label(self) -> &'static str {
        match self {
            ConnectionKind::Sql => "SQL",
            ConnectionKind::Kafka => "Kafka",
            ConnectionKind::Redis => "Redis",
        }
    }

    /// The `$kind` of the requests that name a connection of this kind.
    pub fn request_kind(self) -> &'static str {
        match self {
            ConnectionKind::Sql => "sql-request",
            ConnectionKind::Kafka => "kafka-request",
            ConnectionKind::Redis => "redis-request",
        }
    }

    /// Where such a request names it. Postman refuses a `kafka-request` with a field it does not
    /// know, so there the name sits under `preman` with preman's other additions.
    pub fn request_field(self) -> &'static [&'static str] {
        match self {
            ConnectionKind::Sql | ConnectionKind::Redis => &["connection"],
            ConnectionKind::Kafka => &["preman", "connection"],
        }
    }

    /// What an entry of this kind needs, for an error about one that is not there.
    pub fn needs(self) -> &'static str {
        match self {
            ConnectionKind::Sql => "a url",
            ConnectionKind::Kafka => "kind: kafka and its brokers",
            ConnectionKind::Redis => "kind: redis and a url",
        }
    }
}

/// What a connection holds beside its name and label, every value as written: `{{variables}}`
/// unresolved. Its JSON is the entry of the file with `kind` always present.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum ConnectionSpec {
    Sql(SqlConnection),
    Kafka(KafkaConnection),
    Redis(RedisConnection),
    /// A `kind` this preman does not know. It is listed and can be deleted; nothing else, since
    /// what it holds is not known either.
    Unknown {
        name: String,
    },
}

impl ConnectionSpec {
    pub fn sql(url: impl Into<String>) -> Self {
        ConnectionSpec::Sql(SqlConnection { url: url.into() })
    }

    pub fn redis(url: impl Into<String>) -> Self {
        ConnectionSpec::Redis(RedisConnection { url: url.into() })
    }

    /// `None` for a kind this preman does not know.
    pub fn kind(&self) -> Option<ConnectionKind> {
        match self {
            ConnectionSpec::Sql(_) => Some(ConnectionKind::Sql),
            ConnectionSpec::Kafka(_) => Some(ConnectionKind::Kafka),
            ConnectionSpec::Redis(_) => Some(ConnectionKind::Redis),
            ConnectionSpec::Unknown { .. } => None,
        }
    }

    /// The kind as an error or a list names it.
    pub fn kind_label(&self) -> &str {
        match self {
            ConnectionSpec::Unknown { name } => name,
            known => known.kind().map_or("", ConnectionKind::label),
        }
    }

    pub fn as_sql(&self) -> Option<&SqlConnection> {
        match self {
            ConnectionSpec::Sql(sql) => Some(sql),
            _ => None,
        }
    }

    pub fn as_kafka(&self) -> Option<&KafkaConnection> {
        match self {
            ConnectionSpec::Kafka(kafka) => Some(kafka),
            _ => None,
        }
    }

    pub fn as_redis(&self) -> Option<&RedisConnection> {
        match self {
            ConnectionSpec::Redis(redis) => Some(redis),
            _ => None,
        }
    }

    /// Every text a `{{variable}}` may stand in, under the field it is written in.
    fn texts_mut(&mut self) -> Vec<(&'static str, &mut String)> {
        match self {
            ConnectionSpec::Sql(sql) => sql.texts_mut(),
            ConnectionSpec::Kafka(kafka) => kafka.texts_mut(),
            ConnectionSpec::Redis(redis) => redis.texts_mut(),
            ConnectionSpec::Unknown { .. } => Vec::new(),
        }
    }

    /// Those texts, in the order the file writes them.
    pub fn texts(&self) -> Vec<(&'static str, String)> {
        self.clone()
            .texts_mut()
            .into_iter()
            .map(|(field, text)| (field, text.clone()))
            .collect()
    }

    /// This connection with `resolve` applied to each text: how a run and a test fill in the
    /// variables, and how a caller finds the ones that are missing.
    pub fn map_texts<E>(
        &self,
        mut resolve: impl FnMut(&str) -> Result<String, E>,
    ) -> Result<Self, E> {
        let mut mapped = self.clone();
        for (_, text) in mapped.texts_mut() {
            *text = resolve(text)?;
        }
        Ok(mapped)
    }

    /// The names of the variables in it, in order, each once.
    pub fn token_names(&self) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for (_, text) in self.texts() {
            for name in token_names(&text) {
                if !names.contains(&name) {
                    names.push(name);
                }
            }
        }
        names
    }

    /// The password of the login when it is written here rather than held by a variable, as a
    /// variable standing for it would hold it (percent-encoded out of a url).
    pub fn literal_password(&self) -> Option<String> {
        match self {
            ConnectionSpec::Sql(sql) => url_login::literal_password(&sql.url),
            ConnectionSpec::Kafka(kafka) => kafka
                .password()
                .filter(|password| is_literal(password))
                .map(str::to_owned),
            ConnectionSpec::Redis(redis) => redis.literal_password(),
            ConnectionSpec::Unknown { .. } => None,
        }
    }

    /// Writes `value` as the password of the login; a connection without a login stays as it is.
    pub fn set_password(&mut self, value: &str) {
        match self {
            ConnectionSpec::Sql(sql) => url_login::set_password(&mut sql.url, value),
            ConnectionSpec::Kafka(kafka) => {
                if let Some(password) = kafka.password_mut() {
                    value.clone_into(password);
                }
            }
            ConnectionSpec::Redis(redis) => redis.set_password(value),
            ConnectionSpec::Unknown { .. } => {}
        }
    }

    /// This connection as it may be shown: literal passwords masked, `{{variables}}` kept.
    pub fn masked(&self) -> Self {
        let mut shown = self.clone();
        match &mut shown {
            ConnectionSpec::Sql(sql) => sql.url = masked(&sql.url),
            ConnectionSpec::Kafka(kafka) => kafka.mask(),
            ConnectionSpec::Redis(redis) => redis.url = redis.masked_url(),
            ConnectionSpec::Unknown { .. } => {}
        }
        shown
    }

    /// What it holds as a list shows it, a label and a value each, passwords masked.
    pub fn rows(&self) -> Vec<(&'static str, String)> {
        match self.masked() {
            ConnectionSpec::Sql(sql) => vec![("URL", sql.url)],
            ConnectionSpec::Redis(redis) => vec![("URL", redis.url)],
            ConnectionSpec::Kafka(kafka) => kafka.rows(),
            ConnectionSpec::Unknown { .. } => Vec::new(),
        }
    }

    /// Refuses what a save must not write: a mask in place of a password, and per kind what no
    /// server could be reached with. A `{{variable}}` is never judged, its value is not known.
    pub fn check(&self) -> Result<(), PremanError> {
        if let Some((field, _)) = self
            .texts()
            .iter()
            .find(|(_, text)| text.contains(MASKED_PASSWORD))
        {
            return Err(PremanError::new(format!(
                "{field} holds a masked password, not a password"
            ))
            .with_details([
                "a masked value is what preman shows; write the password or a {{variable}}",
            ]));
        }
        match self {
            ConnectionSpec::Sql(_) => Ok(()),
            ConnectionSpec::Kafka(kafka) => kafka.check(),
            ConnectionSpec::Redis(redis) => redis.check(),
            ConnectionSpec::Unknown { name } => Err(PremanError::new(format!(
                "preman does not know \"{name}\" connections"
            ))
            .with_details([known_kinds()])),
        }
    }
}

/// `kinds: sql, kafka, redis`, for an error about another one.
pub fn known_kinds() -> String {
    let names: Vec<&str> = ConnectionKind::ALL.iter().map(|kind| kind.name()).collect();
    format!("kinds: {}", names.join(", "))
}

/// A password written out: not empty and no `{{variable}}` in it.
pub(crate) fn is_literal(password: &str) -> bool {
    !password.is_empty() && token_names(password).is_empty()
}

/// `password` as it may be shown: itself when a `{{variable}}` holds the whole of it, else the
/// mask, so a password only partly in a variable does not show its other part.
pub(crate) fn shown(password: &str) -> String {
    if password.is_empty() || token_name(password).is_some() {
        password.to_owned()
    } else {
        MASKED_PASSWORD.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cluster() -> ConnectionSpec {
        ConnectionSpec::Kafka(KafkaConnection {
            brokers: vec!["kafka-1:9093".into(), "{{moreBrokers}}".into()],
            secure_connection: true,
            strict_ssl: false,
            sasl: Some(KafkaSasl {
                mechanism: "scram-sha-512".into(),
                username: "app".into(),
                password: "s3cret".into(),
            }),
            schema_registry: Some(SchemaRegistry {
                url: "https://{{registryHost}}:8081".into(),
            }),
        })
    }

    #[test]
    fn given_each_kind_when_named_then_its_name_reads_back() {
        for kind in ConnectionKind::ALL {
            assert_eq!(ConnectionKind::of_name(kind.name()), Some(kind));
        }
        assert_eq!(ConnectionKind::of_name("carrier-pigeon"), None);
    }

    #[test]
    fn given_each_kind_when_sent_as_json_then_it_reads_back_the_same() {
        let unknown = ConnectionSpec::Unknown {
            name: "carrier-pigeon".into(),
        };
        for spec in [
            ConnectionSpec::sql("sqlite:a.db"),
            cluster(),
            ConnectionSpec::redis("redis://localhost:6379/0"),
            unknown,
        ] {
            let json = serde_json::to_string(&spec).unwrap();
            assert_eq!(
                serde_json::from_str::<ConnectionSpec>(&json).unwrap(),
                spec,
                "{json}"
            );
        }
    }

    #[test]
    fn given_a_plain_cluster_when_sent_as_json_then_defaults_are_left_out() {
        let spec = ConnectionSpec::Kafka(KafkaConnection::with_brokers(["localhost:9092"]));
        assert_eq!(
            serde_json::to_string(&spec).unwrap(),
            r#"{"kind":"kafka","brokers":["localhost:9092"]}"#
        );
    }

    #[test]
    fn given_a_cluster_when_masked_then_only_literal_passwords_are_hidden() {
        let masked = cluster().masked();
        let kafka = masked.as_kafka().unwrap();
        assert_eq!(kafka.sasl.as_ref().unwrap().password, MASKED_PASSWORD);
        assert_eq!(kafka.sasl.as_ref().unwrap().username, "app");
        assert_eq!(
            kafka.schema_registry.as_ref().unwrap().url,
            "https://{{registryHost}}:8081"
        );
    }

    #[test]
    fn given_each_kind_when_printed_for_debugging_then_no_literal_password_shows() {
        let sql = ConnectionSpec::sql("mysql://app:s3cret@db:3306/orders");
        let redis = ConnectionSpec::redis("redis://:s3cret@cache:6379");
        for spec in [sql, cluster(), redis] {
            assert!(!format!("{spec:?}").contains("s3cret"));
        }
    }

    #[test]
    fn given_a_cluster_when_its_texts_are_mapped_then_every_variable_is_reached() {
        let spec = cluster();
        assert_eq!(spec.token_names(), ["moreBrokers", "registryHost"]);
        let resolved = spec
            .map_texts(|text| {
                Ok::<_, ()>(
                    text.replace("{{moreBrokers}}", "kafka-2:9093, kafka-3:9093")
                        .replace("{{registryHost}}", "registry"),
                )
            })
            .unwrap();
        assert!(resolved.token_names().is_empty());
        assert_eq!(
            resolved.as_kafka().unwrap().broker_list(),
            ["kafka-1:9093", "kafka-2:9093", "kafka-3:9093"]
        );
    }

    #[test]
    fn given_a_literal_password_when_it_moves_to_a_variable_then_the_field_names_it() {
        let mut spec = cluster();
        assert_eq!(spec.literal_password().as_deref(), Some("s3cret"));
        spec.set_password("{{eventsPw}}");
        assert_eq!(spec.literal_password(), None);

        let mut sql = ConnectionSpec::sql("mysql://app:a%40b@db/orders");
        assert_eq!(sql.literal_password().as_deref(), Some("a%40b"));
        sql.set_password("{{ordersPw}}");
        assert_eq!(
            sql,
            ConnectionSpec::sql("mysql://app:{{ordersPw}}@db/orders")
        );

        let mut redis = ConnectionSpec::redis("rediss://:a/b@cache:6380/2");
        assert_eq!(redis.literal_password().as_deref(), Some("a/b"));
        redis.set_password("{{cachePw}}");
        assert_eq!(redis.literal_password(), None);
        assert_eq!(
            redis,
            ConnectionSpec::redis("rediss://:{{cachePw}}@cache:6380/2")
        );
    }

    #[test]
    fn given_a_mask_when_checked_then_it_is_refused() {
        for spec in [
            ConnectionSpec::sql("mysql://app:s3cret@db/orders"),
            cluster(),
            ConnectionSpec::redis("redis://app:s3cret@cache/1"),
        ] {
            assert_eq!(spec.check(), Ok(()));
            let error = spec.masked().check().unwrap_err();
            assert!(
                error
                    .message
                    .ends_with("holds a masked password, not a password")
            );
        }
    }

    #[test]
    fn given_an_unknown_kind_when_checked_then_the_error_lists_the_known_ones() {
        let error = ConnectionSpec::Unknown {
            name: "carrier-pigeon".into(),
        }
        .check()
        .unwrap_err();
        assert_eq!(
            error.message,
            "preman does not know \"carrier-pigeon\" connections"
        );
        assert_eq!(error.details, [known_kinds()]);
    }
}
