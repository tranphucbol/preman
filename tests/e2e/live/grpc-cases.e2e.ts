import { writeFileSync } from "node:fs";
import { join } from "node:path";

import { $, $$, browser, expect } from "@wdio/globals";

import { GRPC_AUTHORITY_ENV, GRPC_ROW_COUNT } from "../grpc.js";
import { atRest, closeSettings, invoke, waitForTree } from "../support.js";

// A test case that expects a value gRPC does not send, because it is the field's default
// (record 156): it passes, and History says the value was left out. A mistyped field still fails.
const WORKSPACE = process.env.PREMAN_WORKSPACE ?? "";
const AUTHORITY = process.env[GRPC_AUTHORITY_ENV] ?? "";
const REQUEST = "Echo Once";
const LEFT_OUT = "amount left at its default";
const MISTYPED = "mistyped field";
const LEFT_OUT_NOTE = "left out by gRPC";
const AGENT_WAIT_SECONDS = 20;
const ROWS = "#history-list [role=option]";
const SCREENSHOT_DIR = process.env.PREMAN_SCREENSHOT_DIR;

const MCP_PORT_FLOOR = 20_000;
const MCP_PORT_SPAN = 10_000;
const MCP_HEADERS = { "Content-Type": "application/json", Accept: "application/json, text/event-stream" };

interface McpStatus {
  settings: Record<string, unknown>;
  token: string;
}

describe("a gRPC test case in the history", () => {
  const port = MCP_PORT_FLOOR + Math.floor(Math.random() * MCP_PORT_SPAN);
  let token = "";

  async function run(name: string, expected: string[]): Promise<void> {
    const answered = await fetch(`http://127.0.0.1:${port}/mcp`, {
      method: "POST",
      headers: { ...MCP_HEADERS, Authorization: `Bearer ${token}`, "X-Preman-Client": "E2E Agent" },
      body: JSON.stringify({
        jsonrpc: "2.0",
        id: 1,
        method: "tools/call",
        params: {
          name: "run",
          arguments: { request: REQUEST, wait_seconds: AGENT_WAIT_SECONDS, case: name, expect: expected },
        },
      }),
    });
    await answered.text();
  }

  before(async () => {
    await closeSettings();
    await waitForTree(GRPC_ROW_COUNT);
    writeFileSync(
      join(WORKSPACE, "postman", "collections", "payment", `${REQUEST}.request.yaml`),
      [
        "$kind: grpc-request",
        `name: ${REQUEST}`,
        `url: "${AUTHORITY}"`,
        "methodPath: test.echo.EchoService.Echo",
        "message:",
        `  content: '{"text": "hi"}'`,
        "schema:",
        "  source: reflection",
        "order: 500",
        "",
      ].join("\n"),
    );
    await waitForTree(GRPC_ROW_COUNT + 1);
    await invoke("save_mcp_settings", { settings: { enabled: true, port, allowRun: true, allowEdit: false } });
    token = (await invoke<McpStatus>("mcp_status"))?.token ?? "";
  });

  after(async () => {
    const status = await invoke<McpStatus>("mcp_status");
    await invoke("save_mcp_settings", { settings: { ...status?.settings, enabled: false } });
  });

  it("givenADefaultGrpcLeftOut_whenExpected_thenTheCasePassesAndSaysSo", async () => {
    await run(MISTYPED, ["amuont=0"]);
    await run(LEFT_OUT, ["echoed=hi", "amount=0"]);
    await $("#open-history").click();
    await browser.waitUntil(async () => (await $$(ROWS).length) === 2, {
      timeoutMsg: "the cases' runs were never listed",
    });
    await expect($(`${ROWS} [aria-label="${MISTYPED}, Failed"]`)).toBeDisplayed();
    await $(`${ROWS} [aria-label="${LEFT_OUT}, Passed"]`).click();
    await expect($("#history-case")).toHaveAttribute("data-result", "Passed");
    await expect($("#history-case")).toHaveText(expect.stringContaining(LEFT_OUT_NOTE));
    await expect($("#response-pane")).toHaveText(expect.stringContaining('"echoed"'));
    if (!SCREENSHOT_DIR) return;
    await atRest();
    await browser.saveScreenshot(join(SCREENSHOT_DIR, "history-cases-grpc.png"));
  });
});
