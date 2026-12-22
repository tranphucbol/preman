//! Moving one kafka-request from its own brokers to a saved connection (record 137). Only that
//! request's file and `connections.yaml` change, and only the lines the move is about.

use preman_auth::credentials::sasl_as_written;
use preman_connection::{ConnectionSpec, KafkaConnection, KafkaSasl, SchemaRegistry};
use preman_errors::PremanError;
use preman_workspace::collections::{RequestEntry, list_requests};
use preman_workspace::connections::load_connections;
use preman_workspace::discover::require_workspace;
use preman_workspace::files::{ScriptLevel, resolve_auth};
use preman_workspace::kafka_cluster::{
    BROKERS_FIELD, REGISTRY_SOURCE, SCHEMA_FIELD, SCHEMA_URL_FIELD, SECURE_FIELD, SETTINGS_FIELD,
    STRICT_FIELD, connection_name, on_connection, own_auth,
};
use preman_workspace::request_file::KAFKA_KIND;
use preman_workspace::text::read_utf8;
use preman_yaml::Value;
use preman_yaml::parse::{Mode, parse};
use serde::Serialize;

use crate::mutate::replace_file_text;

const SCHEMA_SOURCE_FIELD: &str = "source";

/// The cluster a request holds itself, as the connection it would become.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnCluster {
    /// As written, its passwords masked.
    pub spec: ConnectionSpec,
    /// The saved connection that already holds these values, which a move uses.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub same: Option<String>,
    /// The collection or folder whose login the request inherits, which the connection takes too.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inherited: Option<String>,
}

/// Where a moved request runs now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MovedRequest {
    pub connection: String,
    /// False when a saved connection already held the same values.
    pub created: bool,
}

struct OwnRequest {
    file: String,
    text: String,
    cluster: KafkaConnection,
    inherited: Option<String>,
}

fn kafka_request(root: &str, id: &str) -> Result<(RequestEntry, String, Value), PremanError> {
    let ws = require_workspace(root)?;
    let entry = list_requests(&ws)?
        .into_iter()
        .find(|entry| entry.file == id)
        .ok_or_else(|| {
            PremanError::new(format!("no request at {id}"))
                .with_details(["name it by its file, from the workspace root"])
        })?;
    if entry.kind != KAFKA_KIND {
        return Err(
            PremanError::new(format!("\"{}\" is not a Kafka request", entry.name))
                .with_details([format!("its kind is {}", entry.kind)]),
        );
    }
    let text = read_utf8(&entry.file_path)
        .map_err(|cause| PremanError::new(format!("could not read {id}")).with_details([cause]))?;
    let request = parse(&text, Mode::Lenient)
        .map_err(|cause| PremanError::new(format!("could not parse {id}")).with_details([cause]))?;
    Ok((entry, text, request))
}

fn own_brokers(request: &Value) -> Vec<String> {
    let Some(Value::Seq(brokers)) = request.get(BROKERS_FIELD) else {
        return Vec::new();
    };
    brokers
        .iter()
        .filter_map(Value::as_str)
        .filter(|broker| !broker.trim().is_empty())
        .map(str::to_owned)
        .collect()
}

fn setting(request: &Value, name: &str, unset: bool) -> bool {
    match request
        .get(SETTINGS_FIELD)
        .and_then(|settings| settings.get(name))
    {
        Some(Value::Bool(set)) => *set,
        _ => unset,
    }
}

fn own_registry(request: &Value) -> Option<SchemaRegistry> {
    let schema = request.get(SCHEMA_FIELD)?;
    if schema.get(SCHEMA_SOURCE_FIELD)?.as_str()? != REGISTRY_SOURCE {
        return None;
    }
    let url = schema.get(SCHEMA_URL_FIELD)?.as_str()?.trim();
    (!url.is_empty()).then(|| SchemaRegistry {
        url: url.to_owned(),
    })
}

