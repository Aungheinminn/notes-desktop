/**
 * The note format shared with the Android app (RichDoc.kt, RichDocJson.kt). `doc` holds
 * `{"v":1,"blocks":[...]}`; a block without a `type` is a line of text, and a reader skips types it doesn't know.
 * `marks` and `colors` are runs of [start, end, value] over the line's UTF-16 units, end exclusive.
 */

export const UNCHECKED = "☐ ";
export const CHECKED = "☑ ";
/** Android's stand-in for a table or drawing in the plain text; it never belongs in a line here. */
export const EMBED_CHAR = "￼";
export const MAX_INDENT = 4;

export const LINE_STYLES = ["title", "heading", "subheading", "body", "mono"] as const;
export type LineStyle = (typeof LINE_STYLES)[number];
export const LIST_KINDS = ["bullet", "dash", "number"] as const;
export type ListKind = (typeof LIST_KINDS)[number];
export const STROKE_TOOLS = ["pen", "marker"] as const;
export type StrokeTool = (typeof STROKE_TOOLS)[number];
export const INK_COLORS = ["accent", "ink", "red", "green"] as const;
export type InkColor = (typeof INK_COLORS)[number];

export const BOLD = 1;
export const ITALIC = 2;
export const UNDERLINE = 4;
export const STRIKE = 8;
const STYLE_BITS = 0xf;
const COLOR_SHIFT = 4;
const PALETTE_COLORS = 6;
const CUSTOM_COLOR = 1 << 24;

export const customColor = (rgb: number) => CUSTOM_COLOR | (rgb & 0xffffff);
export const isCustom = (color: number) => (color & CUSTOM_COLOR) !== 0;
export const colorHex = (color: number) => `#${(color & 0xffffff).toString(16).padStart(6, "0")}`;
export const markBits = (code: number) => code & STYLE_BITS;
export const markColor = (code: number) => code >>> COLOR_SHIFT;
export const markCode = (bits: number, color: number) => (bits & STYLE_BITS) | (color << COLOR_SHIFT);
const validColor = (color: number) =>
  color > 0 && isCustom(color) ? customColor(color) : Math.min(Math.max(color, 0), PALETTE_COLORS - 1);

/** Points are x, y pairs and `width` a line width, all as fractions of the canvas width. */
export interface Stroke { tool: StrokeTool; color: InkColor; width: number; points: number[] }
export interface Table { type: "table"; rows: string[][] }
export interface Drawing { type: "drawing"; aspect: number; strokes: Stroke[] }
export type Embed = Table | Drawing;

export interface Line {
  text: string;
  /** One code per UTF-16 unit: style bits low, text color above them. */
  marks: number[];
  /** null is the default for the position: Subheading first, Body after. */
  style: LineStyle | null;
  list: ListKind | null;
  check: boolean | null;
  quote: boolean;
  indent: number;
  embed: Embed | null;
}

export const DEFAULT_ASPECT = 0.6;
export const defaultStyle = (index: number): LineStyle => (index === 0 ? "subheading" : "body");
export const line = (text = "", rest: Partial<Line> = {}): Line => ({
  text, marks: new Array<number>(text.length).fill(0), style: null, list: null, check: null, quote: false, indent: 0, embed: null, ...rest,
});
export const quantize = (v: number) => Math.round(v * 10_000) / 10_000;

function linePlain(text: string): Line {
  if (text.startsWith(UNCHECKED)) return line(text.slice(UNCHECKED.length), { check: false });
  if (text.startsWith(CHECKED)) return line(text.slice(CHECKED.length), { check: true });
  return line(text);
}

export const linesFromBody = (body: string): Line[] => body.replaceAll(EMBED_CHAR, "").split("\n").map(linePlain);

export function plainText(lines: Line[], drawingLabel: string): string {
  let number = 0;
  return lines.flatMap((l) => {
    number = l.list === "number" ? number + 1 : 0;
    if (l.embed?.type === "table") {
      return l.embed.rows.map((row) => row.map((c) => c.trim()).filter(Boolean).join(" | ")).filter(Boolean);
    }
    if (l.embed) return l.embed.strokes.length ? [drawingLabel] : [];
    const box = l.check === null ? "" : l.check ? CHECKED : UNCHECKED;
    const marker = l.list === "number" ? `${number}. ` : l.list === "bullet" ? "• " : l.list === "dash" ? "– " : "";
    return [box + marker + l.text];
  }).join("\n");
}

const hasFormatting = (l: Line) =>
  l.embed !== null || l.style !== null || l.list !== null || l.quote || l.indent > 0 || l.marks.some((m) => m !== 0);

function runs(codes: number[], value: (code: number) => number): number[][] | undefined {
  const out: number[][] = [];
  for (let i = 0; i < codes.length;) {
    const v = value(codes[i]);
    let j = i + 1;
    while (j < codes.length && value(codes[j]) === v) j++;
    if (v !== 0) out.push([i, j, v]);
    i = j;
  }
  return out.length ? out : undefined;
}

