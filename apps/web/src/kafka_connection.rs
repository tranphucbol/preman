//! What a Kafka request talks to (records 124 and 137): the saved connection it names and what
//! that reaches, or the brokers it holds itself and the way to move them into a connection.

use std::rc::Rc;

use dioxus::prelude::*;
use protocol::EngineCall;
use protocol::connection::{ConnectionKind, ConnectionTarget, KafkaConnection, MovedRequest, OwnCluster};
use serde_json::Value;

use crate::bridge;
use crate::connection_picker::{ConnectionPicker, PickerCommand};
use crate::connections::{self, ResolvedRows, connection_mark};
use crate::controls::{Button, Field, Variant};
use crate::hooks::use_effect;
use crate::icons;
use crate::method::{CONSUME_LABEL, KAFKA_CLASS, PRODUCE_LABEL};
use crate::model::kafka::{
    MECHANISMS, edit_brokers, edit_connection, edits_onto, on_connection, read_bar_topic, read_brokers, read_connection,
};
use crate::model::request::is_kafka_consumer;
use crate::request_editor::apply;
use crate::session::{SessionStore, commit_and_save};
use crate::token_box::{ClickedToken, token_box};
use crate::workspace::WorkspaceStore;

const CONNECTION_PLACEHOLDER: &str = "orders_events";
const BROKERS_PLACEHOLDER: &str = "{{kafkaBrokers}}";
const READING_TARGET: &str = "Reading the connection";
const MOVE_TITLE: &str = "Move to a connection";
const MOVE_LABEL: &str = "Move";
const FIELDS: &str = "relative flex shrink-0 items-center gap-1";
const VERB: &str = "flex h-control shrink-0 items-center px-1.5 font-mono text-xs font-medium";
const ENVIRONMENT_SCOPE: &str = "environment";

fn verb(data: &Value) -> &'static str {
    if is_kafka_consumer(data) {
        CONSUME_LABEL
    } else {
        PRODUCE_LABEL
    }
}

/// `SCRAM-SHA-512 as orders_app, TLS verified`.
fn login_line(cluster: &KafkaConnection) -> String {
    let login = cluster.sasl.as_ref().map_or_else(
        || "No login".to_owned(),
        |sasl| {
            let mechanism = MECHANISMS
                .iter()
                .find(|(value, _)| *value == sasl.mechanism)
                .map_or(sasl.mechanism.as_str(), |(_, label)| *label);
            format!("{mechanism} as {}", sasl.username)
        },
    );
    let tls = match (cluster.secure_connection, cluster.strict_ssl) {
        (false, _) => "TLS off",
        (true, true) => "TLS verified",
        (true, false) => "TLS not verified",
    };
    format!("{login}, {tls}")
}

/// The verb with the card that says where the request goes, and the connection it names.
#[component]
pub fn ConnectionTargetFields(node_id: String, data: Value) -> Element {
    let workspace = use_context::<WorkspaceStore>();
    let session = use_context::<SessionStore>();
    let mut clicked = use_signal(|| None::<ClickedToken>);
    let connection = read_connection(&data);
    let environment = connections::environment(session);
    let revision = Rc::as_ptr(&workspace.tree.read()).cast::<()>() as usize;
    let writes = (session.variable_writes)();
    let mut target = use_signal(|| None::<Result<ConnectionTarget, String>>);
    let mut asked = use_signal(|| 0_u32);
    let saved = workspace.connections.read().clone();
    let question = (
        connection.clone(),
        environment.clone(),
        node_id.clone(),
        revision,
        writes,
        saved,
    );
    use_effect(use_reactive!(|question| {
        let (connection, environment, at, ..) = question;
        asked += 1;
        let mine = *asked.peek();
        spawn(async move {
            let answer = bridge::engine::<ConnectionTarget>(EngineCall::ConnectionTarget {
                connection_kind: ConnectionKind::Kafka,
                connection,
                environment,
                at: Some(at),
            })
            .await;
            if *asked.peek() == mine {
                target.set(Some(answer.map_err(|error| error.message)));
            }
        });
    }));
    let known = target.read().clone();
    let current = known
        .as_ref()
        .and_then(|answer| answer.as_ref().ok())
        .and_then(|target| target.connection.clone());
    rsx! {
        div {
            id: "kafka-target",
            class: "group relative shrink-0 rounded-sm hover:bg-hover focus:outline-none focus-visible:ring-1 focus-visible:ring-accent",
            tabindex: "0",
            "aria-describedby": "kafka-target-card",
            span { id: "kafka-verb", class: "{VERB} {KAFKA_CLASS}", {verb(&data)} }
            div {
                id: "kafka-target-card",
                role: "tooltip",
                class: "absolute top-full left-0 z-menu mt-1 hidden w-96 flex-col gap-1.5 rounded-popover border border-line-strong bg-panel p-2.5 shadow-popover group-hover:flex group-focus-within:flex",
                match known {
                    None => rsx! { p { class: "text-2xs text-ink-faint", "{READING_TARGET}" } },
                    Some(Err(message)) => rsx! { p { class: "text-2xs text-danger", "{message}" } },
                    Some(Ok(target)) => rsx! { TargetRows { target, environment: environment.clone() } },
                }
            }
        }
        div { class: FIELDS,
            div { class: "w-44",
                Field {
                    id: "kafka-connection",
                    value: connection.clone(),
                    placeholder: CONNECTION_PLACEHOLDER,
                    label: "Connection",
                    mono: true,
                    on_token: move |token: ClickedToken| clicked.set(Some(token)),
                    on_commit: {
                        let node_id = node_id.clone();
                        move |typed: String| {
                            if typed != connection {
                                apply(workspace, &node_id, vec![edit_connection(&typed)]);
                            }
                        }
                    },
                }
            }
            {token_box(clicked)}
            ConnectionPicker {
                prefix: "kafka",
                kind: ConnectionKind::Kafka,
                side: "left-0",
                current,
                on_pick: move |name: String| apply(workspace, &node_id, edits_onto(&data, &name)),
            }
        }
    }
}

