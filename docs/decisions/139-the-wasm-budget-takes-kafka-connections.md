# 139: The wasm budget takes Kafka connections

Status: Accepted; amends 127 and 130 (the wasm budget)

## Decision

The embedded page's wasm is held to 5.5 MiB (5,767,168 B), in place of the 5 MiB that
[127](127-the-wasm-budget-takes-the-code-mock-pane.md) set and
[130](130-the-page-budget-takes-grpc-streams.md) kept. It is the first quarter MiB at least 4% over
the page with Kafka connections in the window, the rule
[106](106-the-page-weighs-what-it-carries.md) set, weighed as `tests/e2e/perf/launch.e2e.ts` weighs
it on a release web build:

| Build                                | wasm        | whole page  |
| ------------------------------------ | ----------- | ----------- |
| `f2274710`, `main` before the branch | 5,439,515 B | not weighed |
| `21f32864`, with Kafka connections   | 5,502,656 B | 6,473,989 B |
| budget                               | 5,767,168 B | 6,553,600 B |
| budget over the build                | +4.8%       | +1.2%       |

The whole-page line holds at 6.25 MiB, 79,611 B above the page, and stays. Every other budget of
079, 106, 121, 125, 127 and 130 stands as it was.

## Rationale

`main` was over the wasm line before this branch touched it: 5,439,515 B is 196,635 B over 5 MiB.
The last figure in `docs/performance.md` dates from 130, before SQL landed, and no CI workflow
weighs the page, so nothing reported the crossing. This branch adds 63,141 B of wasm (+1.2%) for
the window's part of Kafka connections. The best compiler setting tried to win bytes back saved
about 35 KB, which is not enough to bring the page under 5 MiB, so the build is unchanged.

5.25 MiB would sit 0.04% over the page, far under 106's 4%, so the line moves half a MiB, as 121,
127 and 130 moved theirs. 5.5 MiB is 4.8% over. The other way was to cut the page until it fits
5 MiB again, which would have meant removing 259,776 B, four times what this branch adds and most
of it code the branch did not write.

## Consequences

- The wasm has 264,512 B before it reopens this, and the whole page 79,611 B. The whole page is the
  nearer line now, 1.2% over the page.
- The cost is a larger page to load: the webview compiles the wasm before anything shows.
- Nobody is warned when the page grows. No CI workflow runs the weight row, so it stays a local
  check, as 106 and 130 found, and the next crossing can again go unseen until someone weighs the
  page.
- `docs/performance.md` and the perf spec's constant follow.