export function toJson(lines: Line[]): string {
  const blocks = lines.map((l) => {
    if (l.embed?.type === "table") return { type: "table", rows: l.embed.rows };
    if (l.embed) {
      const strokes = l.embed.strokes.map((s) => ({ tool: s.tool, color: s.color, width: quantize(s.width), points: s.points.map(quantize) }));
      return { type: "drawing", aspect: quantize(l.embed.aspect), strokes };
    }
    return {
      text: l.text,
      style: l.style ?? undefined,
      list: l.list ?? undefined,
      check: l.check ?? undefined,
      quote: l.quote || undefined,
      indent: l.indent || undefined,
      marks: runs(l.marks, markBits),
      colors: runs(l.marks, markColor),
    };
  });
  return JSON.stringify({ v: 1, blocks });
}

/** null keeps a note of plain lines and checklists stored as its body alone. */
export const docJsonOrNull = (lines: Line[]): string | null => (lines.some(hasFormatting) ? toJson(lines) : null);

type Json = Record<string, unknown>;
const isObject = (v: unknown): v is Json => typeof v === "object" && v !== null && !Array.isArray(v);
const oneOf = <T extends string>(all: readonly T[], v: unknown): T | null => all.find((x) => x === v) ?? null;
const int = (v: unknown) => (typeof v === "number" && Number.isFinite(v) ? Math.trunc(v) : 0);
const clamp = (v: number, lo: number, hi: number) => Math.min(Math.max(v, lo), hi);

function applyRuns(list: unknown, codes: number[], apply: (code: number, v: number) => number) {
  if (!Array.isArray(list)) return;
  for (const run of list) {
    if (!Array.isArray(run)) continue;
    const start = clamp(int(run[0]), 0, codes.length);
    const end = clamp(int(run[1]), start, codes.length);
    for (let i = start; i < end; i++) codes[i] = apply(codes[i], int(run[2]));
  }
}

function readLine(o: Json): Line {
  const text = String(o.text ?? "").replaceAll("\n", " ").replaceAll(EMBED_CHAR, "");
  const marks = new Array<number>(text.length).fill(0);
  applyRuns(o.marks, marks, (code, v) => code | markBits(v));
  applyRuns(o.colors, marks, (code, v) => markCode(code, validColor(v)));
  const list = oneOf(LIST_KINDS, o.list);
  return line(text, {
    marks,
    style: oneOf(LINE_STYLES, o.style),
    list,
    check: list === null && "check" in o ? o.check === true : null,
    quote: o.quote === true,
    indent: clamp(int(o.indent), 0, MAX_INDENT),
  });
}

function readTable(o: Json): Table | null {
  if (!Array.isArray(o.rows)) return null;
  const rows = o.rows.filter(Array.isArray).map((row) => row.map((c) => String(c ?? "").replaceAll("\n", " ")));
  const columns = Math.max(0, ...rows.map((r) => r.length));
  if (columns === 0) return null;
  return { type: "table", rows: rows.map((r) => [...r, ...new Array<string>(columns - r.length).fill("")]) };
}

function readStroke(v: unknown): Stroke | null {
  if (!isObject(v) || !Array.isArray(v.points)) return null;
  const points = v.points.slice(0, Math.floor(v.points.length / 2) * 2);
  if (!points.length || points.some((p) => typeof p !== "number" || !Number.isFinite(p))) return null;
  return {
    tool: oneOf(STROKE_TOOLS, v.tool) ?? "pen",
    color: oneOf(INK_COLORS, v.color) ?? "ink",
    width: typeof v.width === "number" && v.width > 0 ? v.width : 0.01,
    points,
  };
}

function readDrawing(o: Json): Drawing {
  const strokes = Array.isArray(o.strokes) ? o.strokes.map(readStroke).filter((s) => s !== null) : [];
  const aspect = typeof o.aspect === "number" && o.aspect > 0 ? clamp(o.aspect, 0.1, 4) : DEFAULT_ASPECT;
  return { type: "drawing", aspect, strokes };
}

/** null when `json` isn't a doc this version can read. */
export function parseDoc(json: string): Line[] | null {
  let root: unknown;
  try {
    root = JSON.parse(json);
  } catch {
    return null;
  }
  if (!isObject(root) || !Array.isArray(root.blocks) || !root.blocks.every(isObject)) return null;
  const lines = root.blocks.flatMap((o: Json) => {
    const type = o.type ?? "text";
    const embed = type === "table" ? readTable(o) : type === "drawing" ? readDrawing(o) : null;
    if (embed) return [line("", { embed })];
    return type === "text" ? [readLine(o)] : [];
  });
  return lines.length ? lines : [line()];
}

export const loadLines = (body: string, doc: string | null): Line[] => (doc && parseDoc(doc)) || linesFromBody(body);
