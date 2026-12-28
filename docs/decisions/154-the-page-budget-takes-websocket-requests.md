# 154: The page budget takes WebSocket requests

Status: Proposed; amends 130 (the whole-page budget)

## Decision

The whole embedded page is held to 6.75 MiB (7,077,888 B), in place of the 6.25 MiB that
[130](130-the-page-budget-takes-grpc-streams.md) set. It is the first quarter MiB at least 4% over the page with
WebSocket requests in the window, the rule [106](106-the-page-weighs-what-it-carries.md) set, weighed as
`tests/e2e/perf/launch.e2e.ts` weighs it on a release web build:

| Build                                 | wasm                       | whole page                 |
| ------------------------------------- | -------------------------- | -------------------------- |
| before the window had them            | 5,550,020 B                | 6,527,927 B                |
| with WebSocket requests in the window | 5,662,708 B (2.17 MB gzip) | 6,640,806 B (2.48 MB gzip) |
| budget                                | 5,767,168 B (+1.8%)        | 7,077,888 B (+6.6%)        |

The wasm line holds at the 5.5 MiB of [139](139-the-wasm-budget-takes-kafka-connections.md) and stays. Every other
budget stands as it was.

## Rationale

The window's part of [152](152-a-websocket-request-is-a-bounded-session.md) adds 112,688 B of wasm (+2.0%) and
112,879 B in all: the request bar, the saved messages with their unsaved text, the settings, the conversation with its
binary rows, and the serde code for the engine calls behind them. No dependency was added for it. The page had
25,673 B left under 6.25 MiB, so it is 87,206 B over.

6.5 MiB would sit 2.6% over the page, under 106's 4%, so the line moves half a MiB, as 121, 127 and 130 moved theirs.
The other way was to win 87 KB back elsewhere first. Nothing in this work is that large on its own.

## Consequences

- The whole page has 437,082 B before it reopens this, and the wasm 104,460 B.
- The wasm line is the nearer one, 1.8% over the page and under 106's 4%. The next feature with a pane of its own is
  likely to reopen it.
- `docs/performance.md` and the perf spec's constant follow. No CI workflow weighs the page, so it stays a local check.
