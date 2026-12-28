import { invoke } from "./support.js";

// An agent on the window's MCP server, for the live specs in which one takes part.
export const AGENT = "e2e-agent";
// Out of the default (47825) and below the OS's ephemeral range.
const MCP_PORT_FLOOR = 20_000;
const MCP_PORT_SPAN = 10_000;
const MCP_HEADERS = { "Content-Type": "application/json", Accept: "application/json, text/event-stream" };

interface McpSettings {
  enabled: boolean;
  port: number;
  allowRun: boolean;
  allowEdit: boolean;
  openTabs: "background" | "switch" | "agent";
  allowFocus: boolean;
  writeCollection: boolean;
}

export interface McpStatus {
  settings: McpSettings;
  token: string;
}

interface Called {
  isError: boolean;
  text: string;
  json: Record<string, unknown> | unknown[] | null;
}

let url = "";
let token = "";
let next = 0;

/** Calls a tool the way an agent does, over HTTP with the token. */
export async function call(name: string, args: Record<string, unknown> = {}): Promise<Called> {
  next += 1;
  const response = await fetch(url, {
    method: "POST",
    headers: { ...MCP_HEADERS, Authorization: `Bearer ${token}`, "x-preman-client": AGENT },
    body: JSON.stringify({ jsonrpc: "2.0", id: next, method: "tools/call", params: { name, arguments: args } }),
  });
  const body = (await response.json()) as { result: { isError?: boolean; content: { text: string }[] } };
  const text = body.result.content.map((part) => part.text).join("\n");
  return { isError: body.result.isError === true, text, json: parsed(text) };
}

function parsed(text: string): Called["json"] {
  try {
    return JSON.parse(text) as Called["json"];
  } catch {
    return null;
  }
}

/** Turns the server on for an agent that may run, edit and open tabs behind the reader's. */
export async function serveAgents(): Promise<void> {
  const before = await invoke<McpStatus>("mcp_status");
  const port = MCP_PORT_FLOOR + Math.floor(Math.random() * MCP_PORT_SPAN);
  const settings: McpSettings = {
    ...(before?.settings as McpSettings),
    enabled: true,
    port,
    allowRun: true,
    allowEdit: true,
    openTabs: "background",
    allowFocus: false,
    writeCollection: true,
  };
  const status = await invoke<McpStatus>("save_mcp_settings", { settings });
  token = status?.token ?? "";
  url = `http://127.0.0.1:${port}/mcp`;
}
