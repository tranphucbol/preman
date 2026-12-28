# 153: An agent never reads a credential in a url or a header

Status: Proposed; amends 092 and 095

## Decision

Whatever an agent reads over MCP shows `••••••` for a credential preman can tell is one: the value of a header, of gRPC
metadata and of a url's query parameter whose name looks like a credential, the password in `user:password@`, and the
user when a web url has no password. The name stays. This holds for every kind of request, for what was sent and for
what came back.

- **By value first.** preman knows what it sent. The credentials in the headers, metadata, query and login of an agent's
  runs, and in the headers that came back, are kept in memory, 256 at most, and hidden wherever they turn up: in a
  server's echo, a console line or a failed test, under any name. Also without `Bearer`, as the password inside `Basic`, as
  one cookie's value, and percent-encoded or escaped as in JSON. A value under 8 bytes is left out, because hiding `test`
  everywhere would eat ordinary text.
- **By name second**, for what preman did not send: `is_hidden`, a name that holds `token`, `secret`, `password`,
  `passwd`, `apikey`, `authorization`, `credential` or `private`, or is `cookie` or `set-cookie`. Case, `-` and `_` do not
  decide, so `api-key`, `api_key` and `apiKey` are one. In a url's query, `sig` and names that end in `signature` count
  too. Names known to be harmless do not: `Access-Control-…`, rate limits, `max_tokens`, `pageToken`, `is_private`.
- **It happens in one place.** Every tool answers through `Server::serve`, which masks each string of an answer, and
  each line of a refusal. A test holds that no other code makes an answer. A tool added later is covered without
  knowing about it.
- **A url is looked for in text, not only in url fields**: in bodies, console lines, errors, messages and headers such
  as `Location`. Escaped and percent-encoded separators count, and so does a url inside another url's parameter.
- **What has no `?` is masked by its shape**: the `queryParams`, `headers`, `metadata`, `auth` and variables of a request
  file, a mock call's query, the `-H` words of a command, headers as JSON, and a header a text names, such as
  `Authorization: …` in a log or `authorization: '…'` in a failed test.
- **Masked first, cut second.** A body, a packet or a note is masked with 8 KiB more than the answer shows, so a
  credential at the cut is still seen whole.
- **A value that is only a `{{variable}}` stays**, `Bearer {{token}}` too, because it says where the credential is and not what it is.
- **The mask is never written.** `write_request` puts a value back under the name and in the part of the file it came
  from, and a url where its line is as the agent read it. Every other text with the mask is refused, and so is one that would
  make a hidden value readable, such as renaming `access_token` to `page`. When the open tab has unsaved changes that
  would give another value, it is refused too, and `edit_tab` is named.
- **A guess is not confirmed.** `search`, `list_history` and `edit_tab` match what the agent is shown. Matching the real
  text would let an agent find a value a few characters at a time. `search` counts and cuts what is left after masking.
- **Only what agents read changes.** The window, the command line, the reports and the history file keep what was sent.
  `is_secret`, which decides what a flow run's record holds on disk, is as it was; `is_hidden` is wider and only MCP's.

An agent also stops only runs an agent started. `cancel_run` took any run's id, and could have ended a connection the
person opened.

## Rationale

A browser cannot set headers on a WebSocket handshake, so tokens in urls are common there, and preman now runs those
requests (152). 095 masked headers in `read_history` and left urls alone, and `run` answered the headers it sent in full.

**Not in each tool.** About twenty tools answer with a url somewhere, and some only inside an error. The first one
forgotten would leak without anybody seeing it.

**Not in the history file.** 095 keeps what was sent, for the person who looks for what went wrong.

**Not by name alone.** That was the first version. A review printed the same header six ways that no rule on names knew.
A rule for each shape is never finished, while the value is the same in all of them.

**Not by value alone.** A file, a mock's call or a person's run shows credentials no agent's run has sent.

**Not every parameter.** An agent needs the rest of the url to debug a request.

## Consequences

- It is still a guess, and these stay readable: a name the rule does not know, such as `code`, `key` or `jwt`; a secret in a
  url's path; a field of a body, such as `"token"`, whose value preman did not send; a value under 8 bytes, or one changed in
  another way than those above, where no name tells; a token beside a password, as in `https://TOKEN:x@host`; a password
  with an unescaped `/` after digits, `#` or quote; the rest of a value after a space in a url that has no quotes; a number as a header's value in JSON.
- In a request file: a `{key, value}` row that is commented out, a value that another place names with a YAML alias, and a
  secret written into a script.
- What the engine itself cuts, a flow packet's first 512 bytes or a Kafka record's first 1,024 characters, can end in the first part
  of a value that no name tells.
- The values are kept for the whole app until it closes or 256 newer ones come. An ordinary word of 8 bytes that was sent
  as a credential is hidden everywhere until then.
- It stops a credential from reaching an agent by accident. It does not stop an agent that wants one: whoever may run
  scripts can print a value in another form. The switches in Settings are the protection, as 092 says.
- An agent can still use a credential it cannot read: it may change a request's host and send it there, as before.
- `import_request` with a url that has a login needs a `name`.
- A text that would take too long to search, which only one made for it does, is masked from there on.
- A command from `as_command` with a masked value does not run as it is.
- A long body is masked too, so a response that hands out a url with a token reads differently to an agent than to the
  person.
- `edit_tab` cannot change the text between two masked values of one line, and a file that is not valid YAML has every
  value under `queryParams`, `headers`, `metadata`, `auth` and its variables hidden. `write_request` does not put a value back
  into or from such a file.
