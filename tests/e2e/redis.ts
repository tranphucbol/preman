// The Redis specs run against the fake server in crates/preman-redis-fake (record 138), started as
// its own process for each spec file: no Docker, no server. Each spec gets a copy of
// tests/fixtures/redis-ws with its own requests, one for each thing a server can answer, and the
// server holds the keys they read.
import { spawn, type ChildProcess } from "node:child_process";
import { appendFileSync, cpSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { connect } from "node:net";
import { tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { freePort } from "./launch.js";

const HERE = dirname(fileURLToPath(import.meta.url));
const REDIS_FIXTURE = resolve(HERE, "..", "..", "tests", "fixtures", "redis-ws");
const FAKE_NAME = process.platform === "win32" ? "preman-redis-fake.exe" : "preman-redis-fake";
/** Built by `cargo xtask e2e build` beside the app. */
const FAKE_BINARY = process.env.PREMAN_REDIS_FAKE ?? resolve(HERE, "..", "..", "target", "debug", FAKE_NAME);
const WORKSPACE_PREFIX = "preman-live-redis-";
const SPEC_PREFIX = "redis-";
/** The spec whose server answers as Redis 5 does. */
const OLD_SPEC_PREFIX = "redis-old";
const OLD_ARGUMENT = "old";
const COLLECTION = join("postman", "collections", "shop");
const ENVIRONMENT_FILE = join("postman", "environments", "local.environment.yaml");
const CONNECTIONS_FILE = join(".postman", "connections.yaml");
const REQUEST_SUFFIX = ".request.yaml";
const FIXTURE_ADDRESS = "value: localhost:6379";
const READY = /fake Redis on (\S+)/;
const START_TIMEOUT_MS = 30_000;
const ORDER_STEP = 1000;
/** The server never answers this command, so a run stays in flight until it is cancelled. */
const STALLED = "XREAD";

const CONNECTIONS = `sessions:
  kind: redis
  url: redis://{{redisAddress}}/0
  label: Sessions
down:
  kind: redis
  url: redis://127.0.0.1:1/0
`;
/** What the guarded connection logs in with: a value no message or page would hold by chance. */
export const REFUSED_PASSWORD = "pw-not-shown-7341";
// The server has no user "app", so the guarded connection's login is refused.
const VALUES = `  - key: userId
    value: u-1042
  - key: cachePassword
    value: ${REFUSED_PASSWORD}
`;

const REQUESTS: [name: string, connection: string, command: string][] = [
  ["Profile Cache", "sessions", "GET profile:{{userId}}"],
  ["Missing Profile", "sessions", "GET profile:u-none"],
  ["Cart Size", "sessions", "SCARD cart:{{userId}}"],
  ["Cart Lines", "sessions", "LRANGE cart:{{userId}}:lines 0 -1"],
  ["Session By User", "sessions", "HGETALL session:{{userId}}"],
  ["Order Stream", "sessions", "XRANGE orders:stream - + COUNT 5"],
  ["Profile Size", "sessions", "SCARD profile:{{userId}}"],
  ["Lock Cart", "sessions", "SET cart:{{userId}}:lock 1 EX 30"],
  ["Watch Orders", "sessions", "SUBSCRIBE orders"],
  ["Next Order", "sessions", "XREAD BLOCK 0 STREAMS orders:stream $"],
  ["Ping Down", "down", "PING"],
  ["Ping Guarded", "guarded", "PING"],
];
export const REQUEST_COUNT = REQUESTS.length;

const SEED: string[][] = [
  ["SET", "profile:u-1042", '{"userId":"u-1042","tier":"gold","locale":"en","updatedAt":1766458800}'],
  ["SADD", "cart:u-1042", ...Array.from({ length: 12 }, (_, at) => `sku-${at}`)],
  [
    "RPUSH",
    "cart:u-1042:lines",
    '{"sku":"A-100","qty":2}',
    '{"sku":"B-220","qty":1}',
    '{"sku":"C-015","qty":4}',
    '{"sku":"D-908","qty":1}',
  ],
  [
    ...["HSET", "session:u-1042", "userId", "u-1042", "device", "ios", "createdAt", "1766451600"],
    ...["expiresAt", "1766480400", "scopes", '["orders:read","orders:write"]', "locale", "en"],
  ],
  ["XADD", "orders:stream", "1766458801204-0", "orderId", "ord-1042", "status", "PAID", "amount", "125000"],
  ["XADD", "orders:stream", "1766458803377-0", "orderId", "ord-1043", "status", "PAID", "amount", "48000"],
  ["XADD", "orders:stream", "1766458804010-0", "orderId", "ord-1041", "status", "CANCELLED", "reason", "out of stock"],
  ["XADD", "orders:stream", "1766458809845-0", "orderId", "ord-1044", "status", "PAID", "amount", "310000"],
];

const running: ChildProcess[] = [];
process.once("exit", () => {
  for (const server of running) server.kill();
});

/** Whether a worker's spec files are the Redis ones, which want the Redis workspace. */
export function wantsRedis(specs: string[]): boolean {
  return specs.some((spec) => basename(spec).startsWith(SPEC_PREFIX));
}

/** Whether they are the ones that want a server as old as Redis 5. */
export function wantsOldRedis(specs: string[]): boolean {
  return specs.some((spec) => basename(spec).startsWith(OLD_SPEC_PREFIX));
}

async function fakeRedis(old: boolean): Promise<string> {
  const port = await freePort();
  const options = [String(port), `stall=${STALLED}`, ...(old ? [OLD_ARGUMENT] : [])];
  const server = spawn(FAKE_BINARY, options, { stdio: ["ignore", "pipe", "pipe"] });
  running.push(server);
  return new Promise((resolveAddress, reject) => {
    let output = "";
    const timer = setTimeout(() => reject(new Error(`the fake Redis never started:\n${output}`)), START_TIMEOUT_MS);
    const read = (chunk: Buffer): void => {
      output += chunk.toString("utf8");
      const ready = READY.exec(output);
      if (ready) {
        clearTimeout(timer);
        resolveAddress(ready[1]);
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

/** Sends the seed as RESP and waits for one reply line each: SET answers +OK, XADD a bulk id. */
async function seed(address: string): Promise<void> {
  const [host, port] = address.split(":");
  const encode = (words: string[]): string =>
    `*${words.length}\r\n${words.map((word) => `$${Buffer.byteLength(word)}\r\n${word}\r\n`).join("")}`;
  await new Promise<void>((done, reject) => {
    const socket = connect(Number(port), host, () => {
      socket.write([...SEED, ["PING"]].map(encode).join(""));
    });
    let reply = "";
    socket.on("data", (chunk: Buffer) => {
      reply += chunk.toString("utf8");
      if (/^-/m.test(reply)) reject(new Error(`the fake Redis refused the seed:\n${reply}`));
      if (reply.endsWith("+PONG\r\n")) {
        socket.destroy();
        done();
      }
    });
    socket.once("error", reject);
  });
}

function requestFile(name: string, connection: string, command: string, order: number): string {
  return [
    "$kind: redis-request",
    `name: ${name}`,
    `connection: ${connection}`,
    `command: ${JSON.stringify(command)}`,
    `order: ${order}`,
    "",
  ].join("\n");
}

/** A copy of the Redis fixture workspace with the specs' requests, on a fresh server that holds their keys. */
export async function redisWorkspace(old: boolean): Promise<string> {
  const workspace = mkdtempSync(join(tmpdir(), WORKSPACE_PREFIX));
  cpSync(REDIS_FIXTURE, workspace, { recursive: true });
  const address = await fakeRedis(old);
  await seed(address);
  const environment = join(workspace, ENVIRONMENT_FILE);
  writeFileSync(environment, readFileSync(environment, "utf8").replace(FIXTURE_ADDRESS, `value: ${address}`) + VALUES);
  appendFileSync(join(workspace, CONNECTIONS_FILE), CONNECTIONS);
  const collection = join(workspace, COLLECTION);
  for (const file of readdirSync(collection)) {
    if (file.endsWith(REQUEST_SUFFIX)) rmSync(join(collection, file));
  }
  REQUESTS.forEach(([name, connection, command], at) => {
    const text = requestFile(name, connection, command, (at + 1) * ORDER_STEP);
    writeFileSync(join(collection, `${name}${REQUEST_SUFFIX}`), text);
  });
  return workspace;
}
