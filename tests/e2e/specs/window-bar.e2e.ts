import { execFileSync, spawn } from "node:child_process";
import { readFileSync } from "node:fs";
import { join } from "node:path";

import { $, $$, browser, expect } from "@wdio/globals";

import { atRest, closeAll, closeSettings, invoke, MOD, open, rightClick, waitForTree } from "../support.js";

// The one bar of a Linux window (record 141). WebDriver's keys go to the page and never to GTK, so
// the shortcuts are pressed with xdotool, as a keyboard would press them.
const FIXTURE_ROW_COUNT = 7;
const MENU_BUTTON = "#app-menu";
const MODAL = "[aria-modal=true]";
/** The bar's buttons that stay behind a dialog. */
const BEHIND = [MENU_BUTTON, "#workspace-picker", "#open-settings"];
const MENU = "[role=menu]";
const MENU_ITEM = "[role=menuitem]";
const BUTTONS = ".window-buttons";
const CAPTION_BUTTONS = ".caption-buttons";
/** Where the bar shows through what dims the page behind a dialog. */
const STRIP = ".window-strip";
const BARE_Y = 20;
const SWITCH = "#system-title-bar";
const MESSAGE = "[data-editor='json-template'] .cm-content";
const FILTER = "#tree-filter";
const TYPED = "typedhere";
const CUTS = 6;
/** What xev, a plain window of its own, is called. */
const OTHER_WINDOW = "Event Tester";
const STATE_FILE = "state.json";
const WINDOW_NAME = "^preman$";
/** MIN_WIDTH and MIN_HEIGHT in window.rs. */
const LEAST = { width: 900, height: 560 };
/** GTK's own border where nothing composites the screen: the free size loses it once (record 141). */
const BORDER_PX = 5;
/** Away from the corner and the middle, where a window manager puts a window without a place. */
const PLACED = { x: 500, y: 250, width: 1100, height: 700 };
/** Longer than REST and ARRIVAL in linux_window.rs, after which nothing moves the window. */
const REST_MS = 1_000;
const MENUS = ["File", "Edit", "View", "Window"];
const SCREENSHOT_DIR = process.env.PREMAN_SCREENSHOT_DIR;

interface Frame {
  left: string[];
  right: string[];
  maximized: boolean;
  focused: boolean;
  corners: "none" | "all" | "bottom";
  developerTools: boolean;
  titleBar: boolean;
  captionButtons: boolean;
  over: string | null;
  pressed: boolean;
}
const FRAME: Frame = {
  left: [],
  right: ["minimize", "maximize", "close"],
  maximized: false,
  focused: true,
  corners: "all",
  developerTools: false,
  titleBar: true,
  captionButtons: false,
  over: null,
  pressed: false,
};
/** As Windows' own buttons are (record 143). */
const CAPTION_WIDTH_PX = 46;
const CLOSE_RED = "rgb(196, 43, 28)";

async function shoot(name: string): Promise<void> {
  if (!SCREENSHOT_DIR) return;
  await atRest();
  await browser.saveScreenshot(join(SCREENSHOT_DIR, `window-bar-${name}.png`));
}

function saved(): Record<string, unknown> {
  const profile = process.env.PREMAN_PROFILE_DIR;
  if (!profile) throw new Error("PREMAN_PROFILE_DIR is not set; wdio.conf.ts makes it");
  const state = JSON.parse(readFileSync(join(profile, STATE_FILE), "utf8")) as {
    preferences: Record<string, unknown>;
  };
  return state.preferences;
}

function pressKeys(...keys: string[]): void {
  execFileSync("xdotool", ["key", "--clearmodifiers", ...keys]);
}

function caretIsAtTheEnd(): Promise<boolean> {
  return browser.execute((editor) => {
    const { focusNode, focusOffset } = getSelection()!;
    const text = document.querySelector(editor)!;
    if (!focusNode || !text.contains(focusNode)) return false;
    const after = document.createRange();
    after.selectNodeContents(text);
    after.setStart(focusNode, focusOffset);
    return after.toString() === "";
  }, MESSAGE);
}

/** Says how the window is, as the shell does when the desktop changes it. */
async function windowIs(change: Partial<Frame>): Promise<void> {
  await invoke("e2e_window_frame", { frame: { ...FRAME, ...change } });
}

