//! What a test of a connection found out, and the rows every front end shows it as.

use serde::{Deserialize, Serialize};

/// Each kind fills in what its server tells; the rest stays absent.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionFacts {
    /// `MySQL 8.4.13`, `TiDB v8.5.1`, `Postgres 16.4`, `Redis 7.4.1`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    /// The resolved url with its password masked, or the `host:port` of the broker that answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reached: Option<String>,
    /// How many brokers a cluster has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brokers: Option<usize>,
    /// How many topics the login can see.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topics: Option<usize>,
    /// The version and what became of the certificate, or `Off`; absent for a file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_registry: Option<RegistryFacts>,
}

/// A schema registry is asked on its own: a cluster works without it, so a registry that does not
/// answer is a warning and never fails the test.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistryFacts {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subjects: Option<usize>,
    /// Why it did not answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// One line of a test's result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FactRow {
    pub label: &'static str,
    pub value: String,
    pub warning: bool,
}

impl ConnectionFacts {
    pub fn rows(&self) -> Vec<FactRow> {
        let row = |label, value| FactRow {
            label,
            value,
            warning: false,
        };
        [
            self.server.clone().map(|server| row("Server", server)),
            self.reached.clone().map(|reached| row("Reached", reached)),
            self.brokers
                .map(|brokers| row("Brokers", format!("{brokers} in the cluster"))),
            self.topics
                .map(|topics| row("Topics", format!("{topics} this login can see"))),
            self.tls.clone().map(|tls| row("TLS", tls)),
            self.schema_registry.as_ref().map(|registry| FactRow {
                label: "Schema registry",
                value: registry.describe(),
                warning: !registry.ok,
            }),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

impl RegistryFacts {
    fn describe(&self) -> String {
        match (&self.message, self.subjects) {
            (Some(message), _) => message.clone(),
            (None, Some(1)) => "Reached, 1 subject".to_owned(),
            (None, Some(subjects)) => format!("Reached, {subjects} subjects"),
            (None, None) => "Reached".to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(facts: &ConnectionFacts) -> Vec<(&'static str, String, bool)> {
        facts
            .rows()
            .into_iter()
            .map(|row| (row.label, row.value, row.warning))
            .collect()
    }

    #[test]
    fn given_a_cluster_with_a_registry_when_shown_then_each_fact_has_its_row() {
        let facts = ConnectionFacts {
            reached: Some("localhost:9093".to_owned()),
            brokers: Some(3),
            topics: Some(42),
            tls: Some("TLSv1.3, certificate verified".to_owned()),
            schema_registry: Some(RegistryFacts {
                ok: true,
                subjects: Some(18),
                ..RegistryFacts::default()
            }),
            ..ConnectionFacts::default()
        };

        assert_eq!(
            shown(&facts),
            [
                ("Reached", "localhost:9093".to_owned(), false),
                ("Brokers", "3 in the cluster".to_owned(), false),
                ("Topics", "42 this login can see".to_owned(), false),
                ("TLS", "TLSv1.3, certificate verified".to_owned(), false),
                ("Schema registry", "Reached, 18 subjects".to_owned(), false),
            ]
        );
    }

    #[test]
    fn given_a_registry_that_did_not_answer_when_shown_then_its_row_warns_with_the_reason() {
        let facts = ConnectionFacts {
            schema_registry: Some(RegistryFacts {
                message: Some("no answer".to_owned()),
                ..RegistryFacts::default()
            }),
            ..ConnectionFacts::default()
        };

        assert_eq!(
            shown(&facts),
            [("Schema registry", "no answer".to_owned(), true)]
        );
    }
}
