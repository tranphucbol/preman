import { readFileSync } from "node:fs";
import { join } from "node:path";
import { $, browser, expect } from "@wdio/globals";
import { Key } from "webdriverio";
import { command, focus } from "../display.js";
import { APP_PID_ENV } from "../launch.js";
import { atRest, closeSettings, invoke, loadSample, MOD, pick, waitForTree } from "../support.js";

// The panel that hides and orders the sidebar's sections (record 150). What the layout file keeps of
// it over a restart is in live/pane-layout.e2e.ts, and the MCP chip's part in live/agents.e2e.ts.
const FIXTURE_ROW_COUNT = 7;
const HTTP_NODES = 10;
const DEFAULT_ORDER = ["collections", "flows", "environments", "connections", "agents", "mock"];
const ROOMY = { width: 1440, height: 900 };
/** MIN_WIDTH and MIN_HEIGHT in window.rs. */
const LEAST = { width: 900, height: 560 };
/** Half a level each, a level being 20%: the smallest window's sidebar is then lower than the panel. */
const ZOOM_PRESSES = 8;
/** Low enough that every section matters in a picture. */
const PICTURED = { width: 1000, height: 720 };
/** `PANEL_INSET_PX` in sidebar_customize.rs, and `TRIGGER_OFFSET_PX` in popover.rs. */
const INSET_PX = 5;
const OFFSET_PX = 4;
const SLACK_PX = 1.5;
const SCROLLED_PX = 40;
const DRAG_START_PX = 6;
const STATE_FILE = "state.json";
const SCREENSHOT_DIR = process.env.PREMAN_SCREENSHOT_DIR;
const BUTTON = "#customize-sidebar";
const PANEL = "#customize-panel";
const RESET = "#reset-sidebar";
const STATUS_LINE = "[role=status].sr-only";
const SIDEBAR_HANDLE = "[role=separator][aria-label='Resize the sidebar']";
/** The driver sends keys to the page, not to the browser, so only a display can press Tab. */
const onADisplay = process.platform === "linux" ? it : it.skip;

function rowOf(section: string): string {
  return `${PANEL} [data-section='${section}']`;
}

function shownSections(): Promise<string[]> {
  return browser.execute(() =>
    [...document.querySelectorAll("#sidebar section[id^='sidebar-']")].map((each) => each.id.slice("sidebar-".length)),
  );
}

function listedSections(): Promise<string[]> {
  return browser.execute(
    (panel: string) =>
      [...document.querySelectorAll<HTMLElement>(`${panel} [data-section]`)].map((each) => each.dataset.section ?? ""),
    PANEL,
  );
}

async function sidebarIs(order: string[]): Promise<void> {
  await browser.waitUntil(async () => (await shownSections()).join() === order.join(), {
    timeoutMsg: `the sidebar never showed ${order.join()}`,
  });
}

function box(selector: string): Promise<DOMRect> {
  return browser.execute(
    (target: string) => document.querySelector(target)?.getBoundingClientRect().toJSON() as DOMRect,
    selector,
  );
}

async function openPanel(): Promise<void> {
  if (!(await $(PANEL).isExisting())) await $(BUTTON).click();
  await expect($(PANEL)).toBeDisplayed();
  await atRest();
}

async function closePanel(): Promise<void> {
  if (await $(PANEL).isExisting()) await $(BUTTON).click();
  await expect($(PANEL)).not.toBeExisting();
}

async function tick(section: string): Promise<void> {
  await openPanel();
  await $(`${rowOf(section)} label`).click();
}

/** Presses `section`'s name, moves to the middle of `onto`'s row and lets go. */
async function dragOnto(section: string, onto: string, meanwhile?: () => Promise<void>): Promise<void> {
  const from = await box(`${rowOf(section)} label`);
  const to = await box(rowOf(onto));
  const x = Math.round(from.left + from.width / 3);
  const fromY = Math.round(from.top + from.height / 2);
  const down = to.top > from.top;
  // Past the middle of the row, on the side the section is to land on.
  const toY = Math.round(to.top + to.height * (down ? 0.8 : 0.2));
  const hold = browser
    .action("pointer")
    .move({ x, y: fromY })
    .down()
    .move({ x, y: fromY + (down ? DRAG_START_PX : -DRAG_START_PX), duration: 50 })
    .move({ x, y: toY, duration: 100 });
  if (meanwhile) {
    await hold.perform(true);
    await meanwhile();
    await browser.action("pointer").move({ x, y: toY }).up().perform();
    return;
  }
  await hold.up().perform();
}

