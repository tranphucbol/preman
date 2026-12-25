// A desktop portal for one spec, on a session bus of its own: `apps/desktop/examples/fake_portal`,
// which `cargo xtask e2e build` builds on Linux. On the box's shared bus every app would see it.
import { spawn, type ChildProcess, type ChildProcessByStdio } from "node:child_process";
import { dirname, resolve } from "node:path";
import { createInterface } from "node:readline";
import type { Readable, Writable } from "node:stream";
import { fileURLToPath } from "node:url";

const HERE = dirname(fileURLToPath(import.meta.url));
const FAKE_BINARY = resolve(HERE, "..", "..", "target", "debug", "examples", "fake_portal");
const ANSWER_TIMEOUT_MS = 10_000;

/** The portal's `color-scheme`. */
export const NO_PREFERENCE = 0;
export const PREFER_DARK = 1;
export const PREFER_LIGHT = 2;

export interface Portal {
  /** The bus it is on, for the app's `DBUS_SESSION_BUS_ADDRESS`. */
  address: string;
  /** Changes the scheme and announces it, as a desktop does. */
  change: (scheme: number) => Promise<void>;
  /** Changes the answer and tells nobody. */
  changeQuietly: (scheme: number) => Promise<void>;
  /** Places the window's buttons and announces it. */
  placeButtons: (left: string[], right: string[]) => Promise<void>;
  stop: () => void;
}

/** The next line each process writes, in turn. */
function reader(child: ChildProcess, name: string): () => Promise<string> {
  if (!child.stdout) throw new Error(`${name} has no output`);
  const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  let failure = "";
  child.once("error", (error) => (failure = error.message));
  return async () => {
    let timer: NodeJS.Timeout | undefined;
    const late = new Promise<never>((_, reject) => {
      timer = setTimeout(() => reject(new Error(`${name} did not answer`)), ANSWER_TIMEOUT_MS);
    });
    try {
      const next = await Promise.race([lines.next(), late]);
      if (next.done) throw new Error(`${name} ended ${failure}`);
      return next.value;
    } finally {
      clearTimeout(timer);
    }
  };
}

export async function startPortal(scheme: number): Promise<Portal> {
  const bus = spawn("dbus-daemon", ["--session", "--nofork", "--print-address"], {
    stdio: ["ignore", "pipe", "inherit"],
  });
  let portal: ChildProcessByStdio<Writable, Readable, null> | undefined;
  const stop = (): void => {
    portal?.kill();
    bus.kill();
  };
  try {
    const address = await reader(bus, "dbus-daemon")();
    portal = spawn(FAKE_BINARY, [address, String(scheme)], { stdio: ["pipe", "pipe", "inherit"] });
    const { stdin } = portal;
    const answer = reader(portal, "the fake portal");
    await answer();
    const tell = async (line: string): Promise<void> => {
      stdin.write(`${line}\n`);
      await answer();
    };
    return {
      address,
      change: (next) => tell(String(next)),
      changeQuietly: (next) => tell(`quiet ${next}`),
      placeButtons: (left, right) => tell(`buttons ${left.join()}:${right.join()}`),
      stop,
    };
  } catch (error) {
    stop();
    throw error;
  }
}
