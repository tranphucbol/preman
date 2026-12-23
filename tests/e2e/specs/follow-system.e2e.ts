import { readFileSync } from "node:fs";
import { join } from "node:path";

import { $, $$, browser, expect } from "@wdio/globals";

import { atRest, closeAll, closeSettings, invoke, open, pick, waitForTree } from "../support.js";

// Following the system's light or dark mode (record 140). `e2e_system_mode` stands in for the
// system: what it says takes the path a real change takes, from the shell to the page.
const FIXTURE_ROW_COUNT = 7;
const DARK = { id: "preman-dark", canvas: "#0e1016" };
const LIGHT = { id: "preman-light", canvas: "#fbfcff" };
const NORD = { id: "nord-dark", light: "nord-light" };
const SIDE_COUNT = 22;
const SWATCH_COUNT = 12;
const FOLLOW = "#settings-follow-system";
const SINGLE = "#settings-theme";
const LIGHT_SIDE = "#settings-theme-light";
const DARK_SIDE = "#settings-theme-dark";
const MESSAGE = "[data-editor='json-template'] .cm-content";
const TYPED = "typed-before-the-switch";
const STATE_FILE = "state.json";
const SCREENSHOT_DIR = process.env.PREMAN_SCREENSHOT_DIR;
const WINDOW = { width: 1200, height: 800 };
const SMALLEST = { width: 900, height: 560 };

type Mode = "light" | "dark" | "no-preference" | "unreadable";

async function shoot(name: string): Promise<void> {
  if (!SCREENSHOT_DIR) return;
  await atRest();
  await browser.saveScreenshot(join(SCREENSHOT_DIR, `follow-${name}.png`));
}

function saved(): Record<string, unknown> {
  const profile = process.env.PREMAN_PROFILE_DIR;
  if (!profile) throw new Error("PREMAN_PROFILE_DIR is not set; wdio.conf.ts makes it");
  const state = JSON.parse(readFileSync(join(profile, STATE_FILE), "utf8")) as {
    preferences: Record<string, unknown>;
  };
  return state.preferences;
}

async function waitForSaved(key: string, value: unknown): Promise<void> {
  await browser.waitUntil(() => saved()[key] === value, { timeoutMsg: `${key} was never saved as ${String(value)}` });
}

async function systemSays(mode: Mode): Promise<void> {
  await invoke("e2e_system_mode", { mode });
}

async function waitForCanvas(canvas: string): Promise<void> {
  await browser.waitUntil(
    () =>
      browser.execute(
        (wanted: string) =>
          document.documentElement.style.getPropertyValue("--color-canvas").trim() === wanted &&
          !document.documentElement.hasAttribute("data-retheme"),
        canvas,
      ),
    { timeoutMsg: `the page was never painted on ${canvas}` },
  );
}

async function openAppearance(): Promise<void> {
  if (!(await $("#settings").isExisting())) await $("#open-settings").click();
  await $("#settings-tab-appearance").click();
  await $(FOLLOW).scrollIntoView({ block: "center" });
}

/** Every row of an open list and how many colours its strip has. */
function strips(list: string): Promise<{ id: string; colours: number }[]> {
  return browser.execute(
    (target: string) =>
      [...document.querySelectorAll<HTMLElement>(`${target}-list [role=option]`)].map((row) => ({
        id: row.dataset.value ?? "",
        colours: row.querySelectorAll("[aria-hidden=true] > span").length,
      })),
    list,
  );
}

async function closeList(list: string): Promise<void> {
  await browser.keys("Escape");
  await expect($(`${list}-list`)).not.toBeExisting();
}

