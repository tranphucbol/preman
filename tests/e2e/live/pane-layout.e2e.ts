import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { expect } from "@wdio/globals";
import { Key, remote } from "webdriverio";

import { launch, PROFILE_ENV, throwawayProfile, type Launched } from "../launch.js";
import { prepare } from "../wdio.conf.js";
import { SHARED_ROOT_ENV, sharedProtoRoot, WORKSPACE_ENV, workspaceCopy } from "../wdio.live.conf.js";

// What the layout file keeps of the two views (record 142) and of the sidebar's sections (record 150),
// each test with apps of its own on one profile, as live/lifecycle.e2e.ts does.
const STATE_FILE = "state.json";
const FIXTURE_ROW_COUNT = 7;
const ECHO_ID = "postman/collections/payment/Echo.request.yaml";
const ROW_SELECTOR = "[role=treeitem]";
const SWITCH = "#toggle-beside";
const DIVIDER = "[role=separator][aria-label='Resize the response']";
const ROOMY = { x: 40, y: 40, width: 1440, height: 900 };
const PERSIST_TIMEOUT_MS = 5_000;
const EXIT_TIMEOUT_MS = 10_000;
const EXIT_POLL_MS = 50;
const SHARE_SLACK = 0.01;
/** The defaults, one keyboard step of 5% up and one to the right. */
const RAISED_HEIGHT = 0.5;
const WIDENED_WIDTH = 0.55;

type Browser = WebdriverIO.Browser;
type Layout = Record<string, unknown>;

interface App {
  launched: Launched;
  browser: Browser;
}

const running: App[] = [];

async function start(env: Record<string, string | undefined>): Promise<App> {
  const launched = await launch({
    env: { [WORKSPACE_ENV]: undefined, [SHARED_ROOT_ENV]: sharedProtoRoot(), ...env },
  });
  const browser = await remote({
    hostname: "127.0.0.1",
    port: launched.port,
    capabilities: {},
    logLevel: "warn",
    waitforTimeout: 10_000,
  });
  await prepare(browser, launched.child.pid);
  const app = { launched, browser };
  running.push(app);
  await browser.waitUntil(async () => (await browser.$$(ROW_SELECTOR).length) === FIXTURE_ROW_COUNT, {
    timeoutMsg: `the tree never showed ${FIXTURE_ROW_COUNT} rows`,
  });
  return app;
}

function invoke(browser: Browser, command: string, args: Record<string, unknown> = {}): Promise<void> {
  // Not awaited in the page: quitting ends the app before its webdriver server answers.
  return browser.execute(
    (name: string, payload: Record<string, unknown>) => {
      void (
        window as unknown as { __TAURI_INTERNALS__: { invoke: (c: string, a: unknown) => Promise<unknown> } }
      ).__TAURI_INTERNALS__.invoke(name, payload);
    },
    command,
    args,
  );
}

async function quit(app: App): Promise<void> {
  await invoke(app.browser, "e2e_quit").catch(() => undefined);
  await app.browser.deleteSession().catch(() => undefined);
  const deadline = Date.now() + EXIT_TIMEOUT_MS;
  while (app.launched.child.exitCode === null && Date.now() < deadline)
    await new Promise((done) => setTimeout(done, EXIT_POLL_MS));
  expect(app.launched.child.exitCode).toBe(0);
  running.splice(running.indexOf(app), 1);
}

function readState(profile: string): Record<string, unknown> {
  return JSON.parse(readFileSync(join(profile, STATE_FILE), "utf8")) as Record<string, unknown>;
}

/** The session is written on a slower clock than the layout, and a relaunch without it opens no tab. */
function savedTabs(profile: string, root: string): string[] {
  const workspaces = (readState(profile).workspaces ?? []) as { root: string; tabs?: { nodeId: string }[] }[];
  return workspaces.find((entry) => entry.root === root)?.tabs?.map((tab) => tab.nodeId) ?? [];
}

function near(value: unknown, share: number): boolean {
  return typeof value === "number" && Math.abs(value - share) < SHARE_SLACK;
}

async function openEcho(browser: Browser): Promise<void> {
  await browser.$(`${ROW_SELECTOR}[data-node-id="${ECHO_ID}"]`).click();
  await expect(browser.$("#request-editor")).toHaveAttribute("data-node", ECHO_ID);
}

async function shows(browser: Browser, view: "beside" | "below"): Promise<void> {
  await expect(browser.$("[data-view]")).toHaveAttribute("data-view", view);
}

async function nudge(browser: Browser, key: string): Promise<void> {
  await browser.execute((selector: string) => document.querySelector<HTMLElement>(selector)?.focus(), DIVIDER);
  await browser.keys(key);
}

async function requestShare(browser: Browser): Promise<number> {
  return browser.execute(() => {
    const whole = document.querySelector("[data-view]")?.getBoundingClientRect();
    const response = document.querySelector("#response-pane")?.getBoundingClientRect();
    if (!whole || !response) return -1;
    return document.querySelector("[data-view='beside']")
      ? (response.left - whole.left) / whole.width
      : (response.top - whole.top) / whole.height;
  });
}

function shownSections(browser: Browser): Promise<string[]> {
  return browser.execute(() =>
    [...document.querySelectorAll("#sidebar section[id^='sidebar-']")].map((each) => each.id.slice("sidebar-".length)),
  );
}

async function stopAll(): Promise<void> {
  for (const app of running.splice(0)) {
    await app.browser.deleteSession().catch(() => undefined);
    await app.launched.stop();
  }
}

