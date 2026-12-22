import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocked = vi.hoisted(() => ({ trigger: vi.fn().mockResolvedValue(undefined), invoke: vi.fn().mockResolvedValue(undefined), tauri: false }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocked.invoke, isTauri: () => mocked.tauri }));
vi.mock("web-haptics", () => ({ WebHaptics: class { trigger = mocked.trigger; } }));

describe("interaction feedback preferences", () => {
  let values: Map<string, string>;
  beforeEach(() => {
    vi.resetModules();
    values = new Map();
    mocked.trigger.mockClear();
    mocked.invoke.mockClear();
    mocked.tauri = false;
    vi.stubGlobal("localStorage", { getItem: (key: string) => values.get(key) ?? null, setItem: (key: string, value: string) => values.set(key, value) });
    vi.stubGlobal("navigator", { maxTouchPoints: 0 });
  });
  afterEach(() => vi.unstubAllGlobals());

  it("keeps sounds opt-in and persists both preferences", async () => {
    const feedback = await import("./feedback");
    expect(feedback.getFeedbackPreferences()).toEqual({ haptics: true, sounds: false });
    const listener = vi.fn();
    const unsubscribe = feedback.subscribeFeedback(listener);
    feedback.setFeedbackPreferences({ sounds: true, haptics: false });
    expect(listener).toHaveBeenCalledOnce();
    expect(JSON.parse(values.get("rig.feedback.preferences")!)).toEqual({ haptics: false, sounds: true });
    unsubscribe();
    vi.resetModules();
    expect((await import("./feedback")).getFeedbackPreferences()).toEqual({ haptics: false, sounds: true });
  });

  it("falls back quietly if persistence is unavailable", async () => {
    vi.stubGlobal("localStorage", { getItem: () => { throw new Error("blocked"); }, setItem: () => { throw new Error("blocked"); } });
    const feedback = await import("./feedback");
    expect(feedback.getFeedbackPreferences().sounds).toBe(false);
    expect(() => feedback.setFeedbackPreferences({ sounds: true })).not.toThrow();
    expect(feedback.getFeedbackPreferences().sounds).toBe(true);
  });

  it("does not create audio on unsupported desktop with sound disabled", async () => {
    const audio = vi.fn();
    vi.stubGlobal("AudioContext", audio);
    const feedback = await import("./feedback");
    feedback.playFeedback("selection");
    expect(audio).not.toHaveBeenCalled();
  });

  it("uses web-haptics on mobile only after a user interaction, and honors the preference", async () => {
    vi.stubGlobal("navigator", { maxTouchPoints: 5, userAgent: "Android", platform: "Linux" });
    const feedback = await import("./feedback");
    expect(mocked.trigger).not.toHaveBeenCalled();
    feedback.playFeedback("selection");
    expect(mocked.trigger).toHaveBeenCalledWith("selection");
    feedback.setFeedbackPreferences({ haptics: false });
    vi.resetModules();
    mocked.trigger.mockClear();
    (await import("./feedback")).playFeedback("selection");
    expect(mocked.trigger).not.toHaveBeenCalled();
  });

  it("requests native feedback in Tauri only after interaction", async () => {
    mocked.tauri = true;
    const feedback = await import("./feedback");
    expect(mocked.invoke).not.toHaveBeenCalled();
    feedback.playFeedback("confirm");
    expect(mocked.invoke).toHaveBeenCalledWith("haptic_feedback", { kind: "confirm" });
    expect(mocked.trigger).not.toHaveBeenCalled();
  });

  it("uses mobile feedback for an iPad presenting a desktop user agent in Tauri", async () => {
    mocked.tauri = true;
    vi.stubGlobal("navigator", { maxTouchPoints: 5, userAgent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15)", platform: "MacIntel" });
    const feedback = await import("./feedback");
    feedback.playFeedback("selection");
    expect(mocked.trigger).toHaveBeenCalledWith("selection");
    expect(mocked.invoke).not.toHaveBeenCalled();
  });
});