fn read_own(root: &str, id: &str) -> Result<OwnRequest, PremanError> {
    let (entry, text, request) = kafka_request(root, id)?;
    if let Some(name) = connection_name(&request) {
        return Err(PremanError::new(format!(
            "\"{}\" already runs on the connection \"{name}\"",
            entry.name
        ))
        .with_details(["it holds no brokers of its own to move"]));
    }
    let brokers = own_brokers(&request);
    if brokers.is_empty() {
        return Err(
            PremanError::new(format!("\"{}\" names no Kafka broker", entry.name))
                .with_details(["there is nothing to move: name a saved connection instead"]),
        );
    }
    let auth = resolve_auth(&entry, own_auth(&request));
    let login = sasl_as_written(auth.as_ref().map(|auth| &auth.auth))?;
    let inherited = auth
        .filter(|auth| login.is_some() && auth.origin.level != ScriptLevel::Request)
        .map(|auth| auth.origin.label);
    let mut cluster = KafkaConnection::with_brokers(brokers);
    cluster.secure_connection = setting(&request, SECURE_FIELD, false);
    cluster.strict_ssl = setting(&request, STRICT_FIELD, true);
    cluster.sasl = login.map(|login| KafkaSasl {
        mechanism: login.mechanism,
        username: login.username,
        password: login.password,
    });
    cluster.schema_registry = own_registry(&request);
    Ok(OwnRequest {
        file: entry.file_path,
        text,
        cluster,
        inherited,
    })
}

/// `strictSSL` tells two clusters apart only where a certificate may be checked: at the brokers
/// under TLS, and at the registry, whose own url says whether it uses TLS.
fn same_cluster(one: &KafkaConnection, other: &KafkaConnection) -> bool {
    let checks = one.secure_connection || one.schema_registry.is_some();
    one.broker_list() == other.broker_list()
        && one.secure_connection == other.secure_connection
        && (!checks || one.strict_ssl == other.strict_ssl)
        && one.sasl == other.sasl
        && one.schema_registry == other.schema_registry
}

fn saved_as(root: &str, cluster: &KafkaConnection) -> Result<Option<String>, PremanError> {
    Ok(load_connections(root)?
        .list
        .into_iter()
        .find(|saved| {
            saved
                .spec
                .as_kafka()
                .is_some_and(|saved| same_cluster(saved, cluster))
        })
        .map(|saved| saved.name))
}

fn moved(id: &str, text: &str, name: &str) -> Result<String, PremanError> {
    on_connection(text, name)
        .map_err(|cause| PremanError::new(format!("could not edit {id}")).with_details([cause]))
}

/// What moving the request at `id` would save, and whether a connection holds it already.
pub fn own_cluster(root: &str, id: &str) -> Result<OwnCluster, PremanError> {
    let own = read_own(root, id)?;
    Ok(OwnCluster {
        same: saved_as(root, &own.cluster)?,
        spec: ConnectionSpec::Kafka(own.cluster).masked(),
        inherited: own.inherited,
    })
}

/// Saves the request's own brokers, login, TLS and registry as the connection `name` and points
/// the request at it. When a saved connection holds the same values the request uses that one. A
/// request that cannot be written leaves no new connection behind.
pub fn move_to_connection(root: &str, id: &str, name: &str) -> Result<MovedRequest, PremanError> {
    let own = read_own(root, id)?;
    let same = saved_as(root, &own.cluster)?;
    let created = same.is_none();
    let connection = same.unwrap_or_else(|| name.trim().to_owned());
    let text = moved(id, &own.text, &connection)?;
    if created {
        super::save(
            root,
            None,
            &connection,
            &ConnectionSpec::Kafka(own.cluster),
            None,
        )?;
    }
    if let Err(error) = replace_file_text(&own.file, &text) {
        return Err(if created {
            taken_back(root, &connection, error)
        } else {
            error
        });
    }
    Ok(MovedRequest {
        connection,
        created,
    })
}

/// `error`, once the connection the move added is gone again; or saying that it is still there.
fn taken_back(root: &str, added: &str, mut error: PremanError) -> PremanError {
    if let Err(kept) = super::delete(root, added) {
        error.message = format!(
            "{}; the connection \"{added}\" was added and could not be removed: {}",
            error.message, kept.message
        );
    }
    error
}

/// Points the request at the saved connection `name`, dropping the brokers, login, TLS and
/// registry it held itself.
pub fn use_connection(root: &str, id: &str, name: &str) -> Result<(), PremanError> {
    let (entry, text, _) = kafka_request(root, id)?;
    load_connections(root)?.kafka(name)?;
    replace_file_text(&entry.file_path, &moved(id, &text, name)?)
}
