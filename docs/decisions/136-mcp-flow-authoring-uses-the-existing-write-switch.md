# 136: MCP flow authoring uses the existing write switch

Status: Accepted

## Decision

Add read-only MCP tools to inspect flow kinds, documents, lint results and kept runs. Add
`create_flow` and `edit_flow` behind the existing **Edit requests and flows** permission, and
require **Write the collection when asked** before either tool writes a `.flow` file. Creation
uses `MutateOp::CreateFlow`; graph edits use the same `Intent::FlowEdit` path as the canvas. These
tools write immediately: there is no flow draft store. MCP still offers no `delete_flow`.

## Rationale

Flows are JSON documents edited through atomic structural splices (104), and the canvas already
writes those edits to disk as they happen. The request-draft design (100) is specific to request
YAML and has no graph representation, save/discard UI or conflict handling for a flow. Building a
second draft model just for MCP would mean creating those pieces before an agent could author a
flow.

The existing MCP write switch is the explicit boundary for changing workspace files (092). Reuse
it for flow creation and edits, while keeping **Run requests** separate: authoring a flow does not
grant permission to execute it. A block deletion remains an edit to the graph; removing the flow
file stays under the user's control.

## Consequences

- With editing disabled, `create_flow` and `edit_flow` are not listed. With editing enabled but
  collection writes disabled, they are listed and explain why a write was refused.
- With both permissions enabled, flow changes are written directly and appear in the workspace.
  The caller can inspect and lint the result before using the separately gated `run_flow`.
- Read-only flow tools remain available whenever MCP is served; listing old runs uses the history
  already kept under 105 and does not start a run.
