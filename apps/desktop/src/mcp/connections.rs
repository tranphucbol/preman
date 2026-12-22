//! The saved connection tools (record 137): databases and Kafka clusters alike, over the engine
//! calls the connection's tab makes. Reading and testing are always offered. Creating, changing,
//! renaming, duplicating and deleting are edits, and write `.postman/connections.yaml` at once, so
//! they also need the direct-write switch the flow tools use (record 136).
//!
//! No answer holds a password that is written out: what the engine reads is masked here, and a
//! mask sent back is refused.

use axum::http::request::Parts;
use protocol::EngineCall;
use protocol::connection::{ConnectionDetail, ConnectionFields, ConnectionSpec};
use rmcp::handler::server::common::Extension;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::schemars::JsonSchema;
use rmcp::{ErrorData, tool, tool_router};
use serde::Deserialize;
use serde_json::{Value, json};

use super::Shared;
use super::tools::{Answer, Called, Refusal, Server, catalog, engine, workspace};

pub(super) const CONNECTION_EDIT_TOOLS: [&str; 5] = [
    "create_connection",
    "edit_connection",
    "rename_connection",
    "duplicate_connection",
    "delete_connection",
];

#[derive(Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
pub struct ListConnections {
    /// The workspace's name or root. Defaults to the one open in the window.
    #[serde(default)]
    workspace: Option<String>,
    /// The environment that resolves the connections' variables. Defaults to the window's.
    #[serde(default)]
    environment: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
pub struct OneConnection {
    /// The workspace's name or root. Defaults to the one open in the window.
    #[serde(default)]
    workspace: Option<String>,
    /// The connection's name, as `list_connections` gives it.
    connection: String,
    /// The environment that resolves the connection's variables. Defaults to the window's.
    #[serde(default)]
    environment: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
pub struct WriteConnection {
    /// The workspace's name or root. Defaults to the one open in the window.
    #[serde(default)]
    workspace: Option<String>,
    /// The connection's name: a new one to create, or the saved one to change.
    connection: String,
    #[serde(flatten)]
    fields: Fields,
}

#[derive(Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
struct Fields {
    /// `sql` or `kafka`. A new connection takes it from its fields when absent; a saved one keeps
    /// its kind.
    #[serde(default)]
    kind: Option<String>,
    /// SQL: the database's url. Put its password in a `{{variable}}`.
    #[serde(default)]
    url: Option<String>,
    /// Kafka: the brokers, `host:port` each.
    #[serde(default)]
    brokers: Option<Vec<String>>,
    /// Kafka: `off`, `encrypt` (TLS without checking the certificate) or `verify`.
    #[serde(default)]
    tls: Option<String>,
    /// Kafka: `plain`, `scram-sha-256` or `scram-sha-512`; `none` drops the login.
    #[serde(default)]
    sasl: Option<String>,
    /// Kafka: the login's user name.
    #[serde(default)]
    username: Option<String>,
    /// Kafka: the login's password, best a `{{variable}}`: the file goes into git.
    #[serde(default)]
    password: Option<String>,
    /// Kafka: the schema registry's url; empty drops it.
    #[serde(default)]
    registry: Option<String>,
    /// What the connection is for; empty drops it.
    #[serde(default)]
    label: Option<String>,
}

impl Fields {
    fn split(self) -> (ConnectionFields, Option<String>) {
        let fields = ConnectionFields {
            kind: self.kind,
            url: self.url,
            brokers: self.brokers,
            tls: self.tls,
            sasl: self.sasl,
            username: self.username,
            password: self.password,
            registry: self.registry,
        };
        (fields, self.label)
    }
}

#[derive(Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
pub struct RenameConnection {
    /// The workspace's name or root. Defaults to the one open in the window.
    #[serde(default)]
    workspace: Option<String>,
    /// The connection's name, as `list_connections` gives it.
    connection: String,
    /// Its new name.
    name: String,
}

#[tool_router(router = connection_router, vis = "pub(super)")]
impl Server {
    #[tool(
        name = "list_connections",
        description = "The workspace's saved connections, databases and Kafka clusters: each one's name, label, kind, fields with passwords masked, the host it reaches and the variables that are not set.",
        annotations(read_only_hint = true)
    )]
    async fn list_connections(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<ListConnections>,
    ) -> Result<CallToolResult, ErrorData> {
        let called = Called::new(&self.shared, &parts, args.workspace.clone(), None);
        self.serve("list_connections", called, move |shared| {
            let root = workspace(shared, args.workspace.as_deref())?;
            let environment = environment(shared, &root, args.environment)?;
            let places = engine(shared, &root, EngineCall::ConnectionPlaces { environment })?;
            Ok(json!({ "connections": places }))
        })
        .await
    }