/** The names of the bar's buttons from left to right. */
function barButtons(): Promise<string[]> {
  return browser.execute(() =>
    [...document.querySelectorAll<HTMLElement>("#title-bar button")]
      .sort((one, other) => one.getBoundingClientRect().x - other.getBoundingClientRect().x)
      .map((button) => button.getAttribute("aria-label") ?? button.id),
  );
}

async function waitForBar(names: string[]): Promise<void> {
  await browser.waitUntil(async () => (await barButtons()).join() === names.join(), {
    timeoutMsg: `the bar never read ${names.join()}`,
  });
}

function hasFocus(selector: string): Promise<boolean> {
  return browser.execute((wanted: string) => document.activeElement?.matches(wanted) ?? false, selector);
}

function rows(menu: number): Promise<string[]> {
  return browser.execute(
    (index: number, item: string, menus: string) =>
      [...(document.querySelectorAll(menus)[index]?.querySelectorAll(item) ?? [])].map(
        (row) => row.textContent?.trim() ?? "",
      ),
    menu,
    MENU_ITEM,
    MENU,
  );
}

async function menuIsOpen(open: boolean): Promise<void> {
  await expect($(MENU_BUTTON)).toHaveAttribute("aria-expanded", String(open));
  await expect($$(MENU)).toBeElementsArrayOfSize(open ? 1 : 0);
}

/** Opens the menu, then one of its four lists, and picks a line of it. */
async function pickLine(title: string, label: string): Promise<void> {
  await $(MENU_BUTTON).click();
  await menuIsOpen(true);
  await line(0, title).click();
  await expect($$(MENU)).toBeElementsArrayOfSize(2);
  await line(1, label).click();
  await menuIsOpen(false);
}

/** A line of the menu that opened first or second, by its name: its shortcut follows the name. */
function line(menu: number, label: string): ReturnType<typeof $> {
  return $(`(//*[@role='menu'])[${menu + 1}]//*[@role='menuitem'][starts-with(normalize-space(.), '${label}')]`);
}

/** What a press at the middle of an element would reach. */
function isReached(selector: string): Promise<boolean> {
  return browser.execute((wanted: string) => {
    const element = document.querySelector(wanted);
    const box = element?.getBoundingClientRect();
    if (!element || !box) return false;
    return element.contains(document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2));
  }, selector);
}

function output(command: string, ...args: string[]): string {
  return execFileSync(command, args, { encoding: "utf8" }).trim();
}

function ownWindow(): string {
  return output("xdotool", "search", "--onlyvisible", "--name", WINDOW_NAME).split("\n").at(-1) ?? "";
}

/** Moves the real pointer to a place in the page, then does the rest, as `click 1`. */
async function press(x: number, y: number, ...more: string[]): Promise<void> {
  const id = ownWindow();
  const width = Number(output("xdotool", "getwindowgeometry", "--shell", id).match(/WIDTH=(\d+)/)?.[1]);
  // The page lies inside what GTK draws around it.
  const border = (width - (await browser.execute(() => window.innerWidth))) / 2;
  output("xdotool", "mousemove", "--window", id, String(x + border), String(y + border), ...more);
}

/** A real press on an element: WebDriver's own click takes the focus along. */
async function pressOn(selector: string): Promise<void> {
  await expect($(selector)).toBeDisplayed();
  const { x, y, width, height } = await browser.execute((wanted: string) => {
    const box = document.querySelector(wanted)?.getBoundingClientRect();
    return { x: box?.x ?? 0, y: box?.y ?? 0, width: box?.width ?? 0, height: box?.height ?? 0 };
  }, selector);
  await press(Math.round(x + width / 2), Math.round(y + height / 2), "click", "1");
}

/** How many windows show that no window manager holds, as a menu of its own is. */
function loose(): number {
  const ids = [...output("xwininfo", "-root", "-children").matchAll(/^\s+(0x[0-9a-f]+)/gm)].map((found) => found[1]);
  return ids.filter((id) => {
    const facts = output("xwininfo", "-stats", "-id", id);
    return /Map State: IsViewable/.test(facts) && /Override Redirect State: yes/.test(facts);
  }).length;
}

function pageSize(): Promise<{ width: number; height: number }> {
  return browser.execute(() => ({ width: window.innerWidth, height: window.innerHeight }));
}

