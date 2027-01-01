# 156: History says which test case a run is for, and preman checks it

Status: Accepted

## Decision

A run can name the test case it is for and what its answer should be. History shows the case as a
tag on each of the run's rows, lists the rows by time or by case, and says whether the answer was
the expected one.

- **How a run says it.** `PREMAN_CASE` and `PREMAN_EXPECT` for `preman run`, `case` and `expect` for
  the MCP tools `run` and `send_tab`. No flag was added, for 095's reason: the CLI's help is a
  recorded case. A person's run may name a case too.
- **The name.** At most 60 characters, its white space collapsed. A longer one is an error before
  anything is sent, because cutting it could make two cases one.
- **The expected value.** `field=value`. The field is a path in the JSON body (`data.items[0].id`),
  or `@status` for the HTTP or gRPC status. The value is compared as text, so `1` matches `1` and
  `"1"`; a value in double quotes matches only a string. `PREMAN_EXPECT` separates several with `;`,
  and all must match. An expected value without a case is an error.
- **Who decides.** preman compares once the run ended, against the response it kept. The last request
  is the one checked; the ones before it are steps. A run that stopped before its last request
  failed, whatever its last answer was. A case without an expected value, or whose body was kept
  cut, is not checked. No request's own tests are read: they describe the usual answer, and a case
  that expects a refusal fails them.
- **What it does not change.** The run's output and exit code, as 095 promises.
- **Flows.** `PREMAN_CASE` tags the requests of a `preman flow run`. `PREMAN_EXPECT` is an error
  there: a flow checks its own values, and it has no single last answer.
- **Storage.** Schema version 5 adds `case_name`, `case_result` and `case_checks` to `entries`.

## Rationale

An agent testing a change sends the same few requests many times. The rows then differ only in their
time, and the status does not help: a case that expects a refusal gets `200` with a code in the
body. The purpose of 095 says why in a sentence, but only in the detail, and it cannot be grouped or
checked.

Letting the agent mark the result was refused. It would put the agent's own claim beside evidence
that is there to check that claim. The cost is that preman sees the response alone: a case about a
log line or a row in a database stays not checked, and its evidence lives elsewhere.

Only one comparison exists, equality. A condition language would be a second one beside the scripts'
`pm.test` and a flow's expressions; a case that needs more writes a test.

## Consequences

- An agent that sends its cases with a script of its own still leaves nothing in History. The skill
  tells agents to send them through preman.
- A case is a name, not a record: two runs with the same name are one case, and the newest run is
  its result. Retention can drop a case's older runs.
- The list's `By case` view has no days: a case's runs can be days apart.
- The names and the values compared are kept in clear, as the rest of the entry is. `read_history`
  masks a compared value whose field looks like a credential.
