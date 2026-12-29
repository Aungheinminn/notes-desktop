import { getSchema } from "@tiptap/core";
import { history, undo, undoDepth } from "@tiptap/pm/history";
import { Node } from "@tiptap/pm/model";
import { EditorState, type Transaction } from "@tiptap/pm/state";
import { describe, expect, it } from "vitest";
import { matchRanges } from "../lib/find";
import { line, linesFromBody, type Line } from "../lib/richdoc";
import { linesFromDoc, linesToContent } from "./convert";
import { findInDoc, findKey, findPlugin, foundCells, setFindQuery, stepFind } from "./find";
import { extensions } from "./schema";

const schema = getSchema(extensions(() => {}));
const docOf = (lines: Line[]) => Node.fromJSON(schema, linesToContent(lines));
const table = line("", { embed: { type: "table", rows: [["Gas", "Sam"], ["Food", "gas station"]] } });
const drawing = line("", { embed: { type: "drawing", aspect: 0.6, strokes: [] } });

const names = (doc: Node, query: string) => findInDoc(doc, query).map((h) => (h.cell ? `${h.cell.row},${h.cell.column}` : doc.textBetween(h.from, h.to)));

describe("what is found", () => {
  it("is every match, ignoring case", () => {
    const doc = docOf(linesFromBody("Easy noodle soup\n☐ Egg noodles\nNoodles go last, noodle by noodle"));
    expect(names(doc, "NOODLE")).toEqual(["noodle", "noodle", "Noodle", "noodle", "noodle"]);
    expect(names(doc, " soup ")).toEqual(["soup"]);
    expect(names(doc, "rice")).toEqual([]);
    expect(names(doc, "  ")).toEqual([]);
  });

  it("goes down the note through its tables, counting a cell once", () => {
    expect(names(docOf([line("Gas money"), drawing, table, line("more gas")]), "gas")).toEqual(["Gas", "0,0", "1,1", "gas"]);
  });

  it("can be Burmese", () => {
    expect(names(docOf(linesFromBody("မနက်စာ\nကော်ဖီ နှစ်ခွက်")), "ကော်ဖီ")).toEqual(["ကော်ဖီ"]);
  });

  it("keeps its place after letters that change length with their case", () => {
    expect(matchRanges("İß Tea", "tea")).toEqual([[3, 6]]);
    expect(matchRanges("aaa", "aa")).toEqual([[0, 2]]);
  });
});

describe("a search", () => {
  const open = (lines: Line[], query: string) => {
    let state = EditorState.create({ doc: docOf(lines), plugins: [history(), findPlugin()] });
    const run = (tr: Transaction) => { state = state.apply(tr); };
    run(setFindQuery(state, query));
    return {
      run, step: (by: 1 | -1) => run(stepFind(state, by)), type: (text: string, at: number) => run(state.tr.insertText(text, at)),
      get state() { return state; },
      get now() { const { index, hits } = findKey.getState(state)!; return [index + 1, hits.length]; },
      get marks() { return findKey.getState(state)!.marks.find().map((d) => [state.doc.textBetween(d.from, d.to), (d as unknown as { type: { attrs: { class: string } } }).type.attrs.class]); },
    };
  };

  it("steps round in both directions", () => {
    const s = open([line("tea, tea"), line("tea")], "tea");
    expect(s.now).toEqual([1, 3]);
    s.step(-1);
    expect(s.now).toEqual([3, 3]);
    s.step(1);
    s.step(1);
    expect(s.now).toEqual([2, 3]);
    expect(s.marks).toEqual([["tea", "fd"], ["tea", "fd cur"], ["tea", "fd"]]);
  });

  it("follows the text as it is edited", () => {
    const s = open([line("tea"), line("tea")], "tea");
    s.step(1);
    s.type("tea ", 1);
    expect(s.now).toEqual([3, 3]);
    s.run(s.state.tr.delete(1, 4));
    expect(s.now).toEqual([2, 2]);
    s.run(s.state.tr.delete(1, s.state.doc.content.size - 1));
    expect(s.now).toEqual([1, 0]);
  });

  it("moves on to the next match once the current one is changed", () => {
    const s = open([line("tea tea tea")], "tea");
    s.step(1);
    s.type("x", 6);
    expect(s.now).toEqual([2, 2]);
    expect(s.marks[1]).toEqual(["tea", "fd cur"]);
  });

  it("marks table cells, and keeps its place in a table being typed in", () => {
    const s = open([table], "gas");
    s.step(1);
    expect(foundCells(s.state, 0)).toEqual({ "0-0": false, "1-1": true });
    s.run(s.state.tr.setNodeMarkup(0, undefined, { rows: [["Gas", "gas"], ["Food", "gas station"]] }));
    expect([s.now, foundCells(s.state, 0)]).toEqual([[3, 3], { "0-0": false, "0-1": false, "1-1": true }]);
    expect(foundCells(s.state, 5)).toEqual({});
  });

  it("is never part of the note or its undo history", () => {
    const lines = [line("tea"), table];
    const s = open(lines, "tea");
    s.step(1);
    expect(linesFromDoc(s.state.doc)).toEqual(lines);
    expect(undoDepth(s.state)).toBe(0);
    s.type("green ", 1);
    s.run(setFindQuery(s.state, "gas"));
    undo(s.state, s.run);
    expect(linesFromDoc(s.state.doc)).toEqual(lines);
    expect(s.now).toEqual([1, 2]);
  });
});