/** Alt alone still opens the menu, and only this tap did: one before it would have been undone. */
async function expectOneTap(): Promise<void> {
  pressKeys("Alt_L");
  await menuIsOpen(true);
  pressKeys("Alt_L");
  await menuIsOpen(false);
}

/** Where the window's frame is, as the X server has it: the outermost window around the app's own. */
function framePlace(): { x: number; y: number } {
  const parent = (id: string): string | undefined =>
    output("xwininfo", "-children", "-id", id).match(/Parent window id: (0x[0-9a-f]+)(?! \(the root window\))\b/)?.[1];
  let frame = ownWindow();
  for (let outer = parent(frame); outer; outer = parent(frame)) frame = outer;
  const facts = output("xwininfo", "-id", frame);
  const at = (axis: string): number => Number(facts.match(new RegExp(`Absolute upper-left ${axis}:\\s+(-?\\d+)`))?.[1]);
  return { x: at("X"), y: at("Y") };
}

async function expectPlaced(): Promise<void> {
  await browser.pause(REST_MS);
  const { x, y } = framePlace();
  expect(Math.abs(x - PLACED.x)).toBeLessThanOrEqual(BORDER_PX);
  expect(Math.abs(y - PLACED.y)).toBeLessThanOrEqual(BORDER_PX);
}

const UNSAVED = "button[aria-label='Close Ping, unsaved']";

/** Every dialog that dims the page, how it opens, and what it leaves to put away. */
const DIALOGS: { name: string; show: () => Promise<void>; after?: () => Promise<void> }[] = [
  { name: "create", show: () => pickLine("File", "Create New Workspace") },
  { name: "migrate", show: () => pickLine("File", "Migrate from Postman") },
  { name: "import", show: () => pickLine("File", "Import from cURL") },
  { name: "palette", show: () => browser.keys([MOD, "k"]) },
  {
    name: "close",
    show: async () => {
      await open("Ping");
      await $(MESSAGE).click();
      await browser.keys(["x"]);
      await $("#request-tab-body").click();
      await $(UNSAVED).click();
    },
    after: async () => {
      await $(UNSAVED).click();
      await $("#close-discard").click();
    },
  },
];

const linux = process.platform === "linux" ? describe : describe.skip;

