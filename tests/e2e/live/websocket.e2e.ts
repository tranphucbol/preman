import { cpSync, existsSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { $, $$, browser, expect } from "@wdio/globals";
import { Key } from "webdriverio";

import { call, serveAgents } from "../mcp.js";
import {
  MOD,
  atRest,
  closeAll,
  closeSettings,
  invoke,
  open,
  pick,
  pickItem,
  rightClick,
  unstyledClasses,
  waitForTree,
} from "../support.js";
import { FLOOD_COUNT, LABEL_BYTES, LONG_COUNT, Proxy, ROW_COUNT } from "../websocket.js";

// A WebSocket request in the window against the fake server (record 152, plan 047): connect, send
// by hand, read both directions in one list, disconnect. With PREMAN_SCREENSHOT_DIR each state of
// the plan's drawing is pictured in both themes, at the drawing's size.
const SCREENSHOT_DIR = process.env.PREMAN_SCREENSHOT_DIR;
const THEMES = ["preman-dark", "preman-light"];
const DRAWN = { width: 1440, height: 900 };
const WAIT_MS = 15_000;
const KEPT_ROWS = 1000;
/** Long enough for a second connection to show itself. */
const SETTLE_MS = 500;
const NEW_ROW = "";
const EDITOR = "#ws-message-pane .cm-content";
const FAILED = "#response-failure";
const RECEIVED = "#stream-viewer [data-event=received]";
const SENT = "#stream-viewer [data-event=sent]";
const MESSAGES = join(
  process.env.PREMAN_WORKSPACE ?? "",
  "postman/collections/orders/.resources/Order Updates.resources/messages",
);
const REQUEST = join(process.env.PREMAN_WORKSPACE ?? "", "postman/collections/orders/Order Updates.request.yaml");

/** One scene in both themes. Settings closes what floats, so `show` brings the scene up again. */
async function shoot(name: string, show?: () => Promise<void>): Promise<void> {
  if (!SCREENSHOT_DIR) return;
  for (const id of THEMES) {
    await $("#open-settings").click();
    await pick("#settings-theme", id);
    await closeSettings();
    await show?.();
    await atRest();
    await browser.saveScreenshot(join(SCREENSHOT_DIR, `websocket-${name}-${id.replace("preman-", "")}.png`));
  }
}

/** Picks a saved message by its name; its row's value is its file. */
async function pickMessage(name: string): Promise<void> {
  await $("#ws-message").click();
  await expect($("#ws-message-list")).toBeDisplayed();
  const picked = await browser.execute((wanted: string) => {
    const options = [...document.querySelectorAll<HTMLElement>("#ws-message-list [role=option]")];
    const option = options.find((each) => (each.textContent ?? "").startsWith(wanted));
    option?.click();
    return options.map((each) => each.textContent ?? "");
  }, name);
  await expect($("#ws-message-list")).not.toBeExisting();
  await expect($("#ws-message")).toHaveText(expect.stringContaining(name));
  expect(picked.some((text) => text.startsWith(name))).toBe(true);
}

async function retype(text: string): Promise<void> {
  await $(EDITOR).click();
  await browser.keys([MOD, "a"]);
  await browser.keys(Key.Backspace);
  for (const key of text) await browser.keys(key);
}

async function connect(): Promise<void> {
  await expect($("#ws-connect")).toHaveText("Connect");
  await $("#ws-connect").click();
  await expect($("#stream-state")).toHaveText("Connected", { wait: WAIT_MS });
  await expect($("#ws-connect")).toHaveText("Disconnect");
}

async function disconnect(): Promise<void> {
  await $("#ws-connect").click();
  await expect($("#stream-state")).toHaveText("Closed", { wait: WAIT_MS });
}

/** The filled buttons on screen: the reader is to have one thing to do next. */
function filled(): Promise<string[]> {
  return browser.execute(() =>
    [...document.querySelectorAll<HTMLElement>("#request-editor button, #response-pane button")]
      .filter((button) => button.offsetWidth > 0 && button.classList.contains("bg-accent"))
      .map((button) => button.id),
  );
}

describe("a WebSocket request in the window", () => {
  const proxy = new Proxy();

  before(async () => {
    await proxy.start();
    await closeSettings();
    await waitForTree(ROW_COUNT);
    if (SCREENSHOT_DIR) {
      await browser.setWindowSize(DRAWN.width, DRAWN.height);
      await $("#toggle-beside").click();
    }
    await pick("#environment-select", "local");
  });

  after(() => proxy.stop());

  afterEach(async () => {
    proxy.silent = false;
    proxy.paced = false;
    proxy.drop();
    await closeAll();
  });

  it("givenNoConnection_whenAMessageIsPicked_thenItShowsWithItsFormatAndOnlyConnectIsFilled", async () => {
    await open("Order Updates");
    await expect($("#request-tab-body")).toHaveText("Message");
    await expect($("#response-pane")).toHaveText(expect.stringContaining("Connect to see the conversation."));
    await expect($(EDITOR)).toHaveText(expect.stringContaining('"subscribe"'));
    expect(await filled()).toEqual(["ws-connect"]);
    await expect($("#ws-send")).not.toBeExisting();
    await shoot("idle");
    await pickMessage("Snapshot request");
    await expect($("#ws-format")).toHaveText("Hex");
    await expect($("#ws-bytes")).toHaveText(`${LABEL_BYTES} bytes`);
    await expect($("#ws-beautify")).not.toBeExisting();
    expect(await unstyledClasses("#request-editor")).toEqual([]);
  });

  it("givenAServerThatDoesNotAnswer_whenConnecting_thenCancelGivesConnectBack", async () => {
    proxy.silent = true;
    await open("Store Status");
    await $("#ws-connect").click();
    await expect($("#ws-connect")).toHaveText("Cancel");
    await expect($("#response-pane")).toHaveText(expect.stringContaining("Connecting…"));
    await shoot("connecting");
    await $("#ws-connect").click();
    await expect($("#ws-connect")).toHaveText("Connect", { wait: WAIT_MS });
  });

  it("givenAConnection_whenMessagesAreSentByHand_thenBothDirectionsShowUntilDisconnect", async () => {
    await open("Order Updates");
    await connect();
    expect(await filled()).toEqual(["ws-send"]);
    await expect($("#ws-protocol")).toHaveText("orders.v2");
    await expect($("#stream-count")).toHaveText("0 messages");
    await expect($("#response-summary")).toHaveText(expect.stringContaining("101"));

    await $("#ws-send").click();
    await expect($$(RECEIVED)).toBeElementsArrayOfSize(1);
    await expect($(SENT)).toHaveText(expect.stringContaining('"1042"'));
    await pickMessage("Keep alive");
    await $("#ws-send").click();
    await expect($$(RECEIVED)).toBeElementsArrayOfSize(2);
    await pickMessage("Snapshot request");
    await $("#ws-send").click();
    await expect($$(RECEIVED)).toBeElementsArrayOfSize(3);
    await expect($(RECEIVED)).toHaveText(expect.stringContaining(`binary ${LABEL_BYTES} B`));
    await expect($("#stream-count")).toHaveText("6 messages");

    const openLabel = async (): Promise<void> => {
      const row = $(`${RECEIVED} button`);
      if ((await row.getAttribute("aria-expanded")) !== "true") await row.click();
      await expect($("#stream-viewer")).toHaveText(expect.stringContaining("0000"));
    };
    await openLabel();
    await expect($("#stream-viewer")).toHaveText(expect.stringContaining("packed.."));
    expect(await unstyledClasses("#response-pane")).toEqual([]);
    await shoot("binary", openLabel);
    await shoot("compose", async () => {
      await $("#ws-message").click();
      await expect($("#ws-message-list")).toBeDisplayed();
    });
    if (await $("#ws-message-list").isExisting()) await browser.keys(Key.Escape);
    if (SCREENSHOT_DIR) {
      await $("#toggle-beside").click();
      await shoot("below");
      await $("#toggle-beside").click();
    }

    await disconnect();
    await expect($("#stream-viewer [data-event=closed]")).toHaveText(expect.stringContaining("1000 by you"));
    await expect($("#response-summary")).toHaveText(expect.stringContaining("1000"));
    await expect($("#ws-connect")).toHaveText("Connect");
    expect(await filled()).toEqual(["ws-connect"]);
  });

  it("givenTheKeyboardAlone_whenModEnterIsPressed_thenItConnectsAndThenSends", async () => {
    await open("Order Updates");
    await $(EDITOR).click();
    await browser.keys([MOD, Key.Enter]);
    await expect($("#stream-state")).toHaveText("Connected", { wait: WAIT_MS });
    await browser.keys([MOD, Key.Enter]);
    await expect($$(SENT)).toBeElementsArrayOfSize(1);
    const unnamed = await browser.execute(() =>
      [...document.querySelectorAll<HTMLElement>("#request-editor button, #response-pane button")]
        .filter((button) => !(button.textContent ?? "").trim() && !button.getAttribute("aria-label"))
        .map((button) => button.outerHTML.slice(0, 120)),
    );
    expect(unnamed).toEqual([]);
    await disconnect();
  });

  it("givenANewMessage_whenSaved_thenItHasAFileAndCanBeRenamedDuplicatedAndDeleted", async () => {
    await open("Order Updates");
    await pick("#ws-message", NEW_ROW);
    await pick("#ws-format", "text");
    await retype("status please");
    expect(existsSync(join(MESSAGES, "New message.message.yaml"))).toBe(false);
    // A message is sent as it shows, saved or not, and Connect writes none.
    await connect();
    await $("#ws-send").click();
    await expect($(SENT)).toHaveText(expect.stringContaining("status please"));
    await disconnect();
    expect(existsSync(join(MESSAGES, "New message.message.yaml"))).toBe(false);

    await browser.keys([MOD, "s"]);
    await browser.waitUntil(() => existsSync(join(MESSAGES, "New message.message.yaml")));
    expect(readFileSync(join(MESSAGES, "New message.message.yaml"), "utf8")).toContain("status please");
    await expect($("#ws-message")).toHaveText("New message");

    await $("#ws-more").click();
    await pickItem("Rename…");
    await $("#ask-name").setValue("Status");
    // The driver's Enter is synthetic and submits no form.
    await $("#ask-submit").click();
    await browser.waitUntil(() => existsSync(join(MESSAGES, "Status.message.yaml")));
    await expect($("#ws-message")).toHaveText("Status");

    await $("#ws-more").click();
    await pickItem("Duplicate");
    await browser.waitUntil(() => existsSync(join(MESSAGES, "Status copy.message.yaml")));
    await expect($("#ws-message")).toHaveText("Status copy");

    await $("#ws-more").click();
    await pickItem("Delete");
    await $("#ask-submit").click();
    await browser.waitUntil(() => !existsSync(join(MESSAGES, "Status copy.message.yaml")));
    await expect($("#ws-message")).toHaveText("Subscribe");
    expect(readdirSync(MESSAGES)).toContain("Status.message.yaml");
  });

  it("givenTheSettings_whenAMessageIsTickedAndALimitTyped_thenTheFileSaysSo", async () => {
    await open("Order Updates");
    await $("#request-tab-settings").click();
    await expect($("#ws-sent")).toBeDisplayed();
    await shoot("settings");
    await $("#ws-sent label:nth-child(2) input").click();
    await $("#ws-max-messages").setValue("3");
    await browser.keys(Key.Tab);
    await $("#ws-verify").click();
    expect(await unstyledClasses("#ws-settings")).toEqual([]);
    await browser.keys([MOD, "s"]);
    await browser.waitUntil(() => readFileSync(REQUEST, "utf8").includes("maxMessages: 3"));
    const text = readFileSync(REQUEST, "utf8");
    expect(text).toMatch(/send:\n\s+- Subscribe\n\s+- Unsubscribe\n\s+- Snapshot request\n/);
    expect(text).toContain("strictSSL: false");
  });

  it("givenARefusedHandshake_whenConnecting_thenTheServersWordsShowAndOnly401PointsToAuth", async () => {
    await open("Refused");
    await $("#ws-connect").click();
    await expect($(FAILED)).toHaveText(expect.stringContaining("The server refused the connection"), { wait: WAIT_MS });
    await expect($(FAILED)).toHaveText(
      expect.stringContaining("It answered 401 where a WebSocket needs 101. Check the token in Auth."),
    );
    await expect($(FAILED)).toHaveText(expect.stringContaining("no token"));
    await shoot("refused");
    await open("Missing");
    await $("#ws-connect").click();
    await expect($(FAILED)).toHaveText(expect.stringContaining("It answered 404"), { wait: WAIT_MS });
    await expect($(FAILED)).not.toHaveText(expect.stringContaining("Check the token"));
  });

  it("givenAServerThatCloses_whenConnected_thenTheLastRowHasItsCodeNameAndReason", async () => {
    await open("Policy");
    await $("#ws-connect").click();
    await expect($("#stream-viewer [data-event=closed]")).toHaveText(
      expect.stringContaining("1008 Policy violation bye"),
      { wait: WAIT_MS },
    );
    await expect($("#response-summary")).toHaveText(expect.stringContaining("1008"));
  });

  it("givenALongConversation_whenTheServerGoesAway_thenTheRowsStayUnderADroppedOne", async () => {
    proxy.paced = true;
    await open("Store Status");
    await connect();
    await expect($("#stream-count")).toHaveText(`${LONG_COUNT} messages · first ${LONG_COUNT - KEPT_ROWS} not kept`, {
      wait: WAIT_MS,
    });
    await shoot("connected");
    proxy.drop();
    await expect($("#stream-viewer [data-event=dropped]")).toHaveText(
      expect.stringContaining("The server went away without a close frame"),
      { wait: WAIT_MS },
    );
    await expect($("#response-summary")).toHaveText(expect.stringContaining("1006"));
    await expect($(RECEIVED)).toHaveText(expect.stringContaining(`message ${LONG_COUNT}`));
    await expect($("#ws-connect")).toHaveText("Connect");
    await shoot("dropped");
  });

  it("givenAServerThatFloods_whenConnected_thenEveryMessageIsCountedAndThePageKeepsAnswering", async () => {
    await open("Flood");
    await browser.execute(() => {
      const page = window as unknown as { longest: number; timer: number };
      page.longest = 0;
      let last = performance.now();
      page.timer = window.setInterval(() => {
        const now = performance.now();
        page.longest = Math.max(page.longest, now - last);
        last = now;
      }, 1);
    });
    await $("#ws-connect").click();
    // How many of the last ones are kept depends on how they fell into the window's batches, and
    // "first" is only said when none is missing between two that are kept.
    await expect($("#stream-count")).toHaveText(new RegExp(`^${FLOOD_COUNT} messages · (first )?4\\d{3} not kept$`), {
      wait: WAIT_MS,
    });
    const longest = await browser.execute(() => {
      const page = window as unknown as { longest: number; timer: number };
      window.clearInterval(page.timer);
      return page.longest;
    });
    console.log(`a flood of ${FLOOD_COUNT} messages, longest block ${longest.toFixed(1)}ms`);
    await disconnect();
  });

  it("givenConnectPressedTwice_whenTheFirstIsStillStarting_thenOneConnectionOpens", async () => {
    proxy.silent = true;
    await open("Store Status");
    await browser.execute(() => {
      const button = document.querySelector<HTMLButtonElement>("#ws-connect");
      button?.click();
      button?.click();
    });
    await expect($("#ws-connect")).toHaveText("Cancel", { wait: WAIT_MS });
    await browser.pause(SETTLE_MS);
    expect(proxy.held).toBe(1);
    await $("#ws-connect").click();
    await expect($("#ws-connect")).toHaveText("Connect");
  });

  it("givenAMessageJustTyped_whenCloseTabIsPressed_thenItAsksFirst", async () => {
    await open("Order Updates");
    await pick("#ws-message", NEW_ROW);
    await pick("#ws-format", "text");
    await retype("mine");
    await invoke("e2e_menu", { id: "close-tab" });
    await expect($("#close-confirm")).toBeDisplayed();
    await $("#close-cancel").click();
    await expect($("#close-confirm")).not.toBeExisting();
    await expect($(EDITOR)).toHaveText("mine");
  });

  it("givenAnAgentsTab_whenTheReaderTypedAMessage_thenTheAgentCannotCloseItNorTheReaderEditMessagesOverItsDraft", async () => {
    await serveAgents();
    expect((await call("open_request", { collection: "orders", request: "Order Updates" })).isError).toBe(false);
    await $('#tab-strip [role=tab][title="Order Updates"]').click();
    await pick("#ws-message", NEW_ROW);
    await pick("#ws-format", "text");
    await retype("mine");
    const refused = await call("close_tab", { tab: "Order Updates" });
    expect(refused.isError).toBe(true);
    expect(refused.text).toContain("has unsaved changes");
    await expect($(EDITOR)).toHaveText("mine");

    const { revision } = (await call("read_tab", { tab: "Order Updates" })).json as { revision: string };
    const edited = await call("edit_tab", {
      tab: "Order Updates",
      revision,
      edits: [{ old_text: "name: Order Updates", new_text: "name: Order Updates\ndescription: by an agent" }],
    });
    expect(edited.isError).toBe(false);
    const before = readFileSync(REQUEST, "utf8");
    await pickMessage("Subscribe");
    await $("#ws-more").click();
    await pickItem("Duplicate");
    await expect($("#request-editor")).toHaveText(expect.stringContaining("Save or discard the draft first."));
    expect(readFileSync(REQUEST, "utf8")).toBe(before);
    expect(readdirSync(MESSAGES)).not.toContain("Subscribe copy.message.yaml");

    // The draft goes and the reader's message stays.
    await rightClick("Order Updates");
    await pickItem("Discard draft");
    await $("#ask-submit").click();
    await expect($("#ask-dialog")).not.toBeExisting();
    await pick("#ws-message", NEW_ROW);
    await expect($(EDITOR)).toHaveText("mine");
  });

  it("givenAnUnsavedMessageAndAConnection_whenTheirGroupIsRenamed_thenBothGoAlongAndSaveWritesTheMovedFile", async () => {
    const rename = async (from: string, to: string) => {
      await rightClick(from);
      await pickItem("Rename");
      await $("#ask-name").setValue(to);
      await $("#ask-submit").click();
      await expect($("#ask-dialog")).not.toBeExisting();
    };
    const moved = MESSAGES.replace("/collections/orders/", "/collections/trades/");
    const names = readdirSync(MESSAGES).sort();
    await open("Order Updates");
    await pickMessage("Subscribe");
    const before = readFileSync(join(MESSAGES, "Subscribe.message.yaml"), "utf8");
    await connect();
    await retype("[7]");
    await rename("orders", "trades");
    try {
      await browser.waitUntil(() => existsSync(moved));
      await expect($(EDITOR)).toHaveText("[7]");
      await expect($("#stream-state")).toHaveText("Connected");
      await browser.pause(SETTLE_MS);
      await browser.keys([MOD, "s"]);
      const file = join(moved, "Subscribe.message.yaml");
      await browser.waitUntil(() => readFileSync(file, "utf8").includes("[7]"));
      expect(readdirSync(moved).sort()).toEqual(names);
      await disconnect();
      writeFileSync(file, before);
    } finally {
      // A rename that never happened has nothing to undo, and undoing it would hide why.
      if (existsSync(moved)) {
        await rename("trades", "orders");
        await browser.waitUntil(() => existsSync(MESSAGES));
      }
    }
  });

  // Last: it leaves the workspace and comes back.
  it("givenAConnectionHeldOpen_whenTheWindowLeavesTheWorkspace_thenItEnds", async () => {
    const root = process.env.PREMAN_WORKSPACE ?? "";
    const other = mkdtempSync(join(tmpdir(), "preman-websocket-other-"));
    cpSync(root, other, { recursive: true });
    try {
      await open("Store Status");
      await connect();
      expect(proxy.held).toBe(2);
      await invoke("open_workspace", { root: other });
      await browser.waitUntil(() => proxy.held === 0, {
        timeout: WAIT_MS,
        timeoutMsg: "the connection outlived its workspace",
      });
      await waitForTree(ROW_COUNT);
      await invoke("open_workspace", { root });
      await waitForTree(ROW_COUNT);
    } finally {
      rmSync(other, { recursive: true, force: true });
    }
  });
});