    #[tool(
        name = "read_connection",
        description = "One saved connection: its fields with passwords masked, where each of its variables takes its value, and the requests that use it.",
        annotations(read_only_hint = true)
    )]
    async fn read_connection(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<OneConnection>,
    ) -> Result<CallToolResult, ErrorData> {
        let called = Called::new(
            &self.shared,
            &parts,
            args.workspace.clone(),
            Some(args.connection.clone()),
        );
        self.serve("read_connection", called, move |shared| {
            let root = workspace(shared, args.workspace.as_deref())?;
            let environment = environment(shared, &root, args.environment)?;
            described(shared, &root, &args.connection, environment)
        })
        .await
    }

    #[tool(
        name = "test_connection",
        description = "Connects once to a saved connection and closes: a database's server version, or a Kafka cluster's brokers, topics, TLS and schema registry. `ok: false` comes with the reason and, when a variable is to blame, the variable.",
        annotations(read_only_hint = true)
    )]
    async fn test_connection(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<OneConnection>,
    ) -> Result<CallToolResult, ErrorData> {
        let called = Called::new(
            &self.shared,
            &parts,
            args.workspace.clone(),
            Some(args.connection.clone()),
        );
        self.serve("test_connection", called, move |shared| {
            let root = workspace(shared, args.workspace.as_deref())?;
            let environment = environment(shared, &root, args.environment)?;
            let spec = detail(shared, &root, &args.connection, environment.clone())?.spec;
            engine(shared, &root, EngineCall::ConnectionTest { spec, environment })
        })
        .await
    }

    #[tool(
        name = "create_connection",
        description = "Saves a new connection: a database by its url, or a Kafka cluster by its brokers, login, TLS and schema registry. Requires Edit access and Write the collection when asked; .postman/connections.yaml is written immediately. It goes into git, so name a {{variable}} where a password belongs.",
        annotations(read_only_hint = false, destructive_hint = false)
    )]
    async fn create_connection(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<WriteConnection>,
    ) -> Result<CallToolResult, ErrorData> {
        let called = Called::new(
            &self.shared,
            &parts,
            args.workspace.clone(),
            Some(args.connection.clone()),
        );
        self.serve("create_connection", called, move |shared| {
            may_write_connections(shared)?;
            let root = workspace(shared, args.workspace.as_deref())?;
            let (fields, label) = args.fields.split();
            let spec = fields.apply(None)?;
            save(shared, &root, None, args.connection, spec, label)
        })
        .await
    }

    #[tool(
        name = "edit_connection",
        description = "Changes the fields given of a saved connection and keeps the others, its password included. Requires Edit access and Write the collection when asked; .postman/connections.yaml is written immediately.",
        annotations(read_only_hint = false, destructive_hint = true, idempotent_hint = true)
    )]
    async fn edit_connection(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<WriteConnection>,
    ) -> Result<CallToolResult, ErrorData> {
        let called = Called::new(
            &self.shared,
            &parts,
            args.workspace.clone(),
            Some(args.connection.clone()),
        );
        self.serve("edit_connection", called, move |shared| {
            may_write_connections(shared)?;
            let root = workspace(shared, args.workspace.as_deref())?;
            let saved = detail(shared, &root, &args.connection, None)?;
            let (fields, label) = args.fields.split();
            let spec = fields.apply(Some(&saved.spec))?;
            if fields.is_empty() && label.is_none() {
                return Err(
                    Refusal::new(format!("nothing to change on the connection \"{}\"", args.connection))
                        .with_details(vec!["give the fields to change, or a label".to_owned()]),
                );
            }
            let previous = Some(args.connection.clone());
            save(shared, &root, previous, args.connection, spec, label.or(saved.label))
        })
        .await
    }

    #[tool(
        name = "rename_connection",
        description = "Renames a saved connection. Requests keep the name they hold: `stillNamedBy` lists those that used the old one. Requires Edit access and Write the collection when asked.",
        annotations(read_only_hint = false, destructive_hint = true)
    )]
    async fn rename_connection(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<RenameConnection>,
    ) -> Result<CallToolResult, ErrorData> {
        let called = Called::new(
            &self.shared,
            &parts,
            args.workspace.clone(),
            Some(args.connection.clone()),
        );
        self.serve("rename_connection", called, move |shared| {
            may_write_connections(shared)?;
            let root = workspace(shared, args.workspace.as_deref())?;
            let environment = environment(shared, &root, None)?;
            let saved = detail(shared, &root, &args.connection, None)?;
            let still_named_by = used_by(shared, &root, &args.connection, environment)?;
            let name = args.name.trim().to_owned();
            let previous = Some(args.connection.clone());
            save(shared, &root, previous, name.clone(), saved.spec, saved.label)?;
            Ok(json!({ "name": args.connection, "renamedTo": name, "stillNamedBy": still_named_by }))
        })
        .await
    }

    #[tool(
        name = "duplicate_connection",
        description = "Copies a saved connection under a free name, which is the answer. Requires Edit access and Write the collection when asked.",
        annotations(read_only_hint = false, destructive_hint = false)
    )]
    async fn duplicate_connection(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<OneConnection>,
    ) -> Result<CallToolResult, ErrorData> {
        let called = Called::new(
            &self.shared,
            &parts,
            args.workspace.clone(),
            Some(args.connection.clone()),
        );
        self.serve("duplicate_connection", called, move |shared| {
            may_write_connections(shared)?;
            let root = workspace(shared, args.workspace.as_deref())?;
            let call = EngineCall::ConnectionDuplicate { name: args.connection };
            Ok(json!({ "name": engine(shared, &root, call)? }))
        })
        .await
    }

    #[tool(
        name = "delete_connection",
        description = "Deletes a saved connection. Requests are not changed: `stillNamedBy` lists those that name it and will not run. Requires Edit access and Write the collection when asked.",
        annotations(read_only_hint = false, destructive_hint = true)
    )]
    async fn delete_connection(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<OneConnection>,
    ) -> Result<CallToolResult, ErrorData> {
        let called = Called::new(
            &self.shared,
            &parts,
            args.workspace.clone(),
            Some(args.connection.clone()),
        );
        self.serve("delete_connection", called, move |shared| {
            may_write_connections(shared)?;
            let root = workspace(shared, args.workspace.as_deref())?;
            let environment = environment(shared, &root, args.environment)?;
            let still_named_by = used_by(shared, &root, &args.connection, environment)?;
            let name = args.connection.clone();
            engine(shared, &root, EngineCall::ConnectionDelete { name })?;
            Ok(json!({ "name": args.connection, "stillNamedBy": still_named_by }))
        })
        .await
    }
}

