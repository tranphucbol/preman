import { readFileSync } from "node:fs";
import { join } from "node:path";

import { $, $$, browser, expect } from "@wdio/globals";
import { REQUEST_COUNT } from "../redis.js";
import { MOD, closeAll, closeSettings, open, pick, row, waitForTree } from "../support.js";

// The Redis workspace of tests/e2e/redis.ts: one collection, a request for each kind of answer.
const FIXTURE_ROW_COUNT = REQUEST_COUNT + 1;
const ENVIRONMENT = "local";
const WORKSPACE = process.env.PREMAN_WORKSPACE ?? "";
const COLLECTION = join("postman", "collections", "shop");
const COMMAND = "#redis-command .cm-content";
const SCREENSHOT_DIR = process.env.PREMAN_SCREENSHOT_DIR;
const DARK_THEME = "preman-dark";
const LIGHT_THEME = "catppuccin-light";
const SETTLE_MS = 400;
const LINE_PX = 20;
const WIDE = { width: 1200, height: 800 };
/** The smallest window the app allows. */
const NARROW = { width: 900, height: 560 };

async function save(name: string): Promise<void> {
  if (!SCREENSHOT_DIR) return;
  await browser.pause(SETTLE_MS);
  await browser.saveScreenshot(join(SCREENSHOT_DIR, `${name}.png`));
}

async function theme(id: string): Promise<void> {
  await $("#open-settings").click();
  await pick("#settings-theme", id);
  await closeSettings();
}

/** Saves the state on screen in both themes. `restore` redoes what a visit to Settings undoes. */
async function shoot(scene: string, restore: () => Promise<void> = async () => {}): Promise<void> {
  if (!SCREENSHOT_DIR) return;
  await save(`${scene}-dark`);
  await theme(LIGHT_THEME);
  await restore();
  await save(`${scene}-light`);
  await theme(DARK_THEME);
  await restore();
}

async function pickCell(at: string, whole: string): Promise<void> {
  await $(`#redis-rows [data-cell='${at}']`).click();
  await expect($("#redis-cell")).toHaveText(expect.stringContaining(whole));
}

async function run(name: string): Promise<void> {
  await open(name);
  await $("#request-send").click();
  await expect($("#response-pane[data-status='done']")).toBeDisplayed();
}

async function failsWith(...texts: string[]): Promise<void> {
  for (const text of texts) await expect($("#response-failure")).toHaveText(expect.stringContaining(text));
  await expect($("#response-summary")).toHaveText(expect.stringContaining("ERROR"));
  await expect($("#response-tab-reply")).toBeDisplayed();
}

