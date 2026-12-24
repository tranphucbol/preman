import { execFileSync, spawnSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { expect } from "@wdio/globals";
import { remote } from "webdriverio";

import { APP_PID_ENV, launch, PROFILE_ENV, throwawayProfile, type Launched } from "../launch.js";
import { PREFER_DARK, PREFER_LIGHT, startPortal, type Portal } from "../portal.js";
import { prepare } from "../wdio.conf.js";

// Following the system for real (record 140): the app reads a desktop portal, with nothing standing
// in for the system inside it. `follow-system.e2e.ts` has what a person sees of it.
const DARK = { id: "preman-dark", canvas: "#0e1016", frame: "#20232c", titleBar: "rgb(32,35,44)", mode: "dark" };
const LIGHT = { id: "preman-light", canvas: "#fbfcff", frame: "#e5e7ed", titleBar: "rgb(229,231,237)", mode: "light" };
type Painted = typeof DARK;
// The kept single theme is the light one: whatever fails to read the portal paints light.
const PREFERENCES = { themeId: LIGHT.id, followSystem: true, lightThemeId: LIGHT.id, darkThemeId: DARK.id };
const STATE_VERSION = 1;
const STATE_FILE = "state.json";
const PING = '[role=treeitem][data-node-id$="/Ping.request.yaml"]';
const EDITOR = "[data-editor='json-template'] .cm-editor";
/** In the bar, above its last button. */
const BAR = { fromRight: 12, fromTop: 6 };
const RGB_BYTES = 3;
/** Longer than a change that was announced takes to arrive. */
const QUIET_MS = 1_000;

let portal: Portal;
let profile: string;
let app: Launched;
let browser: WebdriverIO.Browser;
/** The editor's classes while the page is dark: CodeMirror names its light and dark ones itself. */
let darkEditor: string;

function command(name: string, ...args: string[]): string {
  return execFileSync(name, args, { encoding: "utf8", stdio: "pipe" });
}

/** An app's own window. GTK gives an app others, which no window manager puts on a desktop. */
function windowOf(pid: number | undefined): string {
  // `--all`, or a window of any process matches by its name alone.
  const search = ["search", "--all", "--onlyvisible", "--pid", String(pid), "--name", ".*"];
  const windows = command("xdotool", ...search)
    .trim()
    .split("\n");
  const managed = windows.find((id) => {
    try {
      return Number(command("xdotool", "get_desktop_for_window", id)) >= 0;
    } catch {
      return false;
    }
  });
  if (managed === undefined) throw new Error(`${pid} has no window among ${windows.join(", ")}`);
  return managed;
}

function focus(pid: number | undefined): void {
  command("xdotool", "windowactivate", "--sync", windowOf(pid));
}

/** The colour on the display in the bar the page draws. */
function bar(): string {
  // Not xdotool's geometry, which counts the window manager's title bar twice.
  const info = command("xwininfo", "-id", windowOf(app.child.pid));
  const measured = (label: string): number => Number(info.match(new RegExp(`${label}: +(-?\\d+)`))?.[1]);
  const x = measured("Absolute upper-left X") + measured("Width") - BAR.fromRight;
  const y = measured("Absolute upper-left Y") + BAR.fromTop;
  const grab = ["-f", "x11grab", "-draw_mouse", "0", "-video_size", "2x2", "-i", `${process.env.DISPLAY}+${x},${y}`];
  const one = ["-frames:v", "1", "-pix_fmt", "rgb24", "-f", "rawvideo", "-"];
  const result = spawnSync("ffmpeg", ["-loglevel", "error", ...grab, ...one]);
  if (result.status !== 0) throw new Error(`ffmpeg: ${result.stderr?.toString("utf8")}`);
  return `#${result.stdout.subarray(0, RGB_BYTES).toString("hex")}`;
}

async function waitFor(what: string, read: () => string | Promise<string>, wanted: string): Promise<void> {
  let last = "";
  await browser
    .waitUntil(async () => (last = await read()) === wanted, { interval: 200 })
    .catch(() => {
      throw new Error(`${what} is ${last}, not ${wanted}`);
    });
}

async function titleBar(): Promise<string> {
  const held: unknown = await browser.execute(() => {
    const page = window as unknown as { __TAURI__: { core: { invoke: (command: string) => Promise<string> } } };
    return page.__TAURI__.core.invoke("e2e_title_bar_background");
  });
  return String(held);
}

function savedDensity(): string | undefined {
  const state = JSON.parse(readFileSync(join(profile, STATE_FILE), "utf8")) as { preferences: { density?: string } };
  return state.preferences.density;
}

function editor(): Promise<string> {
  return browser.execute((selector: string) => {
    const classes = [...(document.querySelector(selector)?.classList ?? [])];
    return classes.filter((name) => name !== "cm-focused").join(" ");
  }, EDITOR);
}

/** The names of the bar's controls from left to right. */
function controls(): Promise<string> {
  return browser.execute(() =>
    [...document.querySelectorAll("#title-bar button")]
      .sort((one, other) => one.getBoundingClientRect().x - other.getBoundingClientRect().x)
      .map((button) => button.getAttribute("aria-label") ?? button.id)
      .join(),
  );
}

function canvas(): Promise<string> {
  return browser.execute(() => document.documentElement.style.getPropertyValue("--color-canvas").trim());
}

/** The page's tokens, its editor, the bar and the title bar GTK holds, all in one theme. */
async function expectPainted(theme: Painted): Promise<void> {
  await waitFor("the page's canvas", canvas, theme.canvas);
  await waitFor("the editor being dark", async () => String((await editor()) === darkEditor), String(theme === DARK));
  await waitFor("the bar", bar, theme.frame);
  await waitFor("the title bar GTK holds", titleBar, theme.titleBar);
}

const onLinux = process.platform === "linux" ? describe : describe.skip;

onLinux("following the desktop portal", () => {
  before(async () => {
    portal = await startPortal(PREFER_DARK);
    profile = throwawayProfile();
    writeFileSync(join(profile, STATE_FILE), JSON.stringify({ version: STATE_VERSION, preferences: PREFERENCES }));
    app = await launch({ env: { [PROFILE_ENV]: profile, DBUS_SESSION_BUS_ADDRESS: portal.address } });
    browser = await remote({
      hostname: "127.0.0.1",
      port: app.port,
      capabilities: {},
      logLevel: "warn",
      waitforTimeout: 10_000,
    });
    await prepare(browser, app.child.pid);
  });

  after(async () => {
    await browser?.deleteSession().catch(() => undefined);
    await app?.stop();
    portal?.stop();
  });

  it("givenADarkSystem_whenTheAppStarts_thenItWasNeverOnTheLightTheme", async () => {
    await browser.$(PING).click();
    await browser.$(EDITOR).waitForDisplayed();
    const started = await browser.execute(() => {
      const page = window as unknown as {
        __PREMAN_E2E_CANVASES__: string[];
        __PREMAN_BOOT__: { systemMode: string };
      };
      return { canvases: page.__PREMAN_E2E_CANVASES__, mode: page.__PREMAN_BOOT__.systemMode };
    });
    expect(started).toEqual({ canvases: [DARK.canvas], mode: DARK.mode });
    darkEditor = await editor();
    await expectPainted(DARK);
  });

  it("givenTheAppRuns_whenTheDesktopChanges_thenThePageAndTheWindowGoWithItBothWays", async () => {
    await portal.change(PREFER_LIGHT);
    await expectPainted(LIGHT);
    await portal.change(PREFER_DARK);
    await expectPainted(DARK);
  });

  it("givenADarkSystem_whenAPreferenceIsSaved_thenTheWindowStaysDark", async () => {
    await browser.$("#open-settings").click();
    await browser.$("#density-compact").click();
    // The shell paints the window before it writes the file.
    await browser.waitUntil(() => savedDensity() === "compact", { timeoutMsg: "the density was never saved" });
    await browser.$("#close-settings").click();
    await browser.$(EDITOR).waitForDisplayed();
    await expectPainted(DARK);
  });

  it("givenAPortalThatPlacesTheButtons_whenItStartsAndWhenItChanges_thenTheBarFollows", async () => {
    const between = "Menu (F10),workspace-picker,Settings";
    await waitFor("the bar", controls, `Close window,${between},Minimize,Maximize`);
    await portal.placeButtons(["maximize", "minimize"], ["close"]);
    await waitFor("the bar", controls, `Maximize,Minimize,${between},Close window`);
  });

  it("givenAChangeNobodyAnnounced_whenTheWindowGetsTheFocus_thenItIsRead", async () => {
    // The worker's own app takes the focus.
    focus(Number(process.env[APP_PID_ENV]));
    await portal.changeQuietly(PREFER_LIGHT);
    await browser.pause(QUIET_MS);
    expect(await canvas()).toBe(DARK.canvas);
    focus(app.child.pid);
    await expectPainted(LIGHT);
  });

  it("givenEveryReadOfThePortal_whenDone_thenGlibLoggedNothingCritical", () => {
    expect(app.output().filter((line) => line.includes("GLib-CRITICAL"))).toEqual([]);
  });
});
