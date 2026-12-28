//! What the window and the shell say about workspaces rather than inside one: the session a
//! workspace remembers, the recent list, a new workspace's outcome and an engine that gave up.
//! `bridge.ts`'s `SessionSnapshot`, `WorkspaceHandle`, `CreateWorkspaceResult` and `HostFailure`.

use serde::{Deserialize, Deserializer, Serialize};

use crate::SessionTab;

/// An unsaved draft as app data keeps it. `edits` stays JSON: a hand-edited file must not be able
/// to put a malformed edit into a tab, so the page reads it field by field (`persist.ts`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionDraft {
    pub node_id: String,
    #[serde(default)]
    pub edits: serde_json::Value,
    #[serde(default)]
    pub text: Option<String>,
    /// The unsaved messages of a WebSocket request, kept as JSON for the same reason.
    #[serde(default, skip_serializing_if = "is_empty_list")]
    pub messages: serde_json::Value,
}

fn is_empty_list(value: &serde_json::Value) -> bool {
    value.as_array().is_none_or(Vec::is_empty)
}

/// What a workspace restores: the environment, the open tabs, what was collapsed, what was not
/// saved. `active_environment` is `None` when nobody chose (the key is absent, so the sole
/// environment is still adopted) and `Some(None)` for an explicit "No environment".
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSnapshot {
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub active_environment: Option<Option<String>>,
    #[serde(default)]
    pub active_node_id: Option<String>,
    #[serde(default)]
    pub collapsed_ids: Vec<String>,
    #[serde(default)]
    pub tabs: Vec<SessionTab>,
    #[serde(default)]
    pub drafts: Vec<SessionDraft>,
}

fn present<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(deserializer).map(Some)
}

/// A registered workspace as the picker lists it, newest first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceHandle {
    pub root: String,
    pub name: String,
    pub last_opened_at: f64,
}

/// `createWorkspace`'s answer: the new root, or the sentence the naming dialog shows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum CreateWorkspaceResult {
    Created { ok: bool, root: String },
    Refused { ok: bool, message: String },
}

impl CreateWorkspaceResult {
    pub fn created(root: String) -> Self {
        Self::Created { ok: true, root }
    }

    pub fn refused(message: String) -> Self {
        Self::Refused { ok: false, message }
    }
}

/// An engine that stopped: the window shows it as an error state, not a spinner.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostFailure {
    pub root: String,
    pub message: String,
    pub details: Vec<String>,
}

/// Where the log is and which build wrote it: the Settings pane's Diagnostics section.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticsInfo {
    pub log_file: String,
    pub directory: String,
    pub app_version: String,
    /// Electron's `electronVersion`, `chromeVersion` and `nodeVersion` have no counterpart here;
    /// the shell's framework and its webview are what a bug report needs instead.
    #[serde(default)]
    pub tauri_version: String,
    #[serde(default)]
    pub webview_version: String,
}

/// The Protos tab's one setting: the root this machine chose, if any, and the default it
/// otherwise uses (and that workspaces always record).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedProtoRoot {
    pub configured: Option<String>,
    pub default_root: String,
}

/// A log line's level, as `diagnostics.ts` writes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    Info,
    Warn,
    Error,
    Fatal,
}

/// `LogLine`: one record of the log, numbered by the stream; `at` in epoch milliseconds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LogLine {
    pub seq: u64,
    pub at: f64,
    pub level: LogLevel,
    pub text: String,
}

/// `LogBatch`: `replace` is the tail read when streaming started; otherwise lines to append.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LogBatch {
    pub replace: bool,
    pub lines: Vec<LogLine>,
}

/// `ProcessReading`: one process of the app, CPU in percent of one core, memory in kilobytes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessReading {
    pub pid: u32,
    pub label: String,
    pub cpu_percent: f64,
    pub memory_kb: f64,
    pub peak_memory_kb: f64,
}

