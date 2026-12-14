// Fuzzy matching for the command palette: every query character must appear
// in order (case-insensitive); runs of adjacent characters and matches at
// word starts score higher, so "rb" ranks "Run · Build" below "Rebuild".

export type Match = {
  score: number;
  /** Indices of the matched characters in the text, for highlighting. */
  indices: number[];
};

function isWordStart(text: string, i: number): boolean {
  if (i === 0) return true;
  const prev = text[i - 1];
  const here = text[i];
  if (/[\s\-_/\\.·:()]/.test(prev)) return true;
  // camelCase boundary
  return prev === prev.toLowerCase() && here !== here.toLowerCase();
}

/** `null` when `query` is not a subsequence of `text`. Spaces in the query are ignored. */
export function fuzzyMatch(query: string, text: string): Match | null {
  const q = query.replace(/\s+/g, "").toLowerCase();
  if (!q) return { score: 0, indices: [] };
  const lower = text.toLowerCase();

  // A plain substring wins outright: it is what people expect to see first.
  const at = lower.indexOf(q);
  if (at >= 0) {
    const indices = Array.from({ length: q.length }, (_, k) => at + k);
    const score = 100 + q.length * 4 + (isWordStart(text, at) ? 20 : 0) - at * 0.1;
    return { score, indices };
  }

  // Greedy left-to-right, preferring word starts when one is ahead.
  const indices: number[] = [];
  let score = 0;
  let from = 0;
  for (let k = 0; k < q.length; k++) {
    const c = q[k];
    let found = -1;
    let starts = -1;
    for (let i = from; i < lower.length; i++) {
      if (lower[i] !== c) continue;
      if (found < 0) found = i;
      if (isWordStart(text, i)) {
        starts = i;
        break;
      }
      // Keep a run going rather than jumping to a later word start.
      if (indices.length > 0 && i === indices[indices.length - 1] + 1) break;
    }
    if (found < 0) return null;
    const i =
      starts >= 0 && !(indices.length > 0 && found === indices[indices.length - 1] + 1)
        ? starts
        : found;
    if (indices.length > 0 && i === indices[indices.length - 1] + 1) score += 6;
    if (isWordStart(text, i)) score += 8;
    score -= (i - from) * 0.2;
    indices.push(i);
    from = i + 1;
  }
  return { score, indices };
}

/** The items whose label matches, best first; ties keep their order. */
export function fuzzyFilter<T>(
  items: T[],
  query: string,
  label: (item: T) => string,
): { item: T; match: Match }[] {
  const out: { item: T; match: Match; order: number }[] = [];
  items.forEach((item, order) => {
    const match = fuzzyMatch(query, label(item));
    if (match) out.push({ item, match, order });
  });
  out.sort((a, b) => b.match.score - a.match.score || a.order - b.order);
  return out.map(({ item, match }) => ({ item, match }));
}
