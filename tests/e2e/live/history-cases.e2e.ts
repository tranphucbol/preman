import { mkdirSync, writeFileSync } from "node:fs";
import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";
import { join } from "node:path";

import { $, $$, browser, expect } from "@wdio/globals";

import { atRest, closeSettings, invoke, pick, waitForTree } from "../support.js";

// The test case a run is for (record 156): an agent names it and the value it expects over MCP, and
// History tags its rows, groups them, and shows what preman compared.
const WORKSPACE = process.env.PREMAN_WORKSPACE ?? "";
const FIXTURE_ROW_COUNT = 7;
const AGENT = "E2E Agent";
const COLLECTION = "orders";
const CREATE = "Create Order";
const READ = "Get Order";
const FAILING = "amount as a string";
const PASSING = "amount over the limit, sent by a partner with no agreement";
const STEPPED = "created order reads back";
const UNCHECKED = "log line says refused";
const REFUSED = { code: -401, message: "amount is not valid", data: { retry: false } };
const ACCEPTED = { code: 1, message: "ok", data: { retry: false } };
const AGENT_WAIT_SECONDS = 20;
const ROWS = "#history-list [role=option]";
const HEADINGS = "#history-list [data-case]";
const SCREENSHOT_DIR = process.env.PREMAN_SCREENSHOT_DIR;
// The smallest window the app allows (`MIN_WIDTH`, `MIN_HEIGHT` in `window.rs`).
const LEAST_WINDOW = { width: 900, height: 560 };

const MCP_PORT_FLOOR = 20_000;
const MCP_PORT_SPAN = 10_000;
const MCP_HEADERS = { "Content-Type": "application/json", Accept: "application/json, text/event-stream" };

interface McpStatus {
  settings: Record<string, unknown>;
  token: string;
}

async function screenshot(name: string): Promise<void> {
  if (!SCREENSHOT_DIR) return;
  await atRest();
  await browser.saveScreenshot(join(SCREENSHOT_DIR, name));
}

async function waitForRows(count: number, message: string): Promise<void> {
  await browser.waitUntil(async () => (await $$(ROWS).length) === count, { timeoutMsg: message });
}

