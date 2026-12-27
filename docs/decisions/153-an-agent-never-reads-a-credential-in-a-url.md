# 153: An agent never reads a credential in a url

Status: Proposed; amends 092 and 095

## Decision

Whatever an agent reads over MCP shows the value of a url's query parameter as `••••••` when the parameter's name looks
like a credential, by the rule that already masks headers and variables (`is_secret`). This holds for every kind of
request.

- **It happens in one place.** Every tool answers through `Server::serve`, which masks each string of an answer, and
  each line of a refusal. A test holds that no other code makes an answer. A tool added later is covered without
  knowing about it.
- **A url is looked for in text, not only in url fields**: in bodies, console lines, errors, messages and headers such
  as `Location`. Escaped and percent-encoded separators count, and so does a url inside another url's parameter.
- **What has no `?` is masked by its shape**: the `queryParams` of a request file, an API key sent in the query, a mock
  call's query, and a url a script prints as an object.
- **A value that is only a `{{variable}}` stays**, because it says where the credential is and not what it is.
- **The mask is never written.** `write_request` puts the value back where the line is as the agent read it. Every other
  text with the mask is refused, and so is one that would make a hidden value readable, such as renaming
  `access_token` to `page`.
- **Nor can it be guessed.** `search`, `list_history` and `edit_tab` match what the agent is shown. Matching the real
  text would let an agent find a value a few characters at a time.
- **Only what agents read changes.** The window, the command line, the reports and the history file keep the url as it
  was sent.

An agent also stops only runs an agent started. `cancel_run` took any run's id, and could have ended a connection the
person opened.

## Rationale

A browser cannot set headers on a WebSocket handshake, so tokens in urls are common there, and preman now runs those
requests (152). 095 masked headers in `read_history` and left urls alone.

**Not in each tool.** About twenty tools answer with a url somewhere, and some only inside an error. The first one
forgotten would leak without anybody seeing it.

**Not in the history file.** 095 keeps what was sent, for the person who looks for what went wrong.

**Not every parameter.** An agent needs the rest of the url to debug a request.

## Consequences

- It is a guess by name. `sig`, `code` and `api-key` are not on the list, and `pageToken` is masked though it is no
  secret. A password before the `@` of a url and a secret in its path are not masked.
- It stops a credential from reaching an agent by accident. It does not stop an agent that wants one: whoever may run
  scripts can print a value in another form. The switches in Settings are the protection, as 092 says.
- A command from `as_command` with a masked value does not run as it is.
- A long body is masked too, so a response that hands out a url with a token reads differently to an agent than to the
  person.
- `edit_tab` cannot change the text between two masked values of one line, and a file that is not valid YAML has all its
  `queryParams` hidden.