/// Connections have no draft either, so they need the same explicit access as flows.
fn may_write_connections(shared: &Shared) -> Result<(), Refusal> {
    if shared.settings().write_collection {
        return Ok(());
    }
    Err(
        Refusal::new("Settings → MCP does not allow agents to write the collection").with_details(vec![
            "the connection tools write .postman/connections.yaml immediately; enable “Write the collection when asked” or edit the connection in the window".to_owned(),
        ]),
    )
}

/// The environment to resolve in: the one given, else the window's, else the only one there is,
/// as a run picks it.
fn environment(shared: &Shared, root: &str, given: Option<String>) -> Result<Option<String>, Refusal> {
    if given.is_some() {
        return Ok(given);
    }
    if let Some(chosen) = shared.backend.environment(root) {
        return Ok(chosen);
    }
    Ok(match catalog(shared, root)?.environments.as_slice() {
        [only] => Some(only.name.clone()),
        _ => None,
    })
}

/// The connection as saved, a literal password included: never an answer as it is.
fn detail(shared: &Shared, root: &str, name: &str, environment: Option<String>) -> Result<ConnectionDetail, Refusal> {
    let call = EngineCall::ConnectionRead {
        name: name.to_owned(),
        environment,
    };
    serde_json::from_value(engine(shared, root, call)?)
        .map_err(|error| Refusal::new(format!("the connection could not be read: {error}")))
}

fn used_by(shared: &Shared, root: &str, name: &str, environment: Option<String>) -> Answer {
    let call = EngineCall::ConnectionUsedBy {
        name: name.to_owned(),
        environment,
    };
    engine(shared, root, call)
}

fn described(shared: &Shared, root: &str, name: &str, environment: Option<String>) -> Answer {
    let detail = detail(shared, root, name, environment.clone())?;
    Ok(json!({
        "name": detail.name,
        "label": detail.label,
        "spec": detail.spec.masked(),
        "variables": detail.variables,
        "usedBy": used_by(shared, root, name, environment)?,
    }))
}

/// Writes the connection and answers it as saved, masked.
fn save(
    shared: &Shared,
    root: &str,
    previous: Option<String>,
    name: String,
    spec: ConnectionSpec,
    label: Option<String>,
) -> Result<Value, Refusal> {
    let call = EngineCall::ConnectionSave {
        previous,
        name: name.clone(),
        spec,
        label,
    };
    engine(shared, root, call)?;
    let saved = detail(shared, root, name.trim(), None)?;
    Ok(json!({ "name": saved.name, "label": saved.label, "spec": saved.spec.masked() }))
}
