// The MySQL specs need a server that commits a CREATE or a DROP by itself (record 149). They run
// against the fake one in crates/preman-mysql-fake, started as its own process for each spec file:
// no Docker, no server. PREMAN_SQL_MYSQL_URL names a real server to run them on instead; it must hold
// no `orders` table and no `drop_orders` procedure. Each spec gets a copy of tests/fixtures/sql-ws
// with its own requests.
import { spawn, type ChildProcess } from "node:child_process";
import { cpSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { freePort } from "./launch.js";
import { SQL_FIXTURE } from "./sql.js";

const HERE = dirname(fileURLToPath(import.meta.url));
const FAKE_NAME = process.platform === "win32" ? "preman-mysql-fake.exe" : "preman-mysql-fake";
/** Built by `cargo xtask e2e build` beside the app. */
const FAKE_BINARY = process.env.PREMAN_MYSQL_FAKE ?? resolve(HERE, "..", "..", "target", "debug", FAKE_NAME);
const REAL_SERVER = process.env.PREMAN_SQL_MYSQL_URL;
const WORKSPACE_PREFIX = "preman-live-mysql-";
const SPEC_PREFIX = "mysql-";
const COLLECTION = join("postman", "collections", "shop");
const CONNECTIONS_FILE = join(".postman", "connections.yaml");
const REQUEST_SUFFIX = ".request.yaml";
const READY = /fake MySQL on (\S+)/;
const START_TIMEOUT_MS = 30_000;
const ORDER_STEP = 1000;

const WRITES: [name: string, query: string][] = [
  ["Create Orders", "CREATE TABLE orders (id INT)"],
  ["Drop Orders", "DROP TABLE orders"],
  ["Hidden Drop", "/* see db/*.sql */ DROP TABLE orders"],
  ["Add Order", "INSERT INTO orders VALUES (1)"],
  ["Create Procedure", "CREATE PROCEDURE drop_orders() DROP TABLE orders"],
  ["Call Drop", "CALL drop_orders()"],
];
const TABLES: [name: string, query: string] = ["Tables", "SHOW TABLES"];
export const REQUEST_COUNT = WRITES.length + 1;

const running: ChildProcess[] = [];
process.once("exit", () => {
  for (const server of running) server.kill();
});

/** Whether a worker's spec files are the MySQL ones, which want a MySQL server. */
export function wantsMysql(specs: string[]): boolean {
  return specs.some((spec) => basename(spec).startsWith(SPEC_PREFIX));
}

async function fakeMysql(): Promise<string> {
  const port = await freePort();
  const server = spawn(FAKE_BINARY, [String(port)], { stdio: ["ignore", "pipe", "pipe"] });
  running.push(server);
  return new Promise((resolveUrl, reject) => {
    let output = "";
    const timer = setTimeout(() => reject(new Error(`the fake MySQL never started:\n${output}`)), START_TIMEOUT_MS);
    const read = (chunk: Buffer): void => {
      output += chunk.toString("utf8");
      const ready = READY.exec(output);
      if (ready) {
        clearTimeout(timer);
        resolveUrl(ready[1]);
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

function requestFile(name: string, query: string, order: number, writes: boolean): string {
  return [
    "$kind: sql-request",
    `name: ${name}`,
    "connection: shop",
    `query: ${JSON.stringify(query)}`,
    ...(writes ? ["settings:", "  mutationsEnabled: true"] : []),
    `order: ${order}`,
    "",
  ].join("\n");
}

/** A copy of the SQL fixture workspace with the specs' requests, its `shop` connection on a MySQL server. */
export async function mysqlWorkspace(): Promise<string> {
  const workspace = mkdtempSync(join(tmpdir(), WORKSPACE_PREFIX));
  cpSync(SQL_FIXTURE, workspace, { recursive: true });
  const url = REAL_SERVER ?? (await fakeMysql());
  writeFileSync(join(workspace, CONNECTIONS_FILE), `shop:\n  kind: sql\n  url: ${JSON.stringify(url)}\n`);
  const collection = join(workspace, COLLECTION);
  for (const file of readdirSync(collection)) {
    if (file.endsWith(REQUEST_SUFFIX)) rmSync(join(collection, file));
  }
  [...WRITES, TABLES].forEach(([name, query], at) => {
    const text = requestFile(name, query, (at + 1) * ORDER_STEP, name !== TABLES[0]);
    writeFileSync(join(collection, `${name}${REQUEST_SUFFIX}`), text);
  });
  return workspace;
}
