import { expect, test } from "vitest";
import { errorText, RpcCallError } from "./rpc";

test("error text leaves out the method name and nothing else", () => {
  const error = new RpcCallError("worktree.list", { code: -32003, message: "Files browsing is not supported on Windows" });
  expect(errorText(error)).toBe("Files browsing is not supported on Windows");
  expect(errorText(new Error("not connected to rigd"))).toBe("not connected to rigd");
  expect(errorText("plain")).toBe("plain");
});
