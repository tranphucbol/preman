import { $, browser, expect } from "@wdio/globals";
import { Key } from "webdriverio";
import { command, focus } from "../display.js";
import { APP_PID_ENV } from "../launch.js";
import { closeAll, closeSettings, invoke, loadSample, MOD, open, waitForTree } from "../support.js";

// The response below the request, or beside it (record 142). The bounds are `model/exchange.rs`'s:
// each pane keeps 360 px beside the other, and a response under 740 px draws its header short.
const FIXTURE_ROW_COUNT = 7;
const HTTP_NODES = 10;
const RESPONSE_NODES = 5;
const ROOMY = { width: 1440, height: 900 };
/** With the sidebar open the exchange has about 700 px here, under two panes of 360. */
const CRAMPED = { width: 900, height: 700 };
/** Beside, the response has under 740 px here wherever the divider was left. */
const HALVED = { width: 1200, height: 800 };
/** MIN_WIDTH and MIN_HEIGHT in window.rs. */
const LEAST = { width: 900, height: 560 };
const PANE_MIN_PX = 360;
const EDGE_SLACK_PX = 2;
const SHARE_SLACK = 0.01;
const KEY_STEP = 0.05;
const DEFAULT_HEIGHT_SHARE = 0.55;
const DEFAULT_WIDTH_SHARE = 0.5;
const SCROLLED_PX = 60;
const GRAB_PX = 3;
const MARK = "caretwashere";
const SWITCH = "#toggle-beside";
const MENU = "[role=menu]";
const WINDOW_BUTTONS = ".window-buttons";
const SYSTEM_TITLE_BAR = "#system-title-bar";
const DIVIDER = "[role=separator][aria-label='Resize the response']";
/** Enough lines for the request's editor to scroll in a whole window's height. */
const LONG_BODY_LINES = 80;
const BODY = "#request-editor [data-editor='json-template'] .cm-content";
const BODY_SCROLLER = "#request-editor [data-editor='json-template'] .cm-scroller";
const RESPONSE_SCROLLER = "#body-viewer .cm-scroller";

type View = "beside" | "below";

interface Panes {
  view: string | null;
  whole: DOMRect;
  sections: DOMRect;
  response: DOMRect;
}

function panes(): Promise<Panes> {
  return browser.execute(() => {
    const box = (selector: string): DOMRect =>
      (document.querySelector(selector)?.getBoundingClientRect().toJSON() ?? {}) as DOMRect;
    return {
      view: document.querySelector("[data-view]")?.getAttribute("data-view") ?? null,
      whole: box("[data-view]"),
      sections: box("#request-sections"),
      response: box("#response-pane"),
    };
  });
}

async function shows(view: View): Promise<void> {
  await expect($("[data-view]")).toHaveAttribute("data-view", view);
}

async function choose(view: View): Promise<void> {
  const pressed = view === "beside" ? "true" : "false";
  if ((await $(SWITCH).getAttribute("aria-pressed")) !== pressed) await $(SWITCH).click();
  await expect($(SWITCH)).toHaveAttribute("aria-pressed", pressed);
}

/** What the request takes of the exchange, along the axis the view divides. */
async function requestShare(): Promise<number> {
  const { view, whole, response } = await panes();
  return view === "beside" ? (response.left - whole.left) / whole.width : (response.top - whole.top) / whole.height;
}

async function shareIs(share: number): Promise<void> {
  await browser.waitUntil(async () => Math.abs((await requestShare()) - share) < SHARE_SLACK, {
    timeoutMsg: `the request never took ${share} of the exchange`,
  });
}

async function press(...keys: string[]): Promise<void> {
  await browser.execute((selector: string) => document.querySelector<HTMLElement>(selector)?.focus(), DIVIDER);
  for (const key of keys) await browser.keys(key);
}

/** Presses 3 px after the line and moves `by`; false when something else is under that point. The
 * driver sends every event to what is under the pointer, so the moves a captured pointer brings
 * the divider are dispatched here. */
