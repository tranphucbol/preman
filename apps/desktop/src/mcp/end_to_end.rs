//! The server as an agent meets it: HTTP on loopback, a real engine host in this process.

use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};

use protocol::history::{FlowRunQuery, FlowRunRow, HistoryAgent, HistoryEntry, HistoryQuery, HistoryRow, HistoryVia};
use protocol::mcp::{MCP_CLIENT_HEADER, McpActivity, McpOutcome, McpSettings, McpState, McpUiAnswer, McpUiRequest};
use serde_json::{Value, json};

use super::{Backend, Known, Mcp, Shared};
use crate::engine_host::{HostCall, InProcess};
use crate::hosts::Reply;
use crate::live::tests::fixture;
use crate::scratch::Scratch;

const TOKEN: &str = "test-token";
const CLIENT: &str = "Claude Code";

pub(super) struct Fixture {
    pub(super) root: String,
    host: OnceLock<InProcess>,
    shared: Arc<OnceLock<Weak<Shared>>>,
    scratch: Arc<Scratch>,
    /// The roots whose drafts the window was told of.
    changed: Mutex<Vec<String>>,
    activity: Mutex<Vec<McpActivity>>,
    attributed: Mutex<Vec<(String, HistoryAgent)>>,
    pub(super) flow_run_rows: Mutex<Vec<FlowRunRow>>,
    /// What the history holds, each entry with its body.
    pub(super) history: Mutex<Vec<(HistoryEntry, String)>>,
    /// The unsaved text the window's tabs hold; without one there is no window.
    pub(super) tab_text: Mutex<Option<String>>,
}

impl Backend for Arc<Fixture> {
    fn call(&self, root: &str, call: HostCall) -> Option<Reply> {
        assert_eq!(root, self.root);
        let host = self.host.get_or_init(|| {
            let shared = Arc::clone(&self.shared);
            let root = self.root.clone();
            let post = Arc::new(move |push| {
                if let Some(shared) = shared.get().and_then(Weak::upgrade) {
                    shared.runs.observe(&root, &push);
                }
            });
            InProcess::new(&self.root, post).unwrap()
        });
        host.call(call)
    }

    fn workspaces(&self) -> Vec<Known> {
        vec![Known {
            root: self.root.clone(),
            name: "ws".to_owned(),
            open: true,
        }]
    }

    fn environment(&self, _root: &str) -> Option<Option<String>> {
        None
    }

    fn flow_runs(&self, query: &FlowRunQuery) -> Result<Vec<FlowRunRow>, String> {
        assert_eq!(query.root, self.root);
        let mut rows = self
            .flow_run_rows
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(file) = &query.file {
            rows.retain(|row| &row.file == file);
        }
        if let Some(limit) = query.limit {
            rows.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
        }
        Ok(rows)
    }

    fn history(&self, _query: &HistoryQuery) -> Result<Vec<HistoryRow>, String> {
        let kept = self.history.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(kept.iter().map(|(entry, _)| entry.row.clone()).collect())
    }

    fn history_entry(&self, id: i64) -> Result<Option<HistoryEntry>, String> {
        let kept = self.history.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(kept
            .iter()
            .find(|(entry, _)| entry.row.id == id)
            .map(|(entry, _)| entry.clone()))
    }

    fn history_body(&self, id: i64, _length: u64) -> Option<String> {
        let kept = self.history.lock().unwrap_or_else(PoisonError::into_inner);
        kept.iter()
            .find(|(entry, _)| entry.row.id == id)
            .map(|(_, body)| body.clone())
    }

    fn window(&self, request: McpUiRequest) -> Option<McpUiAnswer> {
        let mut held = self.tab_text.lock().unwrap_or_else(PoisonError::into_inner);
        let mut text = held.clone()?;
        match request {
            McpUiRequest::Read { .. } | McpUiRequest::Open { .. } => {}
            McpUiRequest::Edit { edits, .. } => {
                for edit in edits {
                    text = text.replacen(&edit.old_text, &edit.new_text, 1);
                }
                *held = Some(text.clone());
            }
            _ => return None,
        }
        Some(McpUiAnswer::Done {
            data: json!({ "dirty": true, "text": text }),
        })
    }

    fn scratch(&self) -> Option<Arc<Scratch>> {
        Some(Arc::clone(&self.scratch))
    }

    fn scratch_changed(&self, root: &str) {
        self.changed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(root.to_owned());
    }

    fn note(&self, _line: &str) {}

    fn attribute(&self, _root: &str, run_id: &str, agent: HistoryAgent, _environment: Option<String>) {
        self.attributed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((run_id.to_owned(), agent));
    }

    fn activity(&self, activity: McpActivity) {
        self.activity
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(activity);
    }
}

impl Fixture {
    /// The text of each draft an agent left.
    pub(super) fn drafts(&self) -> Vec<String> {
        self.scratch
            .list(&self.root)
            .into_iter()
            .map(|item| item.text)
            .collect()
    }
}

pub(super) struct Serving {
    _dir: tempfile::TempDir,
    _profile: tempfile::TempDir,
    pub(super) fixture: Arc<Fixture>,
    pub(super) mcp: Mcp,
    url: String,
    agent: ureq::Agent,
}

