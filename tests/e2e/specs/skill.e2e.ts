import { createHash } from "node:crypto";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  symlinkSync,
  unlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";

import { expect } from "@wdio/globals";
import { remote } from "webdriverio";

import { launch, type Launched } from "../launch.js";
import { atRest } from "../support.js";
import { prepare } from "../wdio.conf.js";

// The skill for coding agents in Settings → MCP (record 147), end to end. The e2e build takes the
// home folder from the environment (`apps/desktop/src/skill.rs`), so no spec reaches the agents of
// whoever runs it.
//
// Each test starts an app of its own: what the start does to a copy that is already there is half
// of what is tested.
const HOME_ENV = "PREMAN_SKILL_HOME";
const LOCALHOST = "127.0.0.1";
const SKILL = "preman-collection";
const SKILL_FILE = "SKILL.md";
const MANIFEST = ".preman-skill.json";
/** Before every version an app can have. */
const OLDER = "0.0.1";
const OLD_TEXT = "the skill an older preman wrote\n";
const EDIT = "my own words\n";
const CLAUDE = "Claude Code";
const SHARED = "OpenCode, Cursor and Codex";
/** Each mode and the canvas of its default theme. */
const MODES = { dark: "#0e1016", light: "#fbfcff" };
const WINDOW = { width: 900, height: 900 };
const SCREENSHOT_DIR = process.env.PREMAN_SCREENSHOT_DIR;

type Browser = WebdriverIO.Browser;

interface App {
  launched: Launched;
  browser: Browser;
}

const running: App[] = [];

class Home {
  readonly root = mkdtempSync(join(tmpdir(), "preman-skill-"));
  readonly claude = join(this.root, ".claude", "skills", SKILL);
  readonly shared = join(this.root, ".agents", "skills", SKILL);

  /** A copy as an older preman left it: the file, and the list of what it wrote. */
  older(folder: string): void {
    mkdirSync(folder, { recursive: true });
    writeFileSync(join(folder, SKILL_FILE), OLD_TEXT);
    const files = { [SKILL_FILE]: createHash("sha256").update(OLD_TEXT).digest("hex") };
    writeFileSync(join(folder, MANIFEST), JSON.stringify({ version: OLDER, files }));
  }
}

function text(folder: string): string {
  return readFileSync(join(folder, SKILL_FILE), "utf8");
}

function edit(folder: string): void {
  writeFileSync(join(folder, SKILL_FILE), EDIT);
}

async function start(home: Home): Promise<Browser> {
  const launched = await launch({ env: { [HOME_ENV]: home.root } });
  const browser = await remote({
    hostname: LOCALHOST,
    port: launched.port,
    capabilities: {},
    logLevel: "warn",
    waitforTimeout: 10_000,
  });
  running.push({ launched, browser });
  await prepare(browser, launched.child.pid);
  await browser.setWindowSize(WINDOW.width, WINDOW.height);
  await browser.$("#open-settings").click();
  // Only so that `shoot` can go through both themes.
  if (SCREENSHOT_DIR) await browser.$("#settings-follow-system").click();
  return browser;
}

async function openMcp(browser: Browser): Promise<void> {
  await browser.$("#settings-tab-mcp").click();
  await browser.$("#mcp-skill").waitForExist();
  await browser.$("#mcp-skill").scrollIntoView({ block: "center" });
}

/** The row in both default themes, beside the drawing it was built from. */
async function shoot(browser: Browser, name: string): Promise<void> {
  if (!SCREENSHOT_DIR) return;
  for (const [mode, canvas] of Object.entries(MODES)) {
    await browser.executeAsync((mode: string, done: () => void) => {
      const internals = (
        window as unknown as { __TAURI_INTERNALS__: { invoke: (c: string, a: unknown) => Promise<unknown> } }
      ).__TAURI_INTERNALS__;
      internals.invoke("e2e_system_mode", { mode }).then(done, done);
    }, mode);
    await browser.waitUntil(
      () =>
        browser.execute(
          (wanted: string) =>
            document.documentElement.style.getPropertyValue("--color-canvas").trim() === wanted &&
            !document.documentElement.hasAttribute("data-retheme"),
          canvas,
        ),
      { timeoutMsg: `the page was never painted ${mode}` },
    );
    await atRest(browser);
    await browser.saveScreenshot(join(SCREENSHOT_DIR, `skill-${name}-${mode}.png`));
  }
}

async function ask(browser: Browser, button: string, title: string): Promise<void> {
  await browser.$(button).click();
  await browser.$("#ask-dialog").waitForDisplayed();
  await expect(browser.$("#ask-dialog")).toHaveText(expect.stringContaining(title));
}