describe("a Redis request against a server that holds the shop's keys", () => {
  before(async () => {
    await closeSettings();
    await waitForTree(FIXTURE_ROW_COUNT);
    await pick("#environment-select", ENVIRONMENT);
    await browser.setWindowSize(WIDE.width, WIDE.height);
  });

  // A failed test leaves a picture of the window behind, since the box shows nothing.
  afterEach(async function () {
    if (this.currentTest?.state === "failed") await save(`failed-${this.currentTest.title}`);
    await browser.setWindowSize(WIDE.width, WIDE.height);
  });

  after(closeAll);

  it("givenProfileCache_whenOpened_thenTheBarNamesItsConnectionAndTheCommandTabIsShown", async () => {
    await open("Profile Cache");
    await expect($("#redis-target")).toHaveText("Redis");
    await expect($("#redis-connection")).toHaveValue("sessions");
    await expect($("#request-send")).toHaveText(expect.stringContaining("Run"));
    await expect($("#request-tab-body")).toHaveText("Command");
    await expect($(COMMAND)).toHaveText("GET profile:{{userId}}");
    await expect($("#request-tab-params")).not.toBeExisting();
    await expect(row("Profile Cache")).toHaveText(expect.stringContaining("REDIS"));
    await shoot("redis-idle");
  });

  it("givenAStringThatHoldsJson_whenRun_thenTheReplyIsLaidOut", async () => {
    await run("Profile Cache");
    await expect($("#response-tab-reply")).toBeDisplayed();
    await expect($("#response-tab-headers")).not.toBeExisting();
    await expect($("#redis-kind")).toHaveText("String, 70 bytes");
    await expect($("#redis-reply .cm-content")).toHaveText(expect.stringContaining('"tier": "gold"'));
    await shoot("redis-string");
  });

  it("givenASet_whenCounted_thenTheReplyIsOneFigure", async () => {
    await run("Cart Size");
    await expect($("#redis-kind")).toHaveText("Integer");
    await expect($("#redis-value")).toHaveText("12");
    await shoot("redis-integer");
  });

  it("givenAKeyThatIsNotThere_whenRead_thenTheReplyIsNil", async () => {
    await run("Missing Profile");
    await expect($("#redis-kind")).toHaveText("Nil");
    await expect($("#redis-value")).toHaveText("nil");
    await shoot("redis-nil");
  });

  it("givenAList_whenARowIsPicked_thenItsWholeValueIsShownBelow", async () => {
    await run("Cart Lines");
    await expect($("#redis-kind")).toHaveText("Array, 4 items");
    await expect($$("#redis-rows [data-row]")).toBeElementsArrayOfSize(4);
    const pickLine = () => pickCell("1:0", "B-220");
    await pickLine();
    await shoot("redis-array", pickLine);
  });

  it("givenAHash_whenRun_thenItsFieldsAreRows", async () => {
    await run("Session By User");
    await expect($("#redis-kind")).toHaveText("Map, 6 fields");
    await expect($("#redis-columns")).toHaveText(expect.stringContaining("Field"));
    await expect($("#redis-rows [data-cell='4:0']")).toHaveText("scopes");
    const pickScopes = () => pickCell("4:1", "orders:write");
    await pickScopes();
    await shoot("redis-map", pickScopes);
    await browser.setWindowSize(NARROW.width, NARROW.height);
    await expect($("#redis-cell")).toBeDisplayed();
    await shoot("redis-map-900", pickScopes);
  });

  it("givenEntriesWithDifferentFields_whenRun_thenAMissingFieldIsLeftEmpty", async () => {
    await run("Order Stream");
    await expect($("#redis-kind")).toHaveText("Stream, 4 entries");
    for (const column of ["ID", "orderId", "status", "amount", "reason"]) {
      await expect($("#redis-columns")).toHaveText(expect.stringContaining(column));
    }
    await expect($("#redis-rows [data-cell='2:3']")).toHaveText("");
    await expect($("#redis-rows [data-cell='2:4']")).toHaveText("out of stock");
    await shoot("redis-stream");
  });

  it("givenAKeyOfAnotherType_whenRun_thenTheServersErrorIsShownWithItsCode", async () => {
    await run("Profile Size");
    await failsWith("Redis refused the command", "WRONGTYPE", "wrong kind of value");
    await shoot("redis-error");
  });

  it("givenAWrite_whenWritesAreOff_thenItIsRefusedAndTurningThemOnSendsIt", async () => {
    await run("Lock Cart");
    await failsWith("The command changes data", "this request is read-only", "Turn on Allow writes in Settings");
    await shoot("redis-refused");

    await $("#request-tab-settings").click();
    await $("#redis-writes").click();
    await $("#redis-timeout").setValue("5000");
    await $("#request-send").click();
    await expect($("#redis-kind")).toHaveText("Status");
    await expect($("#redis-value")).toHaveText("OK");
    await shoot("redis-settings");
    await $("#request-save").click();
    await expect($("#request-editor")).toHaveAttribute("data-dirty", "false");
    const saved = readFileSync(join(WORKSPACE, COLLECTION, "Lock Cart.request.yaml"), "utf8");
    expect(saved).toContain("mutationsEnabled: true");
    expect(saved).toContain("timeoutMs: 5000");
    await $("#request-tab-body").click();
  });

  it("givenASubscription_whenRun_thenItIsRefusedBeforeAnythingIsSent", async () => {
    await run("Watch Orders");
    await failsWith("preman cannot run this command", "SUBSCRIBE is not supported in a Redis request");
    await shoot("redis-subscribe");
  });

  it("givenNoServerAtTheAddress_whenRun_thenThePaneSaysNoResponseArrived", async () => {
    await run("Ping Down");
    await failsWith("No response arrived", "could not connect to Redis at 127.0.0.1:1");
    await shoot("redis-unreachable");
  });

  it("givenTheSmallestWindow_whenARunFails_thenItsMessageIsStillThere", async () => {
    await browser.setWindowSize(NARROW.width, NARROW.height);
    await run("Ping Down");
    const box = await $("#response-failure-box").getSize("height");
    expect(box).toBeGreaterThanOrEqual(LINE_PX);
    await save("redis-unreachable-900-dark");
  });

  it("givenALoginTheServerRefuses_whenRun_thenThePasswordIsNotShown", async () => {
    await run("Ping Guarded");
    await failsWith("The server refused the login", "WRONGPASS");
    expect(await $("#response-failure").getText()).not.toContain("wrong@");
    await shoot("redis-login");
  });

  it("givenACommandThatWaits_whenCancelled_thenTheRunEnds", async () => {
    await open("Next Order");
    await $("#request-send").click();
    await expect($("#request-cancel")).toBeDisplayed();
    await shoot("redis-running");
    await $("#request-cancel").click();
    await expect($("#request-send")).toBeDisplayed();
  });

  it("givenTheSmallestWindow_whenThePlusFormOpens_thenAllOfItIsInside", async () => {
    await browser.setWindowSize(NARROW.width, NARROW.height);
    await $("#create-node").click();
    const dialog = $("#ask-dialog");
    await expect(dialog).toBeDisplayed();
    await save("new-request-900-dark");
    const top = await dialog.getLocation("y");
    const height = await dialog.getSize("height");
    expect(top).toBeGreaterThanOrEqual(0);
    expect(top + height).toBeLessThanOrEqual(NARROW.height);
    await browser.keys("Escape");
    await expect(dialog).not.toBeExisting();
  });

  it("givenThePlusForm_whenARedisRequestIsMade_thenItsCommandIsWrittenToItsFile", async () => {
    await open("Profile Cache");
    await $("#create-node").click();
    await $("label=Redis request").click();
    await $("#ask-create-name").setValue("Top Seller");
    await shoot("new-request");
    await $("#ask-submit").click();
    await expect($("#request-editor")).toHaveAttribute("data-node", `postman/collections/shop/Top Seller.request.yaml`);
    await $("#redis-connection").setValue("sessions");
    await $(COMMAND).click();
    await browser.keys("DBSIZE");
    await browser.keys([MOD, "s"]);
    await expect($("#request-editor")).toHaveAttribute("data-dirty", "false");
    const saved = readFileSync(join(WORKSPACE, COLLECTION, "Top Seller.request.yaml"), "utf8");
    expect(saved).toContain("$kind: redis-request");
    expect(saved).toContain("connection: sessions");
    expect(saved).toContain("command: DBSIZE");
    await $("#request-send").click();
    await expect($("#redis-kind")).toHaveText("Integer");
  });
});
