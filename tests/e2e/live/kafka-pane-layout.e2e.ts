import { $, $$, browser, expect } from "@wdio/globals";
import { closeAll, closeSettings, open, pick, waitForTree } from "../support.js";

// The consumer's records beside the request (record 142), against the fake broker this file gets.
const FIXTURE_ROW_COUNT = 7;
const ROOMY = { width: 1440, height: 900 };
const SWITCH = "#toggle-beside";
/** What the value column keeps of a row in the narrowest pane it is read in. */
const VALUE_MIN_PX = 100;

async function produce(offset: number): Promise<void> {
  await open("Order Created");
  await $("#request-send").click();
  await expect($("#kafka-written-offset")).toHaveText(String(offset));
}

/** The records' column names, and the narrowest value cell on screen. */
function records(): Promise<{ heads: string[]; value: number }> {
  return browser.execute(() => {
    const list = document.getElementById("kafka-messages");
    const heads = [...(list?.previousElementSibling?.children ?? [])].map((head) => head.textContent ?? "");
    const values = [...document.querySelectorAll("#kafka-messages [data-seq] > button > span:last-of-type")];
    return { heads, value: Math.min(...values.map((cell) => cell.getBoundingClientRect().width)) };
  });
}

describe("a Kafka read beside its request", () => {
  before(async () => {
    await closeSettings();
    await browser.setWindowSize(ROOMY.width, ROOMY.height);
    await waitForTree(FIXTURE_ROW_COUNT);
    await pick("#environment-select", "local");
    await produce(0);
    await produce(1);
  });

  after(closeAll);

  it("givenRecordsInAWidePane_whenShown_thenEveryColumnIsThere", async () => {
    await open("Order Feed");
    await $("#request-send").click();
    await expect($$("#kafka-messages [data-seq]")).toBeElementsArrayOfSize(2);
    expect((await records()).heads).toEqual(["Time", "Partition", "Offset", "Key", "Value"]);
  });

  it("givenRecords_whenTheyStandBesideTheRequest_thenTheValueKeepsRoomToBeRead", async () => {
    await $(SWITCH).click();
    await expect($("[data-view]")).toHaveAttribute("data-view", "beside");
    // The rows are the ones the read brought: the switch paints them again and reads nothing.
    await expect($$("#kafka-messages [data-seq]")).toBeElementsArrayOfSize(2);
    const { heads, value } = await records();
    expect(heads).toEqual(["Time", "Offset", "Key", "Value"]);
    expect(value).toBeGreaterThan(VALUE_MIN_PX);
    await $(SWITCH).click();
    await expect($("[data-view]")).toHaveAttribute("data-view", "below");
    expect((await records()).heads).toContain("Partition");
  });
});
