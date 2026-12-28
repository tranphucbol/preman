# 155: Text From Elsewhere Cannot Move the Terminal

Status: Accepted

## Decision

The CLI writes a control character to stdout or stderr only when preman itself put it there. Any other
one came from a server, a script or a file, and is printed as `\u001b`. That covers C0, DEL and C1, which
JSON leaves as they are from U+007F on. A tab and a line break stay.

There is one way out: `cli::out` and `cli::err` pass all text through `terminal::settled`. preman marks
its own colours, and the escape that redraws a progress line, with a text that is random in each process.
`settled` takes the marks away and escapes every control character without one.

Two kinds of text are treated in their own way:

| Text                                                                                                                                            | What happens                                                      |
| ----------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------- |
| A value with a line to itself: a test's name, a header, a request path, a row of `list`, `env`, `lint` or `mock list`, a name under "available" | A line break is escaped too, so it cannot start a line of its own |
| A body, a stream's message, a copied command, a JUnit report                                                                                    | Escaped on a terminal. Byte for byte as it came in a pipe or file |

`--json` writes the few raw control characters it held, from U+007F on, as `\u009b`. It is the same JSON
value.

## Rationale

A server's answer could clear the screen, set the window's title, or paint a green result over a red one.

- **Escaping at each place that prints such text** is the smaller change. There are
  many such places, the next one added would be forgotten, and an error message mixes preman's words
  with a server's. With one writer, a forgotten place is escaped, not open.
- **Escaping in a pipe as well** is safer: a piped body can still be shown with `cat`. But people save
  and parse those bytes, and a changed one would be a wrong answer. curl draws the same line.
- **Removing the characters** hides that something was there.
- **Allowing colours from outside** would let a server paint a result.

## Consequences

- A body saved from a pipe and shown with `cat` or `less -R` can still move the terminal, as with curl.
  A CI log that is a pipe gets the body as it came.
- The messages of a WebSocket are the exception among bodies: they are escaped in a pipe too (record 152).
  They are printed between preman's own lines, and `--json` has each of them as it came.
- A command that `preman copy` prints on a terminal is not the exact command when it holds a control
  character. `preman copy … | pbcopy` is.
- Colours that a script puts into `console.log` are shown as text.
- An error, a server's failure message and a script's log may have several lines and keep them. Such a
  line can read like one of preman's, without its colour. The run's status line stands above it.
- An environment's value with several lines, such as a key, is one line of `preman env` with `\n` in it.
  `--json` has the value itself. `preman env set` repeats the value as it was typed.
- Characters that reorder text, such as U+202E, are not control characters and are printed as they are.
- Code that prints a new escape sequence of preman's own has to mark it, or it shows as text.
- The recorded CLI cases did not change: they run through a pipe.
