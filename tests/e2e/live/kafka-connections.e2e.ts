/**
 * Kafka clusters as saved connections (record 137): made and tested in their tab, picked by a
 * request, and taken over from a request that holds its own brokers. Every broker is the fake one.
 */
import { readFileSync } from "node:fs";
import { createServer, type Server, type Socket } from "node:net";
import { join } from "node:path";

import { $, $$, browser, expect } from "@wdio/globals";

import { fakeBroker, KAFKA_FIXTURE } from "../kafka.js";
import { freePort } from "../launch.js";
import { closeAll, closeSettings, open, pick, waitForTree } from "../support.js";

const SCREENSHOT_DIR = process.env.PREMAN_SCREENSHOT_DIR;
const WORKSPACE = process.env.PREMAN_WORKSPACE ?? "";
const FIXTURE_ROW_COUNT = 7;
const SETTLE_MS = 400;
const DARK = "preman-dark";
const LIGHT = "catppuccin-light";
const USER = "orders_app";
const PASSWORD = "s3cret";
const CLUSTER = "orders_events";
const CREATE_PERSONAL = "\u0000create-personal";
const NARROW = { width: 900, height: 560 };
/** A run and a test give up after ten seconds. */
const GIVE_UP_MS = 20_000;
const SCHEMA = join(KAFKA_FIXTURE, "avro", "payment.avsc");

async function shoot(name: string): Promise<void> {
  if (!SCREENSHOT_DIR) return;
  await browser.pause(SETTLE_MS);
  await browser.saveScreenshot(join(SCREENSHOT_DIR, `${name}.png`));
}

async function theme(id: string): Promise<void> {
  await $("#open-settings").click();
  await pick("#settings-theme", id);
  await closeSettings();
}

/** One scene in both themes. Settings closes what floats, so `show` brings the scene up again. */
async function both(name: string, show: () => Promise<void> = async () => {}): Promise<void> {
  if (!SCREENSHOT_DIR) {
    await show();
    return;
  }
  await theme(LIGHT);
  await show();
  await shoot(`${name}-light`);
  await browser.keys("Escape");
  await theme(DARK);
  await show();
  await shoot(`${name}-dark`);
}

async function commit(selector: string, text: string): Promise<void> {
  await $(selector).click();
  await $(selector).setValue(text);
  await browser.keys("Enter");
}

async function save(): Promise<void> {
  await $("#connection-save").click();
  await expect($("#connection-editor")).toHaveAttribute("data-dirty", "false");
}

async function saveRequest(): Promise<void> {
  await $("#request-save").click();
  await expect($("#request-editor")).toHaveAttribute("data-dirty", "false");
}

async function openConnection(name: string): Promise<void> {
  await $(`#sidebar-connections [data-connection='${name}'] button`).click();
  await expect($("#breadcrumb")).toHaveText(expect.stringContaining(name));
}

/** The result's rows as `label value`. */
async function resultRows(): Promise<string> {
  return (await $("#connection-test-result").getText()).replaceAll("\n", " ");
}

const connectionsFile = (): string => readFileSync(join(WORKSPACE, ".postman", "connections.yaml"), "utf8");
const requestFile = (name: string): string =>
  readFileSync(join(WORKSPACE, "postman", "collections", "shop", `${name}.request.yaml`), "utf8");

