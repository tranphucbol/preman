//! Which cluster a Kafka request reaches: the saved connection it names, or the one its own
//! fields describe. Never both and never a mix (record 137).

use preman_auth::credentials::SaslCredentials;
use preman_connection::KafkaConnection;
use preman_errors::PremanError;
use preman_vars::store::VariableStore;
use preman_workspace::collections::RequestEntry;
use preman_workspace::connections::load_connections;
use preman_workspace::kafka_cluster::{
    CONNECTION_FIELD, CONNECTION_PATH, PREMAN_FIELD, connection_name, own_fields,
};
use preman_yaml::Value as Yaml;

use crate::kafka::{URL_FIELD, resolve, resolve_brokers, string_list};
use crate::runner::{RunOptions, field};

/// What opens a `{{variable}}`.
const TOKEN_OPEN: &str = "{{";
const MIXED_REMEDY: &str = "a connection is used as a whole: remove them, or remove preman.connection to use the request's own";

const UNNAMED_REMEDY: &str = "set preman.connection to a connection of .postman/connections.yaml";

pub(crate) enum Cluster {
    Own,
    /// A connection of `.postman/connections.yaml`, its variables not resolved yet.
    Named {
        name: String,
        connection: KafkaConnection,
    },
}

fn names_blank(request: &Yaml) -> bool {
    request
        .get(PREMAN_FIELD)
        .is_some_and(|preman| preman.get(CONNECTION_FIELD).is_some())
}

impl Cluster {
    pub(crate) fn of(
        options: &RunOptions<'_>,
        entry: &RequestEntry,
        request: &Yaml,
        store: &VariableStore,
    ) -> Result<Self, PremanError> {
        let own = own_fields(request);
        let Some(authored) = connection_name(request) else {
            // What a new request holds until its connection is picked.
            if own.is_empty() && names_blank(request) {
                return Err(
                    PremanError::new(format!("\"{}\" names no connection", entry.name))
                        .with_details([UNNAMED_REMEDY]),
                );
            }
            return Ok(Self::Own);
        };
        if !own.is_empty() {
            return Err(PremanError::new(format!(
                "\"{}\" names a connection and also sets {}",
                entry.name,
                own.join(", ")
            ))
            .with_details([MIXED_REMEDY]));
        }
        let name = resolve(authored, store, CONNECTION_PATH)?;
        let connection = load_connections(&options.workspace.root)?
            .kafka(&name)?
            .clone();
        Ok(Self::Named { name, connection })
    }

    /// The first broker as written, for `pm.request.url`. While the name is a variable that does
    /// not lead to a connection yet, the name as written stands in for it: a script may still set
    /// the variable.
    pub(crate) fn first_broker(
        options: &RunOptions<'_>,
        entry: &RequestEntry,
        request: &Yaml,
        store: &VariableStore,
    ) -> Result<Option<String>, PremanError> {
        match Self::of(options, entry, request, store) {
            Ok(Self::Own) => Ok(string_list(field(request, URL_FIELD)).into_iter().next()),
            Ok(Self::Named { name, connection }) => match connection.brokers.into_iter().next() {
                Some(broker) => Ok(Some(broker)),
                None => Err(no_broker(&name)),
            },
            Err(error) => connection_name(request)
                .filter(|name| own_fields(request).is_empty() && name.contains(TOKEN_OPEN))
                .map(|name| Some(name.to_owned()))
                .ok_or(error),
        }
    }

    pub(crate) fn brokers(
        &self,
        entry: &RequestEntry,
        request: &Yaml,
        store: &VariableStore,
    ) -> Result<Vec<String>, PremanError> {
        let Self::Named { name, connection } = self else {
            return resolve_brokers(entry, &string_list(field(request, URL_FIELD)), store);
        };
        let mut resolved = connection.clone();
        for broker in &mut resolved.brokers {
            *broker = resolve(broker, store, &label("brokers", name))?;
        }
        let brokers = resolved.broker_list();
        if brokers.is_empty() {
            return Err(no_broker(name));
        }
        Ok(brokers)
    }

    pub(crate) fn name(&self) -> Option<&str> {
        match self {
            Self::Own => None,
            Self::Named { name, .. } => Some(name),
        }
    }
}

fn no_broker(name: &str) -> PremanError {
    PremanError::new(format!("the connection \"{name}\" names no Kafka broker"))
        .with_details(["list its bootstrap servers under brokers, such as localhost:9092"])
}

/// A connection's login with its variables in; the mechanism is read by the caller, as a
/// request's own is.
pub(crate) fn login(
    name: &str,
    connection: &KafkaConnection,
    store: &VariableStore,
) -> Result<Option<SaslCredentials>, PremanError> {
    let Some(sasl) = &connection.sasl else {
        return Ok(None);
    };
    let label = label("login", name);
    let credentials = SaslCredentials {
        mechanism: resolve(&sasl.mechanism, store, &label)?
            .trim()
            .to_lowercase(),
        username: resolve(&sasl.username, store, &label)?,
        password: resolve(&sasl.password, store, &label)?,
    };
    if credentials.username.trim().is_empty() {
        return Err(PremanError::new(format!(
            "the login of the connection \"{name}\" names no username"
        )));
    }
    Ok(Some(credentials))
}

pub(crate) fn registry_url(
    name: &str,
    connection: &KafkaConnection,
    store: &VariableStore,
) -> Result<Option<String>, PremanError> {
    connection
        .schema_registry
        .as_ref()
        .map(|registry| resolve(&registry.url, store, &label("schema registry", name)))
        .transpose()
}

/// `the brokers of the connection "orders_events"`, where a variable did not resolve.
fn label(part: &str, name: &str) -> String {
    format!("the {part} of the connection \"{name}\"")
}