function dragDivider(by: number): Promise<boolean> {
  return browser.execute(
    (selector: string, offset: number, distance: number) => {
      const divider = document.querySelector(selector);
      if (!divider) return false;
      const box = divider.getBoundingClientRect();
      const [x, y] = [box.left + offset, box.top + box.height / 2];
      if (document.elementFromPoint(x, y) !== divider) return false;
      const fire = (type: string, clientX: number): boolean =>
        divider.dispatchEvent(new PointerEvent(type, { bubbles: true, cancelable: true, clientX, clientY: y }));
      fire("pointerdown", x);
      fire("pointermove", x + distance);
      fire("pointerup", x + distance);
      return true;
    },
    DIVIDER,
    GRAB_PX,
    by,
  );
}

/** One pointer event on the divider's middle, `x` and `y` away from it. */
async function pointer(type: string, x = 0, y = 0): Promise<void> {
  await browser.execute(
    (selector: string, name: string, dx: number, dy: number) => {
      const divider = document.querySelector(selector);
      if (!divider) return;
      const box = divider.getBoundingClientRect();
      const at = { clientX: box.left + box.width / 2 + dx, clientY: box.top + box.height / 2 + dy };
      divider.dispatchEvent(new PointerEvent(name, { bubbles: true, cancelable: true, ...at }));
    },
    DIVIDER,
    type,
    x,
    y,
  );
}

function scrollTop(selector: string): Promise<number> {
  return browser.execute((name: string) => document.querySelector(name)?.scrollTop ?? -1, selector);
}

async function scrollTo(selector: string, top: number): Promise<void> {
  await browser.execute(
    (name: string, px: number) => document.querySelector(name)?.scrollTo({ top: px }),
    selector,
    top,
  );
  expect(await scrollTop(selector)).toBe(top);
}

/** The keys as a keyboard sends them, through the display: the driver's own never reach the menu. */
function pressOnTheDisplay(keys: string): void {
  focus(Number(process.env[APP_PID_ENV]));
  command("xdotool", "key", "--clearmodifiers", keys);
}

async function eventsSeen(): Promise<number> {
  return Number((await $("#response-pane").getText()).match(/(\d+) events?/)?.[1] ?? 0);
}

async function send(): Promise<void> {
  await $("#request-send").click();
  await expect($("#response-pane[data-status='done']")).toBeDisplayed();
}

