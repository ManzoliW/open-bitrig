import { describe, expect, it } from "vitest";
import { diffLines, programName, since, splitArgs, splitPatch } from "./diff";

const PATCH = `diff --git a/README.md b/README.md
index 1111111..2222222 100644
--- a/README.md
+++ b/README.md
@@ -1,2 +1,2 @@
-hello
+hello there
 world
diff --git a/notes.txt b/notes.txt
new file mode 100644
index 0000000..3333333
--- /dev/null
+++ b/notes.txt
@@ -0,0 +1 @@
+one
diff --git a/gone.txt b/gone.txt
deleted file mode 100644
--- a/gone.txt
+++ /dev/null
@@ -1 +0,0 @@
-bye
diff --git a/old.txt b/new.txt
similarity 100%
rename from old.txt
rename to new.txt
diff --git a/img.png b/img.png
new file mode 100644
index 0000000..4444444
Binary files /dev/null and b/img.png differ
diff --git "a/sp\\303\\251cial.txt" "b/sp\\303\\251cial.txt"
--- "a/sp\\303\\251cial.txt"
+++ "b/sp\\303\\251cial.txt"
@@ -1 +1 @@
-a
+b
`;

describe("splitPatch", () => {
  it("keys each file's text by its path", () => {
    const files = splitPatch(PATCH);
    expect([...files.keys()]).toEqual([
      "README.md",
      "notes.txt",
      "gone.txt",
      "new.txt",
      "img.png",
      "spécial.txt",
    ]);
    expect(files.get("README.md")).toContain("+hello there\n world\n");
    expect(files.get("README.md")).not.toContain("notes.txt");
    expect(splitPatch("").size).toBe(0);
  });
});

describe("diffLines", () => {
  it("numbers lines in the old and new file", () => {
    const lines = diffLines(splitPatch(PATCH).get("README.md")!);
    const body = lines.filter((l) => l.kind !== "meta");
    expect(body).toEqual([
      { kind: "hunk", text: "@@ -1,2 +1,2 @@" },
      { kind: "del", text: "hello", old: 1 },
      { kind: "add", text: "hello there", new: 1 },
      { kind: "ctx", text: "world", old: 2, new: 2 },
    ]);
  });
});

describe("splitArgs", () => {
  it("splits words and keeps quoted parts together", () => {
    expect(splitArgs("")).toEqual([]);
    expect(splitArgs("  /Q /K  prompt $G ")).toEqual(["/Q", "/K", "prompt", "$G"]);
    expect(splitArgs(`-c 'exec "\${SHELL:-sh}" -l'`)).toEqual(["-c", 'exec "${SHELL:-sh}" -l']);
    expect(splitArgs(`--msg "two words" ""`)).toEqual(["--msg", "two words", ""]);
  });
});

describe("programName and since", () => {
  it("match rigd's branch names and read as short ages", () => {
    expect(programName("claude")).toBe("claude");
    expect(programName("C:\\tools\\codex.exe")).toBe("codex");
    expect(programName("???")).toBe("agent");
    expect(since(undefined)).toBeNull();
    expect(since(1000, 3000)).toBe("now");
    expect(since(0, 90_000)).toBe("1m");
    expect(since(0, 7_200_000)).toBe("2h");
  });
});
