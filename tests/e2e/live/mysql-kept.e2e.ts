import { join } from "node:path";

import { $, browser, expect } from "@wdio/globals";
import { REQUEST_COUNT } from "../mysql.js";
import { closeAll, closeSettings, open, pick, waitForTree } from "../support.js";

// A statement MySQL commits by itself, run from the app (record 149), on the server tests/e2e/mysql.ts
// gives. The tests follow one another: the server starts with no table.
const COLLECTION_COUNT = 1;
const ENVIRONMENT = "local";
const DARK_THEME = "preman-dark";
const LIGHT_THEME = "jetbrains-light";
const SCREENSHOT_DIR = process.env.PREMAN_SCREENSHOT_DIR;
const SETTLE_MS = 400;
const DONE = "#response-pane[data-status='done']";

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

/** Run, up to the question. */
async function asked(name: string): Promise<void> {
  await open(name);
  await $("#request-send").click();
  await expect($("#ask-dialog")).toBeDisplayed();
}

async function answeredYes(name: string): Promise<void> {
  await asked(name);
  await $("#ask-submit").click();
  await expect($("#ask-dialog")).not.toBeExisting();
  await expect($(DONE)).toBeDisplayed();
}

async function run(name: string): Promise<void> {
  await open(name);
  await $("#request-send").click();
  await expect($(DONE)).toBeDisplayed();
}

async function expectOrdersTable(there: boolean): Promise<void> {
  await run("Tables");
  await expect($("#sql-summary")).toHaveText(there ? "1 row" : "0 rows");
}

async function expectNotSent(): Promise<void> {
  await expect($("#ask-dialog")).not.toBeExisting();
  await expect($("#response-failure")).toHaveText(
    expect.stringContaining("you chose not to run it, so it was not sent"),
  );
}

describe("a statement MySQL keeps at once, run from the app", () => {
  before(async () => {
    await closeSettings();
    await waitForTree(COLLECTION_COUNT + REQUEST_COUNT);
    await pick("#environment-select", ENVIRONMENT);
  });

  // A failed test leaves a picture of the window behind, since the box shows nothing.
  afterEach(async function () {
    if (this.currentTest?.state === "failed") await shoot(`failed-${this.currentTest.title}`);
  });

  after(closeAll);

  it("givenACreateTable_whenRunAndAnsweredYes_thenItIsCommittedWithNoButtons", async () => {
    await answeredYes("Create Orders");
    await expect($("#response-summary")).toHaveText(expect.stringContaining("COMMITTED"));
    await expect($("#sql-hold")).not.toBeExisting();
    await shoot(`kept-committed-${DARK_THEME}`);
    await expectOrdersTable(true);
  });

  it("givenADropTable_whenRun_thenTheAppAsksFirstWithCancelInFocus", async () => {
    await asked("Drop Orders");
    await expect($("#ask-dialog")).toHaveText(expect.stringContaining("Run DROP TABLE on shop?"));
    await expect($("#ask-dialog")).toHaveText(expect.stringContaining("keeps the change at once"));
    await expect($("#ask-dialog")).toHaveText(expect.stringContaining("It cannot be rolled back."));
    await expect($("#ask-cancel")).toBeFocused();
    await shoot(`kept-question-${DARK_THEME}`);
  });

  it("givenTheQuestion_whenCancelled_thenNothingIsSent", async () => {
    await $("#ask-cancel").click();
    await expectNotSent();
    await shoot(`kept-refused-${DARK_THEME}`);
    await expectOrdersTable(true);
  });

  it("givenTheQuestion_whenClosedWithEscape_thenNothingIsSent", async () => {
    await theme(LIGHT_THEME);
    await asked("Drop Orders");
    await shoot(`kept-question-${LIGHT_THEME}`);
    await browser.keys("Escape");
    await expectNotSent();
    await theme(DARK_THEME);
    await expectOrdersTable(true);
  });

  it("givenACommentThatHidesTheStatement_whenRun_thenItIsRefusedWithNoQuestion", async () => {
    await run("Hidden Drop");
    await expect($("#ask-dialog")).not.toBeExisting();
    await expect($("#response-failure")).toHaveText(expect.stringContaining("reword it: /* see db/*.sql */"));
    await shoot(`kept-hidden-${DARK_THEME}`);
    await expectOrdersTable(true);
  });

  it("givenAnInsert_whenRun_thenItStillWaitsForCommitOrRollBack", async () => {
    await run("Add Order");
    await expect($("#ask-dialog")).not.toBeExisting();
    await $("#sql-roll-back").click();
    await expect($("#sql-finished")).toHaveText("Rolled back. Nothing changed.");
    await run("Add Order");
    await $("#sql-commit").click();
    await expect($("#sql-finished")).toHaveText("Committed.");
  });

  it("givenAProcedureThatDropsATable_whenCalled_thenTheAppSaysItIsNotRolledBack", async () => {
    await answeredYes("Create Procedure");
    await run("Call Drop");
    await expect($("#response-summary")).toHaveText(expect.stringContaining("NOT ROLLED BACK"));
    await expect($("#sql-hold")).not.toBeExisting();
    await shoot(`kept-unasked-${DARK_THEME}`);
    await expectOrdersTable(false);
  });

  it("givenADropTable_whenAnsweredYes_thenTheTableIsGone", async () => {
    await answeredYes("Create Orders");
    await expectOrdersTable(true);
    await answeredYes("Drop Orders");
    await expect($("#response-summary")).toHaveText(expect.stringContaining("COMMITTED"));
    await expect($("#sql-hold")).not.toBeExisting();
    await expectOrdersTable(false);
  });
});
