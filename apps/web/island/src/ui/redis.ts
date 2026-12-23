/**
 * A Redis request's one command (record 138), coloured enough to be read at a glance: the command
 * and its option words, the numbers, the quoted arguments, and the `{{token}}` paint every body has.
 *
 * Not a grammar of Redis commands: which arguments are options differs per command and per server
 * module. A word in capitals after the first is an option in every command that has any (`EX`,
 * `COUNT`, `WITHSCORES`), and a key written so is rare enough to wear the colour.
 */
import { StreamLanguage, type StreamParser } from "@codemirror/language";
import type { Extension, StateField } from "@codemirror/state";

import { withVariables } from "./sql.js";
import type { UnresolvedNames } from "./template.js";

const KEYWORD_TAG = "keyword";
const NUMBER_TAG = "number";
const STRING_TAG = "string";
const COMMENT_TAG = "comment";
const PLAIN_TAG = null;

const NUMBER = /^-?\d+(?:\.\d+)?$/;
const OPTION = /^[A-Z]{2,}$/;
const DOUBLE_QUOTE = '"';
const SINGLE_QUOTE = "'";
const ESCAPE = "\\";
const COMMENT = "#";

interface RedisState {
  /** Whether the command word has been read. */
  started: boolean;
  /** The quote an argument opened with, when it runs on to the next line. */
  quote: string | undefined;
}

type Stream = Parameters<StreamParser<RedisState>["token"]>[0];

function eatQuoted(stream: Stream, state: RedisState): void {
  for (let next = stream.next(); next !== undefined; next = stream.next()) {
    if (next === ESCAPE) stream.next();
    else if (next === state.quote) {
      state.quote = undefined;
      return;
    }
  }
}

const redisParser: StreamParser<RedisState> = {
  name: "redis-command",
  startState: () => ({ started: false, quote: undefined }),
  copyState: (state) => ({ ...state }),
  token(stream, state) {
    if (state.quote !== undefined) {
      eatQuoted(stream, state);
      return STRING_TAG;
    }
    const lineStart = stream.sol();
    if (stream.eatSpace()) return PLAIN_TAG;
    const next = stream.peek();
    // The engine skips a whole line that starts with `#`; one further in is part of an argument.
    if (next === COMMENT && (lineStart || stream.string.slice(0, stream.pos).trim() === "")) {
      stream.skipToEnd();
      return COMMENT_TAG;
    }
    const first = !state.started;
    state.started = true;
    if (next === DOUBLE_QUOTE || next === SINGLE_QUOTE) {
      state.quote = next;
      stream.next();
      eatQuoted(stream, state);
      return STRING_TAG;
    }
    const from = stream.pos;
    stream.eatWhile(/\S/);
    const word = stream.string.slice(from, stream.pos);
    if (first || OPTION.test(word)) return KEYWORD_TAG;
    return NUMBER.test(word) ? NUMBER_TAG : PLAIN_TAG;
  },
};

export const redisCommand = StreamLanguage.define(redisParser);

export function redisTemplate(unresolved?: StateField<UnresolvedNames>): Extension {
  return [redisCommand, ...withVariables(redisCommand, unresolved)];
}
