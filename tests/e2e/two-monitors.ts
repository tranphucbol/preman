import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import { existsSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const CONFIG = join(dirname(fileURLToPath(import.meta.url)), "docker", "two-monitors.conf");
/** Above the displays the box starts for its workers. */
const DISPLAY = ":90";
const SOCKET = "/tmp/.X11-unix/X90";
const LOG = "/tmp/xorg-90.log";
const START_TIMEOUT_MS = 10_000;
const POLL_MS = 100;
/** The first is the primary one; the second stands to its right. */
export const MONITORS = { first: { width: 1280, height: 800 }, second: { width: 1600, height: 1200 } };

function sleep(ms: number): Promise<void> {
  return new Promise((done) => setTimeout(done, ms));
}

/** Starts the display, or says why there is none: a test on it may not pass for want of it. */
async function startDisplay(started: ChildProcess[]): Promise<void> {
  const args = ["-config", CONFIG, "-logfile", LOG, "-noreset", "-novtswitch", "-sharevts"];
  const server = spawn("Xorg", [DISPLAY, ...args], { stdio: "ignore" });
  started.push(server);
  let why = "";
  server.once("error", (error) => (why = error.message));
  server.once("exit", (code) => (why = `Xorg ended with ${code}, see ${LOG}`));
  for (const deadline = Date.now() + START_TIMEOUT_MS; !existsSync(SOCKET); await sleep(POLL_MS)) {
    if (Date.now() > deadline) why ||= `Xorg was not ready within ${START_TIMEOUT_MS} ms, see ${LOG}`;
    if (why) throw new Error(`no display with two monitors (the headless box of record 098 has one): ${why}`);
  }
}

/** Runs `use` with `DISPLAY` naming a display of two monitors, with a window manager of its own. */
export async function onTwoMonitors(use: () => Promise<void>): Promise<void> {
  const before = process.env.DISPLAY;
  const started: ChildProcess[] = [];
  const size = ({ width, height }: { width: number; height: number }): string => `${width}x${height}`;
  try {
    await startDisplay(started);
    process.env.DISPLAY = DISPLAY;
    const { first, second } = MONITORS;
    execFileSync("xrandr", ["--addmode", "DUMMY1", size(second)]);
    execFileSync("xrandr", [
      ...["--output", "DUMMY0", "--primary", "--mode", size(first), "--pos", "0x0"],
      ...["--output", "DUMMY1", "--mode", size(second), "--pos", `${first.width}x0`],
    ]);
    // The second output counts as disconnected until a query probes it, and GDK leaves such a one out.
    const outputs = execFileSync("xrandr", ["--query"], { encoding: "utf8" });
    if (!/^DUMMY1 connected/m.test(outputs)) throw new Error(`no display with two monitors:\n${outputs}`);
    started.push(spawn("openbox", { stdio: "ignore" }));
    await use();
  } finally {
    process.env.DISPLAY = before;
    for (const child of started.reverse()) child.kill();
  }
}