describe("the skill for coding agents", () => {
  afterEach(async () => {
    for (const app of running.splice(0)) {
      await app.browser.deleteSession().catch(() => undefined);
      await app.launched.stop();
    }
  });

  it("givenTheServerOff_whenInstalledAndRemoved_thenTheFolderComesAndGoes", async () => {
    const home = new Home();
    const browser = await start(home);
    await openMcp(browser);
    await expect(browser.$("#mcp-enabled")).not.toBeSelected();
    await expect(browser.$("#mcp-skill-text")).toHaveText("Claude Code was not found on this computer.");
    await expect(browser.$("#mcp-skill-remove")).not.toExist();

    await browser.$("#mcp-skill-install").click();
    await expect(browser.$("#mcp-skill-installed")).toHaveText("Skill installed");
    expect(text(home.claude)).toContain(`name: ${SKILL}`);
    expect(existsSync(home.shared)).toBe(false);
    await shoot(browser, "installed");

    await browser.$("#mcp-skill-remove").click();
    await expect(browser.$("#mcp-skill-install")).toBeDisplayed();
    expect(existsSync(home.claude)).toBe(false);
  });

  it("givenTheFolderRemovedInATerminal_whenTheViewIsShownAgain_thenTheRowInstalls", async () => {
    const home = new Home();
    const browser = await start(home);
    await openMcp(browser);
    await browser.$("#mcp-skill-install").click();
    await expect(browser.$("#mcp-skill-installed")).toBeDisplayed();

    rmSync(home.claude, { recursive: true });
    await browser.$("#settings-tab-history").click();
    await openMcp(browser);
    await expect(browser.$("#mcp-skill-install")).toBeDisplayed();
  });

  it("givenOneOfTheThreeThatShareACopy_whenInstalled_thenTheOthersHaveItToo", async () => {
    const home = new Home();
    mkdirSync(join(home.root, ".codex"));
    const browser = await start(home);
    await openMcp(browser);
    await browser.$("#mcp-client-codex").click();
    await expect(browser.$("#mcp-skill-text")).toHaveText(
      "Teaches the agent to write and update preman requests. Works with the server off. OpenCode and Cursor use the same copy.",
    );
    await expect(browser.$("#mcp-skill-install")).toHaveAttribute("aria-label", `Install skill for ${SHARED}`);
    await shoot(browser, "missing-shared");
    await browser.$("#mcp-skill-install").click();
    await expect(browser.$("#mcp-skill-installed")).toBeDisplayed();

    await browser.$("#mcp-client-opencode").click();
    await expect(browser.$("#mcp-skill-installed")).toBeDisplayed();
    await expect(browser.$("#mcp-skill-text")).toHaveText("Cursor and Codex use the same copy.");
    await browser.$("#mcp-client-claude-code").click();
    await expect(browser.$("#mcp-skill-install")).toBeDisplayed();
    expect(existsSync(home.shared)).toBe(true);
    expect(existsSync(home.claude)).toBe(false);
  });

  it("givenAnUntouchedOlderCopy_whenTheAppStarts_thenItIsUpdatedAndNothingAsks", async () => {
    const home = new Home();
    home.older(home.claude);
    const browser = await start(home);
    await openMcp(browser);

    await expect(browser.$("#mcp-skill-installed")).toBeDisplayed();
    await expect(browser.$("#settings-tab-mcp")).toHaveText("MCP");
    expect(text(home.claude)).not.toBe(OLD_TEXT);
    expect(existsSync(home.shared)).toBe(false);
  });

  it("givenASavedFolderWithAFileOfTheReader_whenTheUpdateFails_thenTheRowNamesItAndCanTryAgain", async () => {
    const home = new Home();
    home.older(home.claude);
    // What a preman that was killed halfway left, and the reader's own file is only there.
    const saved = join(dirname(home.claude), `.${SKILL}.preman-old`);
    home.older(saved);
    writeFileSync(join(saved, "mine.md"), EDIT);
    const browser = await start(home);
    await openMcp(browser);

    await expect(browser.$("#mcp-skill-update")).toHaveText("Update skill");
    await expect(browser.$("#mcp-skill-text")).toHaveText(expect.stringContaining("The last update failed."));
    await expect(browser.$("#mcp-skill-text")).toHaveText(expect.stringContaining(saved));
    await expect(browser.$("#mcp-skill-text")).toHaveText(expect.stringContaining("mine.md"));
    await expect(browser.$("#settings-tab-mcp")).toHaveText("MCP");
    expect(text(home.claude)).toBe(OLD_TEXT);
    await shoot(browser, "update-failed");

    rmSync(saved, { recursive: true });
    await browser.$("#mcp-skill-update").click();
    await expect(browser.$("#mcp-skill-installed")).toBeDisplayed();
    await expect(browser.$("#mcp-skill-text")).toHaveText("");
    expect(text(home.claude)).toContain(`name: ${SKILL}`);
  });

  it("givenACopyChangedByHand_whenTheAppStarts_thenItWaitsForTheAnswer", async () => {
    const home = new Home();
    home.older(home.shared);
    edit(home.shared);
    const browser = await start(home);
    await expect(browser.$("#settings-tab-mcp")).toHaveText(expect.stringContaining("new"));
    await openMcp(browser);

    // The pane opens on an agent that reads the copy.
    await expect(browser.$("#mcp-connect")).toHaveAttribute("data-client", "opencode");
    await expect(browser.$("#mcp-skill-update")).toHaveText("Update skill…");
    await expect(browser.$("#mcp-skill-text")).toHaveText(
      "Cursor and Codex use the same copy. It was changed outside preman.",
    );
    expect(text(home.shared)).toBe(EDIT);
    await shoot(browser, "changed");

    await ask(browser, "#mcp-skill-update", "Replace this copy?");
    await expect(browser.$("#ask-dialog")).toHaveText(
      expect.stringContaining(`Updating it for ${SHARED} deletes those changes.`),
    );
    await shoot(browser, "question");
    await browser.$("#ask-cancel").click();
    await expect(browser.$("#ask-dialog")).not.toExist();
    expect(text(home.shared)).toBe(EDIT);

    await ask(browser, "#mcp-skill-update", "Replace this copy?");
    await browser.$("#ask-submit").click();
    await expect(browser.$("#mcp-skill-installed")).toBeDisplayed();
    await expect(browser.$("#mcp-connect")).toHaveAttribute("data-client", "opencode");
    await expect(browser.$("#settings-tab-mcp")).toHaveText("MCP");
    expect(text(home.shared)).toContain(`name: ${SKILL}`);
  });

  it("givenACopyChangedByHand_whenRemoved_thenItAsksFirst", async () => {
    const home = new Home();
    home.older(home.claude);
    edit(home.claude);
    const browser = await start(home);
    await openMcp(browser);

    await expect(browser.$("#mcp-skill-remove")).toHaveText("Remove…");
    await ask(browser, "#mcp-skill-remove", "Remove this copy?");
    expect(text(home.claude)).toBe(EDIT);
    await browser.$("#ask-submit").click();
    await expect(browser.$("#mcp-skill-install")).toBeDisplayed();
    expect(existsSync(home.claude)).toBe(false);
  });

  it("givenAFolderPremanDidNotWrite_whenInstalled_thenItAsksAndKeepsTheOtherFiles", async () => {
    const home = new Home();
    mkdirSync(home.claude, { recursive: true });
    edit(home.claude);
    writeFileSync(join(home.claude, "mine.md"), EDIT);
    const browser = await start(home);
    await openMcp(browser);

    await expect(browser.$("#mcp-skill-installed")).not.toExist();
    await expect(browser.$("#mcp-skill-install")).toHaveText("Install skill…");
    await expect(browser.$("#mcp-skill-text")).toHaveText("There is a folder that preman did not write.");
    await expect(browser.$("#mcp-skill-remove")).toHaveText("Remove…");
    await shoot(browser, "foreign");

    await ask(browser, "#mcp-skill-install", "Install into this folder?");
    await expect(browser.$("#ask-dialog")).toHaveText(
      expect.stringContaining("replaces the files named like the skill's, SKILL.md included. All other files stay."),
    );
    await shoot(browser, "foreign-question");
    await browser.$("#ask-submit").click();
    await expect(browser.$("#mcp-skill-installed")).toBeDisplayed();
    expect(text(home.claude)).toContain(`name: ${SKILL}`);
    expect(readFileSync(join(home.claude, "mine.md"), "utf8")).toBe(EDIT);
  });

  it("givenALinkThatBecameAFolder_whenTheAnswerIsYes_thenTheFolderStaysAndTheRowIsNew", async () => {
    const home = new Home();
    const elsewhere = join(home.root, "elsewhere");
    mkdirSync(elsewhere);
    mkdirSync(dirname(home.claude), { recursive: true });
    symlinkSync(elsewhere, home.claude);
    const browser = await start(home);
    await openMcp(browser);
    await expect(browser.$("#mcp-skill-text")).toHaveText(
      "There is a link to ~/elsewhere, without this version's skill.",
    );
    await ask(browser, "#mcp-skill-remove", "Remove this link?");

    unlinkSync(home.claude);
    mkdirSync(home.claude);
    edit(home.claude);
    await browser.$("#ask-submit").click();
    await expect(browser.$("#settings-failure-banner")).toHaveText(
      expect.stringContaining("changed after the question was asked"),
    );
    await expect(browser.$("#mcp-skill-text")).toHaveText("There is a folder that preman did not write.");
    expect(text(home.claude)).toBe(EDIT);
  });

  it("givenAFileWhereTheFolderGoes_whenInstalled_thenTheBannerSaysWhyAndTheRowStays", async () => {
    const home = new Home();
    mkdirSync(dirname(home.claude), { recursive: true });
    writeFileSync(home.claude, EDIT);
    const browser = await start(home);
    await openMcp(browser);
    await expect(browser.$("#mcp-skill-text")).toHaveText(expect.stringContaining("It cannot be installed."));

    await browser.$("#mcp-skill-install").click();
    await expect(browser.$("#settings-failure-banner")).toHaveText(
      expect.stringContaining(`Could not install the skill for ${CLAUDE}`),
    );
    await expect(browser.$("#settings-failure-banner")).toHaveText(expect.stringContaining("it is a file"));
    await expect(browser.$("#mcp-skill-install")).toBeDisplayed();
    expect(readFileSync(home.claude, "utf8")).toBe(EDIT);
    await shoot(browser, "failed");
  });
});
