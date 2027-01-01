import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { $, $$, browser, expect } from "@wdio/globals";
import { Key } from "webdriverio";

import { MOD, closeAll, closeSettings, open, pick, pickItem, rightClick, waitForTree } from "../support.js";

// The Kafka fixture workspace against the fake broker tests/e2e/kafka.ts starts for this spec
// file: one collection, six requests.
const WORKSPACE = process.env.PREMAN_WORKSPACE ?? "";
const DEFINITION = join(WORKSPACE, "postman", "collections", "shop", ".resources", "definition.yaml");
const FIXTURE_ROW_COUNT = 7;
const ENVIRONMENT = "local";
const SCRIPT = "#group-editor .cm-content";
const KAFKA = "#script-section-kafka";
const SECTION_IDS = ["kafka", "http", "grpc", "sql", "redis", "skipped"].map((key) => `script-section-${key}`);
const BANNER = "#group-editor [role=alert]";
// The watcher's debounce, the reconcile and the push: generous, since a slow disk only delays.
const DISK_TIMEOUT_MS = 10_000;
const SCREENSHOT_DIR = process.env.PREMAN_SCREENSHOT_DIR;
const LIGHT_THEME = "jetbrains-light";
const SETTLE_MS = 400;

const AFTER_PRODUCE = `pm.test("the message was written", () => {
        pm.expect(pm.response.json()).to.have.property("offset");
      });`;
const EDITED_AFTER_PRODUCE = `pm.test("edited in the tab", () => pm.expect(pm.response.json().offset).to.equal(0));`;
const ADDED_HTTP = "pm.variables.set('added', 1);";
const DEFINITION_TEXT = `$kind: collection
name: shop # a comment the save keeps
variables:
  - key: kafka_refund_id
    value: ''
scripts:
  - type: kafka:beforeProduce
    language: text/javascript
    code: |-
      console.log("before produce");
  # checked after each record
  - type: kafka:afterProduce
    language: text/javascript
    code: |-
      ${AFTER_PRODUCE}
  - type: beforeInvoke
    language: text/javascript
    code: |-
      // names no protocol
  - type: kafka:beforeConsume
    language: text/javascript
    code: |-
      if (!/^\\d{15}$/.test(String(pm.variables.get("kafka_refund_id") || ""))) {
        throw new Error("kafka_refund_id needs a 15-digit refund id");
      }
order: 10
`;
/** The file once the edit is saved: a value of one line is written inline, and the rest stays. */
const EDITED_TEXT = DEFINITION_TEXT.replace(`|-\n      ${AFTER_PRODUCE}`, EDITED_AFTER_PRODUCE);

async function shoot(name: string): Promise<void> {
  if (!SCREENSHOT_DIR) return;
  await browser.pause(SETTLE_MS);
  await browser.saveScreenshot(join(SCREENSHOT_DIR, `${name}.png`));
}

async function theme(id: string): Promise<void> {
  await $("#open-settings").click();
  await pick("#settings-theme", id);
  await closeSettings();
}

/**
 * Empties the script and types `text` a key at a time, as a person would. It waits for the editor to
 * commit, because the embedded WebDriver's click on another phase does not blur it first.
 */
async function retypeScript(text: string): Promise<void> {
  await $(SCRIPT).click();
  await browser.keys([MOD, "a"]);
  await browser.keys(Key.Backspace);
  for (const key of text) await browser.keys(key);
  await browser.keys("Escape");
  await expect($("#group-editor")).toHaveAttribute("data-dirty", "true");
}

async function save(): Promise<void> {
  await browser.keys([MOD, "s"]);
  await expect($("#group-editor")).toHaveAttribute("data-dirty", "false");
}

async function waitForDefinition(holds: (text: string) => boolean): Promise<string> {
  const read = (): string => readFileSync(DEFINITION, "utf8");
  await browser.waitUntil(() => Promise.resolve(holds(read())), {
    timeout: DISK_TIMEOUT_MS,
    timeoutMsg: "the definition never took the edit",
  });
  return read();
}