describe("following the system's mode", () => {
  before(async () => {
    await waitForTree(FIXTURE_ROW_COUNT);
    await openAppearance();
  });

  it("givenFollowingOff_whenTheSystemChanges_thenThePageKeepsItsTheme", async () => {
    await expect($(FOLLOW)).not.toBeChecked();
    await expect($(SINGLE)).toHaveAttribute("value", DARK.id);
    await expect($(LIGHT_SIDE)).not.toBeExisting();
    await systemSays("light");
    await systemSays("dark");
    await systemSays("light");
    await waitForCanvas(DARK.canvas);
    await shoot("off");
    await $(SINGLE).click();
    await expect($(`${SINGLE}-list`)).toBeDisplayed();
    await shoot("off-list");
    await closeList(SINGLE);
  });

  it("givenALightSystem_whenFollowingIsTurnedOn_thenTheLightPartnerIsPainted", async () => {
    await $(FOLLOW).click();
    await waitForCanvas(LIGHT.canvas);
    await expect($(SINGLE)).not.toBeExisting();
    await expect($(LIGHT_SIDE)).toHaveAttribute("value", LIGHT.id);
    await expect($(DARK_SIDE)).toHaveAttribute("value", DARK.id);
    await expect($(`${LIGHT_SIDE}-in-use`)).toBeDisplayed();
    await expect($(`${DARK_SIDE}-in-use`)).not.toBeExisting();
    await expect($("#settings")).toHaveText(expect.stringContaining("Your system is in light mode."));
    await waitForSaved("followSystem", true);
    expect(saved()).toMatchObject({ themeId: DARK.id, lightThemeId: LIGHT.id, darkThemeId: DARK.id });
    await shoot("on-light");
  });

  it("givenFollowing_whenTheSystemGoesDarkAndBack_thenThePageGoesWithItBothWays", async () => {
    await systemSays("dark");
    await waitForCanvas(DARK.canvas);
    await expect($(`${DARK_SIDE}-in-use`)).toBeDisplayed();
    await expect($(`${LIGHT_SIDE}-in-use`)).not.toBeExisting();
    await expect($("#settings")).toHaveText(expect.stringContaining("Your system is in dark mode."));
    await shoot("on-dark");
    await systemSays("light");
    await waitForCanvas(LIGHT.canvas);
    await systemSays("dark");
    await waitForCanvas(DARK.canvas);
  });

  for (const [side, first, note] of [
    [LIGHT_SIDE, LIGHT.id, "Matches dark"],
    [DARK_SIDE, DARK.id, "Matches light"],
  ] as const) {
    it(`givenFollowing_when${side}Opens_thenEachRowHasItsColoursAndTheMatchLeads`, async () => {
      await $(side).click();
      await expect($(`${side}-list`)).toBeDisplayed();
      const rows = await strips(side);
      expect(rows).toHaveLength(SIDE_COUNT);
      expect(rows[0]?.id).toBe(first);
      expect(new Set(rows.map((row) => row.colours))).toEqual(new Set([SWATCH_COUNT]));
      await expect($$(`${side}-list [role=separator]`)).toBeElementsArrayOfSize(1);
      await expect($(`${side}-list [role=option]`)).toHaveText(expect.stringContaining(note));
      await expect($(side)).not.toHaveText(expect.stringContaining(note));
      await shoot(`${side.replace("#settings-theme-", "")}-list`);
      await closeList(side);
    });
  }

  it("givenAnOpenList_whenTheSystemChanges_thenItStaysOpenInTheNewTheme", async () => {
    await $(LIGHT_SIDE).click();
    await expect($(`${LIGHT_SIDE}-list`)).toBeDisplayed();
    await systemSays("light");
    await waitForCanvas(LIGHT.canvas);
    await expect($(`${LIGHT_SIDE}-list`)).toBeDisplayed();
    await shoot("light-list-in-light");
    await closeList(LIGHT_SIDE);
    await $(DARK_SIDE).click();
    await expect($(`${DARK_SIDE}-list`)).toBeDisplayed();
    await shoot("dark-list-in-light");
    await closeList(DARK_SIDE);
  });

  it("givenASystemThatStatesNothing_whenFollowed_thenTheLightThemeIsUsed", async () => {
    await systemSays("dark");
    await waitForCanvas(DARK.canvas);
    await systemSays("no-preference");
    await waitForCanvas(LIGHT.canvas);
    await expect($("#settings")).toHaveText(
      expect.stringContaining("Your system states no preference, so preman uses the light theme."),
    );
    await shoot("no-preference");
  });

  it("givenASystemThatCannotBeRead_whenFollowed_thenTheEarlierThemesSideIsUsed", async () => {
    await systemSays("unreadable");
    await waitForCanvas(DARK.canvas);
    await expect($("#settings")).toHaveText(
      expect.stringContaining("preman can't read your system's mode, so it uses the dark theme."),
    );
    await shoot("cant-read");
  });

  it("givenTheSmallestWindow_whenFollowed_thenTheTwoSidesStack", async () => {
    await systemSays("light");
    await waitForCanvas(LIGHT.canvas);
    await browser.setWindowSize(SMALLEST.width, SMALLEST.height);
    await browser.waitUntil(
      async () => (await $(DARK_SIDE).getLocation("y")) > (await $(LIGHT_SIDE).getLocation("y")),
      { timeoutMsg: "the sides never stacked" },
    );
    await $(LIGHT_SIDE).scrollIntoView({ block: "center" });
    await shoot("small-light");
    await systemSays("dark");
    await waitForCanvas(DARK.canvas);
    await shoot("small-dark");
    await browser.setWindowSize(WINDOW.width, WINDOW.height);
  });

  it("givenAnEditedMessage_whenTheSystemChanges_thenTheTextAndTheCaretStay", async () => {
    await closeSettings();
    await open("Ping");
    await $(MESSAGE).click();
    await browser.keys(TYPED);
    await expect($(MESSAGE)).toHaveText(expect.stringContaining(TYPED));
    await systemSays("light");
    await waitForCanvas(LIGHT.canvas);
    await expect($(MESSAGE)).toHaveText(expect.stringContaining(TYPED));
    await browser.keys("!");
    await expect($(MESSAGE)).toHaveText(expect.stringContaining(`${TYPED}!`));
    await shoot("request-light");
    await closeAll();
    await openAppearance();
  });

  it("givenOtherSides_whenFollowingIsTurnedOffAndOn_thenTheEarlierThemeAndThenTheSidesReturn", async () => {
    await pick(DARK_SIDE, NORD.id);
    await waitForSaved("darkThemeId", NORD.id);
    await waitForCanvas(LIGHT.canvas);
    await $(FOLLOW).click();
    await waitForCanvas(DARK.canvas);
    await expect($(SINGLE)).toHaveAttribute("value", DARK.id);
    await waitForSaved("followSystem", false);
    expect(saved().themeId).toBe(DARK.id);
    await $(FOLLOW).click();
    await waitForCanvas(LIGHT.canvas);
    await expect($(DARK_SIDE)).toHaveAttribute("value", NORD.id);
    await $(FOLLOW).click();
  });

  it("givenAThemePickedWhileOff_whenFollowingIsTurnedOn_thenThePairStartsFromIt", async () => {
    await pick(SINGLE, NORD.id);
    await waitForSaved("lightThemeId", null);
    await $(FOLLOW).click();
    await expect($(DARK_SIDE)).toHaveAttribute("value", NORD.id);
    await expect($(LIGHT_SIDE)).toHaveAttribute("value", NORD.light);
  });
});
