/** How Kotlin compares two characters ignoring case, one UTF-16 unit at a time, so both apps find the same things. */
function fold(unit: string): string {
  const upper = unit.toUpperCase();
  return (upper.length === 1 ? upper : unit).toLowerCase()[0];
}

const folded = (text: string) => Array.from({ length: text.length }, (_, i) => fold(text[i])).join("");

/** Where `query` appears in `text`, ignoring case, as non-overlapping [start, end) pairs. */
export function matchRanges(text: string, query: string): [number, number][] {
  const q = folded(query.trim());
  if (!q) return [];
  const lower = folded(text);
  const out: [number, number][] = [];
  for (let at = lower.indexOf(q); at >= 0; at = lower.indexOf(q, at + q.length)) out.push([at, at + q.length]);
  return out;
}
