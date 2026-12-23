//! A connection given field by field, as a command line and an agent write one (record 137). One
//! flat set over every kind: a field the kind does not have is refused by name.
//!
//! A new kind adds its fields here, an arm to [`takes`] and one to [`ConnectionFields::apply`].

use std::fmt;

use preman_errors::PremanError;
use preman_sql_url::{masked, masked_broker};
use serde::{Deserialize, Serialize};

use crate::{
    ConnectionKind, ConnectionSpec, KafkaConnection, KafkaSasl, RedisConnection, SASL_MECHANISMS,
    SchemaRegistry, known_kinds, shown,
};

const NO_LOGIN: &str = "none";
const SQL_EXAMPLE: &str = "mysql://app:{{ordersPw}}@localhost:3306/orders";
const REDIS_EXAMPLE: &str = "redis://app:{{cachePw}}@localhost:6379/0";
const TLS_OFF: &str = "off";
const TLS_ENCRYPT: &str = "encrypt";
const TLS_VERIFY: &str = "verify";
/// What `tls` takes: no TLS, TLS without checking the certificate, and TLS that checks it.
pub const TLS_MODES: [&str; 3] = [TLS_OFF, TLS_ENCRYPT, TLS_VERIFY];

/// The fields given; a missing one keeps what the connection holds.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ConnectionFields {
    pub kind: Option<String>,
    pub url: Option<String>,
    /// `host:port` each; one text may hold several with commas between.
    pub brokers: Option<Vec<String>>,
    /// One of [`TLS_MODES`].
    pub tls: Option<String>,
    /// One of [`SASL_MECHANISMS`], or `none` to drop the login.
    pub sasl: Option<String>,
    pub username: Option<String>,
    pub password: Option<String>,
    /// The url of the schema registry; empty drops it.
    pub registry: Option<String>,
}

/// Never prints a password.
impl fmt::Debug for ConnectionFields {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let url = |url: &Option<String>| url.as_deref().map(masked);
        let brokers = self.brokers.as_ref();
        f.debug_struct("ConnectionFields")
            .field("kind", &self.kind)
            .field("url", &url(&self.url))
            .field(
                "brokers",
                &brokers.map(|all| all.iter().map(|one| masked_broker(one)).collect::<Vec<_>>()),
            )
            .field("tls", &self.tls)
            .field("sasl", &self.sasl)
            .field("username", &self.username)
            .field("password", &self.password.as_deref().map(shown))
            .field("registry", &url(&self.registry))
            .finish()
    }
}

/// The fields a connection of `kind` has.
fn takes(kind: ConnectionKind) -> &'static [&'static str] {
    match kind {
        ConnectionKind::Sql | ConnectionKind::Redis => &["url"],
        ConnectionKind::Kafka => &["brokers", "tls", "sasl", "username", "password", "registry"],
    }
}

