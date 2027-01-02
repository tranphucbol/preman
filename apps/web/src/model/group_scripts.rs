//! A collection's or a folder's scripts as its Scripts tab lists them. Above the request a script's
//! `type` names the protocol it is for (`kafka:beforeProduce`), so the list has a section for each
//! protocol, and one for the scripts no request runs.

use protocol::CatalogProtocol;
use serde_json::Value;

use crate::model::format::js_trim;
use crate::model::request::{
    POST_SCRIPT_ALIASES, PRE_SCRIPT_ALIASES, ScriptSlot, record, script_entries, script_phase, text,
};
use crate::model::suggest::{ScriptContext, ScriptProtocol};

/// One heading of the phase rail and the slots under it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptSection {
    /// Names the section in the tab's state and in its element id.
    pub key: &'static str,
    /// `None` for a request, whose slots are all for its own protocol.
    pub heading: Option<&'static str>,
    pub rows: Vec<ScriptRow>,
}

impl ScriptSection {
    /// How many of its slots hold code: what a folded section says it has.
    pub fn written(&self) -> usize {
        self.rows.iter().filter(|row| !row.slot.code.is_empty()).count()
    }

    pub fn holds(&self, key: &str) -> bool {
        self.rows.iter().any(|row| row.key == key)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptRow {
    /// Names the row in the tab's state and in its element id. It stays the same when an empty
    /// slot gets its first code, so the editor is not remounted under the caret.
    pub key: String,
    pub label: String,
    pub slot: ScriptSlot,
    pub context: ScriptContext,
    /// Why preman never runs this script.
    pub skipped: Option<String>,
}

struct Event {
    /// The event this editor writes, after the protocol's prefix.
    canonical: &'static str,
    label: &'static str,
    /// Every lower-cased spelling core's `scripts/chain.rs` runs here. Copied by hand, as the
    /// request's are: the page may not import the engine.
    aliases: &'static [&'static str],
    /// Whether the list shows the slot while the file has no such script.
    offered: bool,
}

struct Scope {
    protocol: CatalogProtocol,
    prefix: &'static str,
    heading: &'static str,
    events: &'static [Event],
}

const BEFORE_REQUEST: Event = Event {
    canonical: "beforeRequest",
    label: "Before request",
    aliases: PRE_SCRIPT_ALIASES,
    offered: true,
};
const AFTER_RESPONSE: Event = Event {
    canonical: "afterResponse",
    label: "After response",
    aliases: POST_SCRIPT_ALIASES,
    offered: true,
};
const REQUEST_EVENTS: &[Event] = &[BEFORE_REQUEST, AFTER_RESPONSE];
const GRPC_EVENTS: &[Event] = &[
    Event {
        canonical: "beforeInvoke",
        label: "Before invoke",
        aliases: PRE_SCRIPT_ALIASES,
        offered: true,
    },
    Event {
        canonical: "onMessage",
        label: "On message",
        aliases: &["onmessage"],
        offered: true,
    },
    AFTER_RESPONSE,
];
/// The general events run for a producer and a consumer both, so in a group they are scripts of
/// their own and not another spelling of `beforeProduce`.
const KAFKA_EVENTS: &[Event] = &[
    Event {
        offered: false,
        ..BEFORE_REQUEST
    },
    Event {
        canonical: "beforeProduce",
        label: "Before produce",
        aliases: &["beforeproduce"],
        offered: true,
    },
    Event {
        canonical: "afterProduce",
        label: "After produce",
        aliases: &["afterproduce"],
        offered: true,
    },
    Event {
        canonical: "beforeConsume",
        label: "Before consume",
        aliases: &["beforeconsume"],
        offered: true,
    },
    Event {
        canonical: "afterConsume",
        label: "After consume",
        aliases: &["afterconsume"],
        offered: true,
    },
    Event {
        offered: false,
        ..AFTER_RESPONSE
    },
];
const SCOPES: [Scope; 5] = [
    Scope {
        protocol: CatalogProtocol::Http,
        prefix: "http",
        heading: "HTTP",
        events: REQUEST_EVENTS,
    },
    Scope {
        protocol: CatalogProtocol::Grpc,
        prefix: "grpc",
        heading: "gRPC",
        events: GRPC_EVENTS,
    },
    Scope {
        protocol: CatalogProtocol::Kafka,
        prefix: "kafka",
        heading: "Kafka",
        events: KAFKA_EVENTS,
    },
    Scope {
        protocol: CatalogProtocol::Sql,
        prefix: "sql",
        heading: "SQL",
        events: REQUEST_EVENTS,
    },
    Scope {
        protocol: CatalogProtocol::Redis,
        prefix: "redis",
        heading: "Redis",
        events: REQUEST_EVENTS,
    },
];

const SCOPE_SEPARATOR: char = ':';
const SKIPPED_HEADING: &str = "Not run";
const SKIPPED_KEY: &str = "skipped";
/// Postman runs it on each record; preman runs no script while a read is open.
const KAFKA_MESSAGE_EVENT: &str = "onincomingmessage";
const KAFKA_MESSAGE_SKIPPED: &str = "This script does not run: preman runs no script while a read is open.";

/// The slots a group shows: every script of the file on a row of its own, and an empty row for each
/// event it has no script for. The protocols its requests `used` come first. They are read from the
/// tree and not from the scripts, or writing the first script of a protocol would move its section.
pub fn group_sections(data: &Value, used: &[CatalogProtocol]) -> Vec<ScriptSection> {
    let scripts: Vec<ScriptSlot> = script_entries(data)
        .iter()
        .enumerate()
        .map(|(at, entry)| {
            let holder = record(Some(entry));
            ScriptSlot {
                r#type: text(holder.and_then(|holder| holder.get("type"))),
                code: text(holder.and_then(|holder| holder.get("code"))),
                at: Some(at),
            }
        })
        .collect();

    let (first, rest): (Vec<&Scope>, Vec<&Scope>) = SCOPES.iter().partition(|scope| used.contains(&scope.protocol));
    let mut sections: Vec<ScriptSection> = first
        .into_iter()
        .chain(rest)
        .map(|scope| ScriptSection {
            key: scope.prefix,
            heading: Some(scope.heading),
            rows: scope
                .events
                .iter()
                .flat_map(|event| event_rows(scope, event, &scripts))
                .collect(),
        })
        .collect();

    let skipped: Vec<ScriptRow> = scripts
        .iter()
        .filter_map(|slot| skipped_reason(&slot.r#type).map(|reason| (slot, reason)))
        .enumerate()
        .map(|(at, (slot, reason))| ScriptRow {
            key: numbered(SKIPPED_KEY, '-', at),
            label: js_trim(&slot.r#type).to_owned(),
            slot: slot.clone(),
            context: ScriptContext {
                protocol: None,
                phase: None,
            },
            skipped: Some(reason),
        })
        .collect();
    if !skipped.is_empty() {
        sections.push(ScriptSection {
            key: SKIPPED_KEY,
            heading: Some(SKIPPED_HEADING),
            rows: skipped,
        });
    }
    sections
}

/// The row the pane opens on: the one picked, else a group's first script in the order shown. A
/// request has no headings and opens on its first phase, written or not.
pub fn active_row<'a>(sections: &'a [ScriptSection], picked: Option<&str>) -> Option<&'a ScriptRow> {
    let rows = || sections.iter().flat_map(|section| &section.rows);
    rows()
        .find(|row| picked == Some(row.key.as_str()))
        .or_else(|| {
            sections
                .iter()
                .filter(|section| section.heading.is_some())
                .flat_map(|section| &section.rows)
                .find(|row| row.slot.at.is_some())
        })
        .or_else(|| rows().next())
}

fn event_rows(scope: &Scope, event: &Event, scripts: &[ScriptSlot]) -> Vec<ScriptRow> {
    let canonical = format!("{}{SCOPE_SEPARATOR}{}", scope.prefix, event.canonical);
    let mut slots: Vec<ScriptSlot> = scripts
        .iter()
        .filter(|slot| {
            let (prefix, name) = split_type(&slot.r#type);
            prefix.as_deref() == Some(scope.prefix) && event.aliases.contains(&name.as_str())
        })
        .cloned()
        .collect();
    if slots.is_empty() && event.offered {
        slots.push(ScriptSlot {
            r#type: canonical,
            code: String::new(),
            at: None,
        });
    }
    let key = format!("{}-{}", scope.prefix, event.canonical);
    let context = ScriptContext {
        // The island knows the members of an HTTP and a gRPC script only.
        protocol: match scope.protocol {
            CatalogProtocol::Http => Some(ScriptProtocol::Http),
            CatalogProtocol::Grpc => Some(ScriptProtocol::Grpc),
            _ => None,
        },
        phase: script_phase(event.canonical),
    };
    slots
        .into_iter()
        .enumerate()
        .map(|(at, slot)| ScriptRow {
            key: numbered(&key, '-', at),
            label: numbered(event.label, ' ', at),
            slot,
            context,
            skipped: None,
        })
        .collect()
}

/// `name` for the first of its kind, then `name 2`.
fn numbered(name: &str, separator: char, at: usize) -> String {
    if at == 0 {
        name.to_owned()
    } else {
        format!("{name}{separator}{}", at + 1)
    }
}

/// `split_type` in core's `scripts/chain.rs`.
fn split_type(r#type: &str) -> (Option<String>, String) {
    match r#type.split_once(SCOPE_SEPARATOR) {
        None => (None, js_trim(r#type).to_lowercase()),
        Some((prefix, event)) => (Some(js_trim(prefix).to_lowercase()), js_trim(event).to_lowercase()),
    }
}

fn event_of<'a>(scope: &'a Scope, name: &str) -> Option<&'a Event> {
    scope.events.iter().find(|event| event.aliases.contains(&name))
}

/// Why the chain passes over a script of this type in a group; `None` when it runs.
fn skipped_reason(r#type: &str) -> Option<String> {
    let shown = js_trim(r#type);
    let (prefix, name) = split_type(r#type);
    let Some(prefix) = prefix else {
        // The spelling tells `beforeInvoke` from `beforeRequest`, which the aliases do not.
        let (scope, event) = SCOPES
            .iter()
            .flat_map(|scope| scope.events.iter().map(move |event| (scope, event)))
            .find(|(_, event)| event.canonical.to_lowercase() == name)
            .or_else(|| {
                SCOPES
                    .iter()
                    .find_map(|scope| event_of(scope, &name).map(|event| (scope, event)))
            })
            .unwrap_or((&SCOPES[0], &BEFORE_REQUEST));
        return Some(format!(
            "This script does not run: its type \"{shown}\" names no protocol. Change it on the YAML tab, for example to {}{SCOPE_SEPARATOR}{}.",
            scope.prefix, event.canonical
        ));
    };
    let Some(scope) = SCOPES.iter().find(|scope| scope.prefix == prefix) else {
        let known: Vec<&str> = SCOPES.iter().map(|scope| scope.prefix).collect();
        return Some(format!(
            "This script does not run: its type \"{shown}\" starts with an unknown protocol. Use one of {}.",
            known.join(", ")
        ));
    };
    if event_of(scope, &name).is_some() {
        return None;
    }
    if scope.protocol == CatalogProtocol::Kafka && name == KAFKA_MESSAGE_EVENT {
        return Some(KAFKA_MESSAGE_SKIPPED.to_owned());
    }
    Some(format!(
        "This script does not run: {} requests have no event \"{}\".",
        scope.heading,
        js_trim(shown.split_once(SCOPE_SEPARATOR).map_or(shown, |(_, event)| event)),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::request::{edit_script, project};
    use crate::model::suggest::ScriptPhase;
    use serde_json::json;

    fn scripts_of(entries: &[(&str, &str)]) -> Value {
        let scripts: Vec<Value> = entries
            .iter()
            .map(|(kind, code)| json!({ "type": kind, "language": "text/javascript", "code": code }))
            .collect();
        json!({ "$kind": "collection", "scripts": scripts })
    }

    fn headings(sections: &[ScriptSection]) -> Vec<&'static str> {
        sections.iter().filter_map(|section| section.heading).collect()
    }

    fn rows<'a>(sections: &'a [ScriptSection], heading: &str) -> Vec<&'a ScriptRow> {
        sections
            .iter()
            .filter(|section| section.heading == Some(heading))
            .flat_map(|section| &section.rows)
            .collect()
    }

    fn row<'a>(sections: &'a [ScriptSection], key: &str) -> &'a ScriptRow {
        sections
            .iter()
            .flat_map(|section| &section.rows)
            .find(|row| row.key == key)
            .unwrap()
    }

    #[test]
    fn given_prefixed_kafka_scripts_when_listed_then_each_fills_its_own_slot() {
        let data = scripts_of(&[
            ("kafka:beforeProduce", "// bp"),
            ("kafka:afterProduce", "// ap"),
            (" Kafka : beforeconsume ", "// bc"),
        ]);
        let sections = group_sections(&data, &[CatalogProtocol::Kafka]);
        let kafka: Vec<(&str, &str, Option<usize>)> = rows(&sections, "Kafka")
            .into_iter()
            .map(|row| (row.key.as_str(), row.slot.code.as_str(), row.slot.at))
            .collect();
        assert_eq!(
            kafka,
            [
                ("kafka-beforeProduce", "// bp", Some(0)),
                ("kafka-afterProduce", "// ap", Some(1)),
                ("kafka-beforeConsume", "// bc", Some(2)),
                ("kafka-afterConsume", "", None),
            ]
        );
        assert!(!headings(&sections).contains(&SKIPPED_HEADING));
    }

    #[test]
    fn given_scripts_of_several_protocols_when_listed_then_each_is_under_its_own_heading() {
        let data = scripts_of(&[
            ("grpc:test", "// g"),
            ("http:prerequest", "// h"),
            ("sql:beforeRequest", "// s"),
            ("redis:afterResponse", "// r"),
        ]);
        let sections = group_sections(&data, &[CatalogProtocol::Sql, CatalogProtocol::Grpc]);
        assert_eq!(headings(&sections), ["gRPC", "SQL", "HTTP", "Kafka", "Redis"]);
        assert_eq!(row(&sections, "grpc-afterResponse").slot.at, Some(0));
        assert_eq!(row(&sections, "http-beforeRequest").slot.at, Some(1));
        assert_eq!(row(&sections, "sql-beforeRequest").slot.at, Some(2));
        assert_eq!(row(&sections, "redis-afterResponse").slot.at, Some(3));
        assert_eq!(row(&sections, "http-afterResponse").slot.at, None);
    }

    #[test]
    fn given_no_scripts_when_listed_then_every_slot_is_empty_and_the_used_protocol_opens() {
        let data = json!({ "$kind": "collection" });
        let sections = group_sections(&data, &[CatalogProtocol::Kafka]);
        assert!(
            sections
                .iter()
                .flat_map(|section| &section.rows)
                .all(|row| row.slot.at.is_none() && row.slot.code.is_empty() && row.skipped.is_none())
        );
        assert_eq!(rows(&sections, "HTTP").len(), 2);
        assert_eq!(rows(&sections, "gRPC").len(), 3);
        assert_eq!(rows(&sections, "Kafka").len(), 4);
        assert_eq!(active_row(&sections, None).unwrap().key, "kafka-beforeProduce");
    }

    #[test]
    fn given_an_existing_script_when_nothing_is_picked_then_the_pane_opens_on_it() {
        let data = scripts_of(&[("kafka:beforeConsume", "// bc")]);
        let sections = group_sections(&data, &[]);
        let kafka = sections.iter().find(|section| section.key == "kafka").unwrap();
        assert_eq!(kafka.written(), 1);
        assert!(kafka.holds("kafka-beforeConsume") && !kafka.holds("http-beforeRequest"));
        assert_eq!(active_row(&sections, None).unwrap().key, "kafka-beforeConsume");
        assert_eq!(
            active_row(&sections, Some("http-afterResponse")).unwrap().key,
            "http-afterResponse"
        );
        assert_eq!(active_row(&sections, Some("gone")).unwrap().key, "kafka-beforeConsume");
    }

    #[test]
    fn given_two_scripts_of_one_event_when_listed_then_both_show_in_file_order() {
        let data = scripts_of(&[("http:test", "// one"), ("http:afterResponse", "// two")]);
        let sections = group_sections(&data, &[]);
        let http: Vec<(&str, &str, &str)> = rows(&sections, "HTTP")
            .into_iter()
            .map(|row| (row.key.as_str(), row.label.as_str(), row.slot.code.as_str()))
            .collect();
        assert_eq!(
            http,
            [
                ("http-beforeRequest", "Before request", ""),
                ("http-afterResponse", "After response", "// one"),
                ("http-afterResponse-2", "After response 2", "// two"),
            ]
        );
    }

    #[test]
    fn given_a_general_kafka_event_when_listed_then_it_does_not_fill_the_producer_slot() {
        let data = scripts_of(&[("kafka:beforeRequest", "// both"), ("kafka:test", "// both")]);
        let sections = group_sections(&data, &[]);
        let keys: Vec<&str> = rows(&sections, "Kafka").iter().map(|row| row.key.as_str()).collect();
        assert_eq!(
            keys,
            [
                "kafka-beforeRequest",
                "kafka-beforeProduce",
                "kafka-afterProduce",
                "kafka-beforeConsume",
                "kafka-afterConsume",
                "kafka-afterResponse",
            ]
        );
        assert_eq!(row(&sections, "kafka-beforeProduce").slot.at, None);
    }

    #[test]
    fn given_types_no_request_runs_when_listed_then_each_shows_under_not_run_with_its_reason() {
        let data = scripts_of(&[
            ("beforeInvoke", "// a"),
            ("ws:beforeRequest", "// b"),
            ("http:onMessage", "// c"),
            ("kafka:onIncomingMessage", "// d"),
            ("http:beforeRequest", "// runs"),
        ]);
        let sections = group_sections(&data, &[]);
        let skipped = rows(&sections, SKIPPED_HEADING);
        let labels: Vec<&str> = skipped.iter().map(|row| row.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "beforeInvoke",
                "ws:beforeRequest",
                "http:onMessage",
                "kafka:onIncomingMessage"
            ]
        );
        let reasons: Vec<&str> = skipped.iter().filter_map(|row| row.skipped.as_deref()).collect();
        assert!(
            reasons[0].contains("for example to grpc:beforeInvoke"),
            "{}",
            reasons[0]
        );
        assert!(reasons[1].contains("unknown protocol"), "{}", reasons[1]);
        assert!(
            reasons[2].contains("HTTP requests have no event \"onMessage\""),
            "{}",
            reasons[2]
        );
        assert_eq!(reasons[3], KAFKA_MESSAGE_SKIPPED);
        assert_eq!(row(&sections, "http-beforeRequest").slot.at, Some(4));
    }

