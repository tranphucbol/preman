// The apps' windows as the display has them, through xdotool: the headless box has it (record 098).
import { execFileSync } from "node:child_process";

/** What `command` wrote. */
export function command(name: string, ...args: string[]): string {
  return execFileSync(name, args, { encoding: "utf8", stdio: "pipe" });
}

/** An app's own window. GTK gives an app others, which no window manager puts on a desktop. */
export function windowOf(pid: number | undefined): string {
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

export function focus(pid: number | undefined): void {
  command("xdotool", "windowactivate", "--sync", windowOf(pid));
}