/// `ResourceSample`: every process of the app at one instant.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceSample {
    pub taken_at: f64,
    pub processes: Vec<ProcessReading>,
}

/// Where the window's dividers were left: `react-resizable-panels`' `useDefaultLayout`, which
/// Electron keeps in `localStorage` under `preman:panes`, `preman:shell`, `preman:exchange` and
/// `preman:runner`. Here app data keeps it, under the profile, so a throwaway profile starts from
/// the defaults. Shares are of the group the divider splits; a missing one is the default.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Layout {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sidebar: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sidebar_open: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub console: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub console_open: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<f64>,
    /// Whether the response stands beside the request (record 142). A bool, because one field that
    /// cannot be read drops the whole layout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beside: Option<bool>,
    /// The request's share of the width when it does; `request` is its share of the height.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_width: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runner: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sections: Option<SidebarSections>,
    /// The sidebar's sections in the order a person put them, by name (record 150). Names and not
    /// an enum, so a section only a later preman has does not cost this one the whole layout.
    #[serde(default, deserialize_with = "names_or_none", skip_serializing_if = "Option::is_none")]
    pub sidebar_order: Option<Vec<String>>,
    /// The sections a person hid.
    #[serde(default, deserialize_with = "names_or_none", skip_serializing_if = "Option::is_none")]
    pub sidebar_hidden: Option<Vec<String>>,
}

/// A list of names, or `None` when a damaged file holds anything else: failing here would drop
/// every other field of the layout too.
fn names_or_none<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Vec<String>>, D::Error> {
    let serde_json::Value::Array(values) = serde_json::Value::deserialize(deserializer)? else {
        return Ok(None);
    };
    Ok(Some(
        values
            .into_iter()
            .filter_map(|value| match value {
                serde_json::Value::String(name) => Some(name),
                _ => None,
            })
            .collect(),
    ))
}

/// Which of the sidebar's sections are open. A layout written before the sections existed opens
/// all of them, so nobody upgrades into a sidebar with something hidden.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SidebarSections {
    pub collections: bool,
    pub flows: bool,
    pub environments: bool,
    pub connections: bool,
    pub agents: bool,
    pub mock: bool,
}

