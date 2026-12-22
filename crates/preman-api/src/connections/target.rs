//! What a request that names a connection reaches in an environment, read the way a run reads it:
//! what the page shows over a request's verb and what its picker marks as current.

use preman_connection::{ConnectionKind, ConnectionSpec};
use preman_errors::PremanError;
use preman_sql_url::MASKED_PASSWORD;
use preman_vars::store::VariableStore;
use preman_workspace::connections::{Connection, Connections, load_connections};
use serde::Serialize;

use crate::sql::{SqlHop, mask_hops, read_in};
use crate::variables::reader_stores;

const PASSWORD_FIELD_END: &str = "password";

/// The connection a request reaches, its passwords masked.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionTarget {
    /// The connection's name once every variable in it resolved.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connection: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// With every variable a layer sets filled in; absent when no connection is known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spec: Option<ConnectionSpec>,
    pub hops: Vec<SqlHop>,
    /// Variables no layer sets.
    pub missing: Vec<String>,
    /// Why no connection is known when no unset variable is to blame.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

impl ConnectionTarget {
    fn learn(&mut self, hops: Vec<SqlHop>, missing: Vec<String>) {
        for hop in hops {
            if !self.hops.iter().any(|known| known.token == hop.token) {
                self.hops.push(hop);
            }
        }
        for token in missing {
            if !self.missing.contains(&token) {
                self.missing.push(token);
            }
        }
    }
}

/// Which `kind` of connection the request at `at`, naming `connection`, reaches in `environment`.
pub fn target(
    root: &str,
    kind: ConnectionKind,
    connection: &str,
    environment: Option<&str>,
    at: Option<&str>,
) -> Result<ConnectionTarget, PremanError> {
    let store = reader_stores(root, environment, &[at.unwrap_or_default()])?
        .pop()
        .unwrap_or_default();
    target_in(&store, &load_connections(root)?, kind, connection)
}

fn target_in(
    store: &VariableStore,
    connections: &Connections,
    kind: ConnectionKind,
    authored: &str,
) -> Result<ConnectionTarget, PremanError> {
    let name = read_in(store, authored)?;
    let mut target = ConnectionTarget::default();
    let known = name.known() && !name.text.trim().is_empty();
    target.learn(name.hops, name.missing);
    if !known {
        return Ok(target);
    }
    let connection = match of_kind(connections, kind, &name.text) {
        Ok(connection) => connection,
        Err(error) => {
            target.connection = Some(name.text);
            target.problem = Some(error.message);
            return Ok(target);
        }
    };
    target.connection = Some(connection.name.clone());
    target.label = connection.label.clone();
    for (field, text) in connection.spec.texts() {
        let mut reading = read_in(store, &text)?;
        if field.ends_with(PASSWORD_FIELD_END) {
            for hop in &mut reading.hops {
                MASKED_PASSWORD.clone_into(&mut hop.value);
            }
        } else {
            mask_hops(&text, &mut reading.hops);
        }
        target.learn(reading.hops, reading.missing);
    }
    let resolved = connection
        .spec
        .map_texts(|text| read_in(store, text).map(|reading| reading.text))?;
    target.spec = Some(resolved.masked());
    Ok(target)
}

fn of_kind<'a>(
    connections: &'a Connections,
    kind: ConnectionKind,
    name: &str,
) -> Result<&'a Connection, PremanError> {
    match kind {
        ConnectionKind::Sql => connections.sql(name).map(drop),
        ConnectionKind::Kafka => connections.kafka(name).map(drop),
    }?;
    connections.named(name)
}
