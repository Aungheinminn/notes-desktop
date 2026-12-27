import { closeHistory } from "@tiptap/pm/history";
import { Fragment, Slice, type Node as PMNode } from "@tiptap/pm/model";
import { NodeSelection, TextSelection, type EditorState, type Transaction } from "@tiptap/pm/state";
import { calcCompletion } from "../lib/calc";
import { CHECKED, defaultStyle, EMBED_CHAR, markBits, markColor, MAX_INDENT, UNCHECKED, type LineStyle, type ListKind } from "../lib/richdoc";
import { codeOf, STYLE_MARKS, type StyleMark } from "./convert";

export type Command = (state: EditorState, dispatch?: (tr: Transaction) => void) => boolean;

/** A line the selection touches. `from` and `to` are the text it covers: all of it when nothing is selected. */
interface Picked { index: number; pos: number; node: PMNode; from: number; to: number }

const LITERAL_BULLET = /^(- |• )/;

export function selectedLines(state: EditorState): Picked[] {
  const { from, to, empty } = state.selection;
  const out: Picked[] = [];
  if (state.selection instanceof NodeSelection) return out;
  state.doc.forEach((node, pos, index) => {
    const start = pos + 1;
    const end = start + node.content.size;
    if (node.type.name !== "line" || to < start || from > end) return;
    out.push({ index, pos, node, from: empty ? start : Math.max(from, start), to: empty ? end : Math.min(to, end) });
  });
  return out;
}

const setAttrs = (tr: Transaction, l: Picked, attrs: object) => tr.setNodeMarkup(l.pos, null, { ...l.node.attrs, ...attrs });

function mapLines(change: (l: Picked, tr: Transaction) => void): Command {
  return (state, dispatch) => {
    const lines = selectedLines(state);
    if (!lines.length) return false;
    if (dispatch) {
      const tr = closeHistory(state.tr);
      for (const l of lines) change(l, tr);
      dispatch(tr.scrollIntoView());
    }
    return true;
  };
}

export interface FormatState {
  style: LineStyle | null;
  marks: number;
  /** null when the selection mixes colors. */
  color: number | null;
  list: ListKind | null;
  check: boolean;
  quote: boolean;
}

export function formatState(state: EditorState): FormatState {
  const lines = selectedLines(state);
  const same = <T>(f: (l: Picked) => T): T | null => (lines.length && lines.every((l) => f(l) === f(lines[0])) ? f(lines[0]) : null);
  let marks: number | null = null;
  const colors = new Set<number>();
  for (const l of lines) {
    state.doc.nodesBetween(l.from, l.to, (node, pos) => {
      if (!node.isText || Math.max(pos, l.from) >= Math.min(pos + node.nodeSize, l.to)) return;
      const code = codeOf(node.marks);
      marks = marks === null ? markBits(code) : marks & code;
      colors.add(markColor(code));
    });
  }
  const typed = marks === null && state.storedMarks ? codeOf(state.storedMarks) : null;
  return {
    style: same((l) => (l.node.attrs.style as LineStyle | null) ?? defaultStyle(l.index)),
    marks: typed !== null ? markBits(typed) : marks ?? 0,
    color: typed !== null ? markColor(typed) : colors.size > 1 ? null : [...colors][0] ?? 0,
    list: same((l) => l.node.attrs.list as ListKind | null),
    check: lines.length > 0 && lines.every((l) => l.node.attrs.check !== null),
    quote: lines.length > 0 && lines.every((l) => l.node.attrs.quote === true),
  };
}

export const setStyle = (style: LineStyle): Command =>
  mapLines((l, tr) => setAttrs(tr, l, { style: style === defaultStyle(l.index) ? null : style }));

export const toggleList = (kind: ListKind): Command => (state, dispatch) => {
  const off = formatState(state).list === kind;
  return mapLines((l, tr) => setAttrs(tr, l, off ? { list: null } : { list: kind, check: null }))(state, dispatch);
};

export const toggleQuote: Command = (state, dispatch) => {
  const { quote } = formatState(state);
  return mapLines((l, tr) => setAttrs(tr, l, { quote: !quote }))(state, dispatch);
};

export const changeIndent = (delta: number): Command =>
  mapLines((l, tr) => setAttrs(tr, l, { indent: Math.min(Math.max(l.node.attrs.indent + delta, 0), MAX_INDENT) }));

