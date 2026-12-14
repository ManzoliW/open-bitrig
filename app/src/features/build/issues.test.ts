import { describe, expect, it } from "vitest";
import type { Diagnostic } from "../../proto/Diagnostic";
import { countIssues, editorLink, groupIssues, lineCol } from "./issues";

const d = (severity: Diagnostic["severity"], file: string | undefined, line?: number, column?: number, message = "m"): Diagnostic => ({
  severity,
  message,
  file,
  path: file ? `C:\\src\\app\\${file.replace(/\//g, "\\")}` : undefined,
  line,
  column,
});

describe("issues", () => {
  const list = [
    d("warning", "Sources/App/Model.swift", 3, 1),
    d("warning", "Sources/App/View.swift", 40, 2),
    d("error", "Sources/App/View.swift", 12, 5),
    d("error", undefined, undefined, undefined, "Linker failed"),
    d("error", "Sources/App/View.swift", 8, 9),
    d("warning", "Sources/App/Assets.swift", 1),
  ];

  it("groups by file, files with errors first, issues without a file last", () => {
    const groups = groupIssues(list);
    expect(groups.map((g) => g.name)).toEqual(["View.swift", "Assets.swift", "Model.swift", null]);
    expect(groups[0].dir).toBe("Sources/App");
    expect(groups[0].errors).toBe(2);
    expect(groups[0].warnings).toBe(1);
  });

  it("sorts errors first, then by line and column", () => {
    const [view] = groupIssues(list);
    expect(view.items.map((i) => [i.severity, i.line])).toEqual([
      ["error", 8],
      ["error", 12],
      ["warning", 40],
    ]);
  });

  it("filters by severity", () => {
    expect(groupIssues(list, "errors").flatMap((g) => g.items).every((i) => i.severity === "error")).toBe(true);
    expect(groupIssues(list, "errors").map((g) => g.name)).toEqual(["View.swift", null]);
    expect(groupIssues(list, "warnings").map((g) => g.name)).toEqual(["Assets.swift", "Model.swift", "View.swift"]);
    expect(countIssues(list)).toEqual({ errors: 3, warnings: 3 });
  });

  it("links to the local file in the editor", () => {
    expect(editorLink(d("error", "Sources/My App/View.swift", 12, 5))).toBe(
      "vscode://file/C:/src/app/Sources/My%20App/View.swift:12:5",
    );
    expect(editorLink({ severity: "error", message: "m", path: "/Users/me/app/A.swift", line: 2 })).toBe(
      "vscode://file/Users/me/app/A.swift:2",
    );
    // Only on the node (outside the project): no local file to open.
    expect(editorLink({ severity: "error", message: "m", file: "/Applications/Xcode.app/x.h" })).toBeNull();
    expect(lineCol(d("error", "a", 3, 4))).toBe("3:4");
    expect(lineCol(d("error", "a"))).toBe("");
  });
});
