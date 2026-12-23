/**
 * How a Redis command is coloured: the words the engine reads as the command and its options, and
 * nothing inside a quoted argument.
 */
import { ensureSyntaxTree } from "@codemirror/language";
import { EditorState } from "@codemirror/state";
import { describe, expect, it } from "bun:test";

import { redisTemplate } from "../src/ui/redis.js";

const PARSE_MS = 1000;

/** Each coloured run of the text as `tag:text`, in order. */
function painted(doc: string): string[] {
  const state = EditorState.create({ doc, extensions: redisTemplate() });
  const tree = ensureSyntaxTree(state, doc.length, PARSE_MS);
  if (tree === null) throw new Error("the command was not parsed");
  const runs: string[] = [];
  tree.iterate({
    enter(node) {
      if (node.node.firstChild === null && node.from < node.to && !node.type.isTop) {
        runs.push(`${node.name}:${doc.slice(node.from, node.to)}`);
      }
    },
  });
  return runs;
}

describe("the Redis command editor", () => {
  it("given a command with options, when painted, then its words and numbers stand out", () => {
    expect(painted("set cart:{{userId}}:lock 1 EX 30")).toEqual(["keyword:set", "number:1", "keyword:EX", "number:30"]);
  });

  it("given a quoted argument over two lines, when painted, then all of it is one string", () => {
    expect(painted('SET note "paid EX 30\n2 items" NX')).toEqual([
      "keyword:SET",
      'string:"paid EX 30',
      'string:2 items"',
      "keyword:NX",
    ]);
  });

  it("given a note above the command, when painted, then the command word is still the first", () => {
    expect(painted("# the open cart\nGET cart#1")).toEqual(["comment:# the open cart", "keyword:GET"]);
  });
});