impl ConnectionFields {
    fn given(&self) -> Vec<&'static str> {
        [
            ("url", self.url.is_some()),
            ("brokers", self.brokers.is_some()),
            ("tls", self.tls.is_some()),
            ("sasl", self.sasl.is_some()),
            ("username", self.username.is_some()),
            ("password", self.password.is_some()),
            ("registry", self.registry.is_some()),
        ]
        .into_iter()
        .filter_map(|(field, given)| given.then_some(field))
        .collect()
    }

    /// Whether no field beside the kind is given.
    pub fn is_empty(&self) -> bool {
        self.given().is_empty()
    }

    /// The connection `saved` with these fields in it, or a new one.
    pub fn apply(&self, saved: Option<&ConnectionSpec>) -> Result<ConnectionSpec, PremanError> {
        let kind = self.kind_of(saved)?;
        let takes = takes(kind);
        if let Some(field) = self
            .given()
            .into_iter()
            .find(|field| !takes.contains(field))
        {
            return Err(
                PremanError::new(format!("a {} connection has no {field}", kind.label()))
                    .with_details([format!("it takes: {}", takes.join(", "))]),
            );
        }
        let spec = match kind {
            ConnectionKind::Sql => {
                let saved = saved.and_then(ConnectionSpec::as_sql).map(|sql| &sql.url);
                ConnectionSpec::sql(self.url_of(kind, saved, SQL_EXAMPLE)?)
            }
            ConnectionKind::Redis => {
                let saved = saved
                    .and_then(ConnectionSpec::as_redis)
                    .map(|redis| &redis.url);
                ConnectionSpec::redis(self.url_of(kind, saved, REDIS_EXAMPLE)?)
            }
            ConnectionKind::Kafka => {
                let mut kafka = saved
                    .and_then(ConnectionSpec::as_kafka)
                    .cloned()
                    .unwrap_or_else(|| KafkaConnection::with_brokers(Vec::<String>::new()));
                self.apply_to_kafka(&mut kafka)?;
                ConnectionSpec::Kafka(kafka)
            }
        };
        spec.check()?;
        Ok(spec)
    }

    /// The url given, or the one `saved` holds.
    fn url_of(
        &self,
        kind: ConnectionKind,
        saved: Option<&String>,
        example: &str,
    ) -> Result<String, PremanError> {
        let url = self.url.as_ref().or(saved).cloned().unwrap_or_default();
        if url.trim().is_empty() {
            return Err(
                PremanError::new(format!("a {} connection needs a url", kind.label()))
                    .with_details([format!("for example {example}")]),
            );
        }
        Ok(url)
    }

    /// The kind of the saved connection, the one named, or the one whose fields are given. Two
    /// kinds are one url each, and its scheme says which.
    fn kind_of(&self, saved: Option<&ConnectionSpec>) -> Result<ConnectionKind, PremanError> {
        let named = match &self.kind {
            Some(name) => Some(ConnectionKind::of_name(name).ok_or_else(|| {
                PremanError::new(format!("preman does not know \"{name}\" connections"))
                    .with_details([known_kinds()])
            })?),
            None => None,
        };
        if let Some(saved) = saved {
            let Some(kind) = saved.kind() else {
                saved.check()?;
                return Err(PremanError::new("a connection of an unknown kind")
                    .with_details([known_kinds()]));
            };
            return match named {
                Some(named) if named != kind => Err(PremanError::new(format!(
                    "a {} connection cannot become a {} one",
                    kind.label(),
                    named.label()
                ))
                .with_details(["add a new connection instead"])),
                _ => Ok(kind),
            };
        }
        if let Some(named) = named {
            return Ok(named);
        }
        if self.url.as_deref().is_some_and(RedisConnection::owns) {
            return Ok(ConnectionKind::Redis);
        }
        let given = self.given();
        ConnectionKind::ALL
            .into_iter()
            .find(|kind| {
                takes(*kind)
                    .first()
                    .is_some_and(|field| given.contains(field))
            })
            .ok_or_else(|| {
                PremanError::new("a new connection needs its kind").with_details([known_kinds()])
            })
    }

    fn apply_to_kafka(&self, kafka: &mut KafkaConnection) -> Result<(), PremanError> {
        if let Some(brokers) = &self.brokers {
            kafka.brokers = KafkaConnection::with_brokers(brokers).broker_list();
        }
        match self.tls.as_deref() {
            None => {}
            // `strictSSL` also covers the registry, so TLS to the brokers going off leaves it.
            Some(TLS_OFF) => kafka.secure_connection = false,
            Some(mode @ (TLS_ENCRYPT | TLS_VERIFY)) => {
                kafka.secure_connection = true;
                kafka.strict_ssl = mode == TLS_VERIFY;
            }
            Some(mode) => {
                return Err(PremanError::new(format!("\"{mode}\" is not a TLS mode"))
                    .with_details([format!("modes: {}", TLS_MODES.join(", "))]));
            }
        }
        self.apply_login(kafka)?;
        if let Some(url) = &self.registry {
            kafka.schema_registry = (!url.trim().is_empty()).then(|| SchemaRegistry {
                url: url.trim().to_owned(),
            });
        }
        Ok(())
    }

    fn apply_login(&self, kafka: &mut KafkaConnection) -> Result<(), PremanError> {
        if self.sasl.as_deref() == Some(NO_LOGIN) {
            if self.username.is_some() || self.password.is_some() {
                return Err(
                    PremanError::new("a cluster without a login has no username").with_details([
                        "leave username and password out, or name the sasl mechanism",
                    ]),
                );
            }
            kafka.sasl = None;
            return Ok(());
        }
        if self.sasl.is_none() && self.username.is_none() && self.password.is_none() {
            return Ok(());
        }
        let saved = kafka.sasl.take();
        let mechanism = self
            .sasl
            .clone()
            .or_else(|| saved.as_ref().map(|sasl| sasl.mechanism.clone()))
            .ok_or_else(|| {
                PremanError::new("a login needs its SASL mechanism")
                    .with_details([format!("sasl: {}", SASL_MECHANISMS.join(", "))])
            })?;
        let username = self
            .username
            .clone()
            .or_else(|| saved.as_ref().map(|sasl| sasl.username.clone()))
            .unwrap_or_default();
        let password = self
            .password
            .clone()
            .or_else(|| saved.map(|sasl| sasl.password))
            .ok_or_else(|| {
                PremanError::new("a SASL login needs a password").with_details([
                    "a {{variable}} from a personal environment keeps it out of the workspace",
                ])
            })?;
        kafka.sasl = Some(KafkaSasl {
            mechanism,
            username,
            password,
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn some(text: &str) -> Option<String> {
        Some(text.to_owned())
    }

    fn cluster() -> ConnectionSpec {
        ConnectionFields {
            brokers: Some(vec!["a:9093,b:9093".into(), "{{more}}".into()]),
            tls: some("verify"),
            sasl: some("scram-sha-512"),
            username: some("app"),
            password: some("{{pw}}"),
            registry: some("https://registry:8081"),
            ..ConnectionFields::default()
        }
        .apply(None)
        .unwrap()
    }

    fn refused(fields: &ConnectionFields, saved: Option<&ConnectionSpec>) -> String {
        fields.apply(saved).unwrap_err().message
    }

    #[test]
    fn given_the_fields_of_a_cluster_when_new_then_its_kind_needs_no_naming() {
        assert_eq!(
            serde_json::to_string(&cluster()).unwrap(),
            r#"{"kind":"kafka","brokers":["a:9093","b:9093","{{more}}"],"secureConnection":true,"sasl":{"mechanism":"scram-sha-512","username":"app","password":"{{pw}}"},"schemaRegistry":{"url":"https://registry:8081"}}"#
        );
    }

    #[test]
    fn given_passwords_in_the_fields_when_debugged_then_none_is_printed() {
        let printed = format!(
            "{:?}",
            ConnectionFields {
                url: some("mysql://app:s3cret@h/db"),
                brokers: Some(vec!["app:s3cret@h:9092".into()]),
                password: some("s3cret"),
                registry: some("https://key:s3cret@reg.example"),
                ..ConnectionFields::default()
            }
        );
        assert!(!printed.contains("s3cret"), "{printed}");
    }

    #[test]
    fn given_one_field_when_changed_then_the_others_stay() {
        let changed = ConnectionFields {
            username: some("reader"),
            ..ConnectionFields::default()
        }
        .apply(Some(&cluster()))
        .unwrap();
        let mut expected = cluster().as_kafka().unwrap().clone();
        expected.sasl.as_mut().unwrap().username = "reader".into();
        assert_eq!(changed, ConnectionSpec::Kafka(expected));
    }

    #[test]
    fn given_none_and_an_empty_registry_when_changed_then_both_are_dropped() {
        let changed = ConnectionFields {
            sasl: some("none"),
            registry: some(""),
            tls: some("off"),
            ..ConnectionFields::default()
        }
        .apply(Some(&cluster()))
        .unwrap();
        assert_eq!(
            changed,
            ConnectionSpec::Kafka(KafkaConnection::with_brokers([
                "a:9093", "b:9093", "{{more}}"
            ]))
        );
    }

    #[test]
    fn given_a_redis_url_when_new_then_its_kind_needs_no_naming() {
        let of = |kind: Option<&str>, url: &str| {
            ConnectionFields {
                kind: kind.map(str::to_owned),
                url: some(url),
                ..ConnectionFields::default()
            }
            .apply(None)
            .map_err(|error| error.message)
        };
        for url in ["redis://localhost:6379", "rediss://app:{{pw}}@h/2"] {
            assert_eq!(of(None, url), Ok(ConnectionSpec::redis(url)));
        }
        assert_eq!(
            of(None, "{{cacheUrl}}"),
            Ok(ConnectionSpec::sql("{{cacheUrl}}"))
        );
        assert_eq!(
            of(Some("redis"), "{{cacheUrl}}"),
            Ok(ConnectionSpec::redis("{{cacheUrl}}"))
        );
        assert_eq!(
            of(Some("redis"), ""),
            Err("a Redis connection needs a url".into())
        );
        assert_eq!(
            of(Some("redis"), "mysql://h/db"),
            Err("connection url \"mysql://h/db\" is not a Redis url".into())
        );
    }

    #[test]
    fn given_fields_that_do_not_fit_when_applied_then_the_error_names_them() {
        let none = ConnectionFields::default;
        assert_eq!(
            refused(
                &ConnectionFields {
                    url: some("x"),
                    ..none()
                },
                Some(&cluster())
            ),
            "a Kafka connection has no url"
        );
        assert_eq!(
            refused(
                &ConnectionFields {
                    kind: some("sql"),
                    ..none()
                },
                Some(&cluster())
            ),
            "a Kafka connection cannot become a SQL one"
        );
        assert_eq!(refused(&none(), None), "a new connection needs its kind");
        assert_eq!(
            refused(
                &ConnectionFields {
                    kind: some("sql"),
                    ..none()
                },
                None
            ),
            "a SQL connection needs a url"
        );
        assert_eq!(
            refused(
                &ConnectionFields {
                    tls: some("on"),
                    ..none()
                },
                Some(&cluster())
            ),
            "\"on\" is not a TLS mode"
        );
        let plain = ConnectionSpec::Kafka(KafkaConnection::with_brokers(["a:1"]));
        assert_eq!(
            refused(
                &ConnectionFields {
                    username: some("app"),
                    ..none()
                },
                Some(&plain)
            ),
            "a login needs its SASL mechanism"
        );
        assert_eq!(
            refused(
                &ConnectionFields {
                    sasl: some("plain"),
                    username: some("app"),
                    ..none()
                },
                Some(&plain)
            ),
            "a SASL login needs a password"
        );
        assert_eq!(
            refused(
                &ConnectionFields {
                    password: some("•••••"),
                    ..none()
                },
                Some(&cluster())
            ),
            "sasl.password holds a masked password, not a password"
        );
    }
}
