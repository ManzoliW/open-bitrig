import { invoke, isTauri } from "@tauri-apps/api/core";
import { WebHaptics } from "web-haptics";

export type FeedbackPreferences = { haptics: boolean; sounds: boolean };
const KEY = "rig.feedback.preferences";
const defaults: FeedbackPreferences = { haptics: true, sounds: false };
let preferences: FeedbackPreferences = readStored();
const listeners = new Set<() => void>();
let lastFeedback = Number.NEGATIVE_INFINITY;
let audio: AudioContext | undefined;
let webHaptics: WebHaptics | undefined;

function readStored(): FeedbackPreferences {
  try {
    const saved: unknown = JSON.parse(localStorage.getItem(KEY) ?? "null");
    if (saved && typeof saved === "object") {
      const data = saved as Partial<FeedbackPreferences>;
      return { haptics: typeof data.haptics === "boolean" ? data.haptics : defaults.haptics, sounds: typeof data.sounds === "boolean" ? data.sounds : defaults.sounds };
    }
  } catch { /* Storage can be unavailable in restricted contexts. */ }
  return { ...defaults };
}

export function getFeedbackPreferences(): FeedbackPreferences { return preferences; }
export function subscribeFeedback(listener: () => void): () => void { listeners.add(listener); return () => listeners.delete(listener); }
export function setFeedbackPreferences(update: Partial<FeedbackPreferences>): void {
  preferences = { ...preferences, ...update };
  try { localStorage.setItem(KEY, JSON.stringify(preferences)); } catch { /* Keep the setting for this session. */ }
  listeners.forEach(listener => listener());
}

/** Call only from a direct user gesture, never from hover or background events. */
export function playFeedback(kind: "selection" | "confirm" = "selection"): void {
  const now = performance.now();
  if (now - lastFeedback < 60) return;
  lastFeedback = now;
  if (preferences.sounds) {
    try {
      audio ??= new AudioContext();
      const oscillator = audio.createOscillator();
      const gain = audio.createGain();
      const start = audio.currentTime;
      oscillator.type = "sine";
      oscillator.frequency.value = kind === "confirm" ? 620 : 480;
      gain.gain.setValueAtTime(0.025, start);
      gain.gain.exponentialRampToValueAtTime(0.0001, start + 0.025);
      oscillator.connect(gain); gain.connect(audio.destination);
      oscillator.onended = () => { oscillator.disconnect(); gain.disconnect(); };
      if (audio.state === "suspended") void audio.resume().catch(() => {});
      oscillator.start(start); oscillator.stop(start + 0.025);
    } catch { /* Feedback never prevents the interaction. */ }
  }
  if (!preferences.haptics) return;
  const mobile = typeof navigator !== "undefined" && navigator.maxTouchPoints > 0 && (/Android|iPhone|iPad|iPod/i.test(navigator.userAgent) || (navigator.platform === "MacIntel" && navigator.maxTouchPoints > 1));
  if (isTauri() && !mobile) {
    void invoke("haptic_feedback", { kind }).catch(() => {});
    return;
  }
  if (!mobile) return;
  try {
    webHaptics ??= new WebHaptics();
    void webHaptics.trigger(kind === "confirm" ? "success" : "selection").catch(() => {});
  } catch { /* Feedback never prevents the interaction. */ }
}