describe("the response below or beside the request", () => {
  let original = ROOMY;

  before(async () => {
    await closeSettings();
    await waitForTree(FIXTURE_ROW_COUNT);
    original = await browser.getWindowSize();
    await browser.setWindowSize(ROOMY.width, ROOMY.height);
    await loadSample("http-ws", HTTP_NODES);
    await closeAll();
  });

  afterEach(async () => {
    await browser.setWindowSize(ROOMY.width, ROOMY.height);
    await choose("below");
    await closeAll();
  });

  after(async () => {
    await browser.setWindowSize(original.width, original.height);
    await loadSample("ws", FIXTURE_ROW_COUNT);
    await waitForTree(FIXTURE_ROW_COUNT);
  });

  it("givenANewProfile_whenARequestOpens_thenTheResponseIsBelowIt", async () => {
    await open("Login");
    await shows("below");
    await expect($(SWITCH)).toHaveAttribute("aria-pressed", "false");
    await expect($(SWITCH)).toHaveAttribute(
      "aria-label",
      expect.stringContaining("Show the response beside the request"),
    );
    const { sections, response } = await panes();
    expect(response.top).toBeGreaterThanOrEqual(sections.bottom);
    expect(Math.abs(response.left - sections.left)).toBeLessThan(EDGE_SLACK_PX);
    await shareIs(DEFAULT_HEIGHT_SHARE);
  });

  it("givenARequest_whenTheSwitchIsPressed_thenTheResponseStandsBesideIt", async () => {
    await open("Login");
    await choose("beside");
    await shows("beside");
    await expect($(SWITCH)).toHaveAttribute(
      "aria-label",
      expect.stringContaining("Show the response below the request"),
    );
    await expect($(DIVIDER)).toHaveAttribute("aria-orientation", "vertical");
    const { whole, sections, response } = await panes();
    expect(response.left).toBeGreaterThanOrEqual(sections.right);
    expect(Math.abs(response.top - sections.top)).toBeLessThan(EDGE_SLACK_PX);
    expect(Math.abs(response.bottom - whole.bottom)).toBeLessThan(EDGE_SLACK_PX);
    // The address and Send keep the whole width.
    const head = await $("#request-head").getSize("width");
    expect(Math.abs(head - whole.width)).toBeLessThan(EDGE_SLACK_PX);
    await expect($("#status-beside")).toHaveText("");
  });

  it("givenAnEditedBody_whenTheViewChanges_thenTextCaretAndFocusStay", async () => {
    await open("Login");
    await $(BODY).click();
    await browser.keys([MOD, Key.Home]);
    await browser.keys(Key.ArrowRight);
    await browser.keys(MARK);
    await browser.execute((selector: string) => {
      const editor = document.querySelector<HTMLElement>(selector);
      const seen = window as unknown as { kept: Element | null; blurs: number };
      seen.kept = editor;
      seen.blurs = 0;
      editor?.addEventListener("blur", () => (seen.blurs += 1));
    }, BODY);

    // The menu's line, since a click on the switch takes the focus as a click on any button does.
    for (const view of ["beside", "below", "beside"] as const) {
      await invoke("e2e_menu", { id: "toggle-beside" });
      await shows(view);
    }
    const after = await browser.execute((selector: string) => {
      const editor = document.querySelector(selector);
      const seen = window as unknown as { kept: Element | null; blurs: number };
      return { same: editor === seen.kept, focused: document.activeElement === editor, blurs: seen.blurs };
    }, BODY);
    expect(after).toEqual({ same: true, focused: true, blurs: 0 });
    // What is typed next lands where the caret was left.
    await browser.keys("!");
    await expect($(BODY)).toHaveText(expect.stringContaining(`{${MARK}!`));
  });

  it("givenAScrolledRequestBody_whenTheViewChanges_thenItStaysWhereItWas", async () => {
    await open("Login");
    await $(BODY).click();
    await browser.keys(Array.from({ length: LONG_BODY_LINES }, () => Key.Enter));
    await scrollTo(BODY_SCROLLER, SCROLLED_PX);
    for (const view of ["beside", "below"] as const) {
      await choose(view);
      await shows(view);
      expect(await scrollTop(BODY_SCROLLER)).toBe(SCROLLED_PX);
    }
  });

  it("givenBesideWithoutRoom_whenTheWindowGrows_thenItReturnsByItself", async () => {
    await open("Login");
    await choose("beside");
    await shows("beside");
    await browser.setWindowSize(CRAMPED.width, CRAMPED.height);
    await shows("below");
    // The choice stands, and the window says why it does not show.
    await expect($(SWITCH)).toHaveAttribute("aria-pressed", "true");
    await expect($(SWITCH)).toHaveAttribute(
      "aria-label",
      expect.stringContaining("Beside the request when there is room"),
    );
    await expect($("#status-beside")).toHaveText("Too narrow to show beside");
    await expect($("#status-beside")).toHaveAttribute("role", "status");
    await closeAll();
    await expect($("#status-beside")).toHaveText("");
    await open("Login");
    await browser.setWindowSize(ROOMY.width, ROOMY.height);
    await shows("beside");
    await expect($("#status-beside")).toHaveText("");
  });

  it("givenBeside_whenTheCommandColumnLeavesNoRoom_thenItShowsBelowUntilThatCloses", async () => {
    await browser.setWindowSize(HALVED.width, HALVED.height);
    await open("Login");
    await choose("beside");
    await shows("beside");
    await $("#request-command").click();
    await expect($("#command-pane")).toBeDisplayed();
    await shows("below");
    await $("#request-command").click();
    await shows("beside");
  });

  it("givenTheDivider_whenArrowsHomeAndEndArePressed_thenItMovesWithinItsLimits", async () => {
    await open("Login");
    await choose("beside");
    await shareIs(DEFAULT_WIDTH_SHARE);
    await press(Key.ArrowRight);
    await shareIs(DEFAULT_WIDTH_SHARE + KEY_STEP);
    await press(Key.End);
    await browser.waitUntil(async () => Math.abs((await panes()).response.width - PANE_MIN_PX) < EDGE_SLACK_PX, {
      timeoutMsg: "End never left the response its least width",
    });
    await press(Key.Home);
    await browser.waitUntil(async () => Math.abs((await panes()).sections.width - PANE_MIN_PX) < EDGE_SLACK_PX, {
      timeoutMsg: "Home never left the request its least width",
    });
  });

  it("givenBothViewsResized_whenSwitching_thenEachKeepsItsOwnShare", async () => {
    await open("Login");
    await press(Key.ArrowUp);
    await shareIs(DEFAULT_HEIGHT_SHARE - KEY_STEP);
    await choose("beside");
    const width = await requestShare();
    await press(Key.ArrowRight, Key.ArrowRight);
    await shareIs(width + 2 * KEY_STEP);
    await choose("below");
    await shareIs(DEFAULT_HEIGHT_SHARE - KEY_STEP);
    await choose("beside");
    await shareIs(width + 2 * KEY_STEP);
    await press(Key.ArrowLeft, Key.ArrowLeft);
    await choose("below");
    await press(Key.ArrowDown);
    await shareIs(DEFAULT_HEIGHT_SHARE);
  });

  it("givenTheDivider_whenDraggedFromJustBesideTheLine_thenItFollowsThePointer", async () => {
    await open("Login");
    await choose("beside");
    const start = await requestShare();
    const { whole } = await panes();
    const moved = 80;
    for (const [by, share] of [
      [moved, start + moved / whole.width],
      [-moved, start],
    ] as const) {
      expect(await dragDivider(by)).toBe(true);
      await shareIs(share);
    }
  });

  it("givenADragUnderWay_whenTheViewChanges_thenItEndsAndNeitherShareJumps", async () => {
    await open("Login");
    const height = await requestShare();
    await choose("beside");
    const width = await requestShare();
    await pointer("pointerdown");
    await expect($(DIVIDER)).toHaveAttribute("data-separator", "active");
    await invoke("e2e_menu", { id: "toggle-beside" });
    await shows("below");
    for (const away of [-200, -300]) await pointer("pointermove", 0, away);
    await expect($(DIVIDER)).toHaveAttribute("data-separator", "inactive");
    await pointer("pointerup", 0, -300);
    await shareIs(height);
    await choose("beside");
    await shareIs(width);
  });

  it("givenBeside_whenChangingTabs_thenTheOtherTabNeverStandsBelowFirst", async () => {
    await open("Login", "Profile");
    await choose("beside");
    await browser.execute(() => {
      const seen = window as unknown as { views: (string | null)[]; watching: MutationObserver };
      seen.views = [];
      seen.watching = new MutationObserver((records) => {
        for (const record of records) {
          if (record.type === "attributes") seen.views.push(record.oldValue);
        }
        seen.views.push(document.querySelector("[data-view]")?.getAttribute("data-view") ?? null);
      });
      seen.watching.observe(document.body, {
        subtree: true,
        childList: true,
        attributeFilter: ["data-view"],
        attributeOldValue: true,
      });
    });
    for (const name of ["Login", "Profile"]) await open(name);
    const views = await browser.execute(() => {
      const seen = window as unknown as { views: (string | null)[]; watching: MutationObserver };
      seen.watching.disconnect();
      return seen.views;
    });
    expect(views).toContain("beside");
    expect(views).not.toContain("below");
  });

  it("givenBeside_whenATabNotReadYetOpens_thenTheResponseStaysAtItsHeight", async () => {
    await open("Login");
    await choose("beside");
    await shows("beside");
    const { response } = await panes();
    // Read at every change of the page rather than at every frame: the file may be read within one.
    await browser.execute(() => {
      const seen = window as unknown as { tops: number[]; loading: boolean; watching: MutationObserver };
      seen.tops = [];
      seen.loading = false;
      seen.watching = new MutationObserver(() => {
        const pane = document.querySelector("#response-pane");
        if (pane) seen.tops.push(pane.getBoundingClientRect().top);
        if (pane && !document.querySelector("#request-editor")) seen.loading = true;
      });
      seen.watching.observe(document.body, { subtree: true, childList: true, attributes: true });
    });
    await open("Profile");
    await expect($("#request-editor[data-node$='/Profile.request.yaml']")).toBeDisplayed();
    const seen = await browser.execute(() => {
      const { tops, loading, watching } = window as unknown as {
        tops: number[];
        loading: boolean;
        watching: MutationObserver;
      };
      watching.disconnect();
      return { tops: [...new Set(tops)], loading };
    });
    expect(seen.loading).toBe(true);
    expect(seen.tops.filter((top) => Math.abs(top - response.top) >= EDGE_SLACK_PX)).toEqual([]);
  });

  it("givenTheMenuLineAndThePalette_whenChosen_thenTheViewChangesOnce", async () => {
    await open("Login");
    await invoke("e2e_menu", { id: "toggle-beside" });
    await shows("beside");
    await browser.keys([MOD, "k"]);
    await $("#palette-input").setValue("response beside");
    await $("#palette-rows [data-id='beside']").click();
    await shows("below");
  });
});