#[component]
fn TargetRows(target: ConnectionTarget, environment: Option<String>) -> Element {
    let mut hops = target.hops;
    if let Some(name) = &environment {
        for hop in hops.iter_mut().filter(|hop| hop.scope == ENVIRONMENT_SCOPE) {
            hop.scope.clone_from(name);
        }
    }
    let nameless = target.connection.is_none() && target.missing.is_empty() && target.problem.is_none();
    rsx! {
        if let Some(name) = &target.connection {
            p { class: "flex items-center gap-2",
                {connection_mark(ConnectionKind::Kafka, None)}
                span { class: "truncate font-mono text-xs font-medium text-ink", "{name}" }
            }
        }
        if nameless {
            p { class: "text-2xs text-ink-faint", "No connection picked." }
        }
        if let Some(label) = &target.label {
            p { class: "truncate text-xs text-ink-faint", "{label}" }
        }
        ResolvedRows { hops, missing: target.missing, environment }
        if let Some(cluster) = target.spec.as_ref().and_then(|spec| spec.as_kafka()) {
            div { id: "kafka-target-brokers", class: "font-mono text-2xs text-ink-dim",
                for broker in cluster.broker_list() {
                    p { key: "{broker}", class: "truncate", "{broker}" }
                }
            }
            p { id: "kafka-target-login", class: "text-xs text-ink-faint", {login_line(cluster)} }
        }
        if let Some(problem) = &target.problem {
            p { class: "text-2xs text-danger", "{problem}" }
        }
    }
}

/// The verb and the brokers a request holds itself, with the way onto a connection.
#[component]
pub fn OwnBrokers(node_id: String, data: Value) -> Element {
    let workspace = use_context::<WorkspaceStore>();
    let session = use_context::<SessionStore>();
    let mut clicked = use_signal(|| None::<ClickedToken>);
    let brokers = read_brokers(&data);
    // The saved connection that already holds these brokers, login, TLS and registry.
    let mut same = use_signal(|| None::<String>);
    let command = (!brokers.is_empty()).then(|| match same() {
        Some(name) => PickerCommand {
            id: "use",
            icon: icons::PLUG,
            label: format!("Use {name}"),
        },
        None => PickerCommand {
            id: "move",
            icon: icons::PLUG,
            label: MOVE_TITLE.to_owned(),
        },
    });
    rsx! {
        span { id: "kafka-verb", class: "{VERB} {KAFKA_CLASS}", {verb(&data)} }
        div { class: FIELDS,
            div { class: "w-72",
                Field {
                    id: "kafka-brokers",
                    value: brokers,
                    placeholder: BROKERS_PLACEHOLDER,
                    label: "Brokers",
                    mono: true,
                    on_token: move |token: ClickedToken| clicked.set(Some(token)),
                    on_commit: {
                        let node_id = node_id.clone();
                        let data = data.clone();
                        move |typed: String| {
                            if typed != read_brokers(&data) {
                                apply(workspace, &node_id, vec![edit_brokers(&data, &typed)]);
                            }
                        }
                    },
                }
            }
            {token_box(clicked)}
            ConnectionPicker {
                prefix: "kafka",
                kind: ConnectionKind::Kafka,
                side: "left-0",
                current: None::<String>,
                command,
                on_open: {
                    let node_id = node_id.clone();
                    move |()| {
                        same.set(None);
                        // The engine compares the file, so unsaved edits leave it nothing to say.
                        if workspace.tabs.peek().get(&node_id).is_none_or(|tab| tab.dirty()) {
                            return;
                        }
                        let request = node_id.clone();
                        spawn(async move {
                            let own = bridge::engine::<OwnCluster>(EngineCall::KafkaOwnCluster { request }).await;
                            same.set(own.ok().and_then(|own| own.same));
                        });
                    }
                },
                on_pick: {
                    let node_id = node_id.clone();
                    let data = data.clone();
                    move |name: String| apply(workspace, &node_id, edits_onto(&data, &name))
                },
                on_command: move |()| match same.peek().clone() {
                    Some(name) => apply(workspace, &node_id, edits_onto(&data, &name)),
                    None => ask_move(workspace, session, &node_id, &data),
                },
            }
        }
    }
}

