/** A line of the terminal; `wrapped` ones go on from the line before. */
export type ScreenLine = { text: string; wrapped: boolean };

/** The page a CLI asks its user to open: the last whole https address it wrote. */
export function signInLink(lines: ScreenLine[]): string | null {
  const text = lines.map((line, at) => (at > 0 && !line.wrapped ? "\n" : "") + line.text).join("");
  const found = text.match(/https:\/\/[^\s"'<>\u0000-\u001f]+/g)?.at(-1)?.replace(/[.,;:)\]]+$/, "");
  return found && URL.canParse(found) ? found : null;
}