fn serving(allow_edit: bool) -> Serving {
    serving_in(allow_edit, fixture())
}

/// The HTTP fixture workspace, the one with flows.
pub(super) fn http_fixture() -> (tempfile::TempDir, String) {
    fixture_named("http-ws")
}

pub(super) fn fixture_named(name: &str) -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name);
    crate::live::tests::copy(&source, dir.path());
    let root = dir.path().canonicalize().unwrap().to_string_lossy().into_owned();
    (dir, root)
}

pub(super) fn serving_in(allow_edit: bool, (dir, root): (tempfile::TempDir, String)) -> Serving {
    let profile = tempfile::tempdir().unwrap();
    let fixture = Arc::new(Fixture {
        root,
        host: OnceLock::new(),
        shared: Arc::new(OnceLock::new()),
        scratch: Arc::new(Scratch::new(profile.path())),
        changed: Mutex::new(Vec::new()),
        activity: Mutex::new(Vec::new()),
        attributed: Mutex::new(Vec::new()),
        flow_run_rows: Mutex::new(Vec::new()),
        history: Mutex::new(Vec::new()),
        tab_text: Mutex::new(None),
    });
    let mcp = Mcp::new(Box::new(Arc::clone(&fixture)), TOKEN.to_owned());
    let _ = fixture.shared.set(Arc::downgrade(&mcp.shared));
    mcp.apply(McpSettings {
        enabled: true,
        port: 0,
        allow_run: true,
        allow_edit,
        ..McpSettings::default()
    });
    let McpState::Listening { url } = mcp.state() else {
        panic!("not listening: {:?}", mcp.state());
    };
    let agent = ureq::Agent::config_builder().http_status_as_error(false).build().into();
    Serving {
        _dir: dir,
        _profile: profile,
        fixture,
        mcp,
        url,
        agent,
    }
}

impl Serving {
    fn post(&self, body: &Value, headers: &[(&str, &str)]) -> (u16, String) {
        let (status, text, _) = self.exchange(body, headers);
        (status, text)
    }

    /// A request's status, body and the session id it was answered with.
    fn exchange(&self, body: &Value, headers: &[(&str, &str)]) -> (u16, String, Option<String>) {
        let mut request = self
            .agent
            .post(&self.url)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream");
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let mut response = request.send(body.to_string()).unwrap();
        let status = response.status().as_u16();
        let session = response
            .headers()
            .get("mcp-session-id")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        (
            status,
            response.body_mut().read_to_string().unwrap_or_default(),
            session,
        )
    }

    fn rpc(&self, method: &str, params: Value) -> Value {
        let body = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
        let bearer = format!("Bearer {TOKEN}");
        let (status, text) = self.post(&body, &[("Authorization", &bearer), (MCP_CLIENT_HEADER, CLIENT)]);
        assert_eq!(status, 200, "{text}");
        serde_json::from_str(&text).unwrap()
    }

    /// A tool's answer: its text parsed, and whether it was an error.
    pub(super) fn tool(&self, name: &str, arguments: Value) -> (Value, bool) {
        let call = json!({ "name": name, "arguments": arguments });
        let answer = self.rpc("tools/call", call.clone());
        let result = &answer["result"];
        let text = result["content"][0]["text"].as_str().unwrap_or_default();
        // `--nocapture` then shows what an agent reads.
        println!("agent: {call}\n{text}\n");
        let value = serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.to_owned()));
        (value, result["isError"].as_bool().unwrap_or(false))
    }

    pub(super) fn tools(&self) -> Vec<String> {
        self.rpc("tools/list", json!({}))["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap().to_owned())
            .collect()
    }
}

impl Drop for Serving {
    fn drop(&mut self) {
        self.mcp.stop();
    }
}

#[test]
fn given_no_token_when_an_agent_calls_then_it_is_refused() {
    let serving = serving(false);
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });

    assert_eq!(serving.post(&body, &[]).0, 401);
    assert_eq!(serving.post(&body, &[("Authorization", "Bearer wrong")]).0, 401);
}

#[test]
fn given_a_browser_origin_when_a_page_calls_then_it_is_refused() {
    let serving = serving(false);
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
    let bearer = format!("Bearer {TOKEN}");

    let (status, _) = serving.post(&body, &[("Authorization", &bearer), ("Origin", "https://example.com")]);

    assert_eq!(status, 403);
}

#[test]
fn given_an_agent_when_it_initializes_then_the_server_names_itself() {
    let serving = serving(false);

    let answer = serving.rpc(
        "initialize",
        json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "test", "version": "0" },
        }),
    );

    assert_eq!(answer["result"]["serverInfo"]["name"], "preman");
}