/** A typed bullet becomes the box rather than staying after it. */
export const toggleChecklist: Command = (state, dispatch) => {
  const lines = selectedLines(state);
  if (!lines.length) return false;
  const removing = formatState(state).check;
  if (dispatch) {
    const tr = closeHistory(state.tr);
    for (const l of [...lines].reverse()) {
      if (removing) setAttrs(tr, l, { check: null });
      else if (l.node.attrs.check === null) {
        const bullet = LITERAL_BULLET.exec(l.node.textContent)?.[0].length ?? 0;
        setAttrs(tr, l, { check: false, list: null });
        if (bullet) tr.delete(l.pos + 1, l.pos + 1 + bullet);
      }
    }
    dispatch(tr.scrollIntoView());
  }
  return true;
};

export const toggleCheck = (pos: number): Command => (state, dispatch) => {
  const node = state.doc.nodeAt(pos);
  if (node?.type.name !== "line" || node.attrs.check === null) return false;
  dispatch?.(closeHistory(state.tr).setNodeMarkup(pos, null, { ...node.attrs, check: !node.attrs.check }));
  return true;
};

/** On an empty line there is nothing to format yet, so the choice waits for what is typed next. */
function onText(state: EditorState, dispatch: ((tr: Transaction) => void) | undefined, change: (tr: Transaction, from: number, to: number) => void, stored: (tr: Transaction) => void): boolean {
  const lines = selectedLines(state);
  if (!lines.length) return false;
  if (dispatch) {
    const tr = closeHistory(state.tr);
    if (lines.every((l) => l.from === l.to)) stored(tr);
    else for (const l of lines) if (l.to > l.from) change(tr, l.from, l.to);
    dispatch(tr);
  }
  return true;
}

export const toggleMark = (name: StyleMark): Command => (state, dispatch) => {
  const mark = state.schema.marks[name];
  const on = (formatState(state).marks & STYLE_MARKS[name]) !== 0;
  return onText(state, dispatch,
    (tr, from, to) => (on ? tr.removeMark(from, to, mark) : tr.addMark(from, to, mark.create())),
    (tr) => (on ? tr.removeStoredMark(mark) : tr.addStoredMark(mark.create())));
};

/** Choosing the color already shown clears it, as does 0. */
export const setTextColor = (value: number): Command => (state, dispatch) => {
  const mark = state.schema.marks.color;
  const target = value !== 0 && formatState(state).color === value ? 0 : value;
  return onText(state, dispatch,
    (tr, from, to) => (target ? tr.addMark(from, to, mark.create({ value: target })) : tr.removeMark(from, to, mark)),
    (tr) => (target ? tr.addStoredMark(mark.create({ value: target })) : tr.removeStoredMark(mark)));
};

/** Splits the line, carrying on a checklist, list, quote or indent; on an empty item it ends the list instead. */
export const enter: Command = (state, dispatch) => {
  if (state.selection instanceof NodeSelection) return lineAfter(state.selection.from)(state, dispatch);
  const tr = state.tr.deleteSelection();
  const { $from } = tr.selection;
  if ($from.parent.type.name !== "line") return false;
  if (!dispatch) return true;
  const { attrs, textContent: text } = $from.parent;
  const column = $from.parentOffset;
  const pos = $from.before();
  const next = { style: attrs.style === "mono" ? "mono" : null, list: null, check: null, quote: attrs.quote, indent: attrs.indent };

  if (attrs.check !== null || attrs.list !== null) {
    if (column === 0) {
      dispatch(tr.setNodeMarkup(pos, null, { ...attrs, check: null, list: null }).scrollIntoView());
      return true;
    }
    Object.assign(next, { check: attrs.check === null ? null : false, list: attrs.list });
  } else {
    const bullet = LITERAL_BULLET.exec(text)?.[0];
    if (bullet && column >= bullet.length) {
      if (column === bullet.length) dispatch(tr.delete(pos + 1, pos + 1 + bullet.length).scrollIntoView());
      else dispatch(split(tr, next).insertText(bullet).scrollIntoView());
      return true;
    }
  }
  dispatch(split(tr, next).scrollIntoView());
  return true;
};

const split = (tr: Transaction, attrs: object) =>
  closeHistory(tr).split(tr.selection.from, 1, [{ type: tr.doc.type.schema.nodes.line, attrs }]);

/** At the start of a line: takes off the box, then the list, one indent, the quote, and only then joins lines. */
export const backspace: Command = (state, dispatch) => {
  const { $from, empty } = state.selection;
  if (!empty || $from.parent.type.name !== "line" || $from.parentOffset !== 0) return false;
  const { attrs, content } = $from.parent;
  const pos = $from.before();
  const strip = attrs.check !== null ? { check: null } : attrs.list !== null ? { list: null }
    : attrs.indent > 0 ? { indent: attrs.indent - 1 } : attrs.quote ? { quote: false } : null;
  const tr = closeHistory(state.tr);
  if (strip) {
    dispatch?.(tr.setNodeMarkup(pos, null, { ...attrs, ...strip }).scrollIntoView());
    return true;
  }
  const before = state.doc.resolve(pos).nodeBefore;
  if (!before) return true;
  if (before.type.name === "line") {
    dispatch?.(tr.join(pos).scrollIntoView());
    return true;
  }
  // Text never joins a table or drawing; backspace only takes away an empty line after one.
  if (content.size === 0 && $from.after() < state.doc.content.size) {
    dispatch?.(tr.delete(pos, $from.after()).scrollIntoView());
  }
  return true;
};

