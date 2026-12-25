import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";

import { $, browser, expect } from "@wdio/globals";

import { APP_PID_ENV, BINARY, freePort, PORT_ENV, PROFILE_ENV, throwawayProfile } from "../launch.js";
import { waitForTree } from "../support.js";

// The bar is drawn by the page, so a page that crashed or hangs must not take the window's buttons
// with it (record 141). Everything is asked from outside the page, which cannot answer here.
const FIXTURE_ROW_COUNT = 7;
const WINDOW_NAME = "^preman$";
const PAGE_PROCESS = "WebKitWebProces";
const BUTTONS = "#title-bar .window-buttons";
/** The shell gives the page three seconds to answer. */
const NOTICED_MS = 15_000;
/** Short against the time a page takes to paint. */
const POLL_MS = 5;
const STARTED_MS = 30_000;
const PLACED = { x: 500, y: 250, width: 1100, height: 700 };

/** The app the questions below are about. */
let app = Number(process.env[APP_PID_ENV]);

function run(command: string, ...args: string[]): string {
  return execFileSync(command, args, { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] }).trim();
}

/** The window as the desktop has it now: a switch of title bars makes a new one. */
function windowId(): string {
  try {
    return (
      run("xdotool", "search", "--all", "--onlyvisible", "--pid", String(app), "--name", WINDOW_NAME)
        .split("\n")
        .at(-1) ?? ""
    );
  } catch {
    return "";
  }
}

/** How far the desktop's frame reaches out of the window; null while there is no window. */
function desktopFrame(): { left: number; top: number } | null {
  const id = windowId();
  if (!id) return null;
  const extents = /= (\d+), \d+, (\d+), \d+/.exec(run("xprop", "-id", id, "_NET_FRAME_EXTENTS"));
  return extents && { left: Number(extents[1]), top: Number(extents[2]) };
}

/** Where the window is, its desktop's frame included. */
function framePlace(): { x: number; y: number } {
  const { left, top } = desktopFrame() ?? { left: NaN, top: NaN };
  const facts = run("xwininfo", "-id", windowId());
  const at = (axis: string): number => Number(new RegExp(`Absolute upper-left ${axis}:\\s+(-?\\d+)`).exec(facts)?.[1]);
  return { x: at("X") - left, y: at("Y") - top };
}

async function waitForDesktopBar(shown: boolean): Promise<void> {
  await browser.waitUntil(
    () => {
      const frame = desktopFrame();
      return frame !== null && frame.top > 0 === shown;
    },
    { timeout: NOTICED_MS, timeoutMsg: `the desktop's title bar never ${shown ? "came" : "went"}` },
  );
}

/** The process that runs this app's page, if there is one: other apps under test have their own. */
function findPageProcess(): number | undefined {
  const processes = readdirSync("/proc")
    .filter((name) => /^\d+$/.test(name))
    .flatMap((pid) => {
      try {
        const [, name, state, parent] = /\((.*)\) (\S) (\d+)/.exec(readFileSync(`/proc/${pid}/stat`, "utf8")) ?? [];
        return [{ pid, name, state, parent }];
      } catch {
        return [];
      }
    });
  const under = (pid: string): boolean =>
    pid === String(app) || processes.some((process) => process.pid === pid && under(process.parent));
  const page = processes.find(({ name, state, pid }) => name === PAGE_PROCESS && state !== "Z" && under(pid));
  return page && Number(page.pid);
}

function pageProcess(): number {
  const page = findPageProcess();
  if (page === undefined) throw new Error("this app has no page process");
  return page;
}

function loadAgain(): void {
  run("xdotool", "windowactivate", "--sync", windowId());
  run("xdotool", "key", "--clearmodifiers", "ctrl+r");
}

const linux = process.platform === "linux" ? describe : describe.skip;

linux("a Linux window whose page is lost", () => {
  before(async () => {
    await waitForTree(FIXTURE_ROW_COUNT);
    await expect($(BUTTONS)).toBeDisplayed();
    await waitForDesktopBar(false);
  });

  it("givenAPageThatHangs_whenItIsPressed_thenTheDesktopsTitleBarStandsInUntilItAnswers", async () => {
    const page = pageProcess();
    process.kill(page, "SIGSTOP");
    try {
      run("xdotool", "mousemove", "--window", windowId(), "600", "500", "click", "1");
      await waitForDesktopBar(true);
    } finally {
      process.kill(page, "SIGCONT");
    }
    await waitForDesktopBar(false);
    await expect($(BUTTONS)).toBeDisplayed();
  });

  it("givenAPageThatNeverAnswersAgain_whenItIsLoadedAgain_thenANewOneTakesItsPlace", async () => {
    const page = pageProcess();
    process.kill(page, "SIGSTOP");
    run("xdotool", "mousemove", "--window", windowId(), "600", "500", "click", "1");
    await waitForDesktopBar(true);
    loadAgain();
    await waitForDesktopBar(false);
    await waitForTree(FIXTURE_ROW_COUNT);
    expect(pageProcess()).not.toBe(page);
  });

  it("givenAPageThatCrashed_whenItIsLoadedAgain_thenTheDesktopsTitleBarStandsInUntilThen", async () => {
    process.kill(pageProcess(), "SIGKILL");
    await waitForDesktopBar(true);
    loadAgain();
    await waitForDesktopBar(false);
    await waitForTree(FIXTURE_ROW_COUNT);
    await expect($(BUTTONS)).toBeDisplayed();
  });

  describe("before it has painted", () => {
    const first = app;
    let started: ChildProcess;
    let page: number;

    beforeEach(async () => {
      const profile = throwawayProfile();
      writeFileSync(join(profile, "state.json"), JSON.stringify({ version: 1, window: PLACED }));
      started = spawn(BINARY, [], {
        env: { ...process.env, [PROFILE_ENV]: profile, [PORT_ENV]: String(await freePort()) },
        stdio: "ignore",
      });
      app = Number(started.pid);
      const deadline = Date.now() + STARTED_MS;
      while (findPageProcess() === undefined && Date.now() < deadline) await sleep(POLL_MS);
      page = pageProcess();
      process.kill(page, "SIGSTOP");
      await waitForDesktopBar(true);
    });

    afterEach(() => {
      started.kill("SIGKILL");
      app = first;
    });

    it("givenAPageThatIsLate_whenTheWindowOpensWithoutIt_thenItIsWhereTheUserLeftIt", async () => {
      expect(framePlace()).toEqual({ x: PLACED.x, y: PLACED.y });
      process.kill(page, "SIGCONT");
      await waitForDesktopBar(false);
    });

    it("givenAPageThatStopped_whenItIsLoadedAgain_thenANewOneTakesItsPlace", async () => {
      loadAgain();
      // Only a page that has painted takes the desktop's title bar away.
      await waitForDesktopBar(false);
      expect(pageProcess()).not.toBe(page);
    });
  });
});
