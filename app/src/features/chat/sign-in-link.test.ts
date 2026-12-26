import { describe, expect, it } from "vitest";
import { signInLink } from "./sign-in-link";

const line = (text: string, wrapped = false) => ({ text, wrapped });

describe("signInLink", () => {
  it("joins an address the terminal wrapped", () => {
    expect(signInLink([line("Open:"), line("https://example.com/auth?co"), line("de=1&x=2", true), line("Then paste the code")])).toBe("https://example.com/auth?code=1&x=2");
  });
  it("takes the last address and leaves the sentence's full stop", () => {
    expect(signInLink([line("See https://a.example/help."), line("Go to https://b.example/device.")])).toBe("https://b.example/device");
  });
  it("offers nothing but https", () => {
    expect(signInLink([line("http://a.example javascript:alert(1)")])).toBeNull();
  });
});
