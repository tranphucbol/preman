import { join } from "node:path";

import { $, browser, expect } from "@wdio/globals";
import { REFUSED_PASSWORD, REQUEST_COUNT } from "../redis.js";
import { closeAll, closeSettings, open, pick, waitForTree } from "../support.js";

// The Redis workspace of tests/e2e/redis.ts on a server that answers as Redis 5 does: no HELLO, no
// users, and a hash that arrives as a flat list.
const FIXTURE_ROW_COUNT = REQUEST_COUNT + 1;
const ENVIRONMENT = "local";
const SCREENSHOT_DIR = process.env.PREMAN_SCREENSHOT_DIR;

async function save(name: string): Promise<void> {
  if (SCREENSHOT_DIR) await browser.saveScreenshot(join(SCREENSHOT_DIR, `${name}.png`));
}

async function run(name: string): Promise<void> {
  await open(name);
  await $("#request-send").click();
  await expect($("#response-pane[data-status='done']")).toBeDisplayed();
}

async function testConnection(name: string, tag: string): Promise<void> {
  await $(`#sidebar-connections [data-connection='${name}'] button`).click();
  await expect($("#connection-name")).toHaveValue(name);
  await $("#connection-test").click();
  await expect($("#connection-test-tag")).toHaveText(tag);
}

describe("a Redis request against a server as old as Redis 5", () => {
  before(async () => {
    await closeSettings();
    await waitForTree(FIXTURE_ROW_COUNT);
    await pick("#environment-select", ENVIRONMENT);
  });

  after(closeAll);

  it("givenAHash_whenRun_thenItsFieldsAreRows", async () => {
    await run("Session By User");
    await expect($("#redis-kind")).toHaveText("Map, 6 fields");
    await expect($("#redis-columns")).toHaveText(expect.stringContaining("Field"));
    await expect($("#redis-rows [data-cell='4:0']")).toHaveText("scopes");
    await save("redis-old-map");
  });

  it("givenAStream_whenRun_thenItsEntriesAreRows", async () => {
    await run("Order Stream");
    await expect($("#redis-kind")).toHaveText("Stream, 4 entries");
    await expect($("#redis-columns")).toHaveText(expect.stringContaining("orderId"));
  });

  it("givenAConnection_whenTested_thenThePaneNamesTheServersVersion", async () => {
    await testConnection("sessions", "CONNECTED");
    await expect($("#connection-test-result")).toHaveText(expect.stringContaining("Redis 5.0.14"));
  });

  it("givenAUrlThatNamesAUser_whenTested_thenThePaneSaysTheServerHasNone", async () => {
    await testConnection("guarded", "ERROR");
    const failure = $("#connection-test-failure");
    await expect(failure).toHaveText(expect.stringContaining("the server has no users"));
    await expect(failure).not.toHaveText(expect.stringContaining(REFUSED_PASSWORD));
    await save("redis-old-no-users");
  });
});