linux("the one bar of a Linux window", () => {
  before(async () => {
    await waitForTree(FIXTURE_ROW_COUNT);
  });

  it("givenALaunch_whenTheBarIsDrawn_thenItHoldsTheMenuAndTheWindowsButtons", async () => {
    await windowIs({});
    await waitForBar(["Menu (F10)", "workspace-picker", "Settings", "Minimize", "Maximize", "Close window"]);
    await expect($(BUTTONS)).toHaveAttribute("role", "group");
    await expect($(BUTTONS)).toHaveAttribute("aria-label", "Window");
    await expect($(MENU_BUTTON)).toHaveAttribute("aria-haspopup", "menu");
    await shoot("bar");
  });

  it("givenButtonsOnTheLeft_whenTheDesktopSaysSo_thenTheyComeFirstAndInItsOrder", async () => {
    await windowIs({ left: ["close", "minimize", "maximize"], right: [] });
    await waitForBar(["Close window", "Minimize", "Maximize", "Menu (F10)", "workspace-picker", "Settings"]);
    await shoot("left");
    await windowIs({ right: ["close"] });
    await waitForBar(["Menu (F10)", "workspace-picker", "Settings", "Close window"]);
    await windowIs({ right: [] });
    await waitForBar(["Menu (F10)", "workspace-picker", "Settings"]);
    await windowIs({});
  });

  it("givenTheWindowsState_whenItChanges_thenTheBarFollows", async () => {
    await windowIs({ maximized: true, corners: "none" });
    await waitForBar(["Menu (F10)", "workspace-picker", "Settings", "Minimize", "Restore", "Close window"]);
    await expect($("html")).toHaveAttribute("data-corners", "none");
    await windowIs({ focused: false });
    await expect($("#title-bar")).toHaveAttribute("data-unfocused");
    await expect($("html")).toHaveAttribute("data-corners", "all");
    await shoot("unfocused");
    await windowIs({});
    await expect($("#title-bar")).not.toHaveAttribute("data-unfocused");
  });

  // This box's window manager never says which window is focused, so GTK's own word has to do.
  it("givenTheWindow_whenAnotherWindowTakesTheFocus_thenTheBarFadesUntilItReturns", async () => {
    await expect($("#title-bar")).not.toHaveAttribute("data-unfocused");
    const other = spawn("xev", { stdio: "ignore" });
    try {
      const [id] = execFileSync("xdotool", ["search", "--sync", "--name", OTHER_WINDOW], { encoding: "utf8" }).split(
        "\n",
      );
      execFileSync("xdotool", ["windowactivate", "--sync", id]);
      await expect($("#title-bar")).toHaveAttribute("data-unfocused");
    } finally {
      other.kill();
    }
    await expect($("#title-bar")).not.toHaveAttribute("data-unfocused");
  });

  it("givenAMaximizedWindow_whenTheLastButtonIsMeasured_thenItReachesTheVeryCorner", async () => {
    await windowIs({ maximized: true, corners: "none" });
    await expect($("html")).toHaveAttribute("data-corners", "none");
    const hit = await browser.execute((group: string) => {
      const last = document.querySelector<HTMLElement>(`${group} > button:last-child`);
      const bar = document.querySelector<HTMLElement>("#title-bar")?.getBoundingClientRect();
      if (!last || !bar) return [];
      const middle = last.getBoundingClientRect().x + 4;
      return [
        document.elementFromPoint(bar.right - 1, bar.top),
        document.elementFromPoint(middle, bar.top + 1),
        document.elementFromPoint(middle, bar.bottom - 2),
      ].map((element) => element?.closest("button") === last);
    }, BUTTONS);
    expect(hit).toEqual([true, true, true]);
    await windowIs({});
  });

  // The look of the bar on Windows. What the buttons do there is the shell's, and no part of this box.
  it("givenWindowsButtons_whenTheShellSaysWhereThePointerIs_thenTheyFillTheCornerAndLightUp", async () => {
    const look = (): Promise<{ sizes: number[][]; gap: number[]; colours: string[]; same: boolean }> =>
      browser.execute((group: string) => {
        const bar = document.querySelector("#title-bar")!.getBoundingClientRect();
        const buttons = [...document.querySelectorAll<HTMLElement>(`${group} > button`)];
        const boxes = buttons.map((button) => button.getBoundingClientRect());
        return {
          sizes: boxes.map((box) => [box.width, box.height]),
          gap: [bar.right - boxes[boxes.length - 1].right, boxes[0].top - bar.top],
          colours: buttons.map((button) => getComputedStyle(button).backgroundColor),
          same: boxes.every((box) => box.height === bar.height),
        };
      }, CAPTION_BUTTONS);
    await windowIs({ captionButtons: true, corners: "none" });
    await waitForBar(["Menu (F10)", "workspace-picker", "Settings", "Minimize", "Maximize", "Close window"]);
    await atRest();
    const still = await look();
    expect(still.sizes.map(([width]) => width)).toEqual([CAPTION_WIDTH_PX, CAPTION_WIDTH_PX, CAPTION_WIDTH_PX]);
    expect(still.same).toBe(true);
    expect(still.gap).toEqual([0, 0]);

    await windowIs({ captionButtons: true, corners: "none", over: "close" });
    await browser.waitUntil(async () => (await look()).colours[2] === CLOSE_RED);
    expect((await look()).colours.slice(0, 2)).toEqual(still.colours.slice(0, 2));
    await windowIs({ captionButtons: true, corners: "none", over: "minimize", focused: false });
    await browser.waitUntil(async () => (await look()).colours[2] === still.colours[2]);
    expect((await look()).colours[0]).not.toBe(still.colours[0]);
    await shoot("windows");
    await windowIs({});
  });

  it("givenTheMenuButton_whenPressedAndPressedAgain_thenTheMenuOpensUnmarkedAndCloses", async () => {
    await $(MENU_BUTTON).click();
    await menuIsOpen(true);
    expect((await rows(0)).map((name) => MENUS.find((menu) => name.startsWith(menu)))).toEqual(MENUS);
    await expect($(`${MENU} [data-highlighted]`)).not.toBeExisting();
    await browser.keys("Escape");
    await menuIsOpen(false);
  });

  it("givenTheEditor_whenF10AndAltAreTapped_thenTheMenuTakesTheKeysAndGivesTheFocusBack", async () => {
    await open("Ping");
    await $(MESSAGE).click();
    pressKeys("ctrl+End");
    // GTK takes F10 before the page has its keys, so a key still on its way would reach the menu.
    await browser.waitUntil(caretIsAtTheEnd);
    for (const key of ["F10", "Alt_L"]) {
      pressKeys(key);
      await menuIsOpen(true);
      await browser.keys("ArrowRight");
      await expect($$(MENU)).toBeElementsArrayOfSize(2);
      await shoot(`menu-${key}`);
      pressKeys(key);
      await menuIsOpen(false);
      expect(await hasFocus(".cm-content")).toBe(true);
    }
    // The caret is where it was: what is typed lands at the end, not in front of it all.
    await browser.keys(TYPED);
    await expect($(MESSAGE)).toHaveText(new RegExp(`${TYPED}$`));
    pressKeys("ctrl+z");
    await expect($(MESSAGE)).not.toHaveText(expect.stringContaining(TYPED));
  });

  // The buttons no window manager binds reach the window; the first one with Alt never does.
  for (const [what, button] of [
    ["APress", "8"],
    ["AWheel", "6"],
    ["APressTheWindowManagerTakes", "1"],
  ]) {
    it(`given${what}_whenAltIsHeldForIt_thenLettingGoOpensNoMenu`, async () => {
      const { width, height } = await pageSize();
      await press(width / 2, height / 2, "keydown", "Alt_L", "click", button, "keyup", "Alt_L");
      await expectOneTap();
    });
  }

  it("givenAltHeld_whenAnotherWindowHadTheFocusMeanwhile_thenLettingGoOpensNoMenu", async () => {
    const own = ownWindow();
    const other = spawn("xev", { stdio: "ignore" });
    try {
      const [id] = output("xdotool", "search", "--sync", "--name", OTHER_WINDOW).split("\n");
      output("xdotool", "windowactivate", "--sync", id, "windowactivate", "--sync", own);
      await expect($("#title-bar")).not.toHaveAttribute("data-unfocused");
      output("xdotool", "keydown", "Alt_L", "windowactivate", "--sync", id);
      await expect($("#title-bar")).toHaveAttribute("data-unfocused");
      output("xdotool", "windowactivate", "--sync", own);
      await expect($("#title-bar")).not.toHaveAttribute("data-unfocused");
      output("xdotool", "keyup", "Alt_L");
      await expectOneTap();
    } finally {
      output("xdotool", "keyup", "Alt_L");
      other.kill();
    }
  });

  it("givenAnotherMenuOpen_whenF10IsPressed_thenOnlyTheAppMenuIsOpen", async () => {
    await rightClick("Ping");
    await expect($$(MENU)).toBeElementsArrayOfSize(1);
    await expect($(MENU_BUTTON)).toHaveAttribute("aria-expanded", "false");
    pressKeys("F10");
    await menuIsOpen(true);
    pressKeys("F10");
    await menuIsOpen(false);
  });

  it("givenGtksButtonLayout_whenTheDesktopChangesIt_thenTheBarFollows", async () => {
    const between = ["Menu (F10)", "workspace-picker", "Settings"];
    await invoke("e2e_button_layout", { layout: "close,maximize:minimize" });
    await waitForBar(["Close window", "Maximize", ...between, "Minimize"]);
    await invoke("e2e_button_layout", { layout: "menu:minimize,maximize,close" });
    await waitForBar([...between, "Minimize", "Maximize", "Close window"]);
  });

  it("givenTheBareBar_whenRightClicked_thenTheDesktopsWindowMenuOpens", async () => {
    const before = loose();
    await press((await pageSize()).width / 2, BARE_Y, "click", "3");
    await browser.waitUntil(() => loose() > before, { timeoutMsg: "the desktop's window menu never opened" });
    pressKeys("Escape");
    await browser.waitUntil(() => loose() === before, { timeoutMsg: "the desktop's window menu never closed" });
  });

  it("givenTheWindow_whenItIsMadeTooSmall_thenItStopsAtTheLeastSize", async () => {
    const plain = await invoke<Record<string, number>>("e2e_bounds");
    await invoke("e2e_set_bounds", { ...plain, width: LEAST.width / 2, height: LEAST.height / 2 });
    await browser.waitUntil(async () => (await pageSize()).width < (plain?.width ?? 0));
    await atRest();
    expect(await pageSize()).toEqual(LEAST);
    await invoke("e2e_set_bounds", { ...plain });
    await browser.waitUntil(async () => (await pageSize()).width === plain?.width);
  });

  it("givenTheEditMenu_whenItsLinesArePicked_thenTheyActOnTheEditorAndOnAField", async () => {
    await open("Ping");
    const before = await $(MESSAGE).getText();
    await $(MESSAGE).click();
    await browser.keys(TYPED);
    await pickLine("Edit", "Undo");
    await expect($(MESSAGE)).toHaveText(before);
    await pickLine("Edit", "Redo");
    await expect($(MESSAGE)).toHaveText(expect.stringContaining(TYPED));
    // More than once: a command that overtakes the editor's selection fails only some of the time.
    for (let round = 0; round < CUTS; round += 1) {
      await pickLine("Edit", "Select All");
      await pickLine("Edit", "Cut");
      await expect($(MESSAGE)).not.toHaveText(expect.stringContaining(TYPED));
      await pickLine("Edit", "Undo");
      await expect($(MESSAGE)).toHaveText(expect.stringContaining(TYPED));
      await pickLine("Edit", "Redo");
      await expect($(MESSAGE)).not.toHaveText(expect.stringContaining(TYPED));
      await pickLine("Edit", "Undo");
      await expect($(MESSAGE)).toHaveText(expect.stringContaining(TYPED));
    }
    await pickLine("Edit", "Select All");
    await pickLine("Edit", "Cut");
    await expect($(MESSAGE)).not.toHaveText(expect.stringContaining(TYPED));
    await pickLine("Edit", "Paste");
    await expect($(MESSAGE)).toHaveText(expect.stringContaining(TYPED));

    await $(FILTER).click();
    await browser.keys(TYPED);
    await pickLine("Edit", "Select All");
    await pickLine("Edit", "Copy");
    // One trip through the shell, so the copy is done before the text goes.
    await invoke("e2e_menu_items");
    await browser.keys("Delete");
    await expect($(FILTER)).toHaveValue("");
    await pickLine("Edit", "Paste");
    await expect($(FILTER)).toHaveValue(TYPED);
    await pickLine("Edit", "Undo");
    await expect($(FILTER)).not.toHaveValue(TYPED);
    await $(FILTER).setValue("");
    await closeAll();
  });

  it("givenNoMenuBar_whenAShortcutIsPressed_thenItRunsOnceInTheEditorAndInAField", async () => {
    await open("Ping");
    for (const field of [MESSAGE, FILTER]) {
      await $(field).click();
      pressKeys("ctrl+comma");
      await expect($("#settings")).toBeDisplayed();
      await closeSettings();
    }
    await closeAll();
  });

  it("givenTheWindowsEntries_whenPicked_thenTheWindowDoesThem", async () => {
    await invoke("control_window", { action: "frame" });
    const plain = await browser.execute(() => window.innerWidth);
    await pickLine("Window", "Maximize");
    await expect($(`${BUTTONS} [aria-label=Restore]`)).toBeDisplayed();
    await expect($("html")).toHaveAttribute("data-corners", "none");
    await $(`${BUTTONS} [aria-label=Restore]`).click();
    await expect($(`${BUTTONS} [aria-label=Maximize]`)).toBeDisplayed();
    await browser.waitUntil(async () => (await browser.execute(() => window.innerWidth)) === plain, {
      timeoutMsg: "the window never came back to its size",
    });
    pressKeys("F11");
    await expect($(BUTTONS)).not.toBeExisting();
    await expect($(MENU_BUTTON)).toBeDisplayed();
    pressKeys("F11");
    await expect($(BUTTONS)).toBeDisplayed();
  });

  for (const { name, show, after: putAway } of DIALOGS) {
    it(`givenTheDialogOf_${name}_whenTheWindowsButtonsAndTheBarArePressed_thenTheyWorkAndTheDialogStays`, async () => {
      await invoke("control_window", { action: "frame" });
      await show();
      await expect($(MODAL)).toBeDisplayed();
      await atRest();
      await shoot(`dialog-${name}`);
      const focused = (): Promise<boolean> =>
        browser.execute(
          (modal: string) => document.querySelector(modal)?.contains(document.activeElement) ?? false,
          MODAL,
        );
      expect(await focused()).toBe(true);
      for (const control of BEHIND) expect(await isReached(control)).toBe(false);

      await pressOn(`${STRIP} [aria-label=Maximize]`);
      await expect($(`${STRIP} [aria-label=Restore]`)).toBeDisplayed();
      await pressOn(`${STRIP} [aria-label=Restore]`);
      await expect($(`${STRIP} [aria-label=Maximize]`)).toBeDisplayed();

      await invoke("e2e_record_gestures", { on: true });
      const gestures = async (): Promise<string[]> => (await invoke<string[]>("e2e_gestures")) ?? [];
      const bare = await browser.execute(() => window.innerWidth / 2);
      await press(bare, BARE_Y, "click", "1");
      await browser.waitUntil(async () => (await gestures()).includes("drag"));
      await press(bare, BARE_Y, "click", "3");
      await browser.waitUntil(async () => (await gestures()).includes("window-menu"));
      await invoke("e2e_record_gestures", { on: false });

      pressKeys("F10");
      await invoke("e2e_menu_items");
      await expect($$(MENU)).toBeElementsArrayOfSize(0);
      expect(await focused()).toBe(true);
      await expect($(MODAL)).toBeDisplayed();
      await browser.keys("Escape");
      await expect($(MODAL)).not.toBeExisting();
      await putAway?.();
    });
  }

  it("givenTheSystemTitleBar_whenItIsTurnedOnAndOff_thenTheButtonsGoAndComeBackAndThePageStays", async () => {
    await browser.execute(() => {
      document.body.dataset.mark = "kept";
    });
    await $("#open-settings").click();
    await $("#settings-tab-appearance").click();
    await $(SWITCH).scrollIntoView({ block: "center" });
    await expect($(SWITCH)).not.toBeChecked();
    await shoot("setting-off");
    await $(SWITCH).click();
    await expect($(BUTTONS)).not.toBeExisting();
    await expect($(MENU_BUTTON)).toBeDisplayed();
    await browser.waitUntil(() => saved().systemTitleBar === true, { timeoutMsg: "the setting was never saved" });
    await shoot("setting-on");
    await $(SWITCH).click();
    await expect($(BUTTONS)).toBeDisplayed();
    await browser.waitUntil(() => saved().systemTitleBar === false, { timeoutMsg: "the setting was never saved" });
    await expect($("body")).toHaveAttribute("data-mark", "kept");
    await closeSettings();
  });

  it("givenAWindowTheUserPlaced_whenTheTitleBarIsSwitchedAndBack_thenItStaysWhereItWas", async () => {
    const plain = await invoke<Record<string, number>>("e2e_bounds");
    try {
      await invoke("e2e_set_bounds", PLACED);
      await expectPlaced();
      await $("#open-settings").click();
      await $("#settings-tab-appearance").click();
      await $(SWITCH).click();
      await expect($(BUTTONS)).not.toBeExisting();
      await expectPlaced();
      await $(SWITCH).click();
      await expect($(BUTTONS)).toBeDisplayed();
      await expectPlaced();
    } finally {
      // The next test starts from preman's own bar with Settings closed, whatever this one found.
      if (saved().systemTitleBar === true && (await $(SWITCH).isExisting())) await $(SWITCH).click();
      await closeSettings();
      await invoke("e2e_set_bounds", { ...plain });
      await browser.pause(REST_MS);
    }
  });

  it("givenAMaximizedWindow_whenTheTitleBarIsSwitchedAndItIsRestored_thenItHasItsOwnSizeAgain", async () => {
    const plain = await pageSize();
    await $(`${BUTTONS} [aria-label=Maximize]`).click();
    await expect($(`${BUTTONS} [aria-label=Restore]`)).toBeDisplayed();
    await $("#open-settings").click();
    await $("#settings-tab-appearance").click();
    await $(SWITCH).click();
    await expect($(BUTTONS)).not.toBeExisting();
    await $(SWITCH).click();
    await expect($(`${BUTTONS} [aria-label=Restore]`)).toBeDisplayed();
    await closeSettings();
    await $(`${BUTTONS} [aria-label=Restore]`).click();
    await expect($(`${BUTTONS} [aria-label=Maximize]`)).toBeDisplayed();
    await browser.waitUntil(async () => (await pageSize()).width <= plain.width);
    const after = await pageSize();
    expect(plain.width - after.width).toBeLessThanOrEqual(2 * BORDER_PX);
    expect(Math.abs(plain.height - after.height)).toBeLessThanOrEqual(2 * BORDER_PX);
  });
});