/** Every edge of both panes and of the open menus is inside the window, and no pane is a sliver. */
async function nothingIsCut(): Promise<void> {
  const cut = await browser.execute((menus: string) => {
    const parts = ["#title-bar", "footer", "#request-sections", "#response-pane", menus];
    return parts.flatMap((selector) =>
      [...document.querySelectorAll(selector)]
        .map((element) => element.getBoundingClientRect())
        .filter((box) => box.left < 0 || box.top < 0 || box.right > innerWidth || box.bottom > innerHeight)
        .map((box) => `${selector} ${JSON.stringify(box)} in ${innerWidth}x${innerHeight}`),
    );
  }, MENU);
  expect(cut).toEqual([]);
}

/** A line of the menu that opened first or second. */
function menuLine(menu: number, label: string): ReturnType<typeof $> {
  return $(`(//*[@role='menu'])[${menu + 1}]//*[@role='menuitem'][starts-with(normalize-space(.), '${label}')]`);
}

// Only the headless box has a display of its own to type on (record 098), and only Linux has the
// page's own menu and the choice of title bar (record 141).
(process.platform === "linux" ? describe : describe.skip)("the view in a Linux window", () => {
  before(async () => {
    await closeSettings();
    await waitForTree(FIXTURE_ROW_COUNT);
    await browser.setWindowSize(ROOMY.width, ROOMY.height);
    await open("Echo");
  });

  after(async () => {
    await browser.setWindowSize(ROOMY.width, ROOMY.height);
    await choose("below");
    await closeAll();
  });

  it("givenARequest_whenTheShortcutIsPressed_thenTheViewChangesOnceEachTime", async () => {
    await expect($(SWITCH)).toHaveAttribute("aria-label", "Show the response beside the request (Ctrl+J)");
    for (const view of ["beside", "below"] as const) {
      pressOnTheDisplay("ctrl+j");
      await shows(view);
    }
  });

  it("givenTheSmallestWindow_whenTheMenusLineIsPicked_thenTheViewChangesAndTheCaretStays", async () => {
    await browser.setWindowSize(LEAST.width, LEAST.height);
    await $("#toggle-sidebar").click();
    try {
      await $(BODY).click();
      for (const view of ["beside", "below"] as const) {
        await $("#app-menu").click();
        await menuLine(0, "View").click();
        const line = menuLine(1, "Toggle Response Beside Request");
        await expect(line).toHaveText(expect.stringContaining("Ctrl+J"));
        await nothingIsCut();
        await line.click();
        await shows(view);
        await expect($(MENU)).not.toBeExisting();
        await nothingIsCut();
        await expect($(BODY)).toBeFocused();
      }
    } finally {
      await $("#toggle-sidebar").click();
    }
  });

  it("givenTheSystemTitleBar_whenItIsTurnedOnAndOff_thenTheViewStaysAndTheShortcutWorks", async () => {
    await browser.setWindowSize(HALVED.width, HALVED.height);
    await choose("beside");
    for (const on of [true, false]) {
      await $("#open-settings").click();
      await $("#settings-tab-appearance").click();
      await $(SYSTEM_TITLE_BAR).scrollIntoView({ block: "center" });
      await $(SYSTEM_TITLE_BAR).click();
      // The window's buttons are the system's while its title bar is on.
      await $(WINDOW_BUTTONS).waitForExist({ reverse: on });
      await closeSettings();
      await shows("beside");
      await nothingIsCut();
      const { sections, response } = await panes();
      expect(Math.min(sections.width, response.width)).toBeGreaterThanOrEqual(PANE_MIN_PX - EDGE_SLACK_PX);
      for (const view of ["below", "beside"] as const) {
        pressOnTheDisplay("ctrl+j");
        await shows(view);
        await nothingIsCut();
      }
    }
  });
});

