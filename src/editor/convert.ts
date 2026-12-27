import type { JSONContent } from "@tiptap/core";
import type { Mark, Node as PMNode } from "@tiptap/pm/model";
import { BOLD, EMBED_CHAR, ITALIC, line, markBits, markCode, markColor, STRIKE, UNDERLINE, type Line } from "../lib/richdoc";

export const STYLE_MARKS = { bold: BOLD, italic: ITALIC, underline: UNDERLINE, strike: STRIKE } as const;
export type StyleMark = keyof typeof STYLE_MARKS;
const NAMES = Object.keys(STYLE_MARKS) as StyleMark[];

function marksJson(code: number): JSONContent["marks"] {
  const color = markColor(code);
  return [
    ...NAMES.filter((n) => markBits(code) & STYLE_MARKS[n]).map((type) => ({ type })),
    ...(color ? [{ type: "color", attrs: { value: color } }] : []),
  ];
}

export const codeOf = (marks: readonly Mark[]): number => marks.reduce((code, m) => {
  if (m.type.name === "color") return markCode(markBits(code), m.attrs.value as number);
  return code | (STYLE_MARKS[m.type.name as StyleMark] ?? 0);
}, 0);

export function linesToContent(lines: Line[]): JSONContent {
  return {
    type: "doc",
    content: lines.map((l) => {
      if (l.embed?.type === "table") return { type: "table", attrs: { rows: l.embed.rows } };
      if (l.embed) return { type: "drawing", attrs: { aspect: l.embed.aspect, strokes: l.embed.strokes } };
      const content: JSONContent[] = [];
      for (let i = 0; i < l.text.length;) {
        let j = i + 1;
        while (j < l.text.length && l.marks[j] === l.marks[i]) j++;
        content.push({ type: "text", text: l.text.slice(i, j), marks: marksJson(l.marks[i]) });
        i = j;
      }
      return { type: "line", attrs: { style: l.style, list: l.list, check: l.check, quote: l.quote, indent: l.indent }, content };
    }),
  };
}

export function linesFromDoc(doc: PMNode): Line[] {
  const out: Line[] = [];
  doc.forEach((node) => {
    if (node.type.name === "table") return out.push(line("", { embed: { type: "table", rows: node.attrs.rows } }));
    if (node.type.name === "drawing") return out.push(line("", { embed: { type: "drawing", aspect: node.attrs.aspect, strokes: node.attrs.strokes } }));
    let text = "";
    const marks: number[] = [];
    node.forEach((child) => {
      const piece = (child.text ?? "").replaceAll("\n", " ").replaceAll(EMBED_CHAR, "");
      text += piece;
      for (let i = 0; i < piece.length; i++) marks.push(codeOf(child.marks));
    });
    const { style, list, check, quote, indent } = node.attrs;
    out.push(line(text, { marks, style, list, check, quote, indent }));
  });
  return out;
}
