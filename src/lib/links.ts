const TLDS = "com|net|org|io|dev|app|co|me|edu|gov|info|ai|xyz|tv|us|uk|ca|de|jp|fr|au|in|ly|gg|to";
const LINK = new RegExp(
  `(?<![\\w@.])(?:https?://[^\\s<>"]+|www\\.[^\\s<>"]+|[a-z0-9][a-z0-9-]*(?:\\.[a-z0-9-]+)*\\.(?:${TLDS})\\b(?:[/?#][^\\s<>"]*)?)`,
  "gi",
);

const count = (text: string, c: string) => text.split(c).length - 1;

/** Web addresses as [start, end) ranges. Closing punctuation, and a bracket with no opening one, stay out. */
export function findLinks(text: string): [number, number][] {
  return [...text.matchAll(LINK)].flatMap((match): [number, number][] => {
    let link = match[0];
    for (;;) {
      const c = link.at(-1);
      if (c === undefined) return [];
      const unmatched = (c === ")" && count(link, "(") < count(link, ")")) || (c === "]" && !link.includes("["));
      if (!".,;:!?'\"".includes(c) && !unmatched) break;
      link = link.slice(0, -1);
    }
    return [[match.index, match.index + link.length]];
  });
}

export const linkUrl = (link: string) => (/^https?:\/\//i.test(link) ? link : `https://${link}`);