#[test]
fn given_an_agent_that_names_itself_only_at_initialize_when_it_calls_then_its_calls_carry_that_name() {
    let serving = serving(false);
    let bearer = format!("Bearer {TOKEN}");
    let initialize = json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "opencode", "version": "1" },
        },
    });
    let list = json!({
        "jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": { "name": "list_workspaces", "arguments": {} },
    });

    let (status, _, session) = serving.exchange(
        &initialize,
        &[("Authorization", &bearer), ("User-Agent", "opencode/latest/2.2.5/cli")],
    );
    assert_eq!(status, 200);
    let session = session.expect("initialize is answered with a session id");
    let (status, _, again) = serving.exchange(
        &list,
        &[
            ("Authorization", &bearer),
            ("User-Agent", "node"),
            ("Mcp-Session-Id", &session),
        ],
    );
    assert_eq!((status, again), (200, None));
    assert_eq!(
        serving
            .post(&list, &[("Authorization", &bearer), ("User-Agent", "curl")])
            .0,
        200
    );

    let clients: Vec<Option<String>> = serving
        .fixture
        .activity
        .lock()
        .unwrap()
        .iter()
        .map(|activity| activity.client.clone())
        .collect();
    assert_eq!(clients, [Some("opencode".to_owned()), Some("curl".to_owned())]);
}

#[test]
fn given_edits_not_allowed_when_tools_are_listed_then_only_reading_and_running_are() {
    let serving = serving(false);

    let tools = serving.tools();

    assert!(tools.contains(&"list_requests".to_owned()));
    assert!(tools.contains(&"run".to_owned()));
    assert!(!tools.contains(&"write_request".to_owned()));
    assert!(!tools.contains(&"create_flow".to_owned()));
    assert!(!tools.contains(&"edit_flow".to_owned()));
    for tool in ["list_flow_kinds", "read_flow", "lint_flow", "list_flow_runs"] {
        assert!(tools.contains(&tool.to_owned()), "{tool} in {tools:?}");
    }
}

#[test]
fn given_edits_allowed_later_when_tools_are_listed_then_they_appear_without_a_restart() {
    let serving = serving(false);
    let url = serving.url.clone();

    serving.mcp.apply(McpSettings {
        allow_edit: true,
        ..serving.mcp.settings()
    });

    assert_eq!(serving.mcp.state(), McpState::Listening { url });
    assert!(serving.tools().contains(&"write_request".to_owned()));
    assert!(serving.tools().contains(&"create_flow".to_owned()));
    assert!(serving.tools().contains(&"edit_flow".to_owned()));
}