describe("a collection's scripts", () => {
  before(async () => {
    writeFileSync(DEFINITION, DEFINITION_TEXT);
    await closeSettings();
    await waitForTree(FIXTURE_ROW_COUNT);
    await pick("#environment-select", ENVIRONMENT);
  });

  // A failed test leaves a picture of the window behind, since the box shows nothing.
  afterEach(async function () {
    if (this.currentTest?.state === "failed") await shoot(`failed-${this.currentTest.title}`);
  });

  after(closeAll);

  it("givenPrefixedScripts_whenTheScriptsTabOpens_thenEveryProtocolIsShutAndTheFirstScriptShows", async () => {
    await rightClick("shop");
    await pickItem("Edit collection");
    await $("#group-tab-scripts").click();
    await expect($(SCRIPT)).toHaveText('console.log("before produce");');
    const sections = await $$("[id^='script-section-']").map((heading) => heading.getAttribute("id"));
    expect(sections).toEqual(SECTION_IDS);
    await expect($("[id^='script-section-'][aria-expanded='true']")).not.toBeExisting();
    await expect($("[id^='script-phase-']")).not.toBeExisting();
    await expect($(KAFKA)).toHaveText(expect.stringContaining("3"));
    await expect($(KAFKA)).toHaveAttribute("data-state", "active");
    await shoot("group-scripts-shut");
  });

  it("givenAShutProtocol_whenItsHeadingIsClicked_thenItsScriptsOpenAndShutAgain", async () => {
    await $(KAFKA).click();
    await expect($(KAFKA)).toHaveAttribute("aria-expanded", "true");
    await expect($("#script-phase-kafka-beforeProduce")).toHaveAttribute("aria-selected", "true");
    await $(KAFKA).click();
    await expect($("#script-phase-kafka-beforeProduce")).not.toBeExisting();
    await expect($(SCRIPT)).toHaveText('console.log("before produce");');
    await $(KAFKA).click();
    await expect($("#script-phase-kafka-beforeProduce")).toBeDisplayed();
    await shoot("group-scripts-preman-dark");
    await theme(LIGHT_THEME);
    await shoot(`group-scripts-${LIGHT_THEME}`);
    await theme("preman-dark");
  });

  it("givenATypeWithoutAProtocol_whenPicked_thenItsCodeShowsAndABannerSaysItNeverRuns", async () => {
    await $("#script-section-skipped").click();
    await $("#script-phase-skipped").click();
    await expect($(SCRIPT)).toHaveText("// names no protocol");
    await expect($(BANNER)).toHaveText(expect.stringContaining("for example to grpc:beforeInvoke"));
    await shoot("group-scripts-not-run");
    await $("#script-phase-kafka-beforeConsume").click();
    await expect($(BANNER)).not.toBeExisting();
  });

  it("givenAScript_whenEditedAndSaved_thenNothingElseInTheFileChanges", async () => {
    await $("#script-phase-kafka-afterProduce").click();
    await expect($(SCRIPT)).toHaveText(expect.stringContaining("the message was written"));
    await retypeScript(EDITED_AFTER_PRODUCE);
    await save();
    const text = await waitForDefinition((now) => now.includes("edited in the tab"));
    expect(text).toBe(EDITED_TEXT);
  });

  it("givenAnEmptySlot_whenWrittenAndSaved_thenItsPrefixedTypeIsAddedAfterTheOthers", async () => {
    await $("#script-section-http").click();
    await $("#script-phase-http-beforeRequest").click();
    await retypeScript(ADDED_HTTP);
    await $("#script-phase-kafka-afterProduce").click();
    await shoot("group-scripts-unsaved");
    await save();
    const text = await waitForDefinition((now) => now.includes(ADDED_HTTP));
    const [scripts] = EDITED_TEXT.split("order: 10");
    expect(text.startsWith(scripts)).toBe(true);
    expect(text.slice(scripts.length)).toMatch(/^ {2}- type: http:beforeRequest\n/);
    expect(text.endsWith("order: 10\n")).toBe(true);
    await expect($("#script-phase-http-beforeRequest")).toBeDisplayed();
  });

  it("givenTheSavedScripts_whenARecordIsSent_thenTheEditedOneRuns", async () => {
    await open("Order Created");
    await $("#request-send").click();
    await expect($("#response-pane[data-status='done']")).toBeDisplayed();
    await $("#response-tab-tests").click();
    await expect($("#response-pane")).toHaveText(expect.stringContaining("edited in the tab"));
    await shoot("group-scripts-run");
  });
});
