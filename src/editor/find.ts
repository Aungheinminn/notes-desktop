import type { Node as PMNode } from "@tiptap/pm/model";
import { Plugin, PluginKey, type EditorState, type Transaction } from "@tiptap/pm/state";
import { Decoration, DecorationSet } from "@tiptap/pm/view";
import { matchRanges } from "../lib/find";

/** A match, by its place in the document. A table cell counts once however often it matches, with the table's place. */
export interface FindHit { from: number; to: number; cell?: { row: number; column: number } }

interface FindState { query: string; hits: FindHit[]; index: number; marks: DecorationSet }

export const findKey = new PluginKey<FindState>("find");

/** Every match from the top of the note down, as FindInNote.kt does it. */
export function findInDoc(doc: PMNode, query: string): FindHit[] {
  const hits: FindHit[] = [];
  if (!query.trim()) return hits;
  doc.forEach((node, pos) => {
    if (node.type.name === "line") {
      for (const [from, to] of matchRanges(node.textContent, query)) hits.push({ from: pos + 1 + from, to: pos + 1 + to });
    } else if (node.type.name === "table") {
      (node.attrs.rows as string[][]).forEach((cells, row) => cells.forEach((text, column) => {
        if (matchRanges(text, query).length) hits.push({ from: pos, to: pos + node.nodeSize, cell: { row, column } });
      }));
    }
  });
  return hits;
}

const isBefore = (a: FindHit, b: FindHit) =>
  (a.from - b.from || (a.cell?.row ?? 0) - (b.cell?.row ?? 0) || (a.cell?.column ?? 0) - (b.cell?.column ?? 0)) < 0;

function found(doc: PMNode, query: string, hits: FindHit[], index: number): FindState {
  const marks = hits.flatMap((hit, i) => (hit.cell ? [] : [Decoration.inline(hit.from, hit.to, { class: i === index ? "fd cur" : "fd" })]));
  return { query, hits, index, marks: DecorationSet.create(doc, marks) };
}

/** The current match keeps its place while the text around it changes. Once it is gone, the one after it is current. */
function follow(tr: Transaction, now: FindState, hits: FindHit[]): number {
  const current = now.hits[now.index];
  if (!current) return 0;
  const there = { ...current, from: tr.mapping.map(current.from) };
  const next = hits.findIndex((hit) => !isBefore(hit, there));
  return next < 0 ? Math.max(0, hits.length - 1) : next;
}

/** Decorations only, so a search never becomes part of the note, a change to it or a step to undo. */
export const findPlugin = () => new Plugin<FindState>({
  key: findKey,
  state: {
    init: (_, { doc }) => found(doc, "", [], 0),
    apply(tr, now) {
      const asked = tr.getMeta(findKey) as { query?: string; step?: number } | undefined;
      if (asked?.query !== undefined) return found(tr.doc, asked.query, findInDoc(tr.doc, asked.query), 0);
      if (asked?.step && now.hits.length) return found(tr.doc, now.query, now.hits, (now.index + asked.step + now.hits.length) % now.hits.length);
      if (!tr.docChanged || !now.query) return now;
      const hits = findInDoc(tr.doc, now.query);
      return found(tr.doc, now.query, hits, follow(tr, now, hits));
    },
  },
  props: { decorations: (state) => findKey.getState(state)?.marks },
});

export const setFindQuery = (state: EditorState, query: string) => state.tr.setMeta(findKey, { query });
export const stepFind = (state: EditorState, step: 1 | -1) => state.tr.setMeta(findKey, { step });

/** Matching cells of the table at `pos`, and whether each is the current match. */
export function foundCells(state: EditorState, pos: number | undefined): Record<string, boolean> {
  const { hits, index } = findKey.getState(state)!;
  return Object.fromEntries(hits.flatMap((hit, i) => (hit.cell && hit.from === pos ? [[`${hit.cell.row}-${hit.cell.column}`, i === index]] : [])));
}