async function pressOn(selector: string, key: string): Promise<void> {
  await browser.execute((target: string) => document.querySelector<HTMLElement>(target)?.focus(), selector);
  await browser.keys(key);
}

function pressOnTheDisplay(keys: string): void {
  focus(Number(process.env[APP_PID_ENV]));
  command("xdotool", "key", "--clearmodifiers", keys);
}

async function useStyle(style: "islands" | "classic"): Promise<void> {
  await $("#open-settings").click();
  await $("#settings-tab-appearance").click();
  await $(`#window-style-${style}`).click();
  await closeSettings();
}

function savedLayout(): Record<string, unknown> {
  const profile = process.env.PREMAN_PROFILE_DIR;
  if (!profile) throw new Error("PREMAN_PROFILE_DIR is not set; wdio.conf.ts makes it");
  const state = JSON.parse(readFileSync(join(profile, STATE_FILE), "utf8")) as { layout?: Record<string, unknown> };
  return state.layout ?? {};
}

async function shoot(name: string): Promise<void> {
  if (!SCREENSHOT_DIR) return;
  await atRest();
  await browser.saveScreenshot(join(SCREENSHOT_DIR, `customize-${name}.png`));
}

describe("arranging the sidebar", () => {
  let original = ROOMY;

  before(async () => {
    await closeSettings();
    await waitForTree(FIXTURE_ROW_COUNT);
    original = await browser.getWindowSize();
    await browser.setWindowSize(ROOMY.width, ROOMY.height);
  });

  afterEach(async () => {
    await browser.setWindowSize(ROOMY.width, ROOMY.height);
    await openPanel();
    await $(RESET).click();
    await sidebarIs(DEFAULT_ORDER);
    await closePanel();
    if ((await $("#section-collections").getAttribute("aria-expanded")) === "false")
      await $("#section-collections").click();
  });

  after(async () => {
    await browser.setWindowSize(original.width, original.height);
  });

  it("givenANewProfile_whenThePanelOpens_thenItListsTheSidebarAndNothingIsChosen", async () => {
    await sidebarIs(DEFAULT_ORDER);
    await expect($(BUTTON)).toHaveAttribute("aria-expanded", "false");
    await openPanel();
    await expect($(BUTTON)).toHaveAttribute("aria-expanded", "true");
    await expect($(PANEL)).toBeFocused();
    expect(await listedSections()).toEqual(DEFAULT_ORDER);
    await expect($(RESET)).toHaveAttribute("aria-disabled", "true");
    for (const section of DEFAULT_ORDER) await expect($(`${rowOf(section)} input`)).toBeSelected();
  });

  it("givenAnUntickedSection_whenThePanelCloses_thenTheSectionIsGoneAndItsRowsAreNotInTheTabOrder", async () => {
    await tick("agents");
    await sidebarIs(DEFAULT_ORDER.filter((section) => section !== "agents"));
    await expect($(PANEL)).toBeDisplayed();
    await closePanel();
    await expect($("#sidebar-agents")).not.toBeExisting();
    await expect($("#section-agents")).not.toBeExisting();

    await openPanel();
    // Its place in the list is kept, and ticking it brings it back there.
    expect(await listedSections()).toEqual(DEFAULT_ORDER);
    await tick("agents");
    await sidebarIs(DEFAULT_ORDER);
  });

  it("givenCollections_whenItsNameIsPressed_thenItStays", async () => {
    await openPanel();
    await expect($(`${rowOf("collections")} input`)).toBeDisabled();
    await expect($(`${rowOf("collections")} label`)).toHaveAttribute("title", "Collections is always shown");
    await $(`${rowOf("collections")} label`).click();
    await sidebarIs(DEFAULT_ORDER);
    await expect($(`${rowOf("collections")} input`)).toBeSelected();
  });

  it("givenARowDragged_whenDropped_thenTheSidebarHasThatOrderAndTheBoxDidNotFlip", async () => {
    await openPanel();
    await dragOnto("mock", "flows");
    const order = ["collections", "mock", "flows", "environments", "connections", "agents"];
    await sidebarIs(order);
    expect(await listedSections()).toEqual(order);
    await expect($(`${rowOf("mock")} input`)).toBeSelected();
    await expect($(PANEL)).toBeDisplayed();
    await expect($(STATUS_LINE)).toHaveText("Mocks, 2 of 6");

    await dragOnto("collections", "agents");
    await sidebarIs(["mock", "flows", "environments", "connections", "agents", "collections"]);
  });

  it("givenARowBeingDragged_whenEscapeIsPressed_thenNothingMovesAndThePanelStays", async () => {
    await openPanel();
    await dragOnto("mock", "flows", async () => {
      await browser.keys(Key.Escape);
    });
    await sidebarIs(DEFAULT_ORDER);
    await expect($(PANEL)).toBeDisplayed();
    await expect($(`${rowOf("mock")} input`)).toBeSelected();
  });

  it("givenARowBeingDragged_whenTheSystemCancelsThePointer_thenNothingMovesAndTheNextDragWorks", async () => {
    await openPanel();
    await dragOnto("mock", "flows", async () => {
      await browser.execute((rows: string) => {
        document.querySelector(rows)?.dispatchEvent(new PointerEvent("pointercancel", { bubbles: true }));
      }, `${PANEL} [role=list]`);
    });
    await sidebarIs(DEFAULT_ORDER);
    await expect($(PANEL)).toBeDisplayed();
    await dragOnto("mock", "flows");
    await sidebarIs(["collections", "mock", "flows", "environments", "connections", "agents"]);
  });

  it("givenTheHandleFocused_whenDownIsPressed_thenTheSectionMovesAndFocusStaysOnIt", async () => {
    await openPanel();
    await pressOn("#move-flows", Key.ArrowDown);
    await sidebarIs(["collections", "environments", "flows", "connections", "agents", "mock"]);
    await expect($("#move-flows")).toBeFocused();
    await expect($(STATUS_LINE)).toHaveText("Flows, 3 of 6");
    await browser.keys(Key.ArrowUp);
    await browser.keys(Key.ArrowUp);
    await sidebarIs(["flows", "collections", "environments", "connections", "agents", "mock"]);
    await browser.keys(Key.ArrowUp);
    await expect($("#move-flows")).toBeFocused();
    await expect($(STATUS_LINE)).toHaveText("Flows, 1 of 6");
  });

  it("givenAScrolledTree_whenCollectionsMoves_thenItIsScrolledWhereItWas", async () => {
    await browser.setWindowSize(LEAST.width, LEAST.height);
    await loadSample("http-ws", HTTP_NODES);
    const top = (): Promise<number> => browser.execute(() => document.querySelector("#tree")?.scrollTop ?? -1);
    try {
      await browser.execute((px: number) => document.querySelector("#tree")?.scrollTo({ top: px }), SCROLLED_PX);
      expect(await top()).toBe(SCROLLED_PX);
      await openPanel();
      // To the end, and dragged: one place could be made by moving the neighbour, and the tree would
      // then never leave its place in the page.
      await dragOnto("collections", "mock");
      await sidebarIs(["flows", "environments", "connections", "agents", "mock", "collections"]);
      expect(await top()).toBe(SCROLLED_PX);
      const painted = await browser.execute(() => {
        const tree = document.querySelector("#tree")!.getBoundingClientRect();
        const rows = [...document.querySelectorAll("#tree [role=treeitem]")].map((each) =>
          each.getBoundingClientRect(),
        );
        return {
          first: Math.min(...rows.map((row) => row.top)) - tree.top,
          last: Math.max(...rows.map((row) => row.bottom)) - tree.bottom,
        };
      });
      expect(painted.first).toBeLessThanOrEqual(0);
      expect(painted.last).toBeGreaterThanOrEqual(-SCROLLED_PX);
    } finally {
      await loadSample("ws", FIXTURE_ROW_COUNT);
    }
  });

  it("givenCollectionsLastInAShortWindow_whenEverySectionIsOpen_thenNoHeaderIsCutOff", async () => {
    await browser.setWindowSize(LEAST.width, LEAST.height);
    await openPanel();
    for (let step = 1; step < DEFAULT_ORDER.length; step += 1) await pressOn("#move-collections", Key.ArrowDown);
    await sidebarIs(["flows", "environments", "connections", "agents", "mock", "collections"]);
    await closePanel();
    const seen = await browser.execute(() => {
      const sidebar = document.querySelector("#sidebar")!.getBoundingClientRect();
      const sections = [...document.querySelectorAll("#sidebar section[id^='sidebar-']")];
      return {
        bottom: sidebar.bottom,
        headers: sections.map((each) => each.firstElementChild!.getBoundingClientRect().bottom),
        ends: sections.map((each) => each.getBoundingClientRect().bottom),
        tree: document.querySelector("#tree")!.getBoundingClientRect().height,
        first: getComputedStyle(sections[0]).borderTopWidth,
      };
    });
    for (const [at, header] of seen.headers.entries()) {
      expect(header).toBeLessThanOrEqual(seen.bottom + SLACK_PX);
      expect(header).toBeLessThanOrEqual(seen.ends[at] + SLACK_PX);
    }
    expect(seen.tree).toBeGreaterThan(0);
    expect(seen.first).toBe("0px");
  });

  it("givenAChoice_whenReset_thenTheDefaultOrderIsBackAndResetIsOff", async () => {
    await tick("agents");
    await pressOn("#move-mock", Key.ArrowUp);
    await browser.waitUntil(() => JSON.stringify(savedLayout().sidebarHidden) === JSON.stringify(["agents"]), {
      timeoutMsg: "the hidden section was never saved",
    });
    expect(savedLayout().sidebarOrder).toEqual([
      "collections",
      "flows",
      "environments",
      "connections",
      "mock",
      "agents",
    ]);
    await expect($(RESET)).not.toHaveAttribute("aria-disabled");
    await $(RESET).click();
    await sidebarIs(DEFAULT_ORDER);
    await expect($(RESET)).toHaveAttribute("aria-disabled", "true");
    await expect($(STATUS_LINE)).toHaveText("Sidebar reset");
    await browser.waitUntil(() => !("sidebarHidden" in savedLayout()) && !("sidebarOrder" in savedLayout()), {
      timeoutMsg: "the default was written instead of being left out",
    });
  });

  it("givenThePanelOpen_whenTheButtonIsPressed_thenItCloses", async () => {
    await openPanel();
    await $(BUTTON).click();
    await expect($(PANEL)).not.toBeExisting();
    await expect($(BUTTON)).toBeFocused();
  });

  it("givenThePanelOpen_whenEscapeIsPressed_thenItClosesAndTheButtonHasTheFocus", async () => {
    await openPanel();
    await browser.keys(Key.Escape);
    await expect($(PANEL)).not.toBeExisting();
    await expect($(BUTTON)).toBeFocused();
  });

  it("givenThePanelOpenOverSettings_whenEscapeIsPressed_thenOnlyThePanelCloses", async () => {
    await $("#open-settings").click();
    await openPanel();
    await browser.keys(Key.Escape);
    await expect($(PANEL)).not.toBeExisting();
    await expect($("#settings")).toBeDisplayed();
    await closeSettings();
  });

  it("givenThePanelOpen_whenTheWindowResizesOrTheSidebarHides_thenItCloses", async () => {
    await openPanel();
    await browser.setWindowSize(ROOMY.width - 100, ROOMY.height);
    await expect($(PANEL)).not.toBeExisting();
    await openPanel();
    await browser.keys([MOD, "b"]);
    await expect($(PANEL)).not.toBeExisting();
    await expect($(BUTTON)).not.toBeExisting();
    await $("#toggle-sidebar").click();
    await expect($(BUTTON)).toBeDisplayed();
    await expect($(PANEL)).not.toBeExisting();
  });

  it("givenThePanel_whenItOpens_thenItStandsOnTheStatusBarAtTheSidebarsLeftEdge", async () => {
    try {
      for (const style of ["classic", "islands"] as const) {
        await useStyle(style);
        await openPanel();
        const [panel, sidebar, bar] = [await box(PANEL), await box("#sidebar"), await box("#status-bar")];
        expect(Math.abs(panel.left - sidebar.left - INSET_PX)).toBeLessThan(SLACK_PX);
        expect(Math.abs(bar.top - panel.bottom - OFFSET_PX)).toBeLessThan(SLACK_PX);
        expect(panel.right).toBeLessThan(sidebar.right);
        await shoot(`place-${style}`);
        await closePanel();
      }
    } finally {
      await closePanel();
      await useStyle("islands");
    }
  });

  it("givenTheNarrowestSidebar_whenThePanelOpens_thenEveryNameIsWhole", async () => {
    await browser.setWindowSize(LEAST.width, LEAST.height);
    await pressOn(SIDEBAR_HANDLE, Key.Home);
    try {
      await openPanel();
      const [panel, sidebar] = [await box(PANEL), await box("#sidebar")];
      expect(panel.right).toBeGreaterThan(sidebar.right);
      const cut = await browser.execute(
        (target: string) =>
          [...document.querySelectorAll<HTMLElement>(`${target} label span`)]
            .filter((name) => name.scrollWidth > name.clientWidth)
            .map((name) => name.textContent),
        PANEL,
      );
      expect(cut).toEqual([]);
      await shoot("narrow");
    } finally {
      await closePanel();
      await browser.setWindowSize(ROOMY.width, ROOMY.height);
      for (let step = 0; step < 2; step += 1) await pressOn(SIDEBAR_HANDLE, Key.ArrowRight);
    }
  });

  it("givenAZoomedLowWindow_whenThePanelOpens_thenItStaysBelowTheSidebarsTopAndScrolls", async () => {
    await browser.setWindowSize(LEAST.width, LEAST.height);
    const press = (selector: string): Promise<void> =>
      browser.execute((target: string) => document.querySelector<HTMLElement>(target)?.click(), selector);
    try {
      for (let level = 0; level < ZOOM_PRESSES; level += 1) await invoke("e2e_menu", { id: "zoom-in" });
      await browser.waitUntil(async () => (await browser.execute(() => window.innerHeight)) < LEAST.height / 2, {
        timeoutMsg: "the page never zoomed",
      });
      await press(BUTTON);
      await expect($(PANEL)).toBeExisting();
      await atRest();
      const [panel, sidebar, bar] = [await box(PANEL), await box("#sidebar"), await box("#status-bar")];
      expect(panel.top).toBeGreaterThanOrEqual(sidebar.top - SLACK_PX);
      expect(panel.bottom).toBeLessThanOrEqual(bar.top);
      const { scrolls, reached } = await browser.execute((target: string) => {
        const surface = document.querySelector(target)!;
        const taller = surface.scrollHeight > surface.clientHeight;
        surface.scrollTo({ top: surface.scrollHeight });
        const reset = document.querySelector("#reset-sidebar")!.getBoundingClientRect();
        return { scrolls: taller, reached: reset.bottom <= surface.getBoundingClientRect().bottom };
      }, PANEL);
      expect({ scrolls, reached }).toEqual({ scrolls: true, reached: true });
      await shoot("low");
      await press(BUTTON);
    } finally {
      await invoke("e2e_menu", { id: "reset-zoom" });
      await browser.waitUntil(async () => (await browser.execute(() => window.innerHeight)) > LEAST.height / 2);
    }
  });

  it("givenThePanelOpen_whenAHeaderAboveItIsPressed_thenThatSectionFoldsAndThePanelCloses", async () => {
    await openPanel();
    await $("#section-collections").click();
    await expect($("#section-collections")).toHaveAttribute("aria-expanded", "false");
    await expect($(PANEL)).not.toBeExisting();
  });

  it("givenThePanelOpen_whenFocusGoesToAnotherControl_thenItCloses", async () => {
    await openPanel();
    await browser.execute(() => document.querySelector<HTMLElement>("#section-collections")?.focus());
    await expect($(PANEL)).not.toBeExisting();
    await expect($("#section-collections")).toBeFocused();
  });

  onADisplay("givenThePanelOpen_whenTabLeavesIt_thenItCloses", async () => {
    await openPanel();
    await browser.execute((target: string) => document.querySelector<HTMLElement>(target)?.focus(), RESET);
    pressOnTheDisplay("Tab");
    await expect($(PANEL)).not.toBeExisting();
    const next = await browser.execute(() => document.activeElement?.closest("#status-bar") !== null);
    expect(next).toBe(true);
    await expect($(BUTTON)).not.toBeFocused();

    await openPanel();
    pressOnTheDisplay("shift+Tab");
    await expect($(PANEL)).not.toBeExisting();
    await expect($(BUTTON)).toBeFocused();
  });

  it("givenTheSidebarHidden_whenThePaletteCommandRuns_thenTheSidebarAndThePanelShow", async () => {
    await $("#toggle-sidebar").click();
    await expect($(BUTTON)).not.toBeExisting();
    await browser.keys([MOD, "k"]);
    await $("#palette-input").setValue("customize sidebar");
    await $("#palette-rows [data-id='customize-sidebar']").click();
    await expect($("#sidebar")).toBeDisplayed();
    await expect($(PANEL)).toBeDisplayed();
    await expect($(PANEL)).toBeFocused();
  });

  it("givenEveryState_whenPictured_thenBothThemesAreSaved", async function () {
    if (!SCREENSHOT_DIR) this.skip();
    await browser.setWindowSize(PICTURED.width, PICTURED.height);
    try {
      for (const mode of ["light", "dark"] as const) {
        await $("#open-settings").click();
        await $("#settings-tab-appearance").click();
        await pick("#settings-theme", `preman-${mode}`);
        await closeSettings();
        await shoot(`rest-${mode}`);
        await openPanel();
        await shoot(`open-${mode}`);
        await dragOnto("mock", "flows", () => shoot(`drag-${mode}`));
        await $(RESET).click();
        await tick("agents");
        await tick("mock");
        await closePanel();
        await $("#section-collections").click();
        await shoot(`folded-${mode}`);
        await $("#section-collections").click();
        await openPanel();
        await dragOnto("environments", "collections");
        await shoot(`hidden-${mode}`);
        await $(RESET).click();
        await closePanel();
      }
    } finally {
      await closePanel();
    }
  });
});
