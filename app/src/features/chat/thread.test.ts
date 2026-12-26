import { describe, expect, it } from "vitest";
import type { ChatEvent } from "../../proto/ChatEvent";
import type { ChatEventBody } from "../../proto/ChatEventBody";
import { applyEvents, emptyThread, endedText, initials, revealed, typingText } from "./thread";

const ann = { id: "ann", name: "Ann" };
const events = (...bodies: ChatEventBody[]): ChatEvent[] => bodies.map((body, i) => ({ seq: i + 1, at_ms: 0, body }));

const story = events(
  { kind: "title", title: "Fix it" },
  { kind: "turn", turn: { id: "t", state: "running" } },
  { kind: "message", message: { id: "1", turn: "t", author: ann, text: "Fix it" } },
  { kind: "delta", turn: "t", message: "a", text: "On " },
  { kind: "tool", tool: { id: "x", turn: "t", name: "Bash", title: "ls", status: "running" } },
  { kind: "delta", turn: "t", message: "a", text: "it" },
  { kind: "message", message: { id: "a", turn: "t", text: "On it." } },
  { kind: "queue", items: [{ id: "2", author: ann, text: "next" }], paused: false },
  { kind: "turn", turn: { id: "t", state: "stopped", stopped_by: ann } },
);

describe("applyEvents", () => {
  it("builds the thread", () => {
    const thread = applyEvents(emptyThread, story)!;
    expect(thread).toMatchObject({ seq: 9, title: "Fix it", running: false, paused: false });
    expect(thread.items.map((item) => item.type)).toEqual(["message", "message", "tool", "ended"]);
    expect(thread.items[1]).toMatchObject({ text: "On it.", author: undefined });
    expect(thread.items[2]).toMatchObject({ tool: { status: "failed" } });
    expect(thread.queue).toHaveLength(1);
  });

  it("gives the same thread however the events are cut and repeated", () => {
    const whole = applyEvents(emptyThread, story);
    for (let cut = 0; cut <= story.length; cut++) {
      const first = applyEvents(emptyThread, story.slice(0, cut))!;
      expect(applyEvents(first, story.slice(Math.max(0, cut - 2)))).toEqual(whole);
    }
  });

  it("notices missing events and leaves the old state alone", () => {
    const before = applyEvents(emptyThread, story.slice(0, 3))!;
    const copy = structuredClone(before);
    expect(applyEvents(before, story.slice(4))).toBeNull();
    applyEvents(before, story.slice(3));
    expect(before).toEqual(copy);
  });
});

it("says who stopped a turn and why one failed", () => {
  expect(endedText({ id: "t", state: "stopped", stopped_by: ann })).toBe("Ann stopped the agent.");
  expect(endedText({ id: "t", state: "interrupted" })).toContain("not resumed");
  expect(endedText({ id: "t", state: "failed", error: "usage_limit" })).toContain("no usage left");
});

it("names who is typing, but not oneself", () => {
  const people = ["Ann", "Bea", "Cy"].map((name) => ({ member: { id: name.toLowerCase(), name }, typing: true }));
  expect(typingText(people, "ann")).toBe("Bea and Cy are typing…");
  expect(typingText(people.slice(0, 1), "ann")).toBe("");
  expect(typingText(people, undefined)).toBe("3 people are typing…");
});

it("spells out characters that hide part of a command", () => {
  expect(revealed("ls\n\t-la é 你好")).toBe("ls\n\t-la é 你好");
  expect(revealed("rm \u202e/x\r\u001b[2K")).toBe("rm \\u{202e}/x\\u{d}\\u{1b}[2K");
});

it("makes initials", () => {
  expect(["Ann Lee Oh", "bea", " "].map(initials)).toEqual(["AO", "B", "?"]);
});