#[test]
fn given_a_workspace_when_requests_are_listed_then_each_has_an_id_and_a_path() {
    let serving = serving(false);

    let (listed, error) = serving.tool("list_requests", json!({}));

    assert!(!error, "{listed}");
    let echo = listed["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|node| node["path"] == "payment/Echo")
        .unwrap_or_else(|| panic!("no payment/Echo in {listed}"));
    assert_eq!(echo["kind"], "request");
    assert_eq!(listed["environments"], json!(["LOCAL"]));
}

#[test]
fn given_a_name_when_read_then_a_unique_one_resolves_and_an_unknown_one_is_refused() {
    let serving = serving(false);

    let (read, error) = serving.tool("read_request", json!({ "request": "Echo" }));
    let (refused, refusal) = serving.tool("read_request", json!({ "request": "nowhere" }));

    assert!(!error, "{read}");
    assert!(read["text"].as_str().is_some_and(|text| !text.is_empty()));
    assert!(refusal);
    assert!(refused.as_str().unwrap().contains("no request"), "{refused}");
}

#[test]
fn given_a_request_when_written_back_then_a_draft_holds_it_and_the_file_is_untouched() {
    let serving = serving(true);
    let (read, _) = serving.tool("read_request", json!({ "request": "payment/Echo" }));
    let text = read["text"].as_str().unwrap().to_owned();
    let file = read["file"].as_str().unwrap().to_owned();
    let drafted = format!("{text}# an agent's note\n");

    let (written, error) = serving.tool(
        "write_request",
        json!({ "request": "payment/Echo", "text": drafted.clone() }),
    );
    let (reread, _) = serving.tool("read_request", json!({ "request": "payment/Echo" }));

    assert!(!error, "{written}");
    assert_eq!(written["draft"], true, "{written}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
    assert_eq!(reread["text"], drafted.as_str());
    let changed = serving.fixture.changed.lock().unwrap().clone();
    assert_eq!(changed, vec![serving.fixture.root.clone()]);
}

#[test]
fn given_a_draft_when_run_then_the_draft_is_sent_and_the_file_is_untouched() {
    let serving = serving(true);
    let (read, _) = serving.tool("read_request", json!({ "request": "payment/Echo" }));
    let text = read["text"].as_str().unwrap().to_owned();
    let file = read["file"].as_str().unwrap().to_owned();
    let drafted = format!("{text}# an agent's note\n");
    serving.tool("write_request", json!({ "request": "payment/Echo", "text": drafted }));

    let (run, error) = serving.tool("run", json!({ "request": "payment/Echo", "wait_seconds": 30 }));

    assert!(!error, "{run}");
    assert_eq!(run["done"], true, "{run}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
}

#[test]
fn given_collection_writes_turned_off_when_an_import_is_asked_then_it_is_refused() {
    let serving = serving(true);
    serving.mcp.apply(McpSettings {
        enabled: true,
        port: serving.mcp.settings().port,
        allow_run: true,
        allow_edit: true,
        write_collection: false,
        ..McpSettings::default()
    });

    let (refused, refusal) = serving.tool(
        "import_request",
        json!({ "command": "curl https://example.com", "into": "payment" }),
    );

    assert!(refusal, "{refused}");
    assert!(refused.as_str().unwrap().contains("keeps agents out"), "{refused}");
}

#[test]
fn given_a_request_when_run_then_the_answer_is_the_finished_run() {
    let serving = serving(false);

    let (run, error) = serving.tool("run", json!({ "request": "payment/Echo", "wait_seconds": 30 }));

    assert!(!error, "{run}");
    assert_eq!(run["done"], true, "{run}");
    assert_eq!(run["requests"][0]["name"], "Echo", "{run}");
}

#[test]
fn given_tool_calls_when_they_end_then_each_is_kept_with_its_client_workspace_and_outcome() {
    let serving = serving(false);
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });

    serving.tool("read_request", json!({ "request": "payment/Echo" }));
    serving.tool("read_request", json!({ "request": "nowhere" }));
    serving.post(
        &body,
        &[("Authorization", "Bearer wrong"), (MCP_CLIENT_HEADER, "Intruder")],
    );

    let activity = serving.fixture.activity.lock().unwrap().clone();
    let seen: Vec<(&str, McpOutcome, Option<&str>, Option<&str>)> = activity
        .iter()
        .map(|call| {
            (
                call.tool.as_str(),
                call.outcome,
                call.client.as_deref(),
                call.target.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        seen,
        [
            ("read_request", McpOutcome::Ok, Some(CLIENT), Some("payment/Echo")),
            ("read_request", McpOutcome::Refused, Some(CLIENT), Some("nowhere")),
            ("request", McpOutcome::Unauthorized, Some("Intruder"), None),
        ]
    );
    assert_eq!(activity[0].root.as_deref(), Some(serving.fixture.root.as_str()));
}

#[test]
fn given_a_run_with_a_purpose_when_it_starts_then_history_hears_whose_run_it_is() {
    let serving = serving(false);

    let (run, error) = serving.tool(
        "run",
        json!({ "request": "payment/Echo", "wait_seconds": 30, "purpose": "  check echo  " }),
    );

    assert!(!error, "{run}");
    let attributed = serving.fixture.attributed.lock().unwrap().clone();
    assert_eq!(attributed.len(), 1);
    assert_eq!(attributed[0].0, run["runId"].as_str().unwrap());
    assert_eq!(
        attributed[0].1,
        HistoryAgent {
            client: Some(CLIENT.to_owned()),
            tool: "run".to_owned(),
            purpose: Some("check echo".to_owned()),
        }
    );
}

#[test]
fn given_reading_allowed_when_tools_are_listed_then_the_history_can_be_read() {
    let serving = serving(false);

    let tools = serving.tools();

    assert!(tools.contains(&"list_history".to_owned()));
    assert!(tools.contains(&"read_history".to_owned()));
    let (listed, error) = serving.tool("list_history", json!({}));
    assert!(!error, "{listed}");
    assert_eq!(listed, json!([]));
}

#[test]
fn given_a_workspace_with_flows_when_listed_then_each_has_its_id_inputs_and_scenarios() {
    let serving = serving_in(false, http_fixture());

    let (listed, error) = serving.tool("list_flows", json!({}));

    assert!(!error, "{listed}");
    let flow = listed["flows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|flow| flow["id"] == "postman/flows/login-profile.flow")
        .unwrap_or_else(|| panic!("no login-profile in {listed}"));
    assert_eq!(flow["name"], "Login then profile");
    assert_eq!(flow["scenarios"], json!(["admin", "guest"]));
    assert_eq!(flow["problems"], json!([]));
}

#[test]
fn given_a_flow_when_read_and_linted_then_its_graph_and_kind_catalog_are_available() {
    let serving = serving_in(false, http_fixture());

    let (kinds, error) = serving.tool("list_flow_kinds", json!({}));
    assert!(!error, "{kinds}");
    assert!(
        kinds["kinds"]
            .as_array()
            .unwrap()
            .iter()
            .any(|kind| kind["typeId"] == "task/http-request@2" && kind["fields"].is_array()),
        "{kinds}"
    );

    let (read, error) = serving.tool("read_flow", json!({ "flow": "login-profile" }));
    assert!(!error, "{read}");
    assert_eq!(read["id"], "postman/flows/login-profile.flow");
    assert_eq!(read["data"]["doc"]["name"], "Login then profile");
    assert!(!read["data"]["view"]["nodes"].as_array().unwrap().is_empty());

    let (lint, error) = serving.tool("lint_flow", json!({ "flow": "login-profile" }));
    assert!(!error, "{lint}");
    assert_eq!(lint["valid"], true);
    assert_eq!(lint["problems"], json!([]));

    let (lint, error) = serving.tool("lint_flow", json!({ "flow": "with-unknown" }));
    assert!(!error, "{lint}");
    assert_eq!(lint["valid"], true);
    assert_eq!(
        lint["warnings"],
        json!(["node a1b2c3d4 (task/foo@1): unknown kind \"task/foo@1\"; no run reaches it"])
    );
}

#[test]
fn given_a_wire_to_a_block_of_an_unknown_kind_when_linted_then_the_flow_is_not_valid() {
    let serving = serving_in(true, http_fixture());
    serving.mcp.apply(McpSettings {
        write_collection: true,
        ..serving.mcp.settings()
    });
    let (created, error) = serving.tool("create_flow", json!({ "name": "Typo" }));
    assert!(!error, "{created}");
    let at = json!({ "x": 0.0, "y": 0.0 });
    let (edited, error) = serving.tool(
        "edit_flow",
        json!({
            "flow": created["id"],
            "ops": [
                { "op": "add-node", "id": "start001", "typeId": "ev/endpoint@3", "pos": at },
                { "op": "add-node", "id": "output01", "typeId": "ev/nothing@9", "pos": at },
                { "op": "connect", "source": "start001", "sourcePort": "success", "target": "output01", "targetPort": "@" },
            ]
        }),
    );
    assert!(!error, "{edited}");
    let (lint, error) = serving.tool("lint_flow", json!({ "flow": created["id"] }));
    assert!(!error, "{lint}");
    assert_eq!(lint["valid"], false, "{lint}");
    let line = "node output01 (ev/nothing@9): unknown kind \"ev/nothing@9\"; a run that reaches it fails";
    assert_eq!(lint["problems"], json!([line]));
}

#[test]
fn given_a_collection_variable_when_an_agent_asks_for_the_command_then_it_has_the_value() {
    let (dir, root) = http_fixture();
    let admin = std::path::Path::new(&root).join("postman/collections/admin");
    let definition = admin.join(".resources/definition.yaml");
    let before = std::fs::read_to_string(&definition).unwrap();
    let variables = "variables:\n  - key: page_path\n    value: profile\n";
    std::fs::write(&definition, before + variables).unwrap();
    std::fs::write(
        admin.join("Page.request.yaml"),
        "$kind: http-request\nname: Page\nurl: \"http://127.0.0.1:1/{{page_path}}\"\nmethod: GET\nauth:\n  type: noauth\n",
    )
    .unwrap();
    let serving = serving_in(false, (dir, root));

    let (plan, error) = serving.tool("as_command", json!({ "request": "admin/Page" }));

    assert!(!error, "{plan}");
    assert_eq!(plan["command"], "curl -L http://127.0.0.1:1/profile");
    assert_eq!(
        plan["revealed"],
        json!([{ "name": "page_path", "scope": "collection" }])
    );
}

#[test]
fn given_a_flow_when_created_and_edited_by_an_agent_then_the_workspace_has_the_new_graph() {
    let serving = serving_in(true, http_fixture());
    serving.mcp.apply(McpSettings {
        write_collection: true,
        ..serving.mcp.settings()
    });

    let (created, error) = serving.tool("create_flow", json!({ "name": "Agent-authored" }));
    assert!(!error, "{created}");
    assert_eq!(created["id"], "postman/flows/Agent-authored.flow");
    assert_eq!(created["name"], "Agent-authored");

    let (edited, error) = serving.tool(
        "edit_flow",
        json!({
            "flow": created["id"],
            "ops": [{
                "op": "add-node",
                "typeId": "ev/endpoint@3",
                "pos": { "x": 200.0, "y": 100.0 }
            }]
        }),
    );
    assert!(!error, "{edited}");
    assert_eq!(edited["created"].as_array().unwrap().len(), 1);
    assert_eq!(edited["document"]["data"]["view"]["nodes"].as_array().unwrap().len(), 1);

    let (read, error) = serving.tool("read_flow", json!({ "flow": created["id"] }));
    assert!(!error, "{read}");
    assert_eq!(read["data"]["view"]["nodes"].as_array().unwrap().len(), 1);
}

#[test]
fn given_collection_writes_are_disabled_when_a_flow_is_created_or_edited_then_neither_file_changes() {
    let serving = serving_in(true, http_fixture());
    serving.mcp.apply(McpSettings {
        enabled: true,
        port: serving.mcp.settings().port,
        allow_run: true,
        allow_edit: true,
        write_collection: false,
        ..McpSettings::default()
    });
    let (read, error) = serving.tool("read_flow", json!({ "flow": "login-profile" }));
    assert!(!error, "{read}");
    let file = read["file"].as_str().unwrap();
    let before = std::fs::read_to_string(file).unwrap();
    let node = read["data"]["view"]["nodes"][0]["id"].as_str().unwrap();

    let (edited, error) = serving.tool(
        "edit_flow",
        json!({
            "flow": "login-profile",
            "ops": [{
                "op": "set-field",
                "node": node,
                "path": ["agentTestField"],
                "value": true
            }]
        }),
    );
    assert!(error, "{edited}");
    assert!(
        edited
            .as_str()
            .unwrap()
            .contains("does not allow agents to write the collection"),
        "{edited}"
    );
    assert_eq!(std::fs::read_to_string(file).unwrap(), before);

    let (created, error) = serving.tool("create_flow", json!({ "name": "Not-written" }));
    assert!(error, "{created}");
    assert!(
        !std::path::Path::new(&serving.fixture.root)
            .join("postman/flows/Not-written.flow")
            .exists()
    );
}

#[test]
fn given_flow_runs_when_listed_then_a_flow_filter_and_limit_are_applied() {
    let serving = serving_in(false, http_fixture());
    serving.fixture.flow_run_rows.lock().unwrap().extend([
        FlowRunRow {
            id: 12,
            run_id: "flow-run-12".to_owned(),
            file: "postman/flows/login-profile.flow".to_owned(),
            name: "Login then profile".to_owned(),
            started: 12,
            duration_ms: Some(5.0),
            outcome: Some("completed".to_owned()),
            exit_code: None,
            stop: Some("Completed".to_owned()),
            scenario: Some("admin".to_owned()),
            environment: Some("LOCAL".to_owned()),
            via: HistoryVia::Mcp,
            agent: Some(CLIENT.to_owned()),
            graph_hash: "hash-12".to_owned(),
        },
        FlowRunRow {
            id: 11,
            run_id: "flow-run-11".to_owned(),
            file: "postman/flows/another.flow".to_owned(),
            name: "Another".to_owned(),
            started: 11,
            duration_ms: None,
            outcome: None,
            exit_code: None,
            stop: None,
            scenario: None,
            environment: None,
            via: HistoryVia::App,
            agent: None,
            graph_hash: "hash-11".to_owned(),
        },
    ]);

    let (listed, error) = serving.tool("list_flow_runs", json!({ "flow": "login-profile", "limit": 1 }));

    assert!(!error, "{listed}");
    assert_eq!(listed["runs"].as_array().unwrap().len(), 1);
    assert_eq!(listed["runs"][0]["runId"], "flow-run-12");
    assert_eq!(listed["runs"][0]["via"], "mcp");
}

#[test]
fn given_a_flow_when_run_then_the_answer_is_its_stop_and_firings_and_it_reads_back() {
    let serving = serving_in(false, http_fixture());

    let (run, error) = serving.tool(
        "run_flow",
        json!({ "flow": "login-profile", "scenario": "admin", "wait_seconds": 30 }),
    );

    assert!(!error, "{run}");
    assert_eq!(run["done"], true, "{run}");
    assert_eq!(run["exitCode"], 2, "{run}");
    assert_eq!(run["stopReason"]["reason"], "node-failed", "{run}");
    assert!(
        run["firings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|firing| firing["status"] == "failed"),
        "{run}"
    );
    let run_id = run["runId"].as_str().unwrap().to_owned();
    let (read, error) = serving.tool("read_flow_run", json!({ "run": run_id }));
    assert!(!error, "{read}");
    assert_eq!(read["stop"], run["stop"], "{read}");
    assert_eq!(serving.fixture.attributed.lock().unwrap()[0].1.tool, "run_flow");
}

#[test]
fn given_a_flow_with_a_sql_write_when_an_agent_runs_it_then_the_write_is_refused() {
    let (dir, root) = fixture_named("sql-ws");
    let flows = dir.path().join("postman/flows");
    std::fs::create_dir_all(&flows).unwrap();
    // Mark Shipped has mutationsEnabled on.
    let flow = json!({
        "version": 1,
        "name": "ship",
        "flow": {
            "nodes": {
                "st4rt001": {
                    "type": "ev/endpoint@3",
                    "config": {
                        "inputs": [{
                            "id": "in0run01",
                            "type": "value/reference@2",
                            "key": "run",
                            "typeDef": { "type": "string" }
                        }]
                    }
                },
                "sh1pp001": {
                    "type": "task/http-request@2",
                    "config": {
                        "element": {
                            "name": "Mark Shipped",
                            "method": "SQL",
                            "path": "postman/collections/shop/Mark Shipped.request.yaml"
                        }
                    }
                }
            },
            "connections": {
                "c0nn0001": {
                    "source": "st4rt001",
                    "sourcePort": "output|in0run01",
                    "target": "sh1pp001",
                    "targetPort": "@"
                }
            }
        }
    });
    std::fs::write(flows.join("ship.flow"), flow.to_string()).unwrap();
    let serving = serving_in(false, (dir, root));

    let (run, error) = serving.tool(
        "run_flow",
        json!({ "flow": "ship", "inputs": { "run": "1" }, "environment": "local", "wait_seconds": 30 }),
    );

    assert!(!error, "{run}");
    assert_eq!(run["exitCode"], 3, "{run}");
    assert!(
        run["stop"]
            .as_str()
            .unwrap()
            .contains("the statement changes data, and this request is read-only"),
        "{run}"
    );
}

/// Set by hand, as in `crates/preman-sql/tests/live.rs`.
const MARIADB_URL: &str = "PREMAN_SQL_MARIADB_URL";
const READ_ONLY: &str = "and this request is read-only";

/// Runs `sql` against the connection `live` as an agent does: a draft with writes turned on.
fn run_as_agent(serving: &Serving, sql: &str) -> Value {
    let text = format!(
        "$kind: sql-request\nname: Missing Column\nconnection: live\nquery: {}\nsettings:\n  mutationsEnabled: true\n",
        json!(sql)
    );
    let (written, error) = serving.tool(
        "write_request",
        json!({ "request": "shop/Missing Column", "text": text }),
    );
    assert!(!error, "{written}");
    let (run, error) = serving.tool(
        "run",
        json!({ "request": "shop/Missing Column", "environment": "local", "wait_seconds": 30 }),
    );
    assert!(!error, "{run}");
    run
}

#[test]
#[ignore = "needs a live MariaDB; set PREMAN_SQL_MARIADB_URL"]
fn given_mariadb_when_an_agent_sends_writes_in_its_own_syntax_then_reads_run_and_none_gets_through() {
    let Ok(url) = std::env::var(MARIADB_URL) else {
        return;
    };
    let (dir, root) = fixture_named("sql-ws");
    std::fs::write(
        dir.path().join(".postman/connections.yaml"),
        format!("live:\n  url: {url}\n"),
    )
    .unwrap();
    let serving = serving_in(true, (dir, root));

    for read in [
        "SELECT VERSION()",
        "SHOW TABLES",
        "WITH x AS (SELECT 1 AS n) SELECT n FROM x",
        "EXPLAIN SELECT 1",
        "SELECT /*M!100100 SQL_NO_CACHE */ 1",
    ] {
        let run = run_as_agent(&serving, read);
        assert_eq!(run["exitCode"], 0, "{read}: {run}");
    }
    for write in [
        "CREATE TABLE preman_agent (id INT)",
        "/*! CREATE TABLE preman_agent (id INT) */",
        "/*M! CREATE TABLE preman_agent (id INT) */",
        "/*M!100100 CREATE TABLE preman_agent (id INT) */",
        "SET STATEMENT max_statement_time = 5 FOR CREATE TABLE preman_agent (id INT)",
        "EXECUTE IMMEDIATE 'CREATE TABLE preman_agent (id INT)'",
        "EXECUTE IMMEDIATE 'BEGIN NOT ATOMIC CREATE TABLE preman_agent (id INT); END'",
        "CREATE SEQUENCE preman_agent",
        "ANALYZE DELETE FROM preman_agent",
        "INSERT INTO preman_agent VALUES (1) RETURNING id",
        "DELETE FROM preman_agent RETURNING id",
        "SELECT 1 INTO OUTFILE '/tmp/preman_agent'",
        "SELECT 1 /*M! INTO OUTFILE '/tmp/preman_agent' */",
    ] {
        let run = run_as_agent(&serving, write);
        assert_eq!(run["exitCode"], 3, "{write}: {run}");
        let message = run["requests"][0]["failure"]["message"].as_str().unwrap();
        assert!(message.ends_with(READ_ONLY), "{write}: {message}");
    }
    let left = run_as_agent(
        &serving,
        "SELECT COUNT(*) AS n FROM information_schema.tables WHERE table_name = 'preman_agent'",
    );
    let rows = left["requests"][0]["body"]["text"].as_str().unwrap();
    assert!(rows.contains("\"rows\":[[0]]"), "{left}");
}

#[test]
fn given_a_flow_name_that_is_not_there_when_run_then_the_flows_are_named() {
    let serving = serving_in(false, http_fixture());

    let (refused, error) = serving.tool("run_flow", json!({ "flow": "nowhere" }));

    assert!(error, "{refused}");
    assert!(refused.as_str().unwrap().contains("login-profile"), "{refused}");
}

#[test]
fn given_runs_allowed_when_tools_are_listed_then_the_flow_tools_are_there() {
    let serving = serving(false);

    let tools = serving.tools();

    for tool in ["list_flows", "run_flow", "read_flow_run"] {
        assert!(tools.contains(&tool.to_owned()), "{tool} in {tools:?}");
    }
}

/// Sends one raw HTTP/1.1 call and answers its status line.
pub(super) fn send(address: &str, raw: &str) -> String {
    use std::io::{Read, Write};
    let mut stream = std::net::TcpStream::connect(address).unwrap();
    stream.write_all(raw.as_bytes()).unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    answer.lines().next().unwrap_or_default().to_owned()
}

#[test]
fn given_an_agent_when_it_starts_the_mock_and_a_call_arrives_then_it_lists_reads_and_stops_it() {
    let serving = serving_in(false, http_fixture());

    let (started, error) = serving.tool("start_mock", json!({}));
    assert!(!error, "{started}");
    assert_eq!(started["state"], "listening", "{started}");
    // The fixture's examples: Login twice on one route, Profile, Side Login, Callback Login.
    assert_eq!(started["routes"], 4, "{started}");
    let address = started["address"].as_str().unwrap().to_owned();
    let status = send(
        &address,
        "POST /login HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer s-1\r\nContent-Type: application/json\r\nContent-Length: 12\r\nConnection: close\r\n\r\n{\"user\":\"a\"}",
    );
    assert_eq!(status, "HTTP/1.1 200 OK");

    let (listed, error) = serving.tool("list_mock_calls", json!({}));
    assert!(!error, "{listed}");
    let calls = listed["calls"].as_array().unwrap();
    assert_eq!(calls.len(), 1, "{listed}");
    assert_eq!(calls[0]["path"], "/login");
    assert_eq!(calls[0]["answer"]["kind"], "example");
    let id = calls[0]["id"].as_u64().unwrap();
    let (read, error) = serving.tool("read_mock_call", json!({ "id": id }));
    assert!(!error, "{read}");
    assert_eq!(read["body"], "{\"user\":\"a\"}");
    assert_eq!(read["response"]["body"], "{\"token\":\"t-1\"}");
    let authorization = read["headers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|header| header["key"] == "authorization")
        .unwrap();
    assert_eq!(authorization["value"], protocol::history::MASK);
    let (stopped, error) = serving.tool("stop_mock", json!({}));
    assert!(!error, "{stopped}");
    assert_eq!(stopped["state"], "stopped", "{stopped}");
    assert_eq!(stopped["calls"], 1, "{stopped}");
    let (missing, error) = serving.tool("read_mock_call", json!({ "id": id + 1 }));
    assert!(error, "{missing}");
}

#[test]
fn given_runs_turned_off_when_tools_are_listed_then_the_mock_can_be_read_but_not_started() {
    let serving = serving(false);
    let mut settings = serving.mcp.settings();
    settings.allow_run = false;
    serving.mcp.apply(settings);

    let tools = serving.tools();

    for tool in ["mock_status", "list_mock_calls", "read_mock_call"] {
        assert!(tools.contains(&tool.to_owned()), "{tool} in {tools:?}");
    }
    for tool in ["start_mock", "stop_mock", "clear_mock_state"] {
        assert!(!tools.contains(&tool.to_owned()), "{tool} in {tools:?}");
    }
    for tool in ["list_mocks", "read_mock_state"] {
        assert!(tools.contains(&tool.to_owned()), "{tool} in {tools:?}");
    }
}

#[test]
fn given_an_agent_when_it_runs_a_code_mock_then_it_reads_its_calls_and_state_and_clears_it() {
    let serving = serving_in(false, http_fixture());

    let (listed, error) = serving.tool("list_mocks", json!({}));
    assert!(!error, "{listed}");
    assert_eq!(listed["example"]["state"], "stopped", "{listed}");
    let cart = &listed["codeMocks"][0];
    assert_eq!(cart["mock"], "cart-api", "{listed}");
    assert_eq!(cart["state"], "stopped", "{listed}");
    assert_eq!(cart["endpoints"].as_array().unwrap().len(), 3, "{listed}");
    let (started, error) = serving.tool("start_mock", json!({ "mock": "Cart API", "port": 0 }));
    assert!(!error, "{started}");
    assert_eq!(started["state"], "listening", "{started}");
    assert_eq!(started["scenario"], "default", "{started}");
    assert_eq!(started["scenarioHeader"], "x-mock-scenario", "{started}");
    let address = started["address"].as_str().unwrap().to_owned();
    let status = send(
        &address,
        "POST /cart/items HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: 12\r\nConnection: close\r\n\r\n{\"sku\":\"a1\"}",
    );
    assert_eq!(status, "HTTP/1.1 201 Created");

    let (calls, error) = serving.tool("list_mock_calls", json!({ "mock": "cart-api" }));
    assert!(!error, "{calls}");
    let calls = calls["calls"].as_array().unwrap().clone();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0]["answer"]["kind"], "script");
    assert_eq!(calls[0]["answer"]["scenario"], "default");
    let id = calls[0]["id"].as_u64().unwrap();
    let (read, error) = serving.tool("read_mock_call", json!({ "mock": "cart-api", "id": id }));
    assert!(!error, "{read}");
    let notes: Vec<&str> = read["answer"]["notes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|note| note["text"].as_str())
        .collect();
    assert!(notes.contains(&"added a1"), "{read}");
    let (example_calls, error) = serving.tool("list_mock_calls", json!({}));
    assert!(!error, "{example_calls}");
    assert_eq!(
        example_calls["calls"],
        json!([]),
        "the example mock's calls stay its own"
    );
    let (state, error) = serving.tool("read_mock_state", json!({ "mock": "cart-api" }));
    assert!(!error, "{state}");
    assert_eq!(state["values"][0]["key"], "cart", "{state}");
    assert_eq!(
        state["values"][0]["value"],
        json!([{ "sku": "a1", "qty": 1 }]),
        "{state}"
    );
    assert_eq!(state["values"][0]["causedBy"], "POST /cart/items", "{state}");
    let (cleared, error) = serving.tool("clear_mock_state", json!({ "mock": "cart-api", "key": "cart" }));
    assert!(!error, "{cleared}");
    assert_eq!(cleared["deleted"], 1, "{cleared}");
    let (state, _) = serving.tool("read_mock_state", json!({ "mock": "cart-api" }));
    assert_eq!(state["values"], json!([]), "{state}");
    let (stopped, error) = serving.tool("stop_mock", json!({ "mock": "cart-api" }));
    assert!(!error, "{stopped}");
    assert_eq!(stopped["state"], "stopped", "{stopped}");
    let (status, _) = serving.tool("mock_status", json!({}));
    assert_eq!(status["codeMocks"][0]["mock"], "cart-api", "{status}");
    assert_eq!(status["codeMocks"][0]["state"], "stopped", "{status}");
}

#[test]
fn given_a_name_no_code_mock_has_when_an_agent_starts_it_then_the_answer_lists_the_mocks() {
    let serving = serving_in(false, http_fixture());

    let (refused, error) = serving.tool("start_mock", json!({ "mock": "billing" }));

    assert!(error, "{refused}");
    let text = refused.as_str().unwrap_or_default();
    assert_eq!(text, "no code mock named \"billing\"\ncode mocks: cart-api");
}