describe("a response with little width", () => {
  before(async () => {
    await closeSettings();
    await waitForTree(FIXTURE_ROW_COUNT);
    await browser.setWindowSize(ROOMY.width, ROOMY.height);
    await loadSample("responses", RESPONSE_NODES);
    await closeAll();
  });

  afterEach(async () => {
    await browser.setWindowSize(ROOMY.width, ROOMY.height);
    await choose("below");
    await closeAll();
  });

  after(async () => {
    await loadSample("ws", FIXTURE_ROW_COUNT);
    await waitForTree(FIXTURE_ROW_COUNT);
  });

  it("givenAScrolledBody_whenTheViewChanges_thenItStaysWhereItWas", async () => {
    await open("Large Body");
    await send();
    await expect($("#body-viewer .cm-line")).toBeDisplayed();
    await scrollTo(RESPONSE_SCROLLER, SCROLLED_PX);
    for (const view of ["beside", "below"] as const) {
      await choose(view);
      await shows(view);
      expect(await scrollTop(RESPONSE_SCROLLER)).toBe(SCROLLED_PX);
    }
  });

  it("givenAWideResponse_whenItBecomesNarrow_thenItsHeaderKeepsEveryActionByName", async () => {
    await open("Created");
    await send();
    const save = $("#response-save-example");
    await expect(save).toHaveText("Save as example");
    await expect($("#response-size")).toBeDisplayed();
    const size = await $("#response-size").getText();

    // Both ways a pane gets narrow: beside the request, and below it in a small window.
    for (const narrow of [
      async () => {
        await browser.setWindowSize(HALVED.width, HALVED.height);
        await choose("beside");
      },
      async () => {
        await choose("below");
        await browser.setWindowSize(CRAMPED.width, CRAMPED.height);
      },
    ]) {
      await narrow();
      await expect($("#response-size")).not.toBeExisting();
      await expect($("#response-summary")).toHaveAttribute("title", size);
      await expect(save).toHaveText("");
      await expect(save).toHaveAttribute("aria-label", "Save as example");
      await expect($("#response-tab-timeline")).toBeDisplayed();
    }
    await browser.setWindowSize(ROOMY.width, ROOMY.height);
    await expect(save).toHaveText("Save as example");
    await expect($("#response-size")).toHaveText(size);
  });

  it("givenARunningRequestBeside_whenItsBarMoves_thenItStaysInItsPane", async () => {
    await open("Event Stream");
    await choose("beside");
    await $("#request-send").click();
    await expect($(".inflight-bar")).toBeExisting();
    // The bar travels from left of its pane to right of it; the cell cuts it at both edges.
    const clip = await browser.execute(() => {
      const cell = document.querySelector("#response-pane")?.parentElement;
      return cell ? getComputedStyle(cell).overflowX : "";
    });
    expect(clip).toBe("clip");
    await $("#request-cancel").click();
  });

  it("givenAStreamStillReceiving_whenTheViewChanges_thenItGoesOn", async () => {
    await open("Event Stream");
    await $("#request-send").click();
    for (const view of ["beside", "below"] as const) {
      await browser.waitUntil(async () => (await eventsSeen()) > 0, { timeoutMsg: "no event ever came" });
      await choose(view);
      await shows(view);
      const before = await eventsSeen();
      expect(before).toBeGreaterThan(0);
      await browser.waitUntil(async () => (await eventsSeen()) > before, {
        timeoutMsg: `no event came once the response was ${view}`,
      });
      await expect($("#request-cancel")).toBeDisplayed();
    }
    await $("#request-cancel").click();
  });

  it("givenAnEventStreamBeside_whenItRuns_thenItsCountIsLeftToTheToolbarUnderIt", async () => {
    await browser.setWindowSize(HALVED.width, HALVED.height);
    await choose("beside");
    await open("Event Stream");
    await $("#request-send").click();
    const summary = $("#response-summary");
    await expect(summary).toHaveAttribute("title", expect.stringMatching(/events?, /));
    await expect(summary).not.toHaveText(expect.stringMatching(/event/));
    await expect($("#response-pane")).toHaveText(expect.stringMatching(/\d events?/));
    await $("#request-cancel").click();
  });
});
