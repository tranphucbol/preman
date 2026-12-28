# Scripts

A request's scripts are a list, each with `type`, `language: text/javascript` and `code`.

| Request    | Before                           | During      | After                          |
| ---------- | -------------------------------- | ----------- | ------------------------------ |
| HTTP       | `beforeRequest`                  |             | `afterResponse`                |
| gRPC       | `beforeInvoke`                   | `onMessage` | `afterResponse`                |
| Kafka      | `beforeProduce`, `beforeConsume` |             | `afterProduce`, `afterConsume` |
| SQL, Redis | `beforeRequest`                  |             | `afterResponse`                |
| WebSocket  | `beforeRequest`                  | `onMessage` | `afterResponse`                |

On a collection or folder every type carries its protocol, and one without a prefix is skipped with
a warning:

```yaml
# postman/collections/Signed/.resources/definition.yaml
$kind: collection
name: Signed
description: Calls that carry a signature.
order: 2000
auth:
  type: noauth
scripts:
  - type: http:beforeRequest
    language: text/javascript
    code: |-
      pm.request.headers.upsert({ key: "X-Request-ID", value: pm.variables.replaceIn("{{$guid}}") });
```

They run from the collection inwards, also when one request is run alone.

1. [What a script sees](#what-a-script-sees)
2. [Rules that keep a script working in Postman too](#rules-that-keep-a-script-working-in-postman-too)
3. [Shared code](#shared-code)
4. [Tests](#tests)

## What a script sees

Variables are resolved once, **after** the pre-request scripts, as in Postman:

- `pm.request` still holds its `{{tokens}}`. A script that needs the values, to sign them for
  example, resolves them with `pm.variables.replaceIn(...)`.
- A variable the script sets is used by the same request.
- `auth` is applied last and replaces a header of the same name.

This signs a JSON body. It sends exactly the text it signed:

```yaml
# postman/collections/Signed/Pay Order.request.yaml
$kind: http-request
name: Pay Order
description: |-
  `POST /v1/payments`. The signature is HMAC-SHA256 of the body, see `internal/http/sign.go:12`.
  Changes data.
url: "{{http_url}}/v1/payments"
method: POST
body:
  type: json
  content: |-
    {
      "order_id": "{{order_id}}",
      "amount_minor": 150000
    }
scripts:
  - type: beforeRequest
    language: text/javascript
    code: |-
      const body = JSON.parse(pm.variables.replaceIn(pm.request.body.raw));
      body.sent_at = Date.now();
      const text = JSON.stringify(body);
      const key = pm.variables.get("signing_key");
      pm.request.body.raw = text;
      pm.request.headers.upsert({
        key: "X-Signature",
        value: CryptoJS.HmacSHA256(text, key).toString(CryptoJS.enc.Hex),
      });
order: 1000
```

## Rules that keep a script working in Postman too

- Wrap `await` in an async function and end it with a `.catch` that throws again. Postman refuses
  `await` at the top level.
- Use the object form, `upsert({ key, value })`. The two-argument form is preman's own.
- Do not change a gRPC message or its metadata through `pm.request`; only preman supports it. Set a
  variable and put its `{{token}}` in the message.
- Libraries come from `require(...)`: `ajv`, `atob`, `btoa`, `chai`, `cheerio`, `crypto-js`,
  `csv-parse/lib/sync`, `lodash`, `moment`, `tv4`, `uuid`, `xml2js`. `CryptoJS` and `_` are there
  without it. There is no `fetch`, `process` or file access.

`pm.sendRequest` makes a real HTTP call. Name each host in the plan:

```yaml
# postman/collections/Signed/Pay With Fresh Token.request.yaml
$kind: http-request
name: Pay With Fresh Token
description: Fetches a token from `{{http_url}}/token` first, then pays. Changes data.
url: "{{http_url}}/v1/payments"
method: POST
headers:
  Authorization: "Bearer {{payment_token}}"
body:
  type: json
  content: |-
    { "order_id": "{{order_id}}" }
scripts:
  - type: beforeRequest
    language: text/javascript
    code: |-
      const send = (options) =>
        new Promise((resolve, reject) => {
          pm.sendRequest(options, (error, response) => (error ? reject(error) : resolve(response)));
        });

      (async () => {
        const url = pm.variables.replaceIn("{{http_url}}/token");
        const response = await send({ url, method: "POST" });
        pm.variables.set("payment_token", response.json().token);
      })().catch((error) => {
        console.error(`no token: ${error.message}`);
        throw error;
      });
order: 2000
```

`pm.variables.set` lasts for the run. `pm.environment.set` is written to the environment file when the
run ends, so use it only for a value a later run needs, and not for a secret in a shared environment.

## Shared code

Share code only when several requests repeat real signing or key logic, and only after the user agreed.
First try a collection script, as above. Postman's idiom, a library kept in a variable and loaded with
`eval`, needs `safeEval: true` in `.postman/preman.yaml` or `--safe-eval` on the run.

## Tests

- `pm.test` takes a synchronous function. A failed test exits `4`; the other tests still run.
- Assert what the contract promises: a documented status, a field the schema guarantees, a documented
  error body. Do not assert example values the server is free to change.
- HTTP scripts run for any status received, `401` included. gRPC ones run only for `OK`.
