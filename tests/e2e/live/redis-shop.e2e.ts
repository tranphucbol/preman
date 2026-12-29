import { readFileSync } from "node:fs";
import { join } from "node:path";

import { $, $$, browser, expect } from "@wdio/globals";
import { REFUSED_PASSWORD, REQUEST_COUNT } from "../redis.js";
import {
  MOD,
  atRest,
  clickEditorToken,
  closeAll,
  closeSettings,
  closeTokenBox,
  open,
  pick,
  row,
  waitForTree,
} from "../support.js";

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

/** Types into a field in one step, the way a paste arrives. */
async function paste(selector: string, text: string): Promise<void> {
  await browser.execute(
    (target: string, next: string) => {
      const input = document.querySelector<HTMLInputElement>(target);
      if (!input) throw new Error(`no ${target}`);
      input.focus();
      input.value = next;
      input.dispatchEvent(new Event("input", { bubbles: true }));
    },
    selector,
    text,
  );
}

async function commit(selector: string, text: string): Promise<void> {
  await $(selector).click();
  await $(selector).setValue(text);
  await browser.keys("Enter");
}

async function openConnection(name: string): Promise<void> {
  await $(`#sidebar-connections [data-connection='${name}'] button`).click();
  await expect($("#connection-name")).toHaveValue(name);
}

async function testConnection(tag: string): Promise<void> {
  await $("#connection-test").click();
  await expect($("#connection-test-tag")).toHaveText(tag);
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

  it("givenATokenInTheCommand_whenClicked_thenTheTokenBoxShowsItsValue", async () => {
    await open("Profile Cache");
    await clickEditorToken(COMMAND, "userId");
    await expect($("#token-box")).toHaveAttribute("data-token", "userId");
    await expect($("#token-value")).toHaveValue("u-1042");
    await save("redis-token-box");
    await closeTokenBox();
    await expect($("#request-editor")).toHaveAttribute("data-dirty", "false");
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
    const showSettings = async () => {
      await $("#redis-timeout").scrollIntoView();
    };
    await showSettings();
    await shoot("redis-settings", showSettings);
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
    const page = await browser.execute(() => {
      const fields = document.querySelectorAll<HTMLInputElement | HTMLTextAreaElement>("input, textarea");
      return [document.documentElement.outerHTML, ...Array.from(fields, (field) => field.value)].join("\n");
    });
    expect(page.includes(REFUSED_PASSWORD)).toBe(false);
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
    await atRest();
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

  it("givenARequestsBar_whenAnotherConnectionIsPicked_thenTheRequestNamesIt", async () => {
    await open("Missing Profile");
    await $("#redis-connections").click();
    // Found again each time: a visit to Settings draws the bar anew.
    const list = () => $("#redis-connection-list");
    await expect(list().$("[data-connection='sessions']")).toBeDisplayed();
    // The workspace's database is no choice for a Redis request.
    await expect(list().$("[data-connection='shop']")).not.toBeExisting();
    await shoot("redis-picker", async () => {
      await open("Missing Profile");
      if (!(await list().isExisting())) await $("#redis-connections").click();
      await expect(list()).toBeDisplayed();
    });
    // The driver clicks the element itself, so the button inside the row, as a reader's click would hit.
    await list().$("[data-connection='cache'] button").click();
    await expect(list()).not.toBeExisting();
    await expect($("#redis-connection")).toHaveValue("cache");
    await browser.keys([MOD, "s"]);
    await expect($("#request-editor")).toHaveAttribute("data-dirty", "false");
    const saved = readFileSync(join(WORKSPACE, COLLECTION, "Missing Profile.request.yaml"), "utf8");
    expect(saved).toContain("connection: cache");
  });

  it("givenARedisConnection_whenTested_thenThePaneSaysWhatAnswered", async () => {
    await openConnection("sessions");
    await expect($("#connection-kind")).toHaveText(expect.stringContaining("Redis"));
    await expect($("#connection-database")).toHaveValue("0");
    await expect($("#connection-tls")).toHaveText(expect.stringContaining("Off"));
    await testConnection("CONNECTED");
    await expect($("#connection-test-result")).toHaveText(expect.stringContaining("Redis 7.4.1"));
    await expect($("#connection-test-result")).toHaveText(expect.stringMatching(/127\.0\.0\.1:\d+/));
    await shoot("redis-connection", () => testConnection("CONNECTED"));
  });

  it("givenALoginTheServerRefuses_whenTested_thenThePaneSaysWhereThePasswordComesFrom", async () => {
    await openConnection("guarded");
    await testConnection("ERROR");
    const failure = $("#connection-test-failure");
    await expect(failure).toHaveText(expect.stringContaining("refused the login"));
    await expect(failure).toHaveText(expect.stringContaining("WRONGPASS"));
    await expect(failure).toHaveText(expect.stringContaining("cachePassword"));
    await expect($("#connection-edit-variable")).toHaveText("Edit cachePassword");
    await shoot("redis-test-fail", () => testConnection("ERROR"));
  });

  it("givenANewConnection_whenRedisIsPicked_thenItsFieldsWriteTheUrl", async () => {
    await $("#sidebar-new-connection").click();
    await expect($("#connection-editor")).toBeDisplayed();
    const openTypes = async (): Promise<void> => {
      if (!(await $("#connection-kind-list").isExisting())) await $("#connection-kind").click();
      await expect($("#connection-kind-list")).toBeDisplayed();
    };
    await openTypes();
    await shoot("new-type", openTypes);
    await openTypes();
    await pick("#connection-kind", "redis");
    await expect($("#connection-kind")).toHaveText(expect.stringContaining("Redis"));
    await expect($("#connection-url")).toHaveValue("");
    await expect($("#connection-test")).toBeDisabled();
    await expect($("#connection-host")).toHaveAttribute("placeholder", "localhost");
    await shoot("new-redis");
    await commit("#connection-host", "cache.example.test");
    await commit("#connection-user", "app");
    await commit("#connection-database", "3");
    await pick("#connection-tls", "verify");
    await commit("#connection-name", "orders");
    await $("#connection-save").click();
    await expect($("#connection-editor")).toHaveAttribute("data-dirty", "false");
    const saved = readFileSync(join(WORKSPACE, ".postman", "connections.yaml"), "utf8");
    expect(saved).toMatch(/orders:\n\s+kind: redis\n\s+url: "?rediss:\/\/app:@cache\.example\.test\/3"?/);
    await expect($("#sidebar-connections [data-connection='orders']")).toBeDisplayed();
  });

  it("givenANewConnection_whenARedisUrlIsPasted_thenTheTypeFollowsIt", async () => {
    await $("#sidebar-new-connection").click();
    await expect($("#connection-editor")).toBeDisplayed();
    await paste("#connection-url", "redis://:{{cachePassword}}@cache.example.test:6380/1");
    await expect($("#connection-kind")).toHaveText(expect.stringContaining("Redis"));
    await expect($("#connection-host")).toHaveValue("cache.example.test");
    await expect($("#connection-port")).toHaveValue("6380");
    await expect($("#connection-user")).toHaveValue("");
    await expect($("#connection-database")).toHaveValue("1");
  });
});
