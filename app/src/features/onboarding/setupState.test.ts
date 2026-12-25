import { afterEach, describe, expect, it, vi } from "vitest";
import { firstLaunch, initialSetup, parseSetup, readSetup, saveSetup } from "./setupState";
import { WELCOME_DISMISSED } from "./steps";

afterEach(() => vi.unstubAllGlobals());

describe("first launch", () => {
  it("welcomes new profiles and respects projects or an earlier dismissal", () => {
    expect(firstLaunch(false)).toEqual(initialSetup);
    expect(firstLaunch(true).step).toEqual("existing");
    vi.stubGlobal("localStorage", { getItem: (key: string) => key === WELCOME_DISMISSED ? "1" : null });
    expect(firstLaunch(false).step).toEqual("existing");
  });

  it("resumes a choice without persisting diagnostics or paths", () => {
    const storage = new Map<string, string>();
    vi.stubGlobal("localStorage", { setItem: storage.set.bind(storage), getItem: storage.get.bind(storage) });
    const interrupted = { step: "agents", agent: "claude" } as const;
    expect(saveSetup(interrupted)).toBe(true);
    expect(readSetup()).toEqual(interrupted);
    expect(Array.from(storage.values())).toEqual([JSON.stringify(interrupted)]);
    expect(saveSetup({ step: "done", agent: null })).toBe(true);
    expect(readSetup()).toEqual({ step: "done", agent: null });
  });

  it("rejects corrupt or obsolete progress and ignores unknown agents", () => {
    for (const raw of [null, "not json", "3", "{}", '{"step":"bad"}']) expect(parseSetup(raw)).toBeNull();
    expect(parseSetup('{"step":"agents","agent":"untrusted","version":"1.2.3"}')).toEqual({ step: "agents", agent: null });
  });

  it("handles unavailable storage without preventing entry", () => {
    const denied = () => { throw new Error("denied"); };
    vi.stubGlobal("localStorage", { getItem: denied, setItem: denied });
    expect(readSetup()).toBeNull();
    expect(saveSetup(initialSetup)).toBe(false);
    expect(firstLaunch(false)).toEqual(initialSetup);
  });
});
