use std::fmt;

use preman_errors::PremanError;
use preman_sql_url::{masked, masked_broker, token_names};
use serde::{Deserialize, Serialize};

use crate::shown;

/// The SASL mechanisms preman's Kafka client speaks, as a file writes them (record 124). Here
/// rather than in the client, which the page cannot build; a test there holds the two equal.
pub const SASL_MECHANISMS: [&str; 3] = ["plain", "scram-sha-256", "scram-sha-512"];
/// Between the brokers of one text: a variable holds the whole list.
const BROKER_SEPARATOR: char = ',';
/// Ends the login of a url, which a broker is not.
const LOGIN_END: char = '@';

/// A Kafka cluster: how a run reaches its brokers and its schema registry. The switches are
/// Postman's `kafka-request` settings under Postman's names, so they read the same in both.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KafkaConnection {
    /// `host:port` each; one may be a `{{variable}}` that holds several with commas between.
    pub brokers: Vec<String>,
    /// TLS to the brokers.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub secure_connection: bool,
    /// Whether the certificate of a broker and of the registry must be valid for its host.
    #[serde(
        rename = "strictSSL",
        default = "strict_by_default",
        skip_serializing_if = "Clone::clone"
    )]
    pub strict_ssl: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sasl: Option<KafkaSasl>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_registry: Option<SchemaRegistry>,
}

fn strict_by_default() -> bool {
    true
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KafkaSasl {
    /// One of [`SASL_MECHANISMS`], or a `{{variable}}`.
    pub mechanism: String,
    pub username: String,
    pub password: String,
}

/// The schema registry. A login it needs is written in the url, as in a request.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaRegistry {
    pub url: String,
}

impl KafkaConnection {
    /// A cluster reached in the clear, without a login.
    pub fn with_brokers(brokers: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            brokers: brokers.into_iter().map(Into::into).collect(),
            secure_connection: false,
            strict_ssl: strict_by_default(),
            sasl: None,
            schema_registry: None,
        }
    }

    /// Each broker on its own, once the variables are in: a text with commas is several.
    pub fn broker_list(&self) -> Vec<String> {
        self.brokers
            .iter()
            .flat_map(|text| text.split(BROKER_SEPARATOR))
            .map(str::trim)
            .filter(|broker| !broker.is_empty())
            .map(str::to_owned)
            .collect()
    }

    pub(crate) fn texts_mut(&mut self) -> Vec<(&'static str, &mut String)> {
        let mut texts: Vec<(&'static str, &mut String)> = self
            .brokers
            .iter_mut()
            .map(|broker| ("brokers", broker))
            .collect();
        if let Some(sasl) = &mut self.sasl {
            texts.push(("sasl.mechanism", &mut sasl.mechanism));
            texts.push(("sasl.username", &mut sasl.username));
            texts.push(("sasl.password", &mut sasl.password));
        }
        if let Some(registry) = &mut self.schema_registry {
            texts.push(("schemaRegistry.url", &mut registry.url));
        }
        texts
    }

    pub fn password(&self) -> Option<&str> {
        self.sasl.as_ref().map(|sasl| sasl.password.as_str())
    }

    pub(crate) fn password_mut(&mut self) -> Option<&mut String> {
        self.sasl.as_mut().map(|sasl| &mut sasl.password)
    }

    pub(crate) fn mask(&mut self) {
        for broker in &mut self.brokers {
            *broker = masked_broker(broker);
        }
        if let Some(sasl) = &mut self.sasl {
            sasl.password = shown(&sasl.password);
        }
        if let Some(registry) = &mut self.schema_registry {
            registry.url = masked(&registry.url);
        }
    }

    pub(crate) fn rows(self) -> Vec<(&'static str, String)> {
        let tls = match (self.secure_connection, self.strict_ssl) {
            (false, _) => "Off",
            (true, true) => "Verify identity",
            (true, false) => "Encrypt",
        };
        let mut rows = vec![
            ("Brokers", self.brokers.join(", ")),
            ("TLS", tls.to_owned()),
        ];
        if let Some(sasl) = self.sasl {
            rows.push(("SASL", sasl.mechanism));
            rows.push(("Username", sasl.username));
            rows.push(("Password", sasl.password));
        }
        if let Some(registry) = self.schema_registry {
            rows.push(("Schema registry", registry.url));
        }
        rows
    }

    pub(crate) fn check(&self) -> Result<(), PremanError> {
        if self.broker_list().is_empty() {
            return Err(PremanError::new("a Kafka connection needs a broker")
                .with_details(["write each as host:port, or a {{variable}} that holds them"]));
        }
        if self.brokers.iter().any(|broker| broker.contains(LOGIN_END)) {
            return Err(PremanError::new("a Kafka broker has no login of its own")
                .with_details(["write each as host:port, and the login under sasl"]));
        }
        if let Some(sasl) = &self.sasl {
            sasl.check()?;
        }
        if let Some(registry) = &self.schema_registry {
            registry.check()?;
        }
        Ok(())
    }
}