describe("a Kafka cluster as a saved connection", () => {
  let cluster = "";
  let registry = "";
  let silent: Server | undefined;
  const held: Socket[] = [];

  before(async () => {
    cluster = await fakeBroker([`login=${USER}:${PASSWORD}`, `payments.created-value=${SCHEMA}`]);
    const [host, port] = cluster.split(":");
    registry = `http://${host}:${Number(port) + 1}`;
    await closeSettings();
    await waitForTree(FIXTURE_ROW_COUNT);
    await pick("#environment-select", "local");
  });

  afterEach(async function () {
    if (this.currentTest?.state === "failed") await shoot(`failed-${this.currentTest.title}`);
  });

  after(async () => {
    for (const socket of held) socket.destroy();
    silent?.close();
    await closeAll();
  });

  it("givenNoConnections_whenOneIsMade_thenKafkaIsOfferedAndTakesBrokers", async () => {
    await both("empty");

    await $("#sidebar-new-connection").click();
    await expect($("#connection-kind")).toBeDisplayed();
    await both("new-type", async () => {
      if (!(await $("#connection-kind-list").isExisting())) await $("#connection-kind").click();
      await expect($("#connection-kind-list [data-value='kafka']")).toHaveText(expect.stringContaining("9092"));
    });
    await browser.keys("Escape");
    await pick("#connection-kind", "kafka");

    await expect($("#connection-brokers")).toBeDisplayed();
    await expect($("#connection-url")).not.toBeExisting();
    await expect($("#connection-test")).toBeDisabled();
    await both("new-kafka");
  });

  it("givenSaslNone_whenAMechanismIsPicked_thenUserAndPasswordAppear", async () => {
    await expect($("#connection-user")).not.toBeExisting();
    await expect($("#connection-password")).not.toBeExisting();

    await pick("#connection-sasl", "plain");

    await expect($("#connection-user")).toBeDisplayed();
    await expect($("#connection-password")).toBeDisplayed();
  });

  it("givenALiteralPassword_whenTheClusterIsSaved_thenTheFileHoldsItAndTheFormWarns", async () => {
    await commit("#connection-brokers", cluster);
    await commit("#connection-name", CLUSTER);
    await commit("#connection-label", "Order events");
    await commit("#connection-user", USER);
    await commit("#connection-password", PASSWORD);
    await commit("#connection-registry", registry);
    await save();

    await expect($("#connection-literal-password")).toBeDisplayed();
    expect(connectionsFile()).toBe(
      [
        `${CLUSTER}:`,
        "  kind: kafka",
        "  brokers:",
        `    - ${cluster}`,
        "  sasl:",
        "    mechanism: plain",
        `    username: ${USER}`,
        `    password: ${PASSWORD}`,
        "  schemaRegistry:",
        `    url: ${registry}`,
        "  label: Order events",
        "",
      ].join("\n"),
    );
    await both("kafka-secret");
  });

  it("givenAPersonalEnvironment_whenThePasswordIsMoved_thenTheFileNamesAVariable", async () => {
    await pick("#environment-select", CREATE_PERSONAL);
    await $("#ask-name").setValue("mine");
    await $("#ask-submit").click();
    await expect($("#environment-select")).toHaveAttribute("value", "mine");

    await $("#connection-move-password").click();

    await expect($("#connection-literal-password")).not.toBeExisting();
    await save();
    expect(connectionsFile()).toContain('password: "{{ordersEventsPw}}"');
    expect(connectionsFile()).not.toContain(PASSWORD);
  });

  it("givenASavedCluster_whenTested_thenItsBrokersTopicsAndRegistryAreReported", async () => {
    await $("#connection-test").click();

    await expect($("#connection-test-tag")).toHaveText("CONNECTED");
    const rows = await resultRows();
    for (const fact of [cluster, "1 in the cluster", "2 this login can see", "Off", "Reached, 1 subject"])
      expect(rows).toContain(fact);
    await both("kafka-connection");
  });

  it("givenARegistryThatFails_whenTested_thenTheClusterStillReadsConnected", async () => {
    await commit("#connection-registry", `http://127.0.0.1:${await freePort()}`);
    await $("#connection-test").click();

    await expect($("#connection-test-tag")).toHaveText("CONNECTED");
    await browser.waitUntil(async () => (await resultRows()).includes("could not be reached"));
    await both("kafka-registry-fail");
    await commit("#connection-registry", registry);
  });

  it("givenAWrongPassword_whenTested_thenTheRefusalNamesItsVariable", async () => {
    await commit("#connection-user", "someone_else");
    await $("#connection-test").click();

    await expect($("#connection-test-message")).toHaveText(`the Kafka broker at ${cluster} refused the SASL login`);
    await expect($("#connection-test-failure")).toHaveText(expect.stringContaining("ordersEventsPw"));
    await expect($("#connection-edit-variable")).toBeDisplayed();
    await both("kafka-test-fail");
    await commit("#connection-user", USER);
  });

  it("givenABrokerThatNeverAnswers_whenTested_thenThePaneSaysItIsTesting", async () => {
    const port = await freePort();
    silent = createServer((socket) => held.push(socket.on("error", () => {})));
    await new Promise<void>((ready) => silent?.listen(port, "127.0.0.1", ready));
    await commit("#connection-brokers", `127.0.0.1:${port}`);

    for (const [id, name] of [
      [LIGHT, "light"],
      [DARK, "dark"],
    ]) {
      await theme(id);
      await $("#connection-test").click();
      await expect($("#connection-test")).toBeDisabled();
      await shoot(`kafka-testing-${name}`);
      await expect($("#connection-test")).toBeEnabled({ wait: GIVE_UP_MS });
    }
    await commit("#connection-brokers", cluster);
    await save();
    await closeAll();
  });

  it("givenARequestWithItsOwnBrokers_whenShown_thenItsBarIsUnchangedAndSettingsOffersTheMove", async () => {
    await open("Order Avro");
    await expect($("#kafka-brokers")).toHaveValue("{{kafkaBrokers}}");
    await expect($("#kafka-connection")).not.toBeExisting();
    await expect($("#request-tab-auth")).toBeExisting();

    await $("#request-tab-settings").click();
    await expect($("#kafka-move")).toBeDisplayed();
    await both("kafka-own-brokers", async () => {
      await $("#kafka-move").scrollIntoView();
    });
    await both("kafka-own-picker", async () => {
      await $("#kafka-connections").click();
      await expect($("#kafka-connection-list")).toBeDisplayed();
      await expect($("#kafka-connection-move")).toHaveText("Move to a connection");
    });
    await browser.keys("Escape");
  });

  it("givenOwnBrokers_whenMoved_thenOnlyThatRequestNamesTheNewConnection", async () => {
    const untouched = requestFile("Order Proto");
    await both("kafka-move", async () => {
      await $("#kafka-move").click();
      await expect($("#ask-name-note")).toHaveText(
        "Moves the brokers, login, TLS and schema registry into .postman/connections.yaml. Postman cannot send this request afterwards. A variable set on the collection is read by a run, but not by a connection test.",
      );
    });
    await $("#ask-name").setValue("payments_events");
    await $("#ask-submit").click();

    await expect($("#kafka-connection")).toHaveValue("payments_events");
    await expect($("#kafka-brokers")).not.toBeExisting();
    await expect($("#request-tab-auth")).not.toBeExisting();
    const moved = requestFile("Order Avro");
    expect(moved).toContain("preman:\n  connection: payments_events");
    expect(moved).not.toContain("{{kafkaBrokers}}");
    expect(moved).toContain("# An Avro value in the Confluent wire format");
    expect(connectionsFile()).toContain("payments_events:\n  kind: kafka");
    expect(requestFile("Order Proto")).toBe(untouched);
  });

  it("givenAMatchingConnection_whenThePickerOpens_thenItOffersToUseIt", async () => {
    await open("Order Created");
    await $("#kafka-connections").click();
    await $("#kafka-connection-move").click();
    await $("#ask-name").setValue("local_events");
    await $("#ask-submit").click();
    await expect($("#kafka-connection")).toHaveValue("local_events");

    await open("Order Proto");
    await $("#kafka-connections").click();
    await expect($("#kafka-connection-use")).toHaveText("Use local_events");
    await $("#kafka-connection-use").click();
    await expect($("#kafka-connection")).toHaveValue("local_events");
    await saveRequest();
    expect(requestFile("Order Proto")).toContain("connection: local_events");
  });

  it("givenARequestOnAConnection_whenItIsPickedAndSent_thenItReachesThatCluster", async () => {
    await open("Order Avro");
    await both("kafka-picker", async () => {
      await $("#kafka-connections").click();
      await expect($(`#kafka-connection-list [data-connection='${CLUSTER}']`)).toBeDisplayed();
      await expect($("#kafka-connection-new")).toHaveText("New connection");
    });
    await $(`#kafka-connection-list [data-connection='${CLUSTER}'] button`).click();
    await expect($("#kafka-connection")).toHaveValue(CLUSTER);
    await $("#request-tab-body").click();
    await expect($("#kafka-avro-note")).toHaveText(`Avro reads its schema from the registry of ${CLUSTER}.`);
    await saveRequest();

    await $("#request-send").click();
    await expect($("#response-pane[data-status='done']")).toBeExisting({ wait: GIVE_UP_MS });
    await expect($("#response-failure")).not.toBeExisting();
    await both("kafka-request");
  });

  // WebDriver's pointer does not set :hover in the headless box; keyboard focus opens the same card.
  it("givenTheVerb_whenFocused_thenTheClusterItsLoginAndTlsAreNamed", async () => {
    await both("kafka-target", async () => {
      await browser.execute(() => document.querySelector<HTMLElement>("#kafka-target")?.focus());
      await expect($("#kafka-target-card")).toBeDisplayed();
      await expect($("#kafka-target-brokers")).toHaveText(cluster);
      await expect($("#kafka-target-login")).toHaveText(`PLAIN as ${USER}, TLS off`);
      await expect($("#kafka-target-card")).not.toHaveText(expect.stringContaining(PASSWORD));
    });
  });

  it("givenANarrowWindow_whenARequestIsOnAConnection_thenItsBarStillFits", async () => {
    const original = await browser.getWindowSize();
    await browser.setWindowSize(NARROW.width, NARROW.height);
    await expect($("#request-send")).toBeDisplayedInViewport();
    await expect($("#kafka-connection")).toBeDisplayedInViewport();
    const [formEnd, responseStart] = await browser.execute(() => {
      const form = document.querySelector("#kafka-message");
      const response = document.querySelector("#response-pane");
      const clipped = form !== null && getComputedStyle(form).overflowY === "auto";
      return [
        clipped ? form.getBoundingClientRect().bottom : Number.POSITIVE_INFINITY,
        response?.getBoundingClientRect().top ?? 0,
      ];
    });
    expect(formEnd).toBeLessThanOrEqual(responseStart ?? 0);
    await both("kafka-request-900");
    await browser.setWindowSize(original.width, original.height);
  });

  it("givenRequestsOnAConnection_whenItsUsesAreShown_thenEachWearsItsVerb", async () => {
    await open("Order Feed");
    await $("#kafka-connections").click();
    await $(`#kafka-connection-list [data-connection='${CLUSTER}'] button`).click();
    await saveRequest();

    await openConnection(CLUSTER);
    await $("#connection-tab-used-by").click();
    await browser.waitUntil(async () => (await $$("#connection-used-by [data-request]").length) === 2);
    const uses = (await $("#connection-used-by").getText()).replaceAll("\n", " ");
    expect(uses).toContain("PRODUCE");
    expect(uses).toContain("CONSUME");
    await both("kafka-used-by");
  });

  it("givenANewKafkaRequest_whenItOpens_thenItStartsFromAConnection", async () => {
    await open("Order Created");
    await $("#create-node").click();
    await $("label=Kafka producer").click();
    await $("#ask-create-name").setValue("Refund Issued");
    await $("#ask-submit").click();

    await expect($("#kafka-connection")).toHaveValue("");
    await expect($("#kafka-brokers")).not.toBeExisting();
    expect(requestFile("Refund Issued")).toContain("connection:");
    expect(requestFile("Refund Issued")).not.toContain("url:");
  });

  it("givenNoBrokerThatAnswers_whenSent_thenTheFailureNamesTheBroker", async () => {
    const dead = `127.0.0.1:${await freePort()}`;
    await openConnection("local_events");
    await commit("#connection-brokers", dead);
    await save();
    await open("Order Created");
    await $("#request-send").click();

    await expect($("#response-failure")).toBeDisplayed({ wait: GIVE_UP_MS });
    await expect($("#response-failure")).toHaveText(expect.stringContaining(`could not connect to Kafka at ${dead}`));
    await both("kafka-unreachable");
  });
});
