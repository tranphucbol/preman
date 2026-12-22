import { $, $$, expect } from "@wdio/globals";
import { closeAll, closeSettings, pick, unstyledClasses, waitForTree } from "../support.js";

// The sample's connections: two databases and one Kafka cluster (`crates/preman-protocol/src/sample.rs`).
const FIXTURE_ROW_COUNT = 7;
const CLUSTER = "orders_events";

async function openConnection(name: string): Promise<void> {
  await $(`#sidebar-connections [data-connection='${name}'] button`).click();
  await expect($("#breadcrumb")).toHaveText(expect.stringContaining(name));
}

describe("the saved connections", () => {
  before(async () => {
    await closeSettings();
    await waitForTree(FIXTURE_ROW_COUNT);
  });

  afterEach(closeAll);

  it("givenDatabasesAndACluster_whenListed_thenOneListHoldsThemInFileOrder", async () => {
    const names = await $$("#sidebar-connections [data-connection]").map((row) => row.getAttribute("data-connection"));
    expect(names).toEqual(["orders_db", "ledger", CLUSTER]);
  });

  it("givenACluster_whenOpened_thenItsFormHoldsBrokersAndNoUrl", async () => {
    await openConnection(CLUSTER);

    await expect($("#connection-brokers")).toHaveValue("broker-1.events.internal:9093, broker-2.events.internal:9093");
    await expect($("#connection-url")).not.toBeExisting();
    expect(await unstyledClasses("#connection-editor")).toEqual([]);
  });

  it("givenNoLogin_whenAMechanismIsPicked_thenUserAndPasswordAppear", async () => {
    await openConnection(CLUSTER);
    await expect($("#connection-user")).not.toBeExisting();

    await pick("#connection-sasl", "scram-sha-512");

    await expect($("#connection-user")).toBeDisplayed();
    await expect($("#connection-password")).toBeDisplayed();
  });

  it("givenANewConnection_whenItsKindIsSwitched_thenTheFormFollows", async () => {
    await $("#sidebar-new-connection").click();
    await pick("#connection-kind", "kafka");
    await expect($("#connection-brokers")).toBeDisplayed();
    await expect($("#connection-test")).toBeDisabled();

    await pick("#connection-kind", "postgres");
    await expect($("#connection-url")).toBeDisplayed();
    await expect($("#connection-brokers")).not.toBeExisting();
  });

  it("givenACluster_whenTested_thenBrokersAndTopicsAreNamed", async () => {
    await openConnection(CLUSTER);
    await $("#connection-test").click();

    await expect($("#connection-test-tag")).toHaveText("CONNECTED");
    const rows = (await $("#connection-test-result").getText()).replaceAll("\n", " ");
    expect(rows).toContain("2 in the cluster");
    expect(rows).toContain("Reached, 18 subjects");
  });
});