impl KafkaSasl {
    fn check(&self) -> Result<(), PremanError> {
        if token_names(&self.mechanism).is_empty()
            && !SASL_MECHANISMS.contains(&self.mechanism.as_str())
        {
            return Err(PremanError::new(format!(
                "\"{}\" is not a SASL mechanism preman speaks",
                self.mechanism
            ))
            .with_details([format!("mechanisms: {}", SASL_MECHANISMS.join(", "))]));
        }
        if self.username.trim().is_empty() {
            return Err(PremanError::new("a SASL login needs a username")
                .with_details(["leave sasl out for a cluster without a login"]));
        }
        Ok(())
    }
}

impl SchemaRegistry {
    fn check(&self) -> Result<(), PremanError> {
        if self.url.trim().is_empty() {
            return Err(PremanError::new("a schema registry needs a url")
                .with_details(["leave schemaRegistry out for a cluster without one"]));
        }
        Ok(())
    }
}

impl fmt::Debug for KafkaSasl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KafkaSasl")
            .field("mechanism", &self.mechanism)
            .field("username", &self.username)
            .field("password", &shown(&self.password))
            .finish()
    }
}

impl fmt::Debug for SchemaRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SchemaRegistry")
            .field("url", &masked(&self.url))
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refused(change: impl FnOnce(&mut KafkaConnection)) -> String {
        let mut kafka = KafkaConnection::with_brokers(["localhost:9092"]);
        change(&mut kafka);
        kafka.check().unwrap_err().message
    }

    fn sasl(mechanism: &str, username: &str) -> Option<KafkaSasl> {
        Some(KafkaSasl {
            mechanism: mechanism.into(),
            username: username.into(),
            password: "{{pw}}".into(),
        })
    }

    fn registry(url: &str) -> Option<SchemaRegistry> {
        Some(SchemaRegistry { url: url.into() })
    }

    #[test]
    fn given_a_cluster_no_run_could_reach_when_checked_then_the_error_names_the_field() {
        assert_eq!(
            refused(|k| k.brokers = vec![" , ".into()]),
            "a Kafka connection needs a broker"
        );
        assert_eq!(
            refused(|k| k.sasl = sasl("gssapi", "app")),
            "\"gssapi\" is not a SASL mechanism preman speaks"
        );
        assert_eq!(
            refused(|k| k.sasl = sasl("plain", "")),
            "a SASL login needs a username"
        );
        assert_eq!(
            refused(|k| k.schema_registry = registry("")),
            "a schema registry needs a url"
        );
    }

    #[test]
    fn given_a_login_typed_into_a_broker_when_checked_and_shown_then_it_is_refused_and_masked() {
        let mut kafka = KafkaConnection::with_brokers(["app:s3cret@h:9092"]);
        let error = kafka.check().unwrap_err();
        assert_eq!(error.message, "a Kafka broker has no login of its own");
        assert!(!format!("{error:?}").contains("s3cret"));
        kafka.mask();
        assert_eq!(kafka.brokers, ["app:•••••@h:9092"]);
    }

    #[test]
    fn given_a_mechanism_in_a_variable_when_checked_then_it_passes() {
        let mut kafka = KafkaConnection::with_brokers(["{{brokers}}"]);
        kafka.sasl = sasl("{{mechanism}}", "app");
        assert_eq!(kafka.check(), Ok(()));
    }

    #[test]
    fn given_a_login_in_the_registry_url_when_masked_then_its_password_is_hidden() {
        let mut kafka = KafkaConnection::with_brokers(["localhost:9092"]);
        kafka.schema_registry = registry("http://a:s3cret@registry:8081");
        assert_eq!(kafka.check(), Ok(()));
        assert!(!format!("{kafka:?}").contains("s3cret"));
        kafka.mask();
        assert!(!kafka.schema_registry.unwrap().url.contains("s3cret"));
    }
}