/** A space right after a sum's "=" types the answer instead. */
export const completeSum: Command = (state, dispatch) => {
  const { $from, empty } = state.selection;
  if (!empty || $from.parent.type.name !== "line") return false;
  const answer = calcCompletion($from.parent.textContent, $from.parentOffset);
  if (answer === null) return false;
  dispatch?.(closeHistory(state.tr).insertText(answer).scrollIntoView());
  return true;
};

/** The caret goes to the text line after the block at `pos`, which is added when there is none. */
export const lineAfter = (pos: number): Command => (state, dispatch) => {
  const node = state.doc.nodeAt(pos);
  if (!node) return false;
  if (dispatch) {
    const at = pos + node.nodeSize;
    const tr = state.tr;
    if (state.doc.nodeAt(at)?.type.name !== "line") tr.insert(at, state.schema.nodes.line.create());
    dispatch(tr.setSelection(TextSelection.create(tr.doc, at + 1)).scrollIntoView());
  }
  return true;
};

/** For a tool used before the note was ever clicked: the caret goes to an empty line at the end, never the title. */
export const toLastLine: Command = (state, dispatch) => {
  if (dispatch) {
    const { doc, tr } = state;
    const last = doc.lastChild!;
    const reuse = doc.childCount > 1 && last.type.name === "line" && !last.content.size && last.attrs.check === null && last.attrs.list === null;
    if (!reuse) tr.insert(doc.content.size, state.schema.nodes.line.create());
    dispatch(tr.setSelection(TextSelection.create(tr.doc, tr.doc.content.size - 1)).scrollIntoView());
  }
  return true;
};

/**
 * Puts a table or drawing at the caret: an empty line other than the title becomes it, any other line gets it
 * after. A text line always follows, so typing can go on.
 */
export const insertBlock = (type: "table" | "drawing", attrs: object): Command => (state, dispatch) => {
  const { $to } = state.selection;
  const index = Math.min($to.index(0), state.doc.childCount - 1);
  const node = state.doc.child(index);
  const pos = $to.depth ? $to.before(1) : state.selection.from;
  const block = state.schema.nodes[type].create(attrs);
  const reuse = index > 0 && node.type.name === "line" && !node.content.size && node.attrs.check === null && node.attrs.list === null;
  if (dispatch) {
    const tr = closeHistory(state.tr);
    const at = reuse ? pos : pos + node.nodeSize;
    if (reuse) tr.replaceWith(pos, pos + node.nodeSize, block);
    else tr.insert(at, block);
    const after = at + block.nodeSize;
    if (tr.doc.nodeAt(after)?.type.name !== "line") tr.insert(after, state.schema.nodes.line.create());
    dispatch(tr.setSelection(TextSelection.create(tr.doc, after + 1)).scrollIntoView());
  }
  return true;
};

/** Pasted text as lines that join onto the line being typed in at both ends, in the format around the caret. */
export function textSlice(state: EditorState, text: string): Slice {
  const { schema, storedMarks, selection } = state;
  const marks = storedMarks ?? selection.$from.marks();
  const lines = text.replace(/\r\n?/g, "\n").replaceAll(EMBED_CHAR, "").split("\n");
  return new Slice(Fragment.from(lines.map((l) => schema.nodes.line.create(null, l ? schema.text(l, marks) : null))), 1, 1);
}

/** A box typed or pasted at the start of a plain line makes it a checklist item. */
export function convertTypedBoxes(state: EditorState): Transaction | null {
  const found: { pos: number; node: PMNode; check: boolean }[] = [];
  state.doc.forEach((node, pos) => {
    if (node.type.name !== "line" || node.attrs.check !== null || node.attrs.list !== null) return;
    const text = node.textContent;
    if (text.startsWith(UNCHECKED) || text.startsWith(CHECKED)) found.push({ pos, node, check: text.startsWith(CHECKED) });
  });
  if (!found.length) return null;
  const { tr } = state;
  for (const { pos, node, check } of found.reverse()) {
    tr.setNodeMarkup(pos, null, { ...node.attrs, check }).delete(pos + 1, pos + 1 + UNCHECKED.length);
  }
  return tr;
}