describe("test cases in the history", () => {
  const port = MCP_PORT_FLOOR + Math.floor(Math.random() * MCP_PORT_SPAN);
  let server: Server;
  let answer: unknown = ACCEPTED;
  let token = "";

  async function run(request: string, args: object): Promise<string> {
    const answered = await fetch(`http://127.0.0.1:${port}/mcp`, {
      method: "POST",
      headers: { ...MCP_HEADERS, Authorization: `Bearer ${token}`, "X-Preman-Client": AGENT },
      body: JSON.stringify({
        jsonrpc: "2.0",
        id: 1,
        method: "tools/call",
        params: { name: "run", arguments: { request, wait_seconds: AGENT_WAIT_SECONDS, ...args } },
      }),
    });
    return answered.text();
  }

  before(async () => {
    await closeSettings();
    await waitForTree(FIXTURE_ROW_COUNT);
    server = createServer((_, response) => {
      response.writeHead(200, { "content-type": "application/json" });
      response.end(JSON.stringify(answer));
    });
    await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
    const origin = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
    const folder = join(WORKSPACE, "postman", "collections", COLLECTION);
    mkdirSync(join(folder, ".resources"), { recursive: true });
    writeFileSync(join(folder, ".resources", "definition.yaml"), `$kind: collection\nname: ${COLLECTION}\n`);
    writeFileSync(
      join(folder, `${CREATE}.request.yaml`),
      `$kind: http-request\nurl: "${origin}/orders"\nmethod: POST\nbody:\n  type: json\n  content: '{"amount":"10"}'\norder: 1\n`,
    );
    writeFileSync(
      join(folder, `${READ}.request.yaml`),
      `$kind: http-request\nurl: "${origin}/orders/1"\nmethod: GET\norder: 2\n`,
    );
    await browser.waitUntil(async () => (await $("body").getText()).includes(COLLECTION), {
      timeoutMsg: "the new collection never reached the tree",
    });
    await invoke("save_mcp_settings", { settings: { enabled: true, port, allowRun: true, allowEdit: false } });
    token = (await invoke<McpStatus>("mcp_status"))?.token ?? "";
  });

  after(async () => {
    const status = await invoke<McpStatus>("mcp_status");
    await invoke("save_mcp_settings", { settings: { ...status?.settings, enabled: false } });
    await new Promise<void>((done) => server.close(() => done()));
  });

  it("givenNoCases_whenHistoryOpens_thenNothingAsksForOne", async () => {
    await run(CREATE, {});
    await $("#open-history").click();
    await waitForRows(1, "the run was never listed");
    await expect($("#history-case-filter")).not.toExist();
    await expect($("#history-cases")).not.toExist();
  });

  it("givenAnAgentsCases_whenListedByTime_thenEachRowHasItsCaseAndResult", async () => {
    await run(CREATE, { case: FAILING, expect: ["code=-401"] });
    answer = REFUSED;
    await run(CREATE, { case: PASSING, expect: ["@status=200", "code=-401", "data.retry=false"] });
    answer = ACCEPTED;
    await run(COLLECTION, { case: STEPPED, expect: ["code=1"] });
    await run(READ, { case: UNCHECKED });
    await waitForRows(6, "the cases' runs were never all listed");
    await expect($("#history-cases")).toHaveText("4 cases · 1 failed");
    await expect($(`${ROWS} [aria-label="${FAILING}, Failed"]`)).toBeDisplayed();
    await expect($(`${ROWS} [aria-label="${PASSING}, Passed"]`)).toBeDisplayed();
    await expect($(`${ROWS} [aria-label="${STEPPED}, Step"]`)).toBeDisplayed();
    await expect($(`${ROWS} [aria-label="${STEPPED}, Passed"]`)).toBeDisplayed();
    await expect($(`${ROWS} [aria-label="${UNCHECKED}, Not checked"]`)).toBeDisplayed();
    const spilled = await browser.execute((selector) => {
      const list = document.querySelector("#history-list")!.getBoundingClientRect();
      return [...document.querySelectorAll(`${selector} *`)].filter(
        (each) => each.getBoundingClientRect().right > list.right,
      ).length;
    }, ROWS);
    expect(spilled).toBe(0);
  });

  it("givenAFailedCase_whenItsTagIsClicked_thenOnlyItShowsWithTheValuesCompared", async () => {
    await $(`${ROWS} [aria-label="${FAILING}, Failed"]`).click();
    await waitForRows(1, "the list was never narrowed to the case");
    await expect($("#history-case")).toHaveAttribute("data-result", "Failed");
    await expect($("#history-case")).toHaveText(expect.stringContaining("code = -401"));
    await expect($("#history-case")).toHaveText(expect.stringContaining("Show all"));
    await expect($("#response-pane")).toHaveText(expect.stringContaining('"code"'));
    await screenshot("history-cases-failed.png");
    await $("#history-case-only").click();
    await waitForRows(6, "the list never showed every case again");
    await screenshot("history-cases-by-time.png");
  });

  it("givenByCase_whenAGroupIsClosed_thenItsRowsGoAndItsResultStays", async () => {
    await $("button=By case").click();
    await browser.waitUntil(async () => (await $$(HEADINGS).length) === 5, {
      timeoutMsg: "the list was never grouped by case",
    });
    const headings = await $$(HEADINGS).map((heading) => heading.getAttribute("data-case"));
    expect(headings).toEqual([UNCHECKED, STEPPED, PASSING, FAILING, "No case"]);
    await screenshot("history-cases-by-case.png");
    await $(`[data-case="${STEPPED}"]`).click();
    await waitForRows(4, "the closed group kept its rows");
    await expect($(`[data-case="${STEPPED}"]`)).toHaveText(expect.stringContaining("Passed"));
    await $(`[data-case="${STEPPED}"]`).click();
    await waitForRows(6, "the group never opened again");
  });

  it("givenTheCaseMenu_whenRowsOfNoCaseArePicked_thenFiltersThatMatchNothingCanBeCleared", async () => {
    await $("#history-case-filter").click();
    await expect($("#history-case-filter-list")).toBeDisplayed();
    await screenshot("history-cases-menu.png");
    await browser.keys("Escape");
    await pick("#history-case-filter", "none");
    await waitForRows(1, "the rows of no case were never listed alone");
    await $("#history-filter").setValue("nothing is called this");
    await expect($("#history-clear-filters")).toBeDisplayed();
    await $("#history-clear-filters").click();
    await waitForRows(6, "the filters were never cleared");
  });

  it("givenTheSmallestWindow_whenTheFiltersShow_thenTheyStayInsideThePane", async () => {
    const original = await browser.getWindowSize();
    await browser.setWindowSize(LEAST_WINDOW.width, LEAST_WINDOW.height);
    const overflow = await browser.execute(() => {
      const bar = document.querySelector("#history-filter")!.parentElement!;
      return bar.scrollWidth - bar.clientWidth;
    });
    await screenshot("history-cases-smallest.png");
    await browser.setWindowSize(original.width, original.height);
    expect(overflow).toBe(0);
  });
});