/// The move under the Settings tab's connection fields.
#[component]
pub fn MoveButton(node_id: String, data: Value) -> Element {
    let workspace = use_context::<WorkspaceStore>();
    let session = use_context::<SessionStore>();
    rsx! {
        div {
            Button {
                id: "kafka-move",
                variant: Variant::Neutral,
                disabled: read_brokers(&data).is_empty(),
                onclick: move |_| ask_move(workspace, session, &node_id, &data),
                "{MOVE_TITLE}"
            }
        }
    }
}

/// Asks the new connection's name, then moves this one request's brokers, login, TLS and registry
/// into it. The move edits the request's file, so what the tab holds is saved first.
fn ask_move(workspace: WorkspaceStore, session: SessionStore, node_id: &str, data: &Value) {
    let topic = read_bar_topic(data, is_kafka_consumer(data));
    let initial = if topic.contains("{{") { String::new() } else { topic };
    let node_id = node_id.to_owned();
    let reads_variables = ["url", "auth", "schema"]
        .iter()
        .any(|field| data.get(field).is_some_and(|value| value.to_string().contains("{{")));
    let note = rsx! {
        "Moves the brokers, login, TLS and schema registry into "
        span { class: "font-mono", ".postman/connections.yaml" }
        ". Postman cannot send this request afterwards."
        if reads_variables {
            " A variable set on the collection is read by a run, but not by a connection test."
        }
    };
    session.ask_noted_name(
        MOVE_TITLE.to_owned(),
        MOVE_LABEL,
        initial,
        Some(note),
        Rc::new(move |name: String| {
            let request = node_id.clone();
            Box::pin(async move {
                if !commit_and_save(session, workspace, &request).await {
                    return Some("The request could not be saved, so it was not moved.".to_owned());
                }
                bridge::engine::<MovedRequest>(EngineCall::KafkaMove { request, name })
                    .await
                    .err()
                    .map(|error| error.message)
            })
        }),
    );
}

/// Where an Avro key or value finds its schema.
#[component]
pub fn AvroNote(data: Value) -> Element {
    let workspace = use_context::<WorkspaceStore>();
    let name = read_connection(&data);
    let bare = workspace.connections.read().iter().any(|place| {
        place.name == name
            && place
                .spec
                .as_kafka()
                .is_some_and(|cluster| cluster.schema_registry.is_none())
    });
    let class = if bare { "text-warn" } else { "text-ink-faint" };
    rsx! {
        p { id: "kafka-avro-note", class: "pb-1.5 text-2xs {class}",
            if !on_connection(&data) {
                "Avro reads its schema from the registry set on the Settings tab."
            } else if name.is_empty() {
                "Avro reads its schema from the connection's registry."
            } else if bare {
                span { class: "font-mono", "{name}" }
                " has no schema registry."
            } else {
                "Avro reads its schema from the registry of "
                span { class: "font-mono", "{name}" }
                "."
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::connection::KafkaSasl;

    #[test]
    fn given_a_cluster_when_described_then_its_login_and_tls_read_as_one_line() {
        let mut cluster = KafkaConnection::with_brokers(["localhost:9092"]);
        assert_eq!(login_line(&cluster), "No login, TLS off");

        cluster.sasl = Some(KafkaSasl {
            mechanism: "scram-sha-512".to_owned(),
            username: "orders_app".to_owned(),
            password: String::new(),
        });
        cluster.secure_connection = true;
        assert_eq!(login_line(&cluster), "SCRAM-SHA-512 as orders_app, TLS verified");
    }
}
