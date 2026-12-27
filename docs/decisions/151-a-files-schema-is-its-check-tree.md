# 151: A file's schema is its check tree

Status: Accepted

## Decision

What a workspace file may hold is described in one place: the check tree preman reads the file with.

- **A field of a tree says in a sentence what it is for**, beside its key and its type. It can also list the values a
  run knows when others are allowed, and name keys the check lets through as they are.
- **The JSON Schema is made from the trees**, by the crate `preman-schema`. It is draft-07, the version editors read
  best. Nothing is stored: a schema is what this preman does.
- **A key preman does not know stays allowed**, in the check and in the schema. A value list that a run does not
  enforce is offered and does not refuse others.
- **A debug build stops when code reads a key its tree does not declare.** The checked map remembers its tree, and
  `get` of another key panics with the caller's line. A release build has neither the field nor the check.
- **A field nothing reads says so.** It is marked `unread`, and a test runs a workspace with every field to hold that
  each one is read or marked.
- **preman never writes an editor's settings.** People paste the setting.

## Rationale

The fields were known only to the code. A person, or a coding agent, had to find an example that already used the one
they needed. A page written by hand is wrong as soon as a field is added, and nothing says so.

Rejected:

- **A second description beside the trees**, in JSON or Markdown. Tests could compare the keys and the types, but two
  lists would still have to be edited for one field.
- **Types with derived schemas (`schemars`).** The trees hold the order of zod's errors, which is recorded. Types would
  replace the reader for the sake of its description.
- **Refusing unknown keys.** Postman writes keys preman does not know, and a newer Postman will write more.
- **A lint for undeclared reads.** Many readers get the map through two or three calls; only a run knows which tree it
  came from.

## Consequences

- A new field needs a sentence and a reader, or a test fails. The sentence itself is not tested: whoever changes what
  a field does has to change it too.
- Every fixture file, and each file with one value replaced or one key removed, gets the same answer from the schema
  and from the loader, with two exceptions. A changed mock may still load where the schema marks it: preman ignores most
  wrong values there without a word, and warns only about the port, a scenario listed twice and a script it cannot use.
  And no loader refuses a request of an unknown `$kind`, so the test holds the schema to the tree itself.
- The tag sees `get` and `contains_key`. It misses `iter`, `get_mut`, `remove`, keys inside a value that is only loosely
  checked, readers that turn the checked value into JSON first, and those that read a file before its check. For a
  declared field read in such a way, the test names the file that reads it and holds that the file has the key. That is
  weaker than a run.
- The mock's tree describes `config.yaml` only. The loader still reads that file by hand, because it lists a
  mock with a wrong value instead of failing.
- A debug build can stop where a release build would read an undeclared key and go on.
- The sentences are part of the binary.
