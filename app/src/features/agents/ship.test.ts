import { describe, expect, it } from "vitest";
import { RpcCallError } from "../../lib/rpc";
import { mergeSummary, shipError } from "./ship";

describe("ship texts", () => {
  it("drops the method from rigd's errors", () => {
    const e = new RpcCallError("agent.commit", {
      code: -32003,
      message: "nothing to commit: the worktree has no changes",
    });
    expect(shipError(e)).toBe("nothing to commit: the worktree has no changes");
    expect(shipError("plain")).toBe("plain");
  });

  it("summarises each merge outcome", () => {
    const commit = "0123456789abcdef";
    expect(mergeSummary({ outcome: "fast_forward", into: "main", commit })).toBe(
      "Fast-forwarded main to 01234567.",
    );
    expect(mergeSummary({ outcome: "merge_commit", into: "main", commit })).toContain(
      "merge commit 01234567",
    );
    expect(mergeSummary({ outcome: "up_to_date", into: "dev" })).toContain("dev already has");
    expect(mergeSummary({ outcome: "conflict", into: "main", paths: ["a", "b"] })).toContain(
      "conflicts in 2 files",
    );
  });
});
