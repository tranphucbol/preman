// The WebSocket specs run against the fake server in crates/preman-websocket-fake (record 152),
// started as its own process for each spec file. A path of its says how it behaves, and what no
// path does (an answer that never comes, a connection cut on cue) is a proxy the spec starts.
import { spawn, type ChildProcess } from "node:child_process";
import { cpSync, mkdtempSync, mkdirSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { connect, createServer, type Socket } from "node:net";
import { tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath } from "node:url";

import { freePort } from "./launch.js";

const HERE = dirname(fileURLToPath(import.meta.url));
const WEBSOCKET_FIXTURE = resolve(HERE, "..", "..", "tests", "fixtures", "websocket-ws");
const FAKE_NAME = process.platform === "win32" ? "preman-websocket-fake.exe" : "preman-websocket-fake";
/** Built by `cargo xtask e2e build` beside the app. */
const FAKE_BINARY = process.env.PREMAN_WEBSOCKET_FAKE ?? resolve(HERE, "..", "..", "target", "debug", FAKE_NAME);
const WORKSPACE_PREFIX = "preman-live-websocket-";
const SPEC_PREFIX = "websocket";
const LOCALHOST = "127.0.0.1";
const COLLECTION = join("postman", "collections", "orders");
const ENVIRONMENT_FILE = join("postman", "environments", "local.environment.yaml");
const REQUEST_SUFFIX = ".request.yaml";
const READY = /fake WebSocket server on ws:\/\/(\S+)\/echo/;
const START_TIMEOUT_MS = 30_000;
const ORDER_STEP = 1000;
/** Some 130 short messages at a time, slower than the window's own batches, which keep 500 each. */
const PACE_BYTES = 2048;
const PACE_MS = 50;

/** Where the fake listens and where the spec's own proxy is to. */
export const FAKE_PORT_ENV = "PREMAN_E2E_WEBSOCKET_PORT";
export const PROXY_PORT_ENV = "PREMAN_E2E_WEBSOCKET_PROXY_PORT";

export const FLOOD_COUNT = 5000;
export const LONG_COUNT = 1284;
/** A parcel's label: 58 bytes, so its dump has more than one line at either width. */
const LABEL =
  "0a 04 31 30 34 38 12 06 70 61 63 6b 65 64 1a 14\n34 20 4d 69 6c 6c 20 4c 61 6e 65 2c 20 48 61 72\n" +
  "62 6f 75 72 20 03 2a 06 70 61 72 63 65 6c 30 d6\n08 39 00 00 00 00 00 40 5e 40";
export const LABEL_BYTES = 58;

const REQUESTS: [name: string, url: string][] = [
  ["Order Updates", "{{wsUrl}}/protocol/orders.v2"],
  ["Refused", "{{wsUrl}}/refuse/401"],
  ["Missing", "{{wsUrl}}/refuse/404"],
  ["Policy", "{{wsUrl}}/close/1008/bye"],
  ["Flood", `{{wsUrl}}/push/${FLOOD_COUNT}`],
  ["Store Status", `{{proxyUrl}}/push/${LONG_COUNT}`],
];
/** The collection's row and its requests'. */
export const ROW_COUNT = REQUESTS.length + 1;

const MESSAGES: [name: string, format: string, content: string][] = [
  ["Subscribe", "json", '{\n  "type": "subscribe",\n  "channel": "orders",\n  "ids": ["{{orderId}}", "1048"]\n}'],
  ["Unsubscribe", "json", '{\n  "type": "unsubscribe",\n  "channel": "orders"\n}'],
  ["Cancel order", "json", '{ "type": "cancel", "id": "{{orderId}}" }'],
  ["Keep alive", "text", "ping"],
  ["Snapshot request", "hex", LABEL],
];

const running: ChildProcess[] = [];
process.once("exit", () => {
  for (const server of running) server.kill();
});

/** Whether a worker's spec files are the WebSocket ones, which want the WebSocket workspace. */
export function wantsWebSocket(specs: string[]): boolean {
  return specs.some((spec) => basename(spec).startsWith(SPEC_PREFIX));
}

async function fakeWebSocket(): Promise<number> {
  const port = await freePort();
  const server = spawn(FAKE_BINARY, [String(port)], { stdio: ["ignore", "pipe", "pipe"] });
  running.push(server);
  return new Promise((ready, reject) => {
    let output = "";
    const timer = setTimeout(() => reject(new Error(`the fake never started:\n${output}`)), START_TIMEOUT_MS);
    const read = (chunk: Buffer): void => {
      output += chunk.toString("utf8");
      if (READY.test(output)) {
        clearTimeout(timer);
        ready(port);
      }
    };
    server.stdout?.on("data", read);
    server.stderr?.on("data", read);
    server.once("error", (error) => {
      clearTimeout(timer);
      reject(error);
    });
  });
}

const yaml = (lines: string[]): string => [...lines, ""].join("\n");

/** A copy of the WebSocket fixture workspace with the specs' requests, on a fresh server. */
export async function websocketWorkspace(): Promise<Record<string, string> & { workspace: string }> {
  const workspace = mkdtempSync(join(tmpdir(), WORKSPACE_PREFIX));
  cpSync(WEBSOCKET_FIXTURE, workspace, { recursive: true });
  const [port, proxyPort] = [await fakeWebSocket(), await freePort()];
  const values = { wsUrl: `ws://${LOCALHOST}:${port}`, proxyUrl: `ws://${LOCALHOST}:${proxyPort}`, orderId: "1042" };
  writeFileSync(
    join(workspace, ENVIRONMENT_FILE),
    yaml([
      "name: local",
      "values:",
      ...Object.entries(values).flatMap(([key, value]) => [`  - key: ${key}`, `    value: "${value}"`]),
    ]),
  );
  const collection = join(workspace, COLLECTION);
  const resources = join(collection, ".resources");
  for (const file of readdirSync(collection)) {
    if (file.endsWith(REQUEST_SUFFIX)) rmSync(join(collection, file));
  }
  for (const folder of readdirSync(resources)) {
    if (folder.endsWith(".resources")) rmSync(join(resources, folder), { recursive: true });
  }
  REQUESTS.forEach(([name, url], at) => {
    const folder = `${name}.resources`;
    const lines = [
      "$kind: websocket-request",
      `name: ${name}`,
      `url: "${url}"`,
      ...(at === 0 ? ["headers:", "  - key: Sec-WebSocket-Protocol", "    value: orders.v2"] : []),
      `messages: ./.resources/${folder}/messages`,
      ...(at === 0 ? ["preman:", "  send:", "    - Subscribe", "    - Snapshot request"] : []),
      `order: ${(at + 1) * ORDER_STEP}`,
    ];
    writeFileSync(join(collection, `${name}${REQUEST_SUFFIX}`), yaml(lines));
    const messages = join(resources, folder, "messages");
    mkdirSync(messages, { recursive: true });
    MESSAGES.forEach(([message, format, content], index) => {
      writeFileSync(
        join(messages, `${message}.message.yaml`),
        yaml([
          "$kind: websocket-message",
          `name: ${message}`,
          `contentType: ${format}`,
          "content: |-",
          ...content.split("\n").map((line) => `  ${line}`),
          `order: ${(index + 1) * ORDER_STEP}`,
        ]),
      );
    });
  });
  return { workspace, [FAKE_PORT_ENV]: String(port), [PROXY_PORT_ENV]: String(proxyPort) };
}

async function trickle(from: Socket, to: Socket): Promise<void> {
  for await (const chunk of from as AsyncIterable<Buffer>) {
    for (let at = 0; at < chunk.length; at += PACE_BYTES) {
      to.write(chunk.subarray(at, at + PACE_BYTES));
      await sleep(PACE_MS);
    }
  }
  to.end();
}

/** A way to the fake that a spec can hold back or cut. */
export class Proxy {
  /** While true a client is let in and answered nothing, so its handshake waits. */
  silent = false;
  /** While true what the server says comes in small parts, as from one that has it to say over time. */
  paced = false;
  private readonly sockets = new Set<Socket>();
  private readonly server = createServer((client) => {
    this.keep(client);
    if (this.silent) return;
    const upstream = connect(Number(process.env[FAKE_PORT_ENV]), LOCALHOST);
    this.keep(upstream);
    client.pipe(upstream);
    if (this.paced) void trickle(upstream, client).catch(() => client.destroy());
    else upstream.pipe(client);
  });

  private keep(socket: Socket): void {
    this.sockets.add(socket);
    socket.on("error", () => socket.destroy());
    socket.once("close", () => this.sockets.delete(socket));
  }

  async start(): Promise<void> {
    await new Promise<void>((done) => this.server.listen(Number(process.env[PROXY_PORT_ENV]), LOCALHOST, done));
  }

  /** How many connections are open, a client and the fake counted apart. */
  get held(): number {
    return this.sockets.size;
  }

  /** The connections end with no close frame. */
  drop(): void {
    for (const socket of this.sockets) socket.destroy();
  }

  stop(): void {
    this.drop();
    this.server.close();
  }
}