impl Default for SidebarSections {
    fn default() -> Self {
        Self {
            collections: true,
            flows: true,
            environments: true,
            connections: true,
            agents: true,
            mock: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn given_no_environment_key_when_read_then_nobody_chose() {
        let snapshot: SessionSnapshot =
            serde_json::from_str(r#"{"activeNodeId":null,"collapsedIds":[],"tabs":[],"drafts":[]}"#)
                .unwrap_or_default();
        assert_eq!(snapshot.active_environment, None);
        let json = serde_json::to_string(&snapshot).unwrap_or_default();
        assert_eq!(json, r#"{"activeNodeId":null,"collapsedIds":[],"tabs":[],"drafts":[]}"#);
    }

    #[test]
    fn given_an_explicit_none_when_read_then_it_round_trips_as_null() {
        let snapshot: SessionSnapshot =
            serde_json::from_str(r#"{"activeEnvironment":null,"activeNodeId":"a"}"#).unwrap_or_default();
        assert_eq!(snapshot.active_environment, Some(None));
        let json = serde_json::to_string(&snapshot).unwrap_or_default();
        assert!(
            json.starts_with(r#"{"activeEnvironment":null,"activeNodeId":"a""#),
            "{json}"
        );
    }

    #[test]
    fn given_a_layout_without_the_beside_view_when_read_then_nobody_chose_it() {
        let layout: Layout = serde_json::from_str(r#"{"sidebar":0.3,"request":0.4}"#).unwrap_or_default();
        assert_eq!(
            (layout.request, layout.beside, layout.request_width),
            (Some(0.4), None, None)
        );
        let json = serde_json::to_string(&layout).unwrap_or_default();
        assert_eq!(json, r#"{"sidebar":0.3,"request":0.4}"#);
    }

    #[test]
    fn given_the_beside_view_when_written_then_both_keys_round_trip() {
        let layout = Layout {
            beside: Some(true),
            request_width: Some(0.45),
            ..Layout::default()
        };
        let json = serde_json::to_string(&layout).unwrap_or_default();
        assert_eq!(json, r#"{"beside":true,"requestWidth":0.45}"#);
        assert_eq!(serde_json::from_str::<Layout>(&json).ok(), Some(layout));
    }

    #[test]
    fn given_a_layout_without_an_arrangement_when_read_then_nobody_chose_one() {
        let layout: Layout = serde_json::from_str(r#"{"sidebar":0.3,"sections":{"flows":false}}"#).unwrap_or_default();
        assert_eq!(
            (layout.sidebar_order.as_ref(), layout.sidebar_hidden.as_ref()),
            (None, None)
        );
        assert!(layout.sections.is_some_and(|sections| !sections.flows && sections.mock));
        let json = serde_json::to_string(&layout).unwrap_or_default();
        assert!(
            !json.contains("sidebarOrder") && !json.contains("sidebarHidden"),
            "{json}"
        );
    }

    #[test]
    fn given_an_arrangement_when_written_then_both_keys_round_trip() {
        let layout = Layout {
            sidebar_order: Some(vec!["flows".to_owned(), "collections".to_owned()]),
            sidebar_hidden: Some(vec!["mock".to_owned()]),
            ..Layout::default()
        };
        let json = serde_json::to_string(&layout).unwrap_or_default();
        assert_eq!(
            json,
            r#"{"sidebarOrder":["flows","collections"],"sidebarHidden":["mock"]}"#
        );
        assert_eq!(serde_json::from_str::<Layout>(&json).ok(), Some(layout));
    }

    #[test]
    fn given_a_section_nobody_knows_when_read_then_the_rest_of_the_layout_still_reads() {
        let layout: Layout =
            serde_json::from_str(r#"{"request":0.4,"sidebarOrder":["later","flows"]}"#).unwrap_or_default();
        assert_eq!(layout.request, Some(0.4));
        assert_eq!(layout.sidebar_order, Some(vec!["later".to_owned(), "flows".to_owned()]));
    }

    #[test]
    fn given_a_damaged_arrangement_when_read_then_the_rest_of_the_layout_still_reads() {
        for damaged in ["5", "null", r#""flows""#, r#"{"flows":1}"#, "[1,null,{},[]]"] {
            let json = format!(r#"{{"request":0.4,"sidebarOrder":{damaged},"sidebarHidden":{damaged}}}"#);
            let layout: Layout = serde_json::from_str(&json).unwrap_or_default();
            assert_eq!(layout.request, Some(0.4), "{damaged}");
            assert!(layout.sidebar_order.unwrap_or_default().is_empty(), "{damaged}");
            assert!(layout.sidebar_hidden.unwrap_or_default().is_empty(), "{damaged}");
        }
    }

    /// What an older preman does with the keys above, and this one with a later preman's.
    #[test]
    fn given_a_key_nobody_knows_when_read_then_the_rest_of_the_layout_still_reads() {
        let layout: Layout = serde_json::from_str(r#"{"request":0.4,"fromLater":{"a":1}}"#).unwrap_or_default();
        assert_eq!(layout.request, Some(0.4));
    }

    #[test]
    fn given_a_result_when_serialized_then_it_is_the_bridge_shape() {
        let created = serde_json::to_string(&CreateWorkspaceResult::created("/w".into())).unwrap_or_default();
        assert_eq!(created, r#"{"ok":true,"root":"/w"}"#);
        let refused = serde_json::to_string(&CreateWorkspaceResult::refused("no".into())).unwrap_or_default();
        assert_eq!(refused, r#"{"ok":false,"message":"no"}"#);
    }
}
