//! What the engine answers about the connections of `.postman/connections.yaml` (records 134 and
//! 137), mirroring `preman_api::connections`. What a connection holds is `preman-connection`, the
//! same type in the engine and the page, and a url's fields and their sync with it are
//! `preman-sql-url`: both re-exported here, so the page edits either without a round trip.

use serde::{Deserialize, Serialize};

pub use preman_connection::{
    ConnectionFacts, ConnectionFields, ConnectionKind, ConnectionSpec, FactRow, KafkaConnection, KafkaSasl,
    RedisConnection, RegistryFacts, SASL_MECHANISMS, SchemaRegistry, SqlConnection,
};
pub use preman_sql_url as url;

/// Where a `{{variable}}` takes its value from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VariableSource {
    pub token: String,
    /// `globals`, `collection` or `environment`; absent when no layer sets it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<String>,
    #[serde(default)]
    pub personal: bool,
}

/// A connection read in an environment, for the sidebar and the picker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionPlace {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// As written, its passwords masked.
    pub spec: ConnectionSpec,
    /// The database of a SQL connection's resolved url: `mysql`, `mariadb`, `tidb`, `postgres` or `sqlite`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub database: Option<String>,
    /// `host:port`, a SQLite connection's file, or a cluster's first broker (`host:port +2`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
    #[serde(default)]
    pub missing: Vec<String>,
}

/// One connection as its tab edits it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionDetail {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// As written, passwords included: the tab writes it back and masks it itself.
    pub spec: ConnectionSpec,
    #[serde(default)]
    pub variables: Vec<VariableSource>,
}

/// What one test of a connection found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionTest {
    pub ok: bool,
    pub duration_ms: u64,
    #[serde(flatten)]
    pub facts: ConnectionFacts,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// The line under the message: the server's code, or the cause of an unreachable server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// The field a failure points at when a variable fills it: `password`, `host`, `brokers`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variable: Option<VariableSource>,
}

/// A request that reaches a connection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionUse {
    pub id: String,
    pub name: String,
    pub collection: String,
    pub location: String,
    /// The variable it names the connection through.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub through: Option<String>,
}

/// A password moved into a personal environment: the variable that holds it, and the
/// connection naming it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MovedPassword {
    pub variable: String,
    pub spec: ConnectionSpec,
}

/// The connection a request reaches in an environment, its passwords masked.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionTarget {
    /// The connection's name once every variable in it resolved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// With every variable a layer sets filled in; absent when no connection is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec: Option<ConnectionSpec>,
    #[serde(default)]
    pub hops: Vec<crate::SqlHop>,
    #[serde(default)]
    pub missing: Vec<String>,
    /// Why no connection is known when no unset variable is to blame.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

/// The cluster a Kafka request holds itself, as the connection it would become.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnCluster {
    /// As written, its passwords masked.
    pub spec: ConnectionSpec,
    /// The saved connection that already holds these values, which a move uses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub same: Option<String>,
    /// The collection or folder whose login the request inherits, which the connection takes too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inherited: Option<String>,
}

/// The connection a moved Kafka request runs on now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MovedRequest {
    pub connection: String,
    /// False when a saved connection already held the same values.
    pub created: bool,
}
