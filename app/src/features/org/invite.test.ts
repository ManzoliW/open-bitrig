import { expect, test } from "vitest";
import { claimError, readInvite } from "./invite";

const encode = (value: unknown) =>
  "rig1." +
  btoa(String.fromCharCode(...new TextEncoder().encode(JSON.stringify(value))))
    .replace(/\+/g, "-")
    .replace(/\//g, "_")
    .replace(/=+$/, "");

test("an invite code is read from the page's fragment", () => {
  const code = { v: 1, addr: "h:7421", fingerprint: "ab", url: "https://é.example/?>", secret: "s3cret" };
  expect(readInvite("#" + encode(code))).toEqual({ secret: "s3cret", url: "https://é.example/?>" });
  expect(readInvite(`  ${encode(code)}\n`)?.secret).toBe("s3cret");
});

test("anything else is not a code", () => {
  for (const text of ["", "#", "rig1.", "rig1.%%%", "rig1.abc", encode({ v: 2, secret: "a", url: "b" }), encode({ v: 1 }), encode(null)])
    expect(readInvite(text), text).toBeNull();
});

test("an invite that does not work says what to do", () => {
  expect(claimError({ code: -32001, message: "unauthorized" })).toContain("Ask for a new one");
  expect(claimError({ code: -32003, message: "too many attempts; wait a minute" })).toContain("wait a minute");
});