    #[test]
    fn given_an_unprefixed_type_when_skipped_then_the_reason_names_the_closest_form() {
        for (written, expected) in [
            ("beforeProduce", "kafka:beforeProduce"),
            ("onMessage", "grpc:onMessage"),
            ("prerequest", "http:beforeRequest"),
            ("test", "http:afterResponse"),
            ("nonsense", "http:beforeRequest"),
        ] {
            let reason = skipped_reason(written).unwrap();
            assert!(reason.ends_with(&format!("{expected}.")), "{reason}");
        }
    }

    #[test]
    fn given_rows_when_their_context_is_read_then_completions_fit_the_protocol_and_side() {
        let sections = group_sections(&json!({}), &[]);
        let context = |key: &str| row(&sections, key).context;
        assert_eq!(
            context("http-beforeRequest"),
            ScriptContext::new(false, Some(ScriptPhase::Before))
        );
        assert_eq!(context("grpc-onMessage"), ScriptContext::new(true, None));
        assert_eq!(
            context("kafka-afterConsume"),
            ScriptContext {
                protocol: None,
                phase: Some(ScriptPhase::After)
            }
        );
    }

    #[test]
    fn given_an_existing_script_when_edited_then_only_its_code_is_written() {
        let data = scripts_of(&[("http:test", "// h"), ("kafka:afterProduce", "// k")]);
        let sections = group_sections(&data, &[]);
        let edits = edit_script(&data, &row(&sections, "kafka-afterProduce").slot, "// new");
        assert_eq!(
            serde_json::to_value(&edits).unwrap(),
            json!([{ "path": ["scripts", 1, "code"], "value": "// new" }])
        );
    }

    #[test]
    fn given_an_empty_slot_when_written_then_the_prefixed_type_is_added_and_its_row_keeps_its_key() {
        let data = scripts_of(&[("beforeInvoke", "// skipped")]);
        let sections = group_sections(&data, &[]);
        let empty = row(&sections, "kafka-beforeConsume");
        let edits = edit_script(&data, &empty.slot, "// new");
        let next = project(&data, &edits);
        assert_eq!(
            next["scripts"][1],
            json!({ "type": "kafka:beforeConsume", "language": "javascript", "code": "// new" })
        );
        assert_eq!(next["scripts"][0], data["scripts"][0]);
        let sections = group_sections(&next, &[]);
        assert_eq!(row(&sections, "kafka-beforeConsume").slot.at, Some(1));
    }
}