describe("what the layout file keeps of the two views", () => {
  afterEach(stopAll);

  it("givenBesideAndBothSharesMoved_whenQuitAndRelaunched_thenAllThreeComeBack", async () => {
    const profile = throwawayProfile();
    const workspace = workspaceCopy();
    const first = await start({ [PROFILE_ENV]: profile, [WORKSPACE_ENV]: workspace });
    await invoke(first.browser, "e2e_set_bounds", ROOMY);
    await openEcho(first.browser);
    await shows(first.browser, "below");
    await nudge(first.browser, Key.ArrowUp);
    await first.browser.$(SWITCH).click();
    await shows(first.browser, "beside");
    await nudge(first.browser, Key.ArrowRight);
    await first.browser.waitUntil(
      () => {
        const layout = readState(profile).layout as Layout | undefined;
        return (
          savedTabs(profile, workspace).includes(ECHO_ID) &&
          layout?.beside === true &&
          near(layout.request, RAISED_HEIGHT) &&
          near(layout.requestWidth, WIDENED_WIDTH)
        );
      },
      {
        timeout: PERSIST_TIMEOUT_MS,
        timeoutMsg: `the layout and the tab were never written: ${JSON.stringify(readState(profile))}`,
      },
    );
    await quit(first);

    const { browser } = await start({ [PROFILE_ENV]: profile });
    await shows(browser, "beside");
    await expect(browser.$(SWITCH)).toHaveAttribute("aria-pressed", "true");
    expect(near(await requestShare(browser), WIDENED_WIDTH)).toBe(true);
    await browser.$(SWITCH).click();
    await shows(browser, "below");
    expect(near(await requestShare(browser), RAISED_HEIGHT)).toBe(true);
  });

  it("givenALayoutAnOlderPremanWrote_whenLaunched_thenItsSharesHoldAndTheResponseIsBelow", async () => {
    const profile = throwawayProfile();
    const height = 0.4;
    const older = { sidebar: 0.25, sidebarOpen: true, console: 0.3, request: height, command: 0.33, runner: 0.38 };
    writeFileSync(join(profile, STATE_FILE), JSON.stringify({ version: 1, layout: older }));
    const { browser } = await start({ [PROFILE_ENV]: profile, [WORKSPACE_ENV]: workspaceCopy() });
    await openEcho(browser);
    await shows(browser, "below");
    await expect(browser.$(SWITCH)).toHaveAttribute("aria-pressed", "false");
    expect(near(await requestShare(browser), height)).toBe(true);
    expect(near(Number(await browser.$("#sidebar").getAttribute("data-share")), older.sidebar)).toBe(true);
  });
});

describe("what the layout file keeps of the sidebar's sections", () => {
  afterEach(stopAll);

  it("givenAChoice_whenTheAppRestarts_thenTheSidebarIsTheSame", async () => {
    const profile = throwawayProfile();
    const first = await start({ [PROFILE_ENV]: profile, [WORKSPACE_ENV]: workspaceCopy() });
    await first.browser.$("#customize-sidebar").click();
    await first.browser.$("#customize-panel [data-section='agents'] label").click();
    await first.browser.execute(() => document.querySelector<HTMLElement>("#move-environments")?.focus());
    await first.browser.keys(Key.ArrowUp);
    await first.browser.keys(Key.ArrowUp);
    const order = ["environments", "collections", "flows", "connections", "mock"];
    await first.browser.waitUntil(async () => (await shownSections(first.browser)).join() === order.join(), {
      timeoutMsg: "the sidebar never took the order",
    });
    await first.browser.waitUntil(
      () => {
        const layout = readState(profile).layout as Layout | undefined;
        return (
          JSON.stringify(layout?.sidebarHidden) === '["agents"]' && String(layout?.sidebarOrder).startsWith("environm")
        );
      },
      {
        timeout: PERSIST_TIMEOUT_MS,
        timeoutMsg: `the choice was never written: ${JSON.stringify(readState(profile))}`,
      },
    );
    await quit(first);

    const { browser } = await start({ [PROFILE_ENV]: profile });
    expect(await shownSections(browser)).toEqual(order);
    await expect(browser.$("#customize-panel")).not.toBeExisting();
  });

  it("givenAStoredChoiceThatIsDamaged_whenLaunched_thenTheSidebarShowsAndTheRestOfTheLayoutHolds", async () => {
    const width = 0.3;
    const standard = ["collections", "flows", "environments", "connections", "agents", "mock"];
    const damaged: { stored: Layout; shown: string[] }[] = [
      { stored: { sidebarOrder: 7, sidebarHidden: { agents: true } }, shown: standard },
      { stored: { sidebarOrder: null, sidebarHidden: standard }, shown: ["collections"] },
      {
        stored: { sidebarOrder: ["later", 3, "mock", "mock"], sidebarHidden: ["later", null, "flows"] },
        shown: ["collections", "environments", "connections", "agents", "mock"],
      },
    ];
    for (const { stored, shown } of damaged) {
      const profile = throwawayProfile();
      const layout = { sidebar: width, sidebarOpen: true, ...stored };
      writeFileSync(join(profile, STATE_FILE), JSON.stringify({ version: 1, layout }));
      const { browser } = await start({ [PROFILE_ENV]: profile, [WORKSPACE_ENV]: workspaceCopy() });
      expect([...(await shownSections(browser))].sort()).toEqual([...shown].sort());
      expect(near(Number(await browser.$("#sidebar").getAttribute("data-share")), width)).toBe(true);
      await stopAll();
    }
  });
});
